//! 显示链的装饰投影：把各领域的显示元数据统一投影到显示坐标。
//!
//! 装饰以「领域键 + 组合坐标范围」表达，权威仍属其领域所有者：
//! - diff hunk 与词级变化由 MultiBuffer 的投影提供；
//! - 搜索命中与宿主 hunk 由 Editor 注入锚点范围。
//!
//! 折叠候选由 `DisplaySnapshot` 按需查询语法折叠范围，不经过本模块。
//! DisplayMap 在同一显示版本上把输入投影为显示行坐标并随快照保存；
//! EditorElement 只从 DisplaySnapshot 按视口消费，不持有显示坐标副本。

use std::{
    fmt,
    ops::Range,
    sync::{Arc, OnceLock},
};

use gpui::SharedString;
use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::{
    DiffHunkSource, MultiBufferAnchor, MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot,
    ResolvedDiffHunk, WordDiffs,
};
use zcv_text::{Affinity, ByteOffset, Line, TextRange};

use crate::scrollbar::ScrollbarMarkerKind;

use super::{DisplayRange, DisplaySnapshot};

/// 宿主注入的 hunk 展示数据。
/// 文本内容仍由 MultiBuffer 持有，Editor 只消费锚点范围和视觉语义。
#[derive(Clone, Debug, PartialEq)]
pub struct EditorHunk {
    pub id: SharedString,
    pub range: Range<MultiBufferAnchor>,
    pub(crate) parts: Arc<[EditorHunkPart]>,
}

impl EditorHunk {
    /// 由一段 Git 冲突标记构造未解决的冲突 hunk。
    ///
    /// `outer` 是包含冲突标记的完整源范围，`theirs_start` 是传入侧正文的起始偏移；
    /// `map_offset` 把源字节偏移映射到目标文档坐标（普通编辑器为恒等映射，项目差异视图使用 excerpt 输出偏移），再锚定到当前 `snapshot`。范围无效时返回 `None`。
    pub fn conflict(
        id: impl Into<SharedString>,
        snapshot: &MultiBufferSnapshot,
        outer: Range<usize>,
        theirs_start: usize,
        map_offset: impl Fn(usize) -> usize,
    ) -> Option<Self> {
        let start = map_offset(outer.start);
        let mid = map_offset(theirs_start);
        let end = map_offset(outer.end);
        let len = snapshot.len_bytes().get();
        if start > mid || mid > end || end > len {
            return None;
        }
        let start_anchor = snapshot.anchor_at(MultiBufferOffset::new(start), Affinity::Before);
        let mid_anchor = snapshot.anchor_at(MultiBufferOffset::new(mid), Affinity::Before);
        let end_anchor = snapshot.anchor_at(MultiBufferOffset::new(end), Affinity::Before);
        Some(Self {
            id: id.into(),
            range: start_anchor..end_anchor,
            parts: vec![
                EditorHunkPart {
                    range: start_anchor..mid_anchor,
                    content_kind: DiffHunkKind::Deleted,
                    marker_kind: EditorHunkMarkerKind::Conflict,
                },
                EditorHunkPart {
                    range: mid_anchor..end_anchor,
                    content_kind: DiffHunkKind::Added,
                    marker_kind: EditorHunkMarkerKind::Conflict,
                },
            ]
            .into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EditorHunkPart {
    pub(crate) range: Range<MultiBufferAnchor>,
    pub(crate) content_kind: DiffHunkKind,
    pub(crate) marker_kind: EditorHunkMarkerKind,
}

/// Git hunk 的外围状态标记。
///
/// 内容背景由 `content_kind` 决定；
/// gutter 和滚动条则由这里的状态决定，因此冲突可以复用新增/删除的内容背景，同时保留冲突专有的标记颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorHunkMarkerKind {
    /// 普通 Git diff hunk，颜色由具体差异类型决定。
    Diff(DiffHunkKind),
    /// 未解决的 Git 冲突，使用主题中的冲突颜色。
    Conflict,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HunkControlTarget {
    Diff(DiffHunkSource),
    Editor(EditorHunk),
}

/// 搜索命中的显示装饰输入：已解析到组合坐标的匹配范围与活动序号。
///
/// 搜索会话（query、活动匹配、替换）仍由 Editor 的搜索状态拥有；
/// 这里只承载供显示链投影的范围输入，不构成第二份搜索权威。
#[derive(Clone, Debug)]
pub(crate) struct SearchDecorationInput {
    pub(crate) ranges: Arc<[MultiBufferRange]>,
    pub(crate) active_index: usize,
}

impl SearchDecorationInput {
    pub(crate) fn new(ranges: Arc<[MultiBufferRange]>, active_index: usize) -> Self {
        Self {
            ranges,
            active_index,
        }
    }
}

/// 绑定一条显示快照的全部显示装饰。
///
/// 随 DisplaySnapshot 整体替换、可丢弃、可重建，不跨显示版本解释旧坐标。
#[derive(Clone)]
pub(crate) struct DisplayDecorations {
    editor_hunks: Arc<[EditorHunk]>,
    diff_cache: Arc<OnceLock<Arc<DiffDecorationSnapshot>>>,
    search: Option<Arc<SearchDecorationSnapshot>>,
    annotations: Option<Arc<AnnotationDecorationSnapshot>>,
}

impl fmt::Debug for DisplayDecorations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DisplayDecorations").finish_non_exhaustive()
    }
}

impl DisplayDecorations {
    /// 无任何装饰的占位值；用于构造投影装饰前的基线显示快照。
    pub(crate) fn empty() -> Self {
        Self {
            editor_hunks: Arc::from([]),
            diff_cache: Arc::new(OnceLock::new()),
            search: None,
            annotations: None,
        }
    }

    pub(crate) fn new(
        search: Option<&SearchDecorationInput>,
        editor_hunks: Arc<[EditorHunk]>,
        cached_diff: Option<Arc<DiffDecorationSnapshot>>,
        annotations: &Arc<[AnnotationDecoration]>,
    ) -> Self {
        let diff_cache = Arc::new(OnceLock::new());
        if let Some(cached_diff) = cached_diff {
            let _ = diff_cache.set(cached_diff);
        }
        let search = search.map(|input| {
            Arc::new(SearchDecorationSnapshot::from_ranges(
                Arc::clone(&input.ranges),
                input.active_index,
            ))
        });
        let annotations = (!annotations.is_empty()).then(|| {
            Arc::new(AnnotationDecorationSnapshot::from_entries(Arc::clone(
                annotations,
            )))
        });
        Self {
            editor_hunks,
            diff_cache,
            search,
            annotations,
        }
    }

    pub(crate) fn diff(&self, snapshot: &DisplaySnapshot) -> Arc<DiffDecorationSnapshot> {
        Arc::clone(
            self.diff_cache.get_or_init(|| {
                Arc::new(DiffDecorationSnapshot::new(snapshot, &self.editor_hunks))
            }),
        )
    }

    pub(crate) fn cached_diff(&self) -> Option<Arc<DiffDecorationSnapshot>> {
        self.diff_cache.get().cloned()
    }

    pub(crate) fn diff_for_viewport(
        &self,
        snapshot: &DisplaySnapshot,
        viewport: Range<usize>,
    ) -> Arc<DiffDecorationSnapshot> {
        let lines = snapshot.logical_lines_for_display_rows(viewport);
        let buffer = snapshot.buffer_snapshot();
        let hunk_count = buffer.diff_hunk_count();
        let resolved = buffer.diff_hunks_in_lines(lines);
        Arc::new(DiffDecorationSnapshot::from_indexed_resolved(
            snapshot,
            resolved,
            &self.editor_hunks,
            hunk_count,
        ))
    }

    pub(crate) fn search(&self) -> Option<Arc<SearchDecorationSnapshot>> {
        self.search.as_ref().map(Arc::clone)
    }

    pub(crate) fn annotations(&self) -> Option<Arc<AnnotationDecorationSnapshot>> {
        self.annotations.as_ref().map(Arc::clone)
    }

    /// 只替换 diff 域，搜索域与标注域保持原快照。
    pub(crate) fn with_diff_inputs(&self, editor_hunks: Arc<[EditorHunk]>) -> Self {
        Self {
            editor_hunks,
            diff_cache: Arc::new(OnceLock::new()),
            search: self.search.clone(),
            annotations: self.annotations.clone(),
        }
    }

    /// 只替换搜索域，diff 域与标注域保持原快照。
    pub(crate) fn with_search(&self, search: Option<Arc<SearchDecorationSnapshot>>) -> Self {
        Self {
            editor_hunks: Arc::clone(&self.editor_hunks),
            diff_cache: Arc::clone(&self.diff_cache),
            search,
            annotations: self.annotations.clone(),
        }
    }

    /// 只替换标注域，diff 域与搜索域保持原快照。
    pub(crate) fn with_annotations(
        &self,
        annotations: Option<Arc<AnnotationDecorationSnapshot>>,
    ) -> Self {
        Self {
            editor_hunks: Arc::clone(&self.editor_hunks),
            diff_cache: Arc::clone(&self.diff_cache),
            search: self.search.clone(),
            annotations,
        }
    }
}

/// hunks 的单遍装饰数据：滚动条标记、竖条与点击区域共用行区间计算。
#[derive(Clone)]
pub(crate) struct HunkRendering {
    /// 滚动条标记：显示行区间、旧/新侧类型和暂存语义；文本行颜色由组合行状态提供。
    pub(crate) scrollbar_rows: Vec<(Range<usize>, DiffHunkKind, DiffHunkStaging)>,
    /// gutter 竖条：按暂存语义区分空心 / 实心。
    pub(crate) strips: Vec<(Range<usize>, DiffHunkKind, DiffHunkStaging)>,
    pub(crate) hit_regions: Vec<(Range<usize>, usize, DiffHunkKind)>,
    /// hunk 操作栏的锚定显示范围；控件取范围起点作为右上角所在行。
    pub(crate) controls: Vec<(Range<usize>, HunkControlTarget)>,
    /// 与 controls 同序的稳定组合 hunk 序号。
    control_indices: Vec<usize>,
    /// 宿主注入的 hunk 行范围与视觉语义。
    pub(crate) editor_hunks: Vec<(Range<usize>, EditorHunk)>,
    pub(crate) editor_hunk_parts: Vec<(Range<usize>, DiffHunkKind, EditorHunkMarkerKind)>,
    /// 展开的 hollow（已暂存）连续块；边框只在块首 / 末行按该行背景色绘制，相邻行之间不画线。
    pub(crate) hollow_blocks: Vec<Range<usize>>,
    /// 展开 hunk 的词级变化片段（组合文档字节范围 + 新增/删除色）。
    pub(crate) word_diff_highlights: WordDiffs,
}

/// 绑定一条显示快照的 diff 装饰派生状态。
///
/// 逻辑 hunk 按视口解析；词级范围按偏移顺序经前向游标投影，再按显示行排序供视口查询。
#[derive(Clone)]
pub(crate) struct DiffDecorationSnapshot {
    rendering: HunkRendering,
    expanded: Vec<(usize, bool)>,
    projected_word_diff_highlights: Vec<(DiffHunkKind, DisplayRange)>,
    scrollbar_diff_markers: Vec<(Range<usize>, DiffHunkKind)>,
}

impl DiffDecorationSnapshot {
    pub(crate) fn new(snapshot: &DisplaySnapshot, editor_hunks: &[EditorHunk]) -> Self {
        let buffer = snapshot.buffer_snapshot();
        Self::from_indexed_resolved(
            snapshot,
            buffer.resolved_diff_hunks(),
            editor_hunks,
            buffer.diff_hunk_count(),
        )
    }

    fn from_indexed_resolved(
        snapshot: &DisplaySnapshot,
        resolved: Vec<(usize, ResolvedDiffHunk)>,
        editor_hunks: &[EditorHunk],
        hunk_count: usize,
    ) -> Self {
        let expanded = resolved
            .iter()
            .map(|(index, hunk)| (*index, hunk.expanded))
            .collect::<Vec<_>>();
        let mut rendering = hunk_rendering_indexed(snapshot, resolved.into_iter());
        rendering.editor_hunks = editor_hunk_rendering(snapshot, editor_hunks);
        let editor_controls = rendering
            .editor_hunks
            .iter()
            .enumerate()
            .map(|(index, (rows, hunk))| {
                (
                    rows.clone(),
                    HunkControlTarget::Editor(hunk.clone()),
                    hunk_count + index,
                )
            })
            .collect::<Vec<_>>();
        for (range, target, index) in editor_controls {
            rendering.control_indices.push(index);
            rendering.controls.push((range, target));
        }
        sort_controls(&mut rendering);
        rendering.editor_hunk_parts = editor_hunk_part_rendering(snapshot, editor_hunks);
        let mut word_diff_highlights = rendering.word_diff_highlights.clone();
        word_diff_highlights.sort_unstable_by_key(|(_, range)| (range.start, range.end));
        let mut point_converter = snapshot.display_point_converter();
        let mut projected_word_diff_highlights = Vec::new();
        for (kind, range) in word_diff_highlights {
            let Ok(text_range) = MultiBufferRange::new(
                MultiBufferOffset::new(range.start),
                MultiBufferOffset::new(range.end),
            ) else {
                continue;
            };
            if let Ok(Some(projected)) = point_converter.map(text_range) {
                projected_word_diff_highlights.push((kind, projected));
            }
        }
        projected_word_diff_highlights.sort_unstable_by_key(|(_, range)| {
            (
                range.start().row().get(),
                range.start().column().get(),
                range.end().row().get(),
                range.end().column().get(),
            )
        });

        let mut scrollbar_diff_markers = rendering
            .scrollbar_rows
            .iter()
            .map(|(rows, kind, _)| (rows.clone(), *kind))
            .collect::<Vec<_>>();
        for (rows, index, kind) in &rendering.hit_regions {
            if *kind == DiffHunkKind::Deleted
                && !expanded
                    .binary_search_by_key(index, |(expanded_index, _)| *expanded_index)
                    .ok()
                    .is_some_and(|offset| expanded[offset].1)
            {
                scrollbar_diff_markers.push((rows.clone(), DiffHunkKind::Deleted));
            }
        }

        Self {
            rendering,
            expanded,
            projected_word_diff_highlights,
            scrollbar_diff_markers,
        }
    }

    pub(crate) fn rendering_for_viewport(&self, viewport: Range<usize>) -> HunkRendering {
        HunkRendering {
            scrollbar_rows: visible_triples(&self.rendering.scrollbar_rows, &viewport),
            strips: visible_triples(&self.rendering.strips, &viewport),
            hit_regions: visible_triples(&self.rendering.hit_regions, &viewport),
            controls: Vec::new(),
            control_indices: Vec::new(),
            editor_hunks: visible_pairs(&self.rendering.editor_hunks, &viewport),
            editor_hunk_parts: visible_triples(&self.rendering.editor_hunk_parts, &viewport),
            hollow_blocks: visible_ranges(&self.rendering.hollow_blocks, &viewport),
            word_diff_highlights: Vec::new(),
        }
    }

    pub(crate) fn visible_controls(
        &self,
        viewport: &Range<usize>,
    ) -> Vec<(usize, Range<usize>, HunkControlTarget)> {
        let start = self
            .rendering
            .controls
            .partition_point(|(rows, _)| rows.end <= viewport.start);
        self.rendering.controls[start..]
            .iter()
            .enumerate()
            .take_while(|(_, (rows, _))| rows.start < viewport.end)
            .filter(|(_, (rows, _))| ranges_overlap(rows, viewport))
            .map(|(index, (rows, target))| {
                (
                    self.rendering.control_indices[start + index],
                    rows.clone(),
                    target.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn visible_word_diff_highlights<'a>(
        &'a self,
        viewport: &'a Range<usize>,
    ) -> impl Iterator<Item = (DiffHunkKind, DisplayRange)> + 'a {
        let start = self
            .projected_word_diff_highlights
            .partition_point(|(_, range)| {
                range.end().row().get().max(range.start().row().get() + 1) <= viewport.start
            });
        self.projected_word_diff_highlights[start..]
            .iter()
            .take_while(|(_, range)| range.start().row().get() < viewport.end)
            .filter(|(_, range)| {
                let range_start = range.start().row().get();
                let range_end = range.end().row().get().max(range_start + 1);
                range_start < viewport.end && range_end > viewport.start
            })
            .copied()
    }

    pub(crate) fn is_expanded(&self, index: usize) -> bool {
        self.expanded
            .binary_search_by_key(&index, |(expanded_index, _)| *expanded_index)
            .ok()
            .is_some_and(|offset| self.expanded[offset].1)
    }

    /// 滚动条 diff 标记的显示行范围；几何换算由 Editor 的后台任务完成。
    pub(crate) fn scrollbar_marker_ranges(
        &self,
    ) -> impl Iterator<Item = (Range<usize>, ScrollbarMarkerKind)> + '_ {
        let diff_markers = self.scrollbar_diff_markers.iter().map(|(rows, kind)| {
            (
                rows.clone(),
                ScrollbarMarkerKind::Git(EditorHunkMarkerKind::Diff(*kind)),
            )
        });
        let editor_hunk_markers = self
            .rendering
            .editor_hunk_parts
            .iter()
            .map(|(rows, _, marker)| (rows.clone(), ScrollbarMarkerKind::Git(*marker)));
        diff_markers.chain(editor_hunk_markers)
    }
}

fn ranges_overlap(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start < right.end && right.start < left.end
}

fn visible_pairs<T: Clone>(
    items: &[(Range<usize>, T)],
    viewport: &Range<usize>,
) -> Vec<(Range<usize>, T)> {
    let start = items.partition_point(|(range, _)| range.end <= viewport.start);
    items[start..]
        .iter()
        .take_while(|(range, _)| range.start < viewport.end)
        .filter(|(range, _)| ranges_overlap(range, viewport))
        .map(|(range, value)| (range.clone(), value.clone()))
        .collect()
}

fn visible_ranges(items: &[Range<usize>], viewport: &Range<usize>) -> Vec<Range<usize>> {
    let start = items.partition_point(|range| range.end <= viewport.start);
    items[start..]
        .iter()
        .take_while(|range| range.start < viewport.end)
        .filter(|range| ranges_overlap(range, viewport))
        .cloned()
        .collect()
}

fn visible_triples<T: Clone, U: Clone>(
    items: &[(Range<usize>, T, U)],
    viewport: &Range<usize>,
) -> Vec<(Range<usize>, T, U)> {
    let start = items.partition_point(|(range, _, _)| range.end <= viewport.start);
    items[start..]
        .iter()
        .take_while(|(range, _, _)| range.start < viewport.end)
        .filter(|(range, _, _)| ranges_overlap(range, viewport))
        .map(|(range, first, second)| (range.clone(), first.clone(), second.clone()))
        .collect()
}

/// hunks（逻辑行）→ 装饰数据，单遍遍历产出各消费方的视图：
///
/// - `scrollbar_rows`：滚动条标记覆盖的显示行，包含软换行片段
/// - `strips`：竖条范围与状态色（竖条颜色不随展开变化）
/// - `hit_regions`：可点击色带区域（显示行范围 + 点击目标 old_range + 类型）
/// - `hollow_blocks`：展开的已暂存（hollow）连续块（边框按块边界合并绘制，不做逐行描边）
/// - `word_diff_highlights`：展开态 hunk 的词级变化片段（组合文档字节范围；折叠态无）
///
/// 覆盖终点取 hunk 之后第一行的行首显示行（end 行首显示行 − 1 即 hunk 最后一个显示行，左闭右开区间 [start, end) 恰好盖住全部 wrap 片段）；
/// hunk 到达文件末尾时以显示快照行数为终点。
/// 纯删除 hunk（空范围）：折叠时行内不做标记（gutter 红色三角提示），展开后标记物化的旧侧行；
/// 修改 hunk 展开后，滚动条按旧侧删除与新侧新增分别标记。
/// 映射失败（越界等）跳过该 hunk。
fn hunk_rendering_indexed(
    snapshot: &DisplaySnapshot,
    resolved: impl Iterator<Item = (usize, ResolvedDiffHunk)>,
) -> HunkRendering {
    let mut scrollbar_rows = Vec::new();
    let mut strips = Vec::new();
    let mut hit_regions = Vec::new();
    let mut controls = Vec::new();
    let mut control_indices = Vec::new();
    let mut hollow_blocks = Vec::new();
    let mut word_diff_highlights = Vec::new();
    for (index, resolved) in resolved {
        let hunk = resolved.hunk;
        let is_expanded = resolved.expanded;
        let staging = hunk.staging;
        let hollow = is_hollow_hunk(staging);
        // 词级背景只出现在展开态：折叠 hunk 不物化旧侧，也没有可着色的行内文本。
        if is_expanded {
            word_diff_highlights.extend(resolved.word_diffs.iter().cloned());
        }
        let old_rows = resolved
            .old_range
            .as_ref()
            .and_then(|range| logical_rows(snapshot, range));
        let new_rows = logical_rows(snapshot, &hunk.range);
        match hunk.kind {
            DiffHunkKind::Added => {
                if let Some(rows) = new_rows {
                    scrollbar_rows.push((rows.clone(), DiffHunkKind::Added, staging));
                    strips.push((rows.clone(), DiffHunkKind::Added, staging));
                    hit_regions.push((rows.clone(), index, DiffHunkKind::Added));
                    if is_expanded && hollow {
                        hollow_blocks.push(rows.clone());
                    }
                    controls.push((rows, HunkControlTarget::Diff(resolved.source)));
                    control_indices.push(index);
                }
            }
            DiffHunkKind::Deleted => {
                if is_expanded && let Some(rows) = old_rows {
                    scrollbar_rows.push((rows.clone(), DiffHunkKind::Deleted, staging));
                    strips.push((rows.clone(), DiffHunkKind::Deleted, staging));
                    if hollow {
                        hollow_blocks.push(rows.clone());
                    }
                    hit_regions.push((rows.clone(), index, DiffHunkKind::Deleted));
                    controls.push((rows, HunkControlTarget::Diff(resolved.source)));
                    control_indices.push(index);
                } else if let Some(rows) =
                    old_rows.or_else(|| logical_anchor_rows(snapshot, hunk.range.start))
                {
                    hit_regions.push((rows.clone(), index, DiffHunkKind::Deleted));
                    controls.push((rows, HunkControlTarget::Diff(resolved.source)));
                    control_indices.push(index);
                }
            }
            DiffHunkKind::Modified => {
                if is_expanded && let (Some(old_rows), Some(new_rows)) = (&old_rows, &new_rows) {
                    scrollbar_rows.push((old_rows.clone(), DiffHunkKind::Deleted, staging));
                    scrollbar_rows.push((new_rows.clone(), DiffHunkKind::Added, staging));
                    let rows = old_rows.start.min(new_rows.start)..old_rows.end.max(new_rows.end);
                    strips.push((rows.clone(), DiffHunkKind::Modified, staging));
                    if hollow {
                        hollow_blocks.push(rows.clone());
                    }
                    hit_regions.push((rows.clone(), index, DiffHunkKind::Modified));
                    controls.push((rows, HunkControlTarget::Diff(resolved.source)));
                    control_indices.push(index);
                } else if let Some(rows) = new_rows {
                    scrollbar_rows.push((rows.clone(), DiffHunkKind::Modified, staging));
                    strips.push((rows.clone(), DiffHunkKind::Modified, staging));
                    hit_regions.push((rows.clone(), index, DiffHunkKind::Modified));
                    controls.push((rows, HunkControlTarget::Diff(resolved.source)));
                    control_indices.push(index);
                }
            }
        }
    }
    let mut rendering = HunkRendering {
        scrollbar_rows,
        strips,
        hit_regions,
        controls,
        control_indices,
        hollow_blocks,
        word_diff_highlights,
        editor_hunks: Vec::new(),
        editor_hunk_parts: Vec::new(),
    };
    sort_controls(&mut rendering);
    rendering
}

fn sort_controls(rendering: &mut HunkRendering) {
    let mut controls = rendering
        .controls
        .drain(..)
        .zip(rendering.control_indices.drain(..))
        .collect::<Vec<_>>();
    controls.sort_by_key(|((rows, _), _)| (rows.start, rows.end));
    for ((rows, target), index) in controls {
        rendering.controls.push((rows, target));
        rendering.control_indices.push(index);
    }
}

fn resolve_anchor_range(
    snapshot: &MultiBufferSnapshot,
    range: &Range<MultiBufferAnchor>,
) -> Option<MultiBufferRange> {
    let start = snapshot.projected_anchor_offset(&range.start).ok()??;
    let end = snapshot.projected_anchor_offset(&range.end).ok()??;
    let text_range =
        TextRange::new(ByteOffset::new(start.get()), ByteOffset::new(end.get())).ok()?;
    Some(text_range.into())
}

pub(crate) fn editor_hunk_rendering(
    snapshot: &DisplaySnapshot,
    hunks: &[EditorHunk],
) -> Vec<(Range<usize>, EditorHunk)> {
    let buffer = snapshot.buffer_snapshot();
    hunks
        .iter()
        .filter_map(|hunk| {
            let range = resolve_anchor_range(buffer, &hunk.range)?;
            let projected = snapshot
                .project_text_range(range)
                .ok()?
                .into_iter()
                .next()?;
            let start = projected.start().row().get();
            let end = projected.end().row().get();
            let end = end.max(start + 1);
            Some((start..end, hunk.clone()))
        })
        .collect()
}

pub(crate) fn editor_hunk_part_rendering(
    snapshot: &DisplaySnapshot,
    hunks: &[EditorHunk],
) -> Vec<(Range<usize>, DiffHunkKind, EditorHunkMarkerKind)> {
    let buffer = snapshot.buffer_snapshot();
    hunks
        .iter()
        .flat_map(|hunk| hunk.parts.iter())
        .filter_map(|part| {
            let range = resolve_anchor_range(buffer, &part.range)?;
            let projected = snapshot
                .project_text_range(range)
                .ok()?
                .into_iter()
                .next()?;
            let start = projected.start().row().get();
            let end = projected.end().row().get().max(start + 1);
            Some((start..end, part.content_kind, part.marker_kind))
        })
        .collect()
}

fn logical_rows(snapshot: &DisplaySnapshot, range: &Range<usize>) -> Option<Range<usize>> {
    if range.is_empty() {
        return None;
    }
    let start = snapshot.line_to_display_row(Line::new(range.start))?.get();
    let end = snapshot
        .line_to_display_row(Line::new(range.end))
        .map_or_else(|| snapshot.line_count(), |row| row.get());
    Some(start..end.max(start + 1))
}

fn logical_anchor_rows(snapshot: &DisplaySnapshot, line: usize) -> Option<Range<usize>> {
    // 折叠的纯删除块锚定到删除点逻辑行：
    // 软换行拆出的全部子行都属于该行，范围延伸到下一逻辑行的行首（与 logical_rows 的终点换算一致），点击区域与三角标记因此覆盖整行而不是仅第一个子行。
    let start = snapshot.line_to_display_row(Line::new(line))?.get();
    let end = snapshot
        .line_to_display_row(Line::new(line + 1))
        .map_or_else(|| snapshot.line_count(), |row| row.get());
    Some(start..end.max(start + 1))
}

/// 该 hunk 是否用空心色条 + 透明行背景。
///
/// 已暂存与暂存中的 hunk 为空心；其余状态为实心。
pub(crate) fn is_hollow_hunk(staging: DiffHunkStaging) -> bool {
    matches!(
        staging,
        DiffHunkStaging::Staged | DiffHunkStaging::StagingPending
    )
}

/// 绑定搜索状态与显示拓扑版本的不可变装饰快照。
///
/// 视口高亮按字节范围 seek 后连续消费；
/// 滚动栏行投影只在需要绘制滚动条标记时惰性构建，
/// 组合文档不渲染搜索标记，因此不触发整份命中的行投影。
pub(crate) struct SearchDecorationSnapshot {
    ranges: Arc<[MultiBufferRange]>,
    active_index: usize,
    projected_rows: OnceLock<Arc<[Range<usize>]>>,
}

impl SearchDecorationSnapshot {
    pub(crate) fn from_ranges(ranges: Arc<[MultiBufferRange]>, active_index: usize) -> Self {
        Self {
            ranges,
            active_index,
            projected_rows: OnceLock::new(),
        }
    }

    /// 显示行投影；只服务滚动轴标记，按需构建并随快照缓存。
    fn projected_rows(&self, display: &DisplaySnapshot) -> &Arc<[Range<usize>]> {
        self.projected_rows.get_or_init(|| {
            self.ranges
                .iter()
                .flat_map(|range| display.project_text_range(*range).unwrap_or_default())
                .map(projected_row_range)
                .collect::<Arc<[_]>>()
        })
    }

    pub(crate) fn visible_ranges(
        &self,
        viewport: Range<usize>,
    ) -> impl Iterator<Item = (usize, MultiBufferRange)> + '_ {
        let start = self
            .ranges
            .partition_point(|range| range.end().get() <= viewport.start);
        self.ranges[start..]
            .iter()
            .enumerate()
            .take_while(move |(_, range)| range.start().get() < viewport.end)
            .map(move |(index, range)| (start + index, *range))
    }

    pub(crate) fn is_active(&self, index: usize) -> bool {
        index == self.active_index
    }

    /// 搜索命中滚动条标记的显示行范围；由慢标记链按显示装饰消费。
    pub(crate) fn scrollbar_marker_ranges<'a>(
        &'a self,
        display: &'a DisplaySnapshot,
    ) -> impl Iterator<Item = (Range<usize>, ScrollbarMarkerKind)> + 'a {
        self.projected_rows(display)
            .iter()
            .cloned()
            .map(|rows| (rows, ScrollbarMarkerKind::Search))
    }
}

/// 行内标注的显示装饰输入：源锚点范围与视觉语义已由 Editor 解析到组合坐标。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnnotationDecoration {
    pub(crate) range: MultiBufferRange,
    pub(crate) start_line: Line,
    pub(crate) end_line: Line,
    pub(crate) color: gpui::Rgba,
    pub(crate) expanded: bool,
}

impl AnnotationDecoration {
    pub(crate) fn covers_line(&self, line: Line) -> bool {
        self.start_line <= line && line <= self.end_line
    }
}

type AnnotationProjectedRows = Arc<[(Range<usize>, gpui::Rgba)]>;

/// 绑定标注状态与显示拓扑版本的不可变装饰快照。
///
/// 滚动条行投影按需惰性构建并随快照缓存。
pub(crate) struct AnnotationDecorationSnapshot {
    entries: Arc<[AnnotationDecoration]>,
    projected_rows: OnceLock<AnnotationProjectedRows>,
}

impl AnnotationDecorationSnapshot {
    pub(crate) fn from_entries(entries: Arc<[AnnotationDecoration]>) -> Self {
        Self {
            entries,
            projected_rows: OnceLock::new(),
        }
    }

    pub(crate) fn entries(&self) -> &[AnnotationDecoration] {
        &self.entries
    }

    fn projected_rows(&self, display: &DisplaySnapshot) -> &AnnotationProjectedRows {
        self.projected_rows.get_or_init(|| {
            self.entries
                .iter()
                .flat_map(|entry| {
                    let color = entry.color;
                    display
                        .project_text_range(entry.range)
                        .unwrap_or_default()
                        .into_iter()
                        .map(move |range| (projected_row_range(range), color))
                })
                .collect::<Arc<[_]>>()
        })
    }

    /// 标注滚动条标记的显示行范围；由慢标记链按显示装饰消费。
    pub(crate) fn scrollbar_marker_ranges<'a>(
        &'a self,
        display: &'a DisplaySnapshot,
    ) -> impl Iterator<Item = (Range<usize>, ScrollbarMarkerKind)> + 'a {
        self.projected_rows(display)
            .iter()
            .cloned()
            .map(|(rows, color)| (rows, ScrollbarMarkerKind::Annotation(color)))
    }
}

fn projected_row_range(range: DisplayRange) -> Range<usize> {
    let start = range.start();
    let end = range.end();
    let end_line = if end.row() == start.row() || end.column().get() != 0 {
        end.row().get().saturating_add(1)
    } else {
        end.row().get()
    };
    start.row().get()..end_line
}

#[cfg(test)]
#[path = "tests/decorations_tests.rs"]
pub(super) mod tests;

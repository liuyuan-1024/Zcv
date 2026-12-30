//! 编辑器渲染帧的私有派生缓存。
//!
//! 集中管理三类可随时丢弃、由当前显示快照与 `WindowTextSystem` 精确重建的渲染缓存：
//! - 文本塑形缓存：采用两代翻页（`current` / `previous`）策略，离屏行自动淘汰，字号或缩放因子变化时整表失效。
//! - 可见语法高亮缓存：按 `(display_version, placeholder_mode, source_ranges)` 复用 `Arc<[HighlightSpan]>`。
//! - 可折叠行缓存：按 `(display_version, query)` 复用 `BTreeSet<Line>`。

use std::{
    collections::{BTreeSet, HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    mem,
    ops::Range,
    sync::Arc,
};

use gpui::{Hsla, Pixels, ShapedLine, SharedString, TextRun, WindowTextSystem};
use zcv_language::HighlightSpan;
use zcv_text::Line;

/// 单帧文本塑形缓存条目上限，防止极端高分屏或超宽视口下无界增长。
const MAX_CACHED_LINES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameStyleKey {
    font_size_bits: u32,
    scale_factor_bits: u32,
}

struct CachedShapedLine {
    text: SharedString,
    runs: Vec<TextRun>,
    line: Arc<ShapedLine>,
}

struct CachedHighlights {
    display_version: u64,
    placeholder_mode: bool,
    source_ranges: Vec<Range<Line>>,
    spans: Arc<[HighlightSpan]>,
}

#[derive(PartialEq, Eq)]
enum FoldableQueryKey {
    Hovered(Option<Range<Line>>),
    CursorLine(Option<Line>),
}

struct CachedFoldableLines {
    display_version: u64,
    query: FoldableQueryKey,
    lines: BTreeSet<Line>,
}

/// 编辑器私有派生缓存；可随时丢弃并由显示快照与 `WindowTextSystem` 重建。
#[derive(Default)]
pub(crate) struct EditorFrameCache {
    frame_style: Option<FrameStyleKey>,
    current: HashMap<u64, CachedShapedLine>,
    previous: HashMap<u64, CachedShapedLine>,
    highlights: Option<CachedHighlights>,
    foldable_lines: Option<CachedFoldableLines>,
}

impl EditorFrameCache {
    /// 在新一帧首遍布局前轮转文本塑形代际；字号或缩放因子变化时整表清空。
    pub(super) fn begin_frame(&mut self, font_size: Pixels, scale_factor: f32) {
        let style = FrameStyleKey {
            font_size_bits: f32::from(font_size).to_bits(),
            scale_factor_bits: scale_factor.to_bits(),
        };
        if self.frame_style != Some(style) {
            self.frame_style = Some(style);
            self.current.clear();
            self.previous.clear();
            return;
        }
        self.previous = mem::take(&mut self.current);
    }

    /// 获取或塑形单段文本；命中缓存时以 `Arc::clone` 返回，跳过 `shape_line` 调用。
    pub(super) fn shape_line(
        &mut self,
        text: &str,
        font_size: Pixels,
        runs: &[TextRun],
        text_system: &WindowTextSystem,
    ) -> Arc<ShapedLine> {
        let key = fingerprint(text, runs);
        if let Some(entry) = self.current.get(&key)
            && entry.text.as_ref() == text
            && entry.runs.as_slice() == runs
        {
            return Arc::clone(&entry.line);
        }
        if let Some(entry) = self.previous.get(&key)
            && entry.text.as_ref() == text
            && entry.runs.as_slice() == runs
        {
            let entry = self
                .previous
                .remove(&key)
                .expect("刚确认存在于 previous 中的条目必须可取出");
            let line = Arc::clone(&entry.line);
            self.current.insert(key, entry);
            return line;
        }
        let shared: SharedString = text.to_owned().into();
        let line = Arc::new(text_system.shape_line(shared.clone(), font_size, runs, None));
        if self.current.len() < MAX_CACHED_LINES {
            self.current.insert(
                key,
                CachedShapedLine {
                    text: shared,
                    runs: runs.to_vec(),
                    line: Arc::clone(&line),
                },
            );
        }
        line
    }

    /// 缓存可见源行范围的语法高亮切片；同一显示版本与可见范围下跳过 Tree-sitter 查询。
    pub(super) fn visible_highlights(
        &mut self,
        display_version: u64,
        placeholder_mode: bool,
        source_ranges: Vec<Range<Line>>,
        compute: impl FnOnce(&[Range<Line>]) -> Arc<[HighlightSpan]>,
    ) -> Arc<[HighlightSpan]> {
        if let Some(cached) = &self.highlights
            && cached.display_version == display_version
            && cached.placeholder_mode == placeholder_mode
            && cached.source_ranges == source_ranges
        {
            return Arc::clone(&cached.spans);
        }
        let spans = compute(&source_ranges);
        self.highlights = Some(CachedHighlights {
            display_version,
            placeholder_mode,
            source_ranges,
            spans: Arc::clone(&spans),
        });
        spans
    }

    /// 缓存当前帧可折叠行集合；同一显示版本与查询目标下跳过折叠查询。
    pub(super) fn foldable_lines(
        &mut self,
        display_version: u64,
        gutter_hovered: bool,
        hovered_range: Option<Range<Line>>,
        cursor_line: Option<Line>,
        compute: impl FnOnce(Option<&Range<Line>>) -> BTreeSet<Line>,
    ) -> BTreeSet<Line> {
        let query = if gutter_hovered {
            FoldableQueryKey::Hovered(hovered_range)
        } else {
            FoldableQueryKey::CursorLine(cursor_line)
        };
        if let Some(cached) = &self.foldable_lines
            && cached.display_version == display_version
            && cached.query == query
        {
            return cached.lines.clone();
        }
        let lines = match &query {
            FoldableQueryKey::Hovered(range) => compute(range.as_ref()),
            FoldableQueryKey::CursorLine(_) => compute(None),
        };
        self.foldable_lines = Some(CachedFoldableLines {
            display_version,
            query,
            lines: lines.clone(),
        });
        lines
    }
}

fn fingerprint(text: &str, runs: &[TextRun]) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    runs.len().hash(&mut hasher);
    for run in runs {
        run.len.hash(&mut hasher);
        run.font.hash(&mut hasher);
        hash_hsla(run.color, &mut hasher);
        run.background_color.is_some().hash(&mut hasher);
        if let Some(bg) = run.background_color {
            hash_hsla(bg, &mut hasher);
        }
        run.underline.is_some().hash(&mut hasher);
        if let Some(underline) = run.underline {
            f32::from(underline.thickness).to_bits().hash(&mut hasher);
            underline.wavy.hash(&mut hasher);
            underline.color.is_some().hash(&mut hasher);
            if let Some(color) = underline.color {
                hash_hsla(color, &mut hasher);
            }
        }
        run.strikethrough.is_some().hash(&mut hasher);
        if let Some(strike) = run.strikethrough {
            f32::from(strike.thickness).to_bits().hash(&mut hasher);
            strike.color.is_some().hash(&mut hasher);
            if let Some(color) = strike.color {
                hash_hsla(color, &mut hasher);
            }
        }
    }
    hasher.finish()
}

fn hash_hsla(color: Hsla, hasher: &mut impl Hasher) {
    color.h.to_bits().hash(hasher);
    color.s.to_bits().hash(hasher);
    color.l.to_bits().hash(hasher);
    color.a.to_bits().hash(hasher);
}

#[cfg(test)]
mod tests {
    use gpui::{Font, Hsla, TestAppContext, TextRun, px, rgba};

    use super::*;

    fn test_run(len: usize, color: Hsla) -> TextRun {
        TextRun {
            len,
            font: Font::default(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    #[gpui::test]
    fn reuses_across_frames_evicts_unused_and_invalidates_on_style_change(cx: &mut TestAppContext) {
        let text_system = cx.update(|cx| cx.text_system().clone());
        let window_text_system = WindowTextSystem::new(text_system);
        let mut cache = EditorFrameCache::default();
        let run_a = [test_run(5, rgba(0xffffffff).into())];
        let run_b = [test_run(5, rgba(0xccccccff).into())];

        cache.begin_frame(px(14.), 2.0);
        let first = cache.shape_line("hello", px(14.), &run_a, &window_text_system);
        let same_frame = cache.shape_line("hello", px(14.), &run_a, &window_text_system);
        let unused = cache.shape_line("world", px(14.), &run_b, &window_text_system);
        assert!(Arc::ptr_eq(&first, &same_frame));
        assert_eq!(cache.current.len(), 2);

        // 下一帧复用 "hello"，不复用 "world"；"hello" 提升回 current。
        cache.begin_frame(px(14.), 2.0);
        let next_frame = cache.shape_line("hello", px(14.), &run_a, &window_text_system);
        assert!(Arc::ptr_eq(&first, &next_frame));
        assert_eq!(cache.current.len(), 1);
        assert_eq!(cache.previous.len(), 1);

        // 再下一帧轮转后，"world" 已自然淘汰。
        cache.begin_frame(px(14.), 2.0);
        let world_again = cache.shape_line("world", px(14.), &run_b, &window_text_system);
        assert!(!Arc::ptr_eq(&unused, &world_again));

        // 缩放因子或字号变化时整表失效，不再复用旧字形。
        cache.begin_frame(px(16.), 2.0);
        let resized = cache.shape_line("hello", px(16.), &run_a, &window_text_system);
        assert!(!Arc::ptr_eq(&first, &resized));
    }

    #[test]
    fn caches_highlights_and_foldable_lines_by_display_version_and_query() {
        let mut cache = EditorFrameCache::default();
        let range = vec![Line::new(0)..Line::new(20)];
        let mut highlight_calls = 0usize;
        let first = cache.visible_highlights(1, false, range.clone(), |_| {
            highlight_calls += 1;
            Arc::from([])
        });
        let second = cache.visible_highlights(1, false, range.clone(), |_| {
            highlight_calls += 1;
            Arc::from([])
        });
        assert_eq!(highlight_calls, 1);
        assert!(Arc::ptr_eq(&first, &second));

        // 显示版本前进后必须重算。
        let _third = cache.visible_highlights(2, false, range, |_| {
            highlight_calls += 1;
            Arc::from([])
        });
        assert_eq!(highlight_calls, 2);

        let mut fold_calls = 0usize;
        let a = cache.foldable_lines(2, false, None, Some(Line::new(5)), |_| {
            fold_calls += 1;
            BTreeSet::from([Line::new(5)])
        });
        let b = cache.foldable_lines(2, false, None, Some(Line::new(5)), |_| {
            fold_calls += 1;
            BTreeSet::from([Line::new(5)])
        });
        assert_eq!(fold_calls, 1);
        assert_eq!(a, b);

        // 光标换行或悬停态切换后重算。
        let _c = cache.foldable_lines(2, false, None, Some(Line::new(6)), |_| {
            fold_calls += 1;
            BTreeSet::new()
        });
        assert_eq!(fold_calls, 2);
    }
}

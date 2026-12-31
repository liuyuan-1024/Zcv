//! 会话内差异文档装配。状态与任务随宿主释放；交互、搜索和 Item 协议留在宿主。
use super::{DiffGrouping, DiffView, DiffViewEvent, PathOrder, classify};
use gpui::{App, Context, Entity, Subscription};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
use zcv_buffer_diff::{BufferDiff, BufferDiffEvent, BufferDiffInput, diff_line_boundary};
use zcv_editor::{
    Editor, EditorEvent, EditorHunk, FileDisplay, FileDisplayContent, FileDisplayEntry,
};
use zcv_language::{LanguageBuffer, LanguageBufferEvent};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, ExcerptRange, MultiBuffer};

use zcv_i18n::t;
use zcv_project::{
    ConflictSet, ConflictSetSnapshot, DiffFileList, GitChangeFile, Project, ProjectDiffKind,
    ProjectDiffSource,
};
use zcv_text::{Anchor, BufferId, ByteOffset, Snapshot, TextRange};
use zcv_workspace::DefaultPage;

const DIFF_CONTEXT_LINES: usize = 2;

pub(super) use zcv_project::ProjectDiffContent as FileContent;

pub(super) struct DiffFileSubscription {
    pub(super) diff: Entity<BufferDiff>,
    _subscription: Subscription,
}

struct ConflictFileSubscription {
    source: Entity<LanguageBuffer>,
    set: Entity<ConflictSet>,
    _subscription: Subscription,
}

#[derive(Default)]
struct FileProjection {
    auto_fold_reason: Option<classify::NoiseKind>,
    manual: Vec<Range<Anchor>>,
    content: Option<FileContent>,
    diff: Option<DiffFileSubscription>,
    conflict: Option<ConflictFileSubscription>,
}
pub(super) struct DiffDocument {
    project: Entity<Project>,
    source: Entity<ProjectDiffSource>,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    file_list: DiffFileList,
    records: HashMap<PathBuf, FileProjection>,
    retained_documents: HashMap<BufferId, (Entity<LanguageBuffer>, Subscription)>,
}
impl DiffDocument {
    pub(super) fn new(
        project: Entity<Project>,
        source: Entity<ProjectDiffSource>,
        editor: Entity<Editor>,
        multi_buffer: Entity<MultiBuffer>,
        cx: &App,
    ) -> Self {
        let file_list = source.read(cx).snapshot().clone();
        Self {
            project,
            source,
            editor,
            multi_buffer,
            file_list,
            records: HashMap::new(),
            retained_documents: HashMap::new(),
        }
    }
    pub(super) fn file_list(&self) -> &DiffFileList {
        &self.file_list
    }
    pub(super) fn content(&self, path: &Path) -> Option<&FileContent> {
        self.records
            .get(path)
            .and_then(|record| record.content.as_ref())
    }
    pub(super) fn diffs(&self) -> impl Iterator<Item = &DiffFileSubscription> {
        self.records
            .values()
            .filter_map(|record| record.diff.as_ref())
    }
    pub(super) fn diff_for_buffer(&self, id: BufferId, cx: &App) -> Option<&DiffFileSubscription> {
        self.diffs()
            .find(|file| file.diff.read(cx).working().read(cx).buffer_id() == id)
    }
    pub(super) fn auto_fold_reason(&self, path: &Path) -> Option<classify::NoiseKind> {
        self.records.get(path)?.auto_fold_reason
    }

    pub(super) fn sync_auto_folds(&mut self, cx: &App) {
        let editor = self.editor.read(cx);
        for (path, record) in &mut self.records {
            if record.auto_fold_reason.is_some() && !editor.is_file_folded(path, cx) {
                record.auto_fold_reason = None;
            }
        }
    }

    pub(super) fn set_grouping(&mut self, grouping: DiffGrouping, cx: &mut Context<DiffView>) {
        let order = if grouping == DiffGrouping::Role
            && let Some(root) = self.file_list.repository.clone()
        {
            PathOrder::Grouped(Arc::new(move |path| {
                // 路径表为旧锚点保留离开投影的路径，其他仓库的历史键排在当前仓库之后。
                match path.strip_prefix(&root) {
                    Ok(relative) => classify::role(relative) as u8,
                    Err(_) => u8::MAX,
                }
            }))
        } else {
            PathOrder::Tree
        };
        self.editor
            .update(cx, |editor, cx| editor.set_path_order(order, cx));
        if self.file_list.kind == ProjectDiffKind::Conflict {
            self.sync_conflict_hunks(cx);
        }
        self.publish_display(cx);
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<DiffView>) {
        let sources = self
            .file_buffers(cx)
            .into_iter()
            .map(|(source, _)| source)
            .collect::<Vec<_>>();
        self.retain_dirty_sources(sources, cx);
        let folded_paths: Vec<_> = self.records.drain().map(|(path, _)| path).collect();
        self.file_list.files.clear();
        self.editor.update(cx, |editor, cx| {
            editor.set_files_folded(folded_paths, false, cx);
            editor.set_file_display(FileDisplay::multiple(Vec::new()), cx);
            editor.reset_diff_hunk_expansion_state(cx);
            editor.clear_diffs(cx);
            editor.set_editor_hunks(Vec::new(), cx);
        });
        self.multi_buffer.update(cx, |buffer, cx| buffer.clear(cx));
    }
    fn publish_display(&self, cx: &mut Context<DiffView>) {
        cx.emit(DiffViewEvent::DocumentChanged);
    }
    pub(super) fn display_entries(&self, cx: &mut Context<DiffView>) -> Vec<FileDisplayEntry> {
        let projected = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx))
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<HashSet<_>>();
        let calculated_paths = self.calculated_paths(cx);
        let mut entries: Vec<_> = self
            .file_list
            .files
            .iter()
            .map(|file| {
                let display_path = self
                    .project
                    .read(cx)
                    .project_relative_path(&file.path)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| file.path.clone());
                let content = if projected.contains(&file.path) {
                    FileDisplayContent::Text
                } else {
                    let page = match self.content(&file.path) {
                        Some(FileContent::Unsupported) => {
                            DefaultPage::unsupported_file(file.path.clone())
                        }
                        Some(FileContent::Failed(error)) => DefaultPage::message(
                            zcv_i18n::fmt::version_control::diff_read_failed(cx, error),
                        ),
                        Some(FileContent::Text(_)) if calculated_paths.contains(&file.path) => {
                            DefaultPage::message(t(
                                cx,
                                zcv_i18n::key::version_control::DIFF_NO_TEXT_CHANGES,
                            ))
                        }
                        Some(FileContent::Loading | FileContent::Text(_)) | None => {
                            DefaultPage::message(t(
                                cx,
                                zcv_i18n::key::version_control::DIFF_LOADING,
                            ))
                        }
                    };
                    FileDisplayContent::DefaultPage(page)
                };
                FileDisplayEntry {
                    path: file.path.clone(),
                    display_path,
                    content,
                }
            })
            .collect();
        // 文件集合已经是目录树顺序，稳定分组保留组内次序。
        if let PathOrder::Grouped(group) = self.multi_buffer.read(cx).path_order() {
            entries.sort_by_cached_key(|entry| group(&entry.path));
        }
        entries
    }
    pub(super) fn sync_conflict_projection(&mut self, cx: &mut Context<DiffView>) {
        let attached = self.multi_buffer.update(cx, |buffer, cx| {
            buffer.snapshot(cx).excerpts().fold(
                HashMap::<BufferId, Vec<_>>::new(),
                |mut files, excerpt| {
                    files.entry(excerpt.buffer_id()).or_default().push((
                        excerpt.path().to_path_buf(),
                        excerpt.display_path().to_path_buf(),
                        excerpt.source_range(),
                    ));
                    files
                },
            )
        });
        let visible_sources = self
            .file_list
            .files
            .iter()
            .filter_map(|file| {
                let source = &self.records.get(&file.path)?.conflict.as_ref()?.source;
                Some(source.read(cx).buffer_id())
            })
            .collect::<HashSet<_>>();
        for (id, excerpts) in &attached {
            if !visible_sources.contains(id) {
                self.multi_buffer.update(cx, |buffer, cx| {
                    buffer.remove_excerpts_for_path(&excerpts[0].0, cx);
                });
            }
        }
        for file in &self.file_list.files {
            let Some(subscription) = self
                .records
                .get(&file.path)
                .and_then(|record| record.conflict.as_ref())
            else {
                continue;
            };
            let Some(conflicts) = subscription.set.read(cx).snapshot() else {
                continue;
            };
            if conflicts.text().version() != subscription.source.read(cx).text_snapshot().version()
            {
                continue;
            }
            let windows = conflict_excerpt_windows(&conflicts, DIFF_CONTEXT_LINES);
            let display_path = self
                .project
                .read(cx)
                .project_relative_path(&file.path)
                .map(PathBuf::from)
                .unwrap_or_else(|| file.path.clone());
            let source_id = subscription.source.read(cx).buffer_id();
            let current = attached.get(&source_id);
            if windows.is_empty() {
                if let Some(current) = current {
                    self.multi_buffer.update(cx, |buffer, cx| {
                        buffer.remove_excerpts_for_path(&current[0].0, cx);
                    });
                }
                continue;
            }
            let excerpts = windows
                .into_iter()
                .map(|lines| {
                    ExcerptRange::line_range(subscription.source.clone(), lines, cx)
                        .with_display_path(display_path.clone())
                })
                .collect::<Vec<_>>();
            let same_ranges = current.is_some_and(|current| {
                current.len() == excerpts.len()
                    && current
                        .iter()
                        .zip(&excerpts)
                        .all(|((_, label, range), excerpt)| {
                            label == &display_path && *range == excerpt.source_range()
                        })
            });
            if !same_ranges {
                self.multi_buffer.update(cx, |buffer, cx| {
                    buffer.set_excerpts_for_path(excerpts, cx);
                });
            }
        }
        self.sync_conflict_hunks(cx);
    }

    fn sync_conflict_hunks(&mut self, cx: &mut Context<DiffView>) {
        let hunks = self.conflict_editor_hunks(cx);
        self.editor.update(cx, |editor, cx| {
            editor.set_editor_hunks(hunks, cx);
        });
    }
    pub(super) fn conflict_editor_hunks(&mut self, cx: &mut Context<DiffView>) -> Vec<EditorHunk> {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut hunks = Vec::new();
        for file in &self.file_list.files {
            let Some(subscription) = self
                .records
                .get(&file.path)
                .and_then(|record| record.conflict.as_ref())
            else {
                continue;
            };
            let Some(conflicts) = subscription.set.read(cx).snapshot() else {
                continue;
            };
            if conflicts.text().version() != subscription.source.read(cx).text_snapshot().version()
            {
                continue;
            }
            let source_id = subscription.source.read(cx).buffer_id();
            for (index, region) in conflicts.regions().iter().enumerate() {
                let Some(excerpt) = snapshot.excerpts().find(|excerpt| {
                    excerpt.buffer_id() == source_id
                        && excerpt.source_range().start().get() <= region.outer.start
                        && excerpt.source_range().end().get() >= region.outer.end
                }) else {
                    continue;
                };
                let output_offset = |offset: usize| {
                    excerpt.output_range().start().get() + offset
                        - excerpt.source_range().start().get()
                };
                let Some(hunk) = EditorHunk::conflict(
                    format!("{}\n{index}", file.path.display()),
                    &snapshot,
                    region.outer.clone(),
                    region.theirs.start,
                    output_offset,
                ) else {
                    continue;
                };
                hunks.push(hunk);
            }
        }
        hunks
    }
    fn build_file_input(
        &mut self,
        file: &GitChangeFile,
        working: Entity<LanguageBuffer>,
        revisions: (Option<Arc<str>>, Option<Arc<str>>),
        cx: &mut Context<DiffView>,
    ) -> DiffFile {
        let git_store = self.project.read(cx).git_store();
        let (base_text, index_text) = revisions;
        let display_path = self
            .project
            .read(cx)
            .project_relative_path(&file.path)
            .map(PathBuf::from)
            .unwrap_or_else(|| file.path.clone());
        let input = BufferDiffInput {
            working,
            base_text,
            index_text,
            path: file.path.clone(),
            language_registry: git_store.read(cx).language_registry(),
            key: self.file_list.kind as u64,
            operations: (self.file_list.kind != ProjectDiffKind::Conflict).then(|| {
                git_store
                    .read(cx)
                    .diff_operations(self.file_list.kind.base_revision())
            }),
        };
        // GitStore 预创建并按 (working, base, index) 共享；同一文件跨视图复用 diff 实体。
        let base_revision = self.file_list.kind.base_revision();
        let diff = git_store.update(cx, |store, cx| store.file_diff(&input, base_revision, cx));
        let record = self.subscribe_to_diff_ranges(&diff, cx);
        let excerpt_ranges = project_diff_excerpt_ranges(&diff, &record.manual, cx);
        DiffFile {
            diff,
            display_path,
            excerpt_ranges,
        }
    }
    pub(super) fn expand(
        &mut self,
        excerpt: &zcv_multi_buffer::ExcerptSnapshot,
        lines: Range<usize>,
        upwards: bool,
        cx: &mut Context<DiffView>,
    ) {
        let path = excerpt.path();
        let Some(record) = self.records.get_mut(path) else {
            return;
        };
        let Some(file) = &record.diff else { return };
        let diff = file.diff.read(cx);
        let working = diff.working();
        let source = working.read(cx);
        let text = source.text_snapshot();
        if source.buffer_id() != excerpt.buffer_id()
            || lines.is_empty()
            || lines.end > text.line_count()
        {
            return;
        }
        // 只替换与本次展开相接或重叠的区间，保留其他区间的原始锚点。
        let mut expanded = lines;
        record.manual.retain(|range| {
            let previous = manual_lines(&text, range);
            if previous.end < expanded.start || expanded.end < previous.start {
                return true;
            }
            expanded.start = expanded.start.min(previous.start);
            expanded.end = expanded.end.max(previous.end);
            false
        });
        let range = ExcerptRange::line_range(working.clone(), expanded, cx);
        record
            .manual
            .push(text.anchor_range_outside(range.source_range()));
        if !diff.is_current_version_calculated(cx) {
            return;
        }
        let windows = project_diff_excerpt_ranges(&file.diff, &record.manual, cx);
        self.editor.update(cx, |editor, cx| {
            editor.expand_diff_context(
                path,
                windows,
                upwards.then(|| excerpt.output_range().start()),
                cx,
            );
        });
        self.publish_display(cx);
    }

    fn subscribe_to_diff_ranges(
        &mut self,
        diff: &Entity<BufferDiff>,
        cx: &mut Context<DiffView>,
    ) -> &FileProjection {
        let event_path = diff.read(cx).path().clone();
        let record = self
            .records
            .get_mut(&event_path)
            .expect("装配文件必须仍在集合中");
        if let Some(previous) = &record.diff {
            if previous.diff == *diff {
                return record;
            }
            if previous.diff.read(cx).working() != diff.read(cx).working() {
                record.manual.clear();
            }
        }
        let subscription = cx.subscribe(diff, move |view, diff, event, cx| {
            let BufferDiffEvent::DiffChanged { changed_range } = event;
            let Some(record) = view.document.records.get(&event_path) else {
                return;
            };
            if !record.diff.as_ref().is_some_and(|file| file.diff == diff) {
                return;
            }
            let excerpt_ranges = project_diff_excerpt_ranges(&diff, &record.manual, cx);
            view.editor.update(cx, |editor, cx| {
                editor.update_diff_excerpt_ranges(
                    &event_path,
                    excerpt_ranges,
                    changed_range.clone(),
                    cx,
                );
            });
            cx.notify();
            view.document.publish_display(cx);
        });
        record.diff = Some(DiffFileSubscription {
            diff: diff.clone(),
            _subscription: subscription,
        });
        record
    }

    fn apply_loaded(
        &mut self,
        file: &GitChangeFile,
        loaded: &zcv_project::LoadedProjectDiff,
        cx: &mut Context<DiffView>,
    ) {
        let source = loaded.source.clone();
        if self.file_list.kind == ProjectDiffKind::Conflict {
            let store = self.project.read(cx).git_store();
            let set = store.update(cx, |store, cx| store.conflict_set(source.clone(), cx));
            if self.records[&file.path]
                .conflict
                .as_ref()
                .is_none_or(|current| current.set != set)
            {
                let subscription = cx.subscribe(&set, |view, _, _, cx| {
                    view.document.sync_conflict_projection(cx);
                    view.document.publish_display(cx);
                });
                self.records.get_mut(&file.path).unwrap().conflict =
                    Some(ConflictFileSubscription {
                        source,
                        set,
                        _subscription: subscription,
                    });
            }
            self.sync_conflict_projection(cx);
        } else {
            let diff = self.build_file_input(
                file,
                source,
                (loaded.base_text.clone(), loaded.index_text.clone()),
                cx,
            );
            self.editor
                .update(cx, |editor, cx| editor.add_diff(diff, cx));
        }
    }
    pub(super) fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        if self.file_list.kind == ProjectDiffKind::Staged {
            return Vec::new();
        }
        let mut buffers = self.multi_buffer.read(cx).file_buffers(cx);
        let mut ids = buffers
            .iter()
            .map(|(source, _)| source.entity_id())
            .collect::<HashSet<_>>();
        let sources = self
            .records
            .values()
            .filter_map(|record| {
                record
                    .conflict
                    .as_ref()
                    .map(|file| file.source.clone())
                    .or_else(|| {
                        record
                            .diff
                            .as_ref()
                            .map(|file| file.diff.read(cx).working().clone())
                    })
            })
            .chain(
                self.retained_documents
                    .values()
                    .map(|(source, _)| source.clone()),
            );
        for source in sources {
            if ids.insert(source.entity_id())
                && let Some(path) = source.read(cx).file_path()
            {
                buffers.push((source, path));
            }
        }
        buffers
    }
    fn retain_dirty_sources(
        &mut self,
        sources: impl IntoIterator<Item = Entity<LanguageBuffer>>,
        cx: &mut Context<DiffView>,
    ) {
        self.retained_documents
            .retain(|_, (source, _)| source.read(cx).is_dirty());
        if self.file_list.kind == ProjectDiffKind::Staged {
            return;
        }
        for source in sources {
            let id = source.read(cx).buffer_id();
            if source.read(cx).is_dirty() && !self.retained_documents.contains_key(&id) {
                let subscription = cx.subscribe(&source, |view, source, event, cx| {
                    if matches!(
                        event,
                        LanguageBufferEvent::TextChanged | LanguageBufferEvent::MetadataChanged
                    ) {
                        if !source.read(cx).is_dirty() {
                            view.document
                                .retained_documents
                                .remove(&source.read(cx).buffer_id());
                        }
                        cx.emit(DiffViewEvent::Editor(EditorEvent::DirtyChanged));
                    }
                });
                self.retained_documents.insert(id, (source, subscription));
            }
        }
    }
    fn remove_file_projection(&mut self, path: &Path, cx: &mut Context<DiffView>) {
        let source = self.records.get(path).and_then(|record| {
            record
                .conflict
                .as_ref()
                .map(|file| file.source.clone())
                .or_else(|| {
                    record
                        .diff
                        .as_ref()
                        .map(|file| file.diff.read(cx).working().clone())
                })
        });
        self.retain_dirty_sources(source, cx);
        if let Some(record) = self.records.get_mut(path) {
            record.manual.clear();
            record.diff = None;
            record.conflict = None;
        }
        if self.file_list.kind == ProjectDiffKind::Conflict {
            self.multi_buffer.update(cx, |buffer, cx| {
                buffer.remove_excerpts_for_path(path, cx);
            });
            self.sync_conflict_projection(cx);
        } else {
            self.editor.update(cx, |editor, cx| {
                editor.remove_diff(path, cx);
            });
        }
    }
    pub(super) fn calculated_paths(&self, cx: &App) -> HashSet<PathBuf> {
        if self.file_list.kind == ProjectDiffKind::Conflict {
            self.records
                .iter()
                .filter_map(|(path, record)| {
                    let file = record.conflict.as_ref()?;
                    let snapshot = file.set.read(cx).snapshot()?;
                    (snapshot.text().version() == file.source.read(cx).text_snapshot().version())
                        .then(|| path.clone())
                })
                .collect()
        } else {
            self.diffs()
                .filter_map(|file| {
                    let diff = file.diff.read(cx);
                    diff.is_current_version_calculated(cx)
                        .then(|| diff.path().clone())
                })
                .collect::<HashSet<_>>()
        }
    }
    pub(super) fn refresh_files(&mut self, cx: &mut Context<DiffView>) {
        let changed = self.source.read(cx).snapshot().clone();
        if self.file_list != changed {
            cx.notify();
        }
        let switched = self.file_list.repository != changed.repository;
        if switched {
            self.clear(cx);
        }
        let previous = std::mem::replace(&mut self.file_list, changed);
        if switched {
            let grouping = *self
                .project
                .read(cx)
                .git_store()
                .read(cx)
                .diff_grouping()
                .read(cx);
            self.set_grouping(grouping, cx);
        }
        let visible = self
            .file_list
            .files
            .iter()
            .map(|file| file.path.as_path())
            .collect::<HashSet<_>>();
        let removed = previous
            .files
            .into_iter()
            .filter(|file| !visible.contains(file.path.as_path()))
            .map(|file| file.path)
            .collect::<Vec<_>>();
        if !removed.is_empty() {
            self.editor.update(cx, |editor, cx| {
                editor.set_files_folded(removed.iter().cloned(), false, cx)
            });
        }
        for path in removed {
            self.remove_file_projection(&path, cx);
            self.records.remove(&path);
        }
        let files = self.file_list.files.clone();
        let mut fold = Vec::new();
        for file in files {
            let content = self.source.read(cx).content(&file.path).cloned();
            // 记录与变更列表成员同寿命，加载状态变化不重新初始化折叠。
            let record = self.records.entry(file.path.clone()).or_insert_with(|| {
                let auto_fold_reason = classify::noise(&file.path);
                if auto_fold_reason.is_some() {
                    fold.push(file.path.clone());
                }
                FileProjection {
                    auto_fold_reason,
                    ..Default::default()
                }
            });
            let content_changed = record.content != content;
            let already_applied = match (&record.content, &content) {
                (Some(FileContent::Text(current)), Some(FileContent::Text(next))) => {
                    Arc::ptr_eq(current, next)
                }
                _ => false,
            };
            record.content = content.clone();
            if let Some(FileContent::Text(loaded)) = &content {
                if already_applied {
                    continue;
                }
                self.apply_loaded(&file, loaded, cx);
            } else if matches!(
                content,
                Some(FileContent::Unsupported | FileContent::Failed(_))
            ) {
                self.remove_file_projection(&file.path, cx);
                if content_changed && let Some(FileContent::Failed(error)) = content {
                    cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                        "读取变更文件失败（{}）：{error}",
                        file.path.display()
                    ))));
                }
            }
        }
        if !fold.is_empty() {
            self.editor
                .update(cx, |editor, cx| editor.set_files_folded(fold, true, cx));
        }
        if self.file_list.kind == ProjectDiffKind::Conflict {
            self.sync_conflict_projection(cx);
        }
        self.publish_display(cx);
    }
}

/// 可见 hunk 扩展为上下文行，并合并相交或相邻的窗口。
fn project_diff_excerpt_ranges(
    diff: &Entity<BufferDiff>,
    manual: &[Range<Anchor>],
    cx: &App,
) -> DiffExcerptRanges {
    let diff = diff.read(cx);
    let working_text = diff.working().read(cx).text_snapshot();
    let hunks = if diff.is_current_version_calculated(cx) {
        diff.snapshot().visible_hunks(&working_text)
    } else {
        Vec::new()
    };
    if hunks.is_empty() {
        return if diff.is_created() {
            DiffExcerptRanges::FullFile
        } else {
            DiffExcerptRanges::Windows(Vec::new())
        };
    }

    let line_count = working_text.line_count();
    let mut ranges = Vec::with_capacity(hunks.len() + manual.len());
    for hunk in hunks {
        let start = hunk
            .buffer_range
            .start
            .resolve_in(&working_text)
            .expect("当前 BufferDiff hunk 必须能映射到 working 快照");
        let end = hunk
            .buffer_range
            .end
            .resolve_in(&working_text)
            .expect("当前 BufferDiff hunk 必须能映射到 working 快照");
        let start = diff_line_boundary(&working_text, start)
            .min(line_count)
            .saturating_sub(DIFF_CONTEXT_LINES);
        let end = diff_line_boundary(&working_text, end)
            .min(line_count)
            .saturating_add(DIFF_CONTEXT_LINES)
            .min(line_count);
        ranges.push(start..end);
    }
    ranges.extend(
        manual
            .iter()
            .map(|range| manual_lines(&working_text, range)),
    );

    ranges.retain(|range| !range.is_empty());
    ranges.sort_unstable_by_key(|range| range.start);
    ranges.dedup_by(|next, previous| {
        if next.start > previous.end {
            return false;
        }
        previous.end = previous.end.max(next.end);
        true
    });
    DiffExcerptRanges::Windows(ranges)
}

fn manual_lines(text: &Snapshot, range: &Range<Anchor>) -> Range<usize> {
    let start = range
        .start
        .resolve_in(text)
        .expect("展开起点必须属于工作区源");
    let end = range
        .end
        .resolve_in(text)
        .expect("展开终点必须属于工作区源");
    ExcerptRange::source_lines(text, TextRange::new(start, end).expect("展开范围必须有效")).0
}

/// 冲突标记连同上下文构成可见窗口；相邻窗口在组合层只有一个 excerpt。
fn conflict_excerpt_windows(
    conflicts: &ConflictSetSnapshot,
    context_lines: usize,
) -> Vec<Range<usize>> {
    let text = conflicts.text();
    let line_count = text.line_count();
    let mut windows = Vec::<Range<usize>>::new();
    for region in conflicts.regions() {
        let start = diff_line_boundary(text, ByteOffset::new(region.outer.start))
            .saturating_sub(context_lines);
        let end = diff_line_boundary(text, ByteOffset::new(region.outer.end))
            .saturating_add(context_lines)
            .min(line_count);
        if let Some(previous) = windows.last_mut()
            && start <= previous.end
        {
            previous.end = previous.end.max(end);
        } else {
            windows.push(start..end);
        }
    }
    windows
}

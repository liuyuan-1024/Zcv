//! 会话内差异文档装配。状态与任务随宿主释放；交互、搜索和 Item 协议留在宿主。
use super::{DiffView, DiffViewEvent};
use gpui::{App, Context, Entity, Subscription, Task};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    future::poll_fn,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    task::Poll,
};
use zcv_buffer_diff::{BufferDiff, BufferDiffEvent, BufferDiffInput, diff_line_boundary};
use zcv_editor::{
    Editor, EditorEvent, EditorHunk, FileDisplay, FileDisplayContent, FileDisplayEntry,
};
use zcv_git::{FileStatus, GitRevision};
use zcv_language::{LanguageBuffer, LanguageBufferEvent};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, ExcerptRange, MultiBuffer};

async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}
use zcv_project::{
    ConflictSet, ConflictSetSnapshot, DiffFileList, GitChangeFile, Project, ProjectDiffKind,
    diff_file_list,
};
use zcv_text::{BufferId, ByteOffset, Snapshot, TextRange};
use zcv_workspace::DefaultPage;

const DIFF_CONTEXT_LINES: usize = 2;
const MAX_CONCURRENT_BUFFER_LOADS: usize = 16;

/// 内容装配结果独立于 Git 文件成员关系；文本投影就绪后才允许交互。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FileContent {
    Loading,
    Text,
    Unsupported,
    Failed(String),
}

pub(super) struct DiffFileSubscription {
    pub(super) diff: Entity<BufferDiff>,
    _subscription: Subscription,
}

struct ConflictFileSubscription {
    source: Entity<LanguageBuffer>,
    set: Entity<ConflictSet>,
    _subscription: Subscription,
}

struct FileAssembly {
    status: FileStatus,
    content: FileContent,
    diff: Option<DiffFileSubscription>,
    conflict: Option<ConflictFileSubscription>,
    load_task: Option<Task<()>>,
    request: Arc<()>,
    reload: bool,
    revision_support: Vec<bool>,
}
impl FileAssembly {
    fn new(status: FileStatus) -> Self {
        Self {
            status,
            content: FileContent::Loading,
            diff: None,
            conflict: None,
            load_task: None,
            request: Arc::new(()),
            reload: false,
            revision_support: Vec::new(),
        }
    }
}

pub(super) struct DiffDocument {
    project: Entity<Project>,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    file_list: DiffFileList,
    records: HashMap<PathBuf, FileAssembly>,
    retained_documents: HashMap<BufferId, (Entity<LanguageBuffer>, Subscription)>,
}
impl DiffDocument {
    pub(super) fn new(
        kind: ProjectDiffKind,
        project: Entity<Project>,
        editor: Entity<Editor>,
        multi_buffer: Entity<MultiBuffer>,
    ) -> Self {
        Self {
            project,
            editor,
            multi_buffer,
            file_list: diff_file_list(kind, None, std::iter::empty()),
            records: HashMap::new(),
            retained_documents: HashMap::new(),
        }
    }
    pub(super) fn file_list(&self) -> &DiffFileList {
        &self.file_list
    }
    pub(super) fn content(&self, path: &Path) -> Option<&FileContent> {
        self.records.get(path).map(|record| &record.content)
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
    fn clear(&mut self, cx: &mut Context<DiffView>) {
        let sources = self
            .file_buffers(cx)
            .into_iter()
            .map(|(source, _)| source)
            .collect::<Vec<_>>();
        self.retain_dirty_sources(sources, cx);
        self.records.clear();
        self.file_list.files.clear();
        self.editor.update(cx, |editor, cx| {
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
        self.file_list
            .files
            .iter()
            .map(|file| {
                let display_path = self
                    .project
                    .read(cx)
                    .relative_display_path(&file.path)
                    .unwrap_or(&file.path)
                    .to_path_buf();
                let content = if projected.contains(&file.path) {
                    FileDisplayContent::Text
                } else {
                    let page = match self.content(&file.path) {
                        Some(FileContent::Unsupported) => {
                            DefaultPage::unsupported_file(file.path.clone())
                        }
                        Some(FileContent::Failed(error)) => {
                            DefaultPage::message(format!("读取变更文件失败：{error}"))
                        }
                        Some(FileContent::Text) if calculated_paths.contains(&file.path) => {
                            DefaultPage::message("该文件没有可展示的文本差异")
                        }
                        Some(FileContent::Loading | FileContent::Text) | None => {
                            DefaultPage::message("正在加载变更文件…")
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
            .collect()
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
                .relative_display_path(&file.path)
                .unwrap_or(&file.path)
                .to_path_buf();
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
            .relative_display_path(&file.path)
            .unwrap_or(&file.path)
            .to_path_buf();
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
        self.subscribe_to_diff_ranges(&diff, cx);
        let excerpt_ranges = project_diff_excerpt_ranges(&diff, DIFF_CONTEXT_LINES, cx);
        DiffFile {
            diff,
            display_path,
            excerpt_ranges,
        }
    }
    fn subscribe_to_diff_ranges(&mut self, diff: &Entity<BufferDiff>, cx: &mut Context<DiffView>) {
        if self
            .records
            .get(diff.read(cx).path())
            .and_then(|record| record.diff.as_ref())
            .is_some_and(|subscription| subscription.diff == *diff)
        {
            return;
        }
        let event_path = diff.read(cx).path().clone();
        let subscription = cx.subscribe(diff, move |view, diff, event, cx| {
            let BufferDiffEvent::DiffChanged { changed_range } = event;
            if !view
                .document
                .file_list
                .files
                .iter()
                .any(|file| file.path == event_path)
            {
                return;
            }
            let excerpt_ranges = project_diff_excerpt_ranges(&diff, DIFF_CONTEXT_LINES, cx);
            view.editor.update(cx, |editor, cx| {
                editor.update_diff_excerpt_ranges(
                    &event_path,
                    excerpt_ranges,
                    changed_range.clone(),
                    cx,
                );
            });
            view.document.publish_display(cx);
        });
        self.records
            .get_mut(diff.read(cx).path())
            .expect("装配文件必须仍在集合中")
            .diff = Some(DiffFileSubscription {
            diff: diff.clone(),
            _subscription: subscription,
        });
    }
    fn revision_requirements_ready(&self, file: &GitChangeFile, cx: &App) -> bool {
        let git_store = self.project.read(cx).git_store();
        let store = git_store.read(cx);
        (self.file_list.kind == ProjectDiffKind::Conflict
            || store.revision_document_loaded(self.file_list.kind.base_revision(), &file.path))
            && (self.file_list.kind != ProjectDiffKind::Staged
                || store.revision_document_loaded(GitRevision::Index, &file.path))
    }
    fn load_pending_files(&mut self, cx: &mut Context<DiffView>) {
        let active = self
            .records
            .values()
            .filter(|record| record.load_task.is_some())
            .count();
        let files = self
            .file_list
            .files
            .iter()
            .filter(|file| {
                self.records.get(&file.path).is_some_and(|record| {
                    (record.content == FileContent::Loading || record.reload)
                        && record.load_task.is_none()
                })
            })
            .take(MAX_CONCURRENT_BUFFER_LOADS.saturating_sub(active))
            .cloned()
            .collect::<Vec<_>>();
        for file in files {
            let git_store = self.project.read(cx).git_store();
            let project = self.project.clone();
            let kind = self.file_list.kind;
            let revisions = revisions_for_kind(kind);
            let background = cx.background_executor().clone();
            let request = Arc::new(());
            self.records.get_mut(&file.path).unwrap().request = request.clone();
            let path = file.path.clone();
            let task = cx.spawn(async move |this, cx| {
                let source_load = (kind != ProjectDiffKind::Staged).then(|| {
                    project.update(cx, |project, cx| {
                        if kind.is_deleted(file.status) && !file.path.exists() {
                            Task::ready(project.open_deleted_buffer(&file.path, cx))
                        } else {
                            project.open_buffer_async(file.path.clone(), cx)
                        }
                    })
                });
                let tasks = git_store.update(cx, |store, cx| {
                    let mut tasks = Vec::new();
                    for revision in revisions {
                        tasks.push(store.load_revision_document(revision, &file.path, cx));
                    }
                    tasks
                });
                let mut error = None;
                for task in tasks {
                    if let Err(failure) = task.await {
                        error = Some(format!("{failure:#}"));
                    }
                }
                let mut unsupported = false;
                let working = if let Some(source_load) = source_load {
                    match source_load.await {
                        Ok(source) => Some(source),
                        Err(failure) => {
                            if failure.unsupported_reason().is_some() {
                                unsupported = true;
                            } else {
                                error = Some(format!("{failure:#}"));
                            }
                            None
                        }
                    }
                } else {
                    None
                };
                let revision_support = git_store.read_with(cx, |store, _| {
                    revisions_for_kind(kind)
                        .iter()
                        .map(|revision| {
                            store
                                .revision_unsupported_reason(*revision, &file.path)
                                .is_some()
                        })
                        .collect::<Vec<_>>()
                });
                unsupported |= revision_support.iter().any(|unsupported| *unsupported);
                let revision_versions = git_store.read_with(cx, |store, cx| {
                    revisions_for_kind(kind)
                        .iter()
                        .map(|revision| {
                            store
                                .revision_document(*revision, &file.path)
                                .map(|source| {
                                    (
                                        source.entity_id(),
                                        source.read(cx).text_snapshot().version(),
                                    )
                                })
                        })
                        .collect::<Vec<_>>()
                });
                let revision_texts =
                    if error.is_none() && !unsupported && kind != ProjectDiffKind::Conflict {
                        let (base, index) = git_store.update(cx, |store, cx| {
                            let base = store
                                .revision_document(kind.base_revision(), &file.path)
                                .map(|source| source.read(cx).text_snapshot());
                            let index = (kind == ProjectDiffKind::Staged)
                                .then(|| store.revision_document(GitRevision::Index, &file.path))
                                .flatten()
                                .map(|source| source.read(cx).text_snapshot());
                            (base, index)
                        });
                        background
                            .spawn(async move {
                                let base = base.map(revision_snapshot_text);
                                let index = if kind == ProjectDiffKind::Staged {
                                    Some(
                                        index
                                            .map(revision_snapshot_text)
                                            .unwrap_or_else(|| Arc::from("")),
                                    )
                                } else {
                                    base.clone()
                                };
                                (base, index)
                            })
                            .await
                    } else {
                        (None, None)
                    };

                yield_now().await;
                let _ = this.update(cx, |view, cx| {
                    if !view
                        .document
                        .records
                        .get(&file.path)
                        .is_some_and(|record| Arc::ptr_eq(&record.request, &request))
                    {
                        return;
                    }
                    let current_versions = git_store.read_with(cx, |store, cx| {
                        revisions_for_kind(kind)
                            .iter()
                            .map(|revision| {
                                store
                                    .revision_document(*revision, &file.path)
                                    .map(|source| {
                                        (
                                            source.entity_id(),
                                            source.read(cx).text_snapshot().version(),
                                        )
                                    })
                            })
                            .collect::<Vec<_>>()
                    });
                    if current_versions != revision_versions
                        || view.document.revision_support(&file.path, cx) != revision_support
                    {
                        let record = view.document.records.get_mut(&file.path).unwrap();
                        record.load_task = None;
                        record.reload = true;
                        view.document.load_pending_files(cx);
                        return;
                    }
                    let support = view.document.revision_support(&file.path, cx);
                    let record = view.document.records.get_mut(&file.path).unwrap();
                    record.load_task = None;
                    record.reload = false;
                    record.revision_support = support;
                    let revisions = revision_texts;
                    if let Some(error) = error {
                        view.document.remove_file_projection(&file.path, cx);
                        view.document.records.get_mut(&file.path).unwrap().content =
                            FileContent::Failed(error.clone());
                        cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                            "读取变更文件失败（{}）：{error}",
                            file.path.display()
                        ))));
                    } else if unsupported {
                        view.document.remove_file_projection(&file.path, cx);
                        view.document.records.get_mut(&file.path).unwrap().content =
                            FileContent::Unsupported;
                    } else {
                        view.document.records.get_mut(&file.path).unwrap().content =
                            FileContent::Text;
                        if kind == ProjectDiffKind::Conflict {
                            if let Some(source) = working {
                                let git_store = view.document.project.read(cx).git_store();
                                let set = git_store
                                    .update(cx, |store, cx| store.conflict_set(source.clone(), cx));
                                if view.document.records[&file.path]
                                    .conflict
                                    .as_ref()
                                    .is_none_or(|current| current.set != set)
                                {
                                    let subscription = cx.subscribe(&set, |view, _, _, cx| {
                                        view.document.sync_conflict_projection(cx);
                                        view.document.publish_display(cx);
                                    });
                                    view.document.records.get_mut(&file.path).unwrap().conflict =
                                        Some(ConflictFileSubscription {
                                            source,
                                            set,
                                            _subscription: subscription,
                                        });
                                }
                                view.document.sync_conflict_projection(cx);
                            }
                        } else {
                            if view.document.revision_requirements_ready(&file, cx) {
                                let source = if kind == ProjectDiffKind::Staged {
                                    let git_store = view.document.project.read(cx).git_store();
                                    git_store.update(cx, |store, cx| {
                                        store.revision_diff_document(
                                            GitRevision::Index,
                                            &file.path,
                                            cx,
                                        )
                                    })
                                } else {
                                    working
                                };
                                if let Some(source) = source {
                                    let diff_file = view
                                        .document
                                        .build_file_input(&file, source, revisions, cx);
                                    view.editor.update(cx, |editor, cx| {
                                        editor.add_diff(diff_file, cx);
                                    });
                                }
                            }
                        }
                    }

                    view.document.publish_display(cx);
                    view.document.load_pending_files(cx);
                    cx.notify();
                });
            });
            self.records.get_mut(&path).unwrap().load_task = Some(task);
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
    fn revision_support(&self, path: &Path, cx: &App) -> Vec<bool> {
        let store = self.project.read(cx).git_store();
        revisions_for_kind(self.file_list.kind)
            .iter()
            .map(|revision| {
                store
                    .read(cx)
                    .revision_unsupported_reason(*revision, path)
                    .is_some()
            })
            .collect()
    }
    pub(super) fn invalidate_worktree_paths(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<DiffView>,
    ) {
        if self.file_list.kind == ProjectDiffKind::Staged {
            return;
        }
        for (path, record) in &mut self.records {
            if paths.iter().any(|changed| path.starts_with(changed)) {
                record.reload = true;
                record.load_task = None;
            }
        }
        self.load_pending_files(cx);
    }
    pub(super) fn refresh_files(&mut self, cx: &mut Context<DiffView>) {
        let git_store = self.project.read(cx).git_store();
        let changed = {
            let store = git_store.read(cx);
            diff_file_list(
                self.file_list.kind,
                store.active_repository_workdir(),
                store
                    .repositories()
                    .map(|(path, state)| (path, state.ready())),
            )
        };
        if self.file_list != changed {
            cx.notify();
        }
        if self.file_list.repository != changed.repository {
            self.clear(cx);
        }
        let previous = std::mem::replace(&mut self.file_list, changed);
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
        for path in removed {
            self.remove_file_projection(&path, cx);
            self.records.remove(&path);
        }
        for file in &self.file_list.files {
            let support = self.revision_support(&file.path, cx);
            match self.records.entry(file.path.clone()) {
                Entry::Vacant(entry) => {
                    let mut record = FileAssembly::new(file.status);
                    record.revision_support = support;
                    entry.insert(record);
                }
                Entry::Occupied(mut entry) => {
                    let record = entry.get_mut();
                    if record.status != file.status
                        || record.revision_support != support
                        || (matches!(record.content, FileContent::Failed(_))
                            && record.load_task.is_none())
                    {
                        record.status = file.status;
                        record.revision_support = support;
                        record.reload = true;
                        record.load_task = None;
                    }
                }
            }
        }
        if self.file_list.kind == ProjectDiffKind::Conflict {
            self.sync_conflict_projection(cx);
        }
        self.publish_display(cx);
        self.load_pending_files(cx);
    }
}

fn revisions_for_kind(kind: ProjectDiffKind) -> Vec<GitRevision> {
    match kind {
        ProjectDiffKind::Staged => vec![GitRevision::Head, GitRevision::Index],
        ProjectDiffKind::Unstaged => vec![GitRevision::Index],
        ProjectDiffKind::Conflict => Vec::new(),
    }
}

fn revision_snapshot_text(snapshot: Snapshot) -> Arc<str> {
    let range =
        TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("修订全文范围必须有效");
    Arc::from(
        snapshot
            .slice_text(range)
            .expect("修订全文必须可读")
            .as_str(),
    )
}

/// 可见 hunk 扩展为上下文行，并合并相交或相邻的窗口。
fn project_diff_excerpt_ranges(
    diff: &Entity<BufferDiff>,
    context_lines: usize,
    cx: &App,
) -> DiffExcerptRanges {
    let diff = diff.read(cx);
    let working = diff.working().clone();
    let working_text = working.read(cx).text_snapshot();
    let line_count = working_text.line_count();
    if diff.is_created() && !diff.is_current_version_calculated(cx) {
        return DiffExcerptRanges::FullFile;
    }
    if !diff.is_current_version_calculated(cx) {
        return DiffExcerptRanges::Windows(Vec::new());
    }
    let hunks = diff.snapshot().visible_hunks(&working_text);
    if hunks.is_empty() {
        return if diff.is_created() {
            DiffExcerptRanges::FullFile
        } else {
            DiffExcerptRanges::Windows(Vec::new())
        };
    }

    let mut ranges = Vec::<Range<usize>>::with_capacity(hunks.len());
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
            .saturating_sub(context_lines);
        let end = diff_line_boundary(&working_text, end)
            .min(line_count)
            .saturating_add(context_lines)
            .min(line_count);
        if let Some(previous) = ranges.last_mut()
            && start <= previous.end
        {
            previous.end = previous.end.max(end);
        } else {
            ranges.push(start..end);
        }
    }
    DiffExcerptRanges::Windows(ranges)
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

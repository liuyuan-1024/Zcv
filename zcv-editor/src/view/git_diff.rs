//! 普通文件编辑器的 Git 差异投影与冲突标记。

use gpui::{Context, Entity};
use zcv_git::FileStatus;
use zcv_language::{LanguageBuffer, LanguageBufferEvent};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile};
use zcv_project::{GitStore, GitStoreEvent};

use super::{Editor, EditorHunk};

impl Editor {
    pub(crate) fn bind_file_git_diff(
        &mut self,
        working: Entity<LanguageBuffer>,
        store: Entity<GitStore>,
        cx: &mut Context<Self>,
    ) {
        let store_subscription = cx.subscribe(&store, {
            let working = working.clone();
            move |editor, store, event, cx| {
                if matches!(
                    event,
                    GitStoreEvent::Repositories
                        | GitStoreEvent::Statuses
                        | GitStoreEvent::Head
                        | GitStoreEvent::RevisionSupportChanged
                ) {
                    editor.sync_file_conflicts(&working, &store, cx);
                    editor.open_file_git_diff(working.clone(), &store, cx);
                }
            }
        });
        let working_subscription = cx.subscribe(&working, {
            let store = store.clone();
            let mut path = working.read(cx).file_path();
            move |editor, working, event, cx| match event {
                LanguageBufferEvent::TextChanged => {
                    editor.update_file_conflict_hunks(&working, cx);
                }
                LanguageBufferEvent::MetadataChanged | LanguageBufferEvent::FileChanged => {
                    let current_path = working.read(cx).file_path();
                    if current_path != path {
                        path = current_path;
                        if !editor.diff_paths(cx).is_empty() {
                            editor.clear_diffs(cx);
                        }
                        editor.sync_file_conflicts(&working, &store, cx);
                        editor.open_file_git_diff(working, &store, cx);
                    }
                }
                _ => {}
            }
        });
        self.file_git_subscriptions = Some([store_subscription, working_subscription]);
        self.sync_file_conflicts(&working, &store, cx);
        self.open_file_git_diff(working, &store, cx);
    }

    fn open_file_git_diff(
        &mut self,
        working: Entity<LanguageBuffer>,
        store: &Entity<GitStore>,
        cx: &mut Context<Self>,
    ) {
        self.file_diff_task = None;
        let Some(path) = working.read(cx).file_path() else {
            return;
        };
        let task = store.update(cx, |store, cx| store.open_uncommitted_diff(working, cx));
        self.file_diff_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |editor, cx| {
                editor.file_diff_task = None;
                if editor.file_path(cx).as_deref() != Some(path.as_path()) {
                    return;
                }
                match result {
                    Ok(Some(diff)) => {
                        editor.add_diff(
                            DiffFile {
                                diff,
                                display_path: path,
                                excerpt_ranges: DiffExcerptRanges::FullFile,
                            },
                            cx,
                        );
                    }
                    Ok(None) if !editor.diff_paths(cx).is_empty() => {
                        editor.clear_diffs(cx);
                    }
                    // 修订加载错误由 GitStore 统一报告，保留已接入的差异。
                    _ => {}
                }
            })
            .ok();
        }));
    }

    fn sync_file_conflicts(
        &mut self,
        working: &Entity<LanguageBuffer>,
        store: &Entity<GitStore>,
        cx: &mut Context<Self>,
    ) {
        let path = working.read(cx).file_path();
        let Some(_) = path.filter(|path| {
            store
                .read(cx)
                .status_for_path(path)
                .is_some_and(|entry| entry.status == FileStatus::Unmerged)
        }) else {
            self.file_conflict_set = None;
            self.set_editor_hunks(Vec::new(), cx);
            return;
        };
        let set = store.update(cx, |store, cx| store.conflict_set(working.clone(), cx));
        if self
            .file_conflict_set
            .as_ref()
            .is_none_or(|(current, _)| *current != set)
        {
            let source = working.clone();
            let subscription = cx.subscribe(&set, move |editor, _, _, cx| {
                editor.update_file_conflict_hunks(&source, cx);
            });
            self.file_conflict_set = Some((set, subscription));
        }
        self.update_file_conflict_hunks(working, cx);
    }

    fn update_file_conflict_hunks(
        &mut self,
        working: &Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) {
        let buffer_snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = self
            .file_conflict_set
            .as_ref()
            .and_then(|(set, _)| set.read(cx).snapshot())
            .filter(|snapshot| {
                snapshot.text().version() == working.read(cx).text_snapshot().version()
            })
            .map(|snapshot| {
                snapshot
                    .regions()
                    .iter()
                    .enumerate()
                    .filter_map(|(index, region)| {
                        EditorHunk::conflict(
                            format!(
                                "{}\n{index}",
                                working
                                    .read(cx)
                                    .file_path()
                                    .expect("文件冲突必须有源路径")
                                    .display()
                            ),
                            &buffer_snapshot,
                            region.outer.clone(),
                            region.theirs.start,
                            |offset| offset,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.set_editor_hunks(hunks, cx);
    }
}

use std::{fs, process::Command, slice, sync::Arc, time::Duration};

use gpui::{Entity, TestAppContext};
use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_git::{FileStatus, GitRevision};
use zcv_language::LanguageRegistry;
use zcv_multi_buffer::ResolvedDiffHunk;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;

#[gpui::test]
fn provider_supports_files_without_extension(cx: &mut TestAppContext) {
    cx.read(|cx| {
        // .gitignore / Makefile 等无扩展名文件必须可打开（文本兜底）。
        assert!(FileDisplayProvider.supports(Path::new(".gitignore"), cx));
        assert!(FileDisplayProvider.supports(Path::new("Makefile"), cx));
        assert!(FileDisplayProvider.supports(Path::new("src/main.rs"), cx));
    });
}
/// 测试用：走生产路径（快照 `resolved_diff_hunks`）读取编辑器 diff 视图。
fn editor_diff_hunks(editor: &Entity<Editor>, cx: &mut TestAppContext) -> Vec<ResolvedDiffHunk> {
    editor.update(cx, |editor, cx| {
        editor.multi_buffer().update(cx, |buffer, cx| {
            buffer
                .snapshot(cx)
                .resolved_diff_hunks()
                .into_iter()
                .map(|(_, resolved)| resolved)
                .collect::<Vec<_>>()
        })
    })
}

fn run_git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .expect("应执行 Git 命令");
    assert!(
        output.status.success(),
        "Git 命令失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Git 状态由测试显式刷新，文件监听流只需保持打开。
struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn project_with_repo(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf, Entity<Project>) {
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("应规范化仓库路径")
        .into_path_buf();
    run_git(&root, &["init", "-q", "-b", "master"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "原始内容\n").expect("应写入已跟踪文件");
    fs::write(root.join(".gitignore"), "ignored.txt\n").expect("应写入忽略规则");
    run_git(&root, &["add", "tracked.txt", ".gitignore"]);
    run_git(&root, &["commit", "-q", "-m", "initial"]);
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.clone()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    cx.run_until_parked();
    (directory, root, project)
}

fn editor_for_file(
    path: &Path,
    project: &Entity<Project>,
    cx: &mut TestAppContext,
) -> Entity<Editor> {
    let task = cx.update(|cx| FileDisplayProvider.load(path.to_path_buf(), project.clone(), cx));
    let file = futures::executor::block_on(task).expect("应加载文本文件");
    let item = cx.update(|cx| file.build(cx));
    cx.read(|cx| item.act_as::<Editor>(cx).expect("文本文件应打开为编辑器"))
}

#[gpui::test]
fn untracked_file_uses_the_same_git_projection_before_and_after_staging(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let path = root.join("new.txt");
    fs::write(&path, "新增第一行\n新增第二行\n").expect("应写入新文件");
    let store = project.read_with(cx, |project, _| project.git_store());
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        store.read_with(cx, |store, _| store
            .status_for_path(&path)
            .map(|entry| entry.status)),
        Some(FileStatus::Untracked)
    );

    let editor = editor_for_file(&path, &project, cx);
    cx.run_until_parked();
    let hunks = editor_diff_hunks(&editor, cx);
    assert_eq!(hunks.len(), 1, "未跟踪文件应显示整文件新增 hunk");
    assert_eq!(hunks[0].hunk.kind, DiffHunkKind::Added);
    assert_eq!(hunks[0].hunk.staging, DiffHunkStaging::Unstaged);

    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    assert!(editor_diff_hunks(&editor, cx)[0].expanded);

    run_git(&root, &["add", "new.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    let hunks = editor_diff_hunks(&editor, cx);
    assert_eq!(hunks.len(), 1, "暂存后应保留同一条编辑器差异投影");
    assert_eq!(hunks[0].hunk.kind, DiffHunkKind::Added);
    assert_eq!(hunks[0].hunk.staging, DiffHunkStaging::Staged);
    assert!(hunks[0].expanded, "index 更新应保留用户展开的差异块");
}

#[gpui::test]
fn clean_tracked_file_and_ignored_file_have_distinct_diff_eligibility(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let clean_path = root.join("tracked.txt");
    let ignored_path = root.join("ignored.txt");
    fs::write(&ignored_path, "忽略内容\n").expect("应写入忽略文件");
    let store = project.read_with(cx, |project, _| project.git_store());
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&ignored_path), cx)
    });
    cx.run_until_parked();
    assert!(store.read_with(cx, |store, _| store.status_for_path(&clean_path).is_none()));
    assert!(store.read_with(cx, |store, _| store.has_diff_context_for_path(&clean_path)));
    assert!(!store.read_with(cx, |store, _| {
        store.has_diff_context_for_path(&ignored_path)
    }));

    let editor = editor_for_file(&clean_path, &project, cx);
    cx.run_until_parked();
    assert!(editor_diff_hunks(&editor, cx).is_empty());
    assert!(store.read_with(cx, |store, _| {
        store.revision_document_loaded(GitRevision::Head, &clean_path)
    }));
    editor.update(cx, |editor, cx| editor.set_text("未保存的修改\n", cx));
    cx.run_until_parked();
    let hunks = editor_diff_hunks(&editor, cx);
    assert_eq!(hunks.len(), 1, "干净文件的未保存编辑应产生差异");
    assert_eq!(hunks[0].hunk.kind, DiffHunkKind::Modified);

    let ignored_editor = editor_for_file(&ignored_path, &project, cx);
    cx.run_until_parked();
    assert!(ignored_editor.read_with(cx, |editor, cx| editor.diff_paths(cx).is_empty()));
}

#[gpui::test]
fn unsupported_index_is_not_treated_as_missing_and_recovers_after_staging(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let path = root.join("tracked.txt");
    fs::write(&path, b"binary\0index").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&path, "工作区文本\n").unwrap();

    let editor = editor_for_file(&path, &project, cx);
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, cx| editor.diff_paths(cx).is_empty()));

    run_git(&root, &["add", "tracked.txt"]);
    let store = project.read_with(cx, |project, _| project.git_store());
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    let hunks = editor_diff_hunks(&editor, cx);
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].hunk.staging, DiffHunkStaging::Staged);
}

#[gpui::test]
fn file_display_uses_document_identity_when_opened_through_an_alias(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    fs::create_dir(root.join("alias")).unwrap();
    let requested = root.join("alias").join("..").join("tracked.txt");
    let editor = editor_for_file(&requested, &project, cx);
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.file_path(cx), Some(root.join("tracked.txt")))
    });
}

#[gpui::test]
async fn unsupported_file_follows_project_rename_without_item_path_writes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let old = root.join("old.bin");
    let new = root.join("new.bin");
    fs::write(&old, [0, 0xff, 0]).unwrap();
    let canonical = AbsolutePathBuf::canonicalize(&old).unwrap().into_path_buf();
    let requested = if cfg!(windows) {
        PathBuf::from(format!(r"\\?\{}", canonical.display()))
    } else {
        canonical
            .parent()
            .unwrap()
            .join(".")
            .join(canonical.file_name().unwrap())
    };
    let task = cx.update(|cx| FileDisplayProvider.load(requested, project.clone(), cx));
    let file = task.await.unwrap();
    assert_eq!(file.path(), old);
    let item = cx.update(|cx| file.build(cx));
    project
        .update(cx, |project, cx| project.rename_path(&old, &new, cx))
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(item.item_path(cx), Some(new));
        assert_eq!(item.tab_content_text(cx), "new.bin");
    });
}

#[gpui::test]
async fn unsupported_file_alias_follows_parent_rename_and_move(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let parent = root.join("original");
    let renamed = root.join("renamed");
    let destination = root.join("destination");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(parent.join("alias")).unwrap();
    fs::create_dir(&destination).unwrap();
    let old = parent.join("data.bin");
    fs::write(&old, [0, 0xff, 0]).unwrap();
    let requested = parent.join("alias").join("..").join("data.bin");
    let task = cx.update(|cx| FileDisplayProvider.load(requested, project.clone(), cx));
    let file = task.await.unwrap();
    assert_eq!(file.path(), old);
    let item = cx.update(|cx| file.build(cx));
    project
        .update(cx, |project, cx| project.rename_path(&parent, &renamed, cx))
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(item.item_path(cx), Some(renamed.join("data.bin")));
        assert_eq!(item.tab_content_text(cx), "data.bin");
    });
    let moved = destination.join("moved");
    project
        .update(cx, |project, cx| {
            project.move_path(&renamed, &moved, false, cx)
        })
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(item.item_path(cx), Some(moved.join("data.bin")));
        assert_eq!(item.tab_content_text(cx), "data.bin");
    });
}

#[gpui::test]
fn ordinary_editor_consumes_the_shared_versioned_conflict_set(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root, project) = project_with_repo(cx);
    let path = root.join("tracked.txt");
    run_git(&root, &["checkout", "-q", "-b", "incoming"]);
    fs::write(&path, "传入内容\n").unwrap();
    run_git(&root, &["commit", "-qam", "incoming"]);
    run_git(&root, &["checkout", "-q", "master"]);
    fs::write(&path, "当前内容\n").unwrap();
    run_git(&root, &["commit", "-qam", "current"]);
    let merge = Command::new("git")
        .args(["merge", "incoming"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let store = project.read_with(cx, |project, _| project.git_store());
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git")], cx)
    });
    cx.run_until_parked();
    let editor = editor_for_file(&path, &project, cx);
    let source = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();
    let shared = store.update(cx, |store, cx| store.conflict_set(source.clone(), cx));
    cx.run_until_parked();
    let assert_current_projection = |cx: &mut TestAppContext| {
        let conflicts = shared.read_with(cx, |set, _| set.snapshot()).unwrap();
        assert_eq!(
            conflicts.text().version(),
            source.read_with(cx, |source, _| source.text_snapshot().version())
        );
        let buffer_snapshot = editor.update(cx, |editor, cx| {
            editor.display_snapshot(cx).buffer_snapshot().clone()
        });
        let expected = conflicts
            .regions()
            .iter()
            .enumerate()
            .map(|(index, region)| {
                crate::EditorHunk::conflict(
                    format!("{}\n{index}", path.display()),
                    &buffer_snapshot,
                    region.outer.clone(),
                    region.theirs.start,
                    |offset| offset,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let actual = editor.read_with(cx, |editor, cx| {
            editor
                .display_snapshot(cx)
                .diff_decorations()
                .rendering_for_viewport(0..usize::MAX)
                .editor_hunks
                .into_iter()
                .map(|(_, hunk)| hunk)
                .collect::<Vec<_>>()
        });
        assert_eq!(actual, expected);
    };
    assert_current_projection(cx);
    editor.update(cx, |editor, cx| {
        editor.set_text("前言\n<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n", cx)
    });
    cx.run_until_parked();
    assert_eq!(
        store.update(cx, |store, cx| store.conflict_set(source.clone(), cx)),
        shared
    );
    assert_current_projection(cx);
    editor.update(cx, |editor, cx| editor.set_text("已解决\n", cx));
    cx.run_until_parked();
    assert_current_projection(cx);
    assert!(shared.read_with(cx, |set, _| set.snapshot().unwrap().regions().is_empty()));
}

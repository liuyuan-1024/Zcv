use std::{
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use gpui::{Context, TestAppContext};

use zcv_find::FindToolbar;
use zcv_multi_buffer::{DisplayHunk, MultiBuffer, MultiBufferSnapshot};
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};

use super::super::*;
use crate::test_support::test_project;

pub(super) fn init_settings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
}

pub(super) fn park(cx: &mut TestAppContext) {
    for _ in 0..3 {
        cx.run_until_parked();
    }
}

pub(super) fn view_snapshot(
    view: &mut DiffView,
    cx: &mut Context<DiffView>,
) -> MultiBufferSnapshot {
    view.multi_buffer
        .update(cx, |buffer, cx| buffer.snapshot(cx))
}

pub(super) fn view_text(view: &Entity<DiffView>, cx: &mut TestAppContext) -> String {
    view.update(cx, |view, cx| {
        String::from_utf8(view_snapshot(view, cx).text_bytes()).expect("投影应为 UTF-8")
    })
}

pub(super) fn view_paths(view: &Entity<DiffView>, cx: &mut TestAppContext) -> Vec<PathBuf> {
    view.update(cx, |view, cx| {
        view_snapshot(view, cx)
            .excerpts()
            .map(|e| e.path().to_path_buf())
            .collect()
    })
}

pub(super) fn excerpt_count(view: &Entity<DiffView>, cx: &mut TestAppContext) -> usize {
    view.update(cx, |view, cx| view_snapshot(view, cx).excerpts().count())
}

pub(super) fn refresh_paths(project: &Entity<Project>, paths: &[PathBuf], cx: &mut TestAppContext) {
    let store = project.read_with(cx, |project, _| project.git_store());
    store.update(cx, |store, cx| store.refresh_statuses_for_paths(paths, cx));
    park(cx);
}

pub(super) fn open_diff(
    kind: ProjectDiffKind,
    root: PathBuf,
    cx: &mut TestAppContext,
) -> (Entity<Project>, Entity<DiffView>) {
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(kind, project.clone(), cx));
    park(cx);
    (project, view)
}

/// 走生产路径读取组合文档 diff 视图。
pub(super) fn display_hunks(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<DisplayHunk> {
    buffer
        .snapshot(cx)
        .resolved_diff_hunks()
        .into_iter()
        .map(|(_, resolved)| resolved.hunk)
        .collect()
}

pub(super) fn canonical_root(path: &Path) -> PathBuf {
    AbsolutePathBuf::canonicalize(path)
        .expect("应规范化仓库路径")
        .into_path_buf()
}

pub(super) fn git_output(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("应执行 Git 命令");
    assert!(
        output.status.success(),
        "命令 git {args:?} 失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

pub(super) fn run_in(dir: &Path, args: &[&str]) {
    let output = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .expect("应执行 Git 命令");
    assert!(
        output.status.success(),
        "命令 {args:?} 失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) struct DiffFindHost {
    pub(super) view: Entity<DiffView>,
    pub(super) controls: Entity<FindToolbar<DiffView>>,
}

impl Render for DiffFindHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(self.controls.clone()).child(self.view.clone())
    }
}

pub(super) fn notice_repository() -> (tempfile::TempDir, PathBuf) {
    repository_with_files(&[("text.txt", b"base\n")])
}

/// 使用磁盘文件和 Git 索引建立差异视图的源事实。
pub(super) fn repository_with_files(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    for (name, contents) in files {
        fs::write(root.join(name), contents).expect("应写入仓库文件");
    }
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-qm", "初始内容"]);
    (directory, root)
}

/// 设置真实的未合并索引条目，工作区文本继续由调用方提供。
pub(super) fn mark_conflicted(root: &Path, names: &[&str]) {
    let mut entries = String::new();
    for name in names {
        let object =
            String::from_utf8(git_output(root, &["rev-parse", &format!("HEAD:{name}")])).unwrap();
        let object = object.trim();
        entries.push_str(&format!("0 {}\t{name}\n", "0".repeat(object.len())));
        for stage in 1..=3 {
            entries.push_str(&format!("100644 {object} {stage}\t{name}\n"));
        }
    }
    let mut command = Command::new("git")
        .args(["update-index", "--index-info"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("应更新冲突索引");
    command
        .stdin
        .take()
        .unwrap()
        .write_all(entries.as_bytes())
        .unwrap();
    let output = command.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "设置冲突索引失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

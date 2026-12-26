use std::{
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use gpui::Context;

use zcv_find::FindToolbar;
use zcv_multi_buffer::{DisplayHunk, MultiBuffer};

use super::super::*;

/// 测试用：走生产路径（快照 `resolved_diff_hunks`）读取组合文档 diff 视图。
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
        let output = Command::new("git")
            .args(["rev-parse", &format!("HEAD:{name}")])
            .current_dir(root)
            .output()
            .expect("应读取冲突文件的基准对象");
        assert!(output.status.success(), "应能找到已提交的冲突文件");
        let object = String::from_utf8(output.stdout).unwrap();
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

use std::fs;

use gpui::{AppContext, Entity, TestAppContext};

use super::super::*;
use crate::test_support::run_git;

/// 测试用语言注册表；GitStore 的修订文档按它解析语言。
pub(super) fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

pub(super) fn absolute(path: PathBuf) -> AbsolutePathBuf {
    AbsolutePathBuf::canonicalize(&path).expect("GitStore 测试路径应已存在且可规范化")
}

pub(super) fn scanned_store(roots: Vec<PathBuf>, cx: &mut TestAppContext) -> Entity<GitStore> {
    let store = cx.new(|cx| GitStore::new(roots, test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
}

pub(super) fn refresh_paths(store: &Entity<GitStore>, paths: &[PathBuf], cx: &mut TestAppContext) {
    store.update(cx, |store, cx| store.refresh_statuses_for_paths(paths, cx));
    cx.run_until_parked();
}

pub(super) fn init_git_repo(dir: &Path, branch: &str, file: &str, content: &str) {
    fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-q", "-b", branch]);
    run_git(dir, &["config", "user.email", "test@example.com"]);
    run_git(dir, &["config", "user.name", "Test User"]);
    fs::write(dir.join(file), content).unwrap();
    run_git(dir, &["add", file]);
    run_git(dir, &["commit", "-q", "-m", "initial"]);
}

/// 创建工作仓库与裸远程（初始已推送 master），返回 (工作根, 裸远程路径, 临时目录句柄)。
pub(super) fn test_repo_with_remote() -> (PathBuf, PathBuf, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let remote = temp.path().join("remote.git");
    run_git(
        temp.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp.path().join("work");
    init_git_repo(&root, "master", "tracked.txt", "初始内容\n");
    run_git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&root, &["push", "-q", "-u", "origin", "master"]);
    (root, remote, temp)
}

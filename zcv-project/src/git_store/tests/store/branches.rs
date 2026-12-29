use std::fs;

use gpui::{AppContext, TestAppContext};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

#[gpui::test]
fn empty_and_non_git_repository_branch_edge_cases(cx: &mut TestAppContext) {
    // 1. 空仓库（无提交）无当前分支。
    let empty = tempfile::tempdir().unwrap();
    run_git(empty.path(), &["init", "-q", "-b", "master"]);
    let store = scanned_store(vec![empty.path().to_path_buf()], cx);
    assert!(store.read_with(cx, |s, _| s.current_branch().is_none()));

    // 2. 非 git 目录执行分支操作不 panic。
    let non_git = tempfile::tempdir().unwrap();
    let store = cx.new(|cx| GitStore::new(vec![non_git.path().to_path_buf()], test_registry(), cx));
    store.update(cx, |s, cx| {
        drop(s.checkout_branch("master".into(), cx));
        drop(s.create_branch("feature".into(), cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn branch_list_checkout_create_and_external_switch(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    run_git(&root, &["checkout", "-q", "-b", "feature"]);
    fs::write(root.join("tracked.txt"), "feature 内容\n").unwrap();
    run_git(&root, &["commit", "-q", "-am", "feature"]);

    let store = scanned_store(vec![root.clone()], cx);
    let is_head = |name: &str, cx: &TestAppContext| {
        store.read_with(cx, |s, _| {
            s.active_branch_list()
                .is_some_and(|bs| bs.iter().any(|b| b.name == name && b.is_head))
        })
    };

    // 1. 初始扫描报告分支列表与 HEAD。
    store.read_with(cx, |s, _| {
        let by_name: HashMap<_, _> = s
            .active_branch_list()
            .unwrap()
            .iter()
            .map(|b| (b.name.as_str(), b.is_head))
            .collect();
        assert_eq!(by_name.get("master"), Some(&false));
        assert_eq!(by_name.get("feature"), Some(&true));
    });

    // 2. 内部切换回 master。
    store.update(cx, |s, cx| drop(s.checkout_branch("master".into(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        store
            .read_with(cx, |s, _| s.current_branch().map(str::to_owned))
            .as_deref(),
        Some("master")
    );
    assert!(is_head("master", cx));

    // 3. 创建并切换新分支。
    store.update(cx, |s, cx| drop(s.create_branch("new-branch".into(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        store
            .read_with(cx, |s, _| s.current_branch().map(str::to_owned))
            .as_deref(),
        Some("new-branch")
    );
    assert!(is_head("new-branch", cx));

    // 4. 外部 checkout 回 master：含 .git/HEAD 的增量刷新同步更新当前分支与分支列表。
    run_git(&root, &["checkout", "-q", "master"]);
    refresh_paths(
        &store,
        &[root.join("tracked.txt"), root.join(".git/HEAD")],
        cx,
    );
    assert_eq!(
        store
            .read_with(cx, |s, _| s.current_branch().map(str::to_owned))
            .as_deref(),
        Some("master")
    );
    assert!(is_head("master", cx));
}

#[gpui::test]
async fn branch_mutation_returns_creation_and_deletion_failures(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let store = scanned_store(vec![root], cx);
    let current = store.read_with(cx, |s, _| s.current_branch().unwrap().to_owned());

    let create = store.update(cx, |s, cx| s.create_branch(current.clone(), cx));
    assert!(matches!(create.await.unwrap(), GitOperationOutcome::Failed(e) if !e.is_empty()));

    let delete = store.update(cx, |s, cx| {
        s.delete_branch("missing-test-branch".into(), cx)
    });
    assert!(matches!(delete.await.unwrap(), GitOperationOutcome::Failed(e) if !e.is_empty()));

    let current_delete = store.update(cx, |s, cx| s.delete_branch(current, cx));
    assert!(current_delete.await.is_err());
}

use std::fs;

use gpui::{AppContext, TestAppContext};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

#[gpui::test]
fn empty_repository_reports_no_branch(cx: &mut TestAppContext) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    run_git(temp_dir.path(), &["init", "-q", "-b", "master"]);

    let git_store = cx.update(|cx| {
        cx.new(|cx| GitStore::new(vec![temp_dir.path().to_path_buf()], test_registry(), cx))
    });
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let branch = cx.read_entity(&git_store, |store, _| {
        store.current_branch().map(str::to_string)
    });
    assert!(branch.is_none());
}

#[gpui::test]
fn external_checkout_updates_head(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    // 第二个分支。
    run_git(&root, &["checkout", "-q", "-b", "feature"]);
    fs::write(root.join("tracked.txt"), "feature 内容\n").expect("应写入");
    run_git(&root, &["commit", "-q", "-am", "feature"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 外部 checkout 回 master：fs 事件同时触发 .git/HEAD 与工作区文件，
    // 增量刷新包含 .git 路径 → 重读 head（快路径只跳过纯文件变化批次）。
    run_git(&root, &["checkout", "-q", "master"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("tracked.txt"), root.join(".git/HEAD")], cx)
    });
    cx.run_until_parked();

    let branch = cx.read_entity(&git_store, |store, _| {
        store.current_branch().map(str::to_string)
    });
    assert_eq!(branch.as_deref(), Some("master"));
}

#[gpui::test]
fn scan_reports_branch_list(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    run_git(&root, &["checkout", "-q", "-b", "feature"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let branches = cx.read_entity(&git_store, |store, _| {
        store.active_branch_list().map(|branches| branches.to_vec())
    });
    let branches = branches.expect("应有分支列表");
    let by_name: HashMap<_, _> = branches
        .iter()
        .map(|branch| (branch.name.as_str(), branch.is_head))
        .collect();
    assert_eq!(by_name.get("master"), Some(&false));
    assert_eq!(by_name.get("feature"), Some(&true));
}

#[gpui::test]
fn checkout_branch_switches_and_refreshes(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    run_git(&root, &["checkout", "-q", "-b", "feature"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 选择器确认切换到 master：job 完成后自动重扫，Head 事件驱动 UI 刷新。
    cx.update_entity(&git_store, |store, cx| {
        let _task = store.checkout_branch("master".into(), cx);
    });
    cx.run_until_parked();
    cx.run_until_parked(); // 等 checkout 完成后触发的重新扫描落地。

    let (branch, is_master_head) = cx.read_entity(&git_store, |store, _| {
        let branch = store.current_branch().map(str::to_string);
        let is_master_head = store.active_branch_list().is_some_and(|branches| {
            branches
                .iter()
                .find(|branch| branch.name == "master")
                .is_some_and(|branch| branch.is_head)
        });
        (branch, is_master_head)
    });
    assert_eq!(branch.as_deref(), Some("master"));
    assert!(is_master_head);
}

#[gpui::test]
fn create_branch_creates_and_refreshes(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 选择器"创建分支"行确认：以当前 HEAD 为基创建并切换。
    cx.update_entity(&git_store, |store, cx| {
        let _task = store.create_branch("new-branch".into(), cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();

    let (branch, has_new) = cx.read_entity(&git_store, |store, _| {
        let branch = store.current_branch().map(str::to_string);
        let has_new = store
            .active_branch_list()
            .is_some_and(|branches| branches.iter().any(|branch| branch.name == "new-branch"));
        (branch, has_new)
    });
    assert_eq!(branch.as_deref(), Some("new-branch"));
    assert!(has_new);
}

#[gpui::test]
fn external_checkout_updates_branch_list(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    run_git(&root, &["checkout", "-q", "-b", "feature"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 外部 checkout 回 master：增量刷新含 .git 路径 → 分支列表随 head 重读。
    run_git(&root, &["checkout", "-q", "master"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/HEAD")], cx)
    });
    cx.run_until_parked();

    let is_master_head = cx.read_entity(&git_store, |store, _| {
        store.active_branch_list().is_some_and(|branches| {
            branches
                .iter()
                .find(|branch| branch.name == "master")
                .is_some_and(|branch| branch.is_head)
        })
    });
    assert!(is_master_head);
}

#[gpui::test]
fn branch_ops_skip_when_no_repository(cx: &mut TestAppContext) {
    // 非 git 目录：checkout/create 入口不 panic，仅触发扫描后返回。
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let git_store = cx.update(|cx| {
        cx.new(|cx| GitStore::new(vec![temp_dir.path().to_path_buf()], test_registry(), cx))
    });
    cx.update_entity(&git_store, |store, cx| {
        let _task = store.checkout_branch("master".into(), cx);
        let _task = store.create_branch("feature".into(), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
async fn branch_mutation_returns_creation_and_deletion_failures(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let store = cx.new(|cx| GitStore::new(vec![root], test_registry(), cx));
    cx.update_entity(&store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let current = cx.read_entity(&store, |store, _| {
        store.current_branch().unwrap().to_owned()
    });
    let create = cx.update_entity(&store, |store, cx| store.create_branch(current.clone(), cx));
    assert!(
        matches!(create.await.unwrap(), GitOperationOutcome::Failed(error) if !error.is_empty())
    );
    let delete = cx.update_entity(&store, |store, cx| {
        store.delete_branch("missing-test-branch".into(), cx)
    });
    assert!(
        matches!(delete.await.unwrap(), GitOperationOutcome::Failed(error) if !error.is_empty())
    );
    let current_delete = cx.update_entity(&store, |store, cx| store.delete_branch(current, cx));
    assert!(
        current_delete.await.is_err(),
        "删除当前分支必须明确返回失败"
    );
}

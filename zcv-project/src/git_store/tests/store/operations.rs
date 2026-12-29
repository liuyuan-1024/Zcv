use std::{cell::RefCell, fs, rc::Rc};

use gpui::{AppContext, TestAppContext};
use zcv_git::{FileStatus, StatusCode};

use super::{super::*, support::*};
use crate::test_support::{rev_parse, run_git, test_git_repo};

#[cfg(unix)]
use std::{
    os::unix::fs::PermissionsExt as _,
    time::{Duration, Instant},
};

#[gpui::test]
fn remote_operation_state_and_push_to_remote(cx: &mut TestAppContext) {
    // 1. 无 remote 时返回默认状态。
    let (local_root, _local_temp) = test_git_repo();
    let local_store = scanned_store(vec![local_root], cx);
    assert_eq!(
        local_store.read_with(cx, |s, _| s.remote_operation_state()),
        RemoteOperationState::default()
    );

    // 2. 有 remote：同步 → 本地提交 ahead=1 → push → 远端同步且 ahead 归零。
    let (root, remote, _temp) = test_repo_with_remote();
    let store = scanned_store(vec![root.clone()], cx);
    assert!(store.read_with(cx, |s, _| !s.repositories.is_empty()));
    let synced = RemoteOperationState {
        has_remote: true,
        ahead: 0,
        behind: 0,
        ..Default::default()
    };
    assert_eq!(
        store.read_with(cx, |s, _| s.remote_operation_state()),
        synced
    );

    fs::write(root.join("new.txt"), "新文件\n").unwrap();
    run_git(&root, &["add", "new.txt"]);
    run_git(&root, &["commit", "-q", "-m", "本地提交"]);
    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();
    assert_eq!(
        store.read_with(cx, |s, _| s.remote_operation_state().ahead),
        1
    );

    store.update(cx, |s, cx| {
        drop(s.run_operation(GitOperationKind::Push, cx))
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| {
        !s.pending_jobs
            .contains_key(&GitJobKey::GitOperation(GitOperationKind::Push))
    }));
    assert_eq!(rev_parse(&remote), rev_parse(&root));
    assert_eq!(
        store.read_with(cx, |s, _| s.remote_operation_state()),
        synced
    );
}

#[gpui::test]
fn cancelling_queued_remote_operation_keeps_gate_closed_until_finished(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let store = scanned_store(vec![root], cx);

    store.update(cx, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
        let status = store.current_job().unwrap();
        assert_eq!(status.phase, ActivityPhase::Queued);
        assert_eq!(status.operation, Some(GitOperationKind::Push));

        store.cancel_current_job(cx);
        assert_eq!(
            store.current_job().map(|s| s.phase),
            Some(ActivityPhase::Cancelling)
        );
        let next_job_id = store.next_job_id;
        drop(store.run_operation(GitOperationKind::Fetch, cx));
        assert_eq!(
            store.next_job_id, next_job_id,
            "取消完成前不得启动新远程操作"
        );
        assert_eq!(
            store
                .jobs
                .values()
                .filter(|j| j.operation.is_some())
                .count(),
            1
        );
    });

    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.jobs.values().all(|j| j.operation.is_none())));
}

#[gpui::test]
fn stale_job_completion_does_not_remove_newer_same_key(cx: &mut TestAppContext) {
    let store = cx.new(|cx| GitStore::new(Vec::new(), test_registry(), cx));
    store.update(cx, |store, cx| {
        let key = GitJobKey::GitOperation(GitOperationKind::Push);
        let old_id = store
            .schedule_job(
                GitJob::GitOperation {
                    operation: GitOperationKind::Push,
                    on_done: None,
                },
                cx,
            )
            .unwrap();
        let new_id = old_id + 1;
        store.jobs.insert(
            new_id,
            GitJobRecord {
                id: new_id,
                key: key.clone(),
                name: "新推送".into(),
                operation: Some(GitOperationKind::Push),
                phase: ActivityPhase::Queued,
                cancellation: Some(GitCancellation::new()),
            },
        );
        store.pending_jobs.insert(key.clone(), new_id);

        store.finish_job(old_id, cx);
        assert_eq!(store.pending_jobs.get(&key), Some(&new_id));
        assert!(store.jobs.contains_key(&new_id));
    });
}

#[cfg(unix)]
#[gpui::test]
fn cancelling_running_push_allows_clean_retry_after_process_exit(cx: &mut TestAppContext) {
    let (root, remote, _temp) = test_repo_with_remote();
    fs::write(root.join("new.txt"), "待推送内容\n").unwrap();
    run_git(&root, &["add", "new.txt"]);
    run_git(&root, &["commit", "-q", "-m", "待取消推送"]);

    let hook_path = root.join(".git/hooks/pre-push");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho '测试推送等待中' >&2\nsleep 30\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&hook_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&hook_path, perms).unwrap();

    let store = scanned_store(vec![root.clone()], cx);
    let started = Instant::now();
    let cancellation = store.update(cx, |s, cx| {
        drop(s.run_operation(GitOperationKind::Push, cx));
        s.jobs
            .values()
            .find_map(|j| j.cancellation.clone())
            .unwrap()
    });
    let cancel_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        cancellation.cancel();
    });
    cx.run_until_parked();
    cancel_thread.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(8));
    assert!(store.read_with(cx, |s, _| s.jobs.values().all(|j| j.operation.is_none())));
    assert_ne!(rev_parse(&remote), rev_parse(&root));

    fs::remove_file(&hook_path).unwrap();
    store.update(cx, |s, cx| {
        drop(s.run_operation(GitOperationKind::Push, cx))
    });
    cx.run_until_parked();
    assert_eq!(rev_parse(&remote), rev_parse(&root));
}

#[gpui::test]
fn staging_updates_file_status_diff_stat_and_scopes_refresh(cx: &mut TestAppContext) {
    let (root, _dir) = test_git_repo();
    let (other, _other_dir) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "修改后的内容\n").unwrap();
    let store = scanned_store(vec![root.clone(), other.clone()], cx);

    let unrelated = root.join("unrelated.txt");
    let other_file = other.join("untracked.txt");
    fs::write(&unrelated, "unobserved\n").unwrap();
    fs::write(&other_file, "unobserved\n").unwrap();

    let is_status = |index_status, worktree_status, cx: &TestAppContext| {
        store.read_with(cx, |s, _| {
            matches!(
                s.status_for_path(&path).map(|e| e.status),
                Some(FileStatus::Tracked { index_status: i, worktree_status: w })
                    if i == index_status && w == worktree_status
            )
        })
    };
    assert!(is_status(StatusCode::Unmodified, StatusCode::Modified, cx));
    assert!(!store.read_with(cx, |s, _| {
        s.has_staged_changes(absolute(root.clone()).as_path())
    }));

    store.update(cx, |s, cx| s.stage_paths(vec![absolute(path.clone())], cx));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(is_status(StatusCode::Modified, StatusCode::Unmodified, cx));
    store.read_with(cx, |s, _| {
        assert_eq!(
            s.status_for_path(&path).map(|e| e.staged_diff_stat),
            Some(DiffStat {
                added: 1,
                deleted: 2
            })
        );
        assert!(s.has_staged_changes(absolute(root.clone()).as_path()));
        // 暂存不得隐式刷新无关路径或无关仓库。
        assert!(s.status_for_path(&unrelated).is_none());
        assert!(s.status_for_path(&other_file).is_none());
    });

    store.update(cx, |s, cx| {
        s.unstage_paths(vec![absolute(path.clone())], cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(is_status(StatusCode::Unmodified, StatusCode::Modified, cx));
    store.read_with(cx, |s, _| {
        assert!(!s.has_staged_changes(absolute(root.clone()).as_path()));
        assert!(s.status_for_path(&unrelated).is_none());
        assert!(s.status_for_path(&other_file).is_none());
    });
}

#[gpui::test]
fn stage_paths_expands_directory_to_matching_files(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("src/sub")).unwrap();
    for (rel, body) in [
        ("src/a.txt", "改动的 a\n"),
        ("src/new.txt", "新文件\n"),
        ("src/sub/b.txt", "改动的 b\n"),
    ] {
        fs::write(root.join(rel), body).unwrap();
    }
    let store = scanned_store(vec![root.clone()], cx);
    let files = ["src/a.txt", "src/new.txt", "src/sub/b.txt"];

    store.update(cx, |s, cx| {
        s.stage_paths(vec![absolute(root.join("src"))], cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| {
        files.iter().all(|r| {
            s.status_for_path(&root.join(r))
                .is_some_and(|e| e.status.has_staged())
        })
    }));

    store.update(cx, |s, cx| {
        s.unstage_paths(vec![absolute(root.join("src"))], cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| {
        files.iter().all(|r| {
            s.status_for_path(&root.join(r))
                .is_some_and(|e| e.status.has_unstaged())
        })
    }));
}

#[gpui::test]
fn commit_uncommit_and_commit_graph_target_active_repository(cx: &mut TestAppContext) {
    let (root_a, _temp_a) = test_git_repo();
    let (root_b, _temp_b) = test_git_repo();
    run_git(&root_a, &["commit", "--amend", "-m", "仓库 A 的初始提交"]);
    run_git(&root_b, &["commit", "--amend", "-m", "仓库 B 的初始提交"]);
    fs::write(root_a.join("tracked.txt"), "仓库 A 的修改\n").unwrap();
    run_git(&root_a, &["add", "tracked.txt"]);
    let before_a = rev_parse(&root_a);
    let before_b = rev_parse(&root_b);

    let store = scanned_store(vec![root_a.clone(), root_b.clone()], cx);
    let graph = store.update(cx, |s, cx| {
        s.set_active_repository(absolute(root_a.clone()), cx);
        assert!(s.has_staged_changes(absolute(root_a.clone()).as_path()));
        assert!(!s.has_staged_changes(absolute(root_b.clone()).as_path()));
        s.load_commit_graph(None, 10)
    });
    let commits = cx.foreground_executor().block_test(graph).unwrap();
    assert_eq!(commits[0].subject, "仓库 A 的初始提交");
    assert!(commits.iter().all(|c| c.subject != "仓库 B 的初始提交"));

    store.update(cx, |s, cx| {
        s.commit(absolute(root_a.clone()), "提交仓库 A 的修改".into(), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_ne!(rev_parse(&root_a), before_a);
    assert_eq!(rev_parse(&root_b), before_b);

    store.update(cx, |s, cx| s.uncommit(absolute(root_a.clone()), cx));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(rev_parse(&root_a), before_a);
    assert_eq!(rev_parse(&root_b), before_b);
}

#[gpui::test]
fn git_operation_targets_active_repository(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let temp_dir = tempfile::tempdir().unwrap();
    let remote = temp_dir.path().join("remote.git");
    run_git(
        temp_dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let nested = root.join("nested");
    init_git_repo(&nested, "master", "n.txt", "嵌套\n");
    run_git(
        &nested,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&nested, &["push", "-q", "-u", "origin", "master"]);

    let store = scanned_store(vec![root], cx);
    store.update(cx, |s, cx| {
        s.set_active_repository(absolute(nested.clone()), cx)
    });
    fs::write(nested.join("new.txt"), "新提交\n").unwrap();
    run_git(&nested, &["add", "new.txt"]);
    run_git(&nested, &["commit", "-q", "-m", "新提交"]);
    store.update(cx, |s, cx| {
        drop(s.run_operation(GitOperationKind::Push, cx))
    });
    cx.run_until_parked();

    assert!(store.read_with(cx, |s, _| {
        !s.pending_jobs
            .contains_key(&GitJobKey::GitOperation(GitOperationKind::Push))
    }));
    assert_eq!(rev_parse(&remote), rev_parse(&nested));
}

#[gpui::test]
fn failed_stage_reports_one_path_operation_error(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "修改\n").unwrap();
    let store = scanned_store(vec![root.clone()], cx);
    let errors = Rc::new(RefCell::new(Vec::new()));
    let observed = errors.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&store, move |_, event, _| {
            if let GitStoreEvent::PathOperationFailed(error) = event {
                observed.borrow_mut().push(error.clone());
            }
        })
    });

    fs::write(root.join(".git/index.lock"), "").unwrap();
    store.update(cx, |s, cx| {
        s.stage_paths(vec![absolute(root.join("tracked.txt"))], cx)
    });
    cx.run_until_parked();
    assert_eq!(errors.borrow().len(), 1);
    assert!(errors.borrow()[0].starts_with("暂存更改失败："));
    fs::remove_file(root.join(".git/index.lock")).unwrap();
}

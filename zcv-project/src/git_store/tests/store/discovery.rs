use std::{cell::RefCell, fs, rc::Rc};

use gpui::{AppContext, TestAppContext};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

#[test]
fn refresh_paths_merge_ancestors_without_dropping_siblings() {
    let rel = |path: &str| RelativePathBuf::from_path(Path::new(path)).unwrap();
    let paths = vec![
        rel("src/a.rs"),
        rel("src-old/b.rs"),
        rel("src"),
        rel("src/nested/c.rs"),
        rel("docs/readme.md"),
        rel("src"),
    ];
    assert_eq!(
        coalesce_refresh_paths(paths),
        vec![rel("docs/readme.md"), rel("src"), rel("src-old/b.rs")]
    );
    assert_eq!(
        coalesce_refresh_paths(vec![rel("src/a.rs"), RelativePathBuf::empty()]),
        vec![RelativePathBuf::empty()]
    );
}

#[gpui::test]
fn scan_discovers_repository_before_status_and_reports_diff_stat(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "已修改\n").unwrap();
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));

    let status_at_discovery = Rc::new(RefCell::new(None));
    let observed = status_at_discovery.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&store, move |store, event, cx| {
            if matches!(event, GitStoreEvent::Repositories) {
                let s = store.read(cx);
                assert_eq!(s.repository_discovery(), &GitScanState::Ready(()));
                assert!(s.active_repository_workdir().is_some());
                *observed.borrow_mut() = Some(matches!(
                    s.active_repository_status(),
                    Some(GitScanState::Pending)
                ));
            }
        })
    });

    assert_eq!(
        store.read_with(cx, |s, _| s.repository_discovery().clone()),
        GitScanState::Pending
    );
    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();

    assert_eq!(*status_at_discovery.borrow(), Some(true));
    store.read_with(cx, |s, _| {
        assert!(matches!(
            s.active_repository_status(),
            Some(GitScanState::Ready(_))
        ));
        assert_eq!(s.current_branch(), Some("master"));
        let entry = s.status_for_path(&root.join("tracked.txt")).unwrap();
        assert!(entry.status.is_modified());
        assert!(entry.diff_stat.added >= 1);
        assert!(
            s.diff_stat_for_repository(absolute(root.clone()).as_path())
                .added
                >= 1
        );
    });
}

#[gpui::test]
fn discovery_and_initial_status_failures_are_distinct_and_recoverable(cx: &mut TestAppContext) {
    // 1. 根目录不存在导致发现失败，区别于确认无根的 Ready 状态。
    let temp = tempfile::tempdir().unwrap();
    let missing_root = absolute(temp.path().to_path_buf());
    let store = cx.new(|cx| {
        GitStore::new(
            vec![missing_root.as_path().to_path_buf()],
            test_registry(),
            cx,
        )
    });
    temp.close().unwrap();
    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert!(matches!(s.repository_discovery(), GitScanState::Failed(_)));
        assert!(!s.has_repositories());
    });

    store.update(cx, |s, cx| s.set_roots(Vec::new(), cx));
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert_eq!(s.repository_discovery(), &GitScanState::Ready(()));
        assert!(!s.has_repositories());
    });

    // 2. 损坏的 .git 目录保留已发现仓库并标记状态失败，初始化后可恢复。
    let broken = tempfile::tempdir().unwrap();
    fs::create_dir(broken.path().join(".git")).unwrap();
    let store = scanned_store(vec![broken.path().to_path_buf()], cx);
    store.read_with(cx, |s, _| {
        assert_eq!(s.repository_discovery(), &GitScanState::Ready(()));
        assert_eq!(s.repositories().count(), 1);
        assert!(matches!(
            s.active_repository_status(),
            Some(GitScanState::Failed(_))
        ));
    });
    run_git(broken.path(), &["init", "-q"]);
    refresh_paths(&store, &[broken.path().join(".git/HEAD")], cx);
    assert!(matches!(
        store.read_with(cx, |s, _| s.active_repository_status().cloned()),
        Some(GitScanState::Ready(_))
    ));
}

#[gpui::test]
fn failed_git_status_scan_keeps_last_valid_snapshot(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "已修改\n").unwrap();
    let store = scanned_store(vec![root.clone()], cx);

    let before = store.read_with(cx, |s, _| {
        s.status_for_path(&root.join("tracked.txt")).cloned()
    });
    assert!(before.is_some());
    let abs_root = absolute(root);
    let check_path = abs_root.as_path().join("tracked.txt");

    for (job, result) in [
        (
            GitJob::ReloadGitState,
            JobResult::Reload(vec![Err((abs_root.clone(), "无效的 Git 状态路径".into()))]),
        ),
        (
            GitJob::RefreshStatuses,
            JobResult::Refresh(vec![(0, Err("无效的 Git 状态路径".into()))]),
        ),
    ] {
        store.update(cx, |s, cx| s.commit_job(&job, result, cx));
        assert_eq!(
            store.read_with(cx, |s, _| s.status_for_path(&check_path).cloned()),
            before
        );
    }
}

/// 回归：全量扫描或增量刷新执行期间到达的新请求不得被丢弃，必须补跑最新请求。
#[gpui::test]
fn in_flight_scan_and_refresh_requests_are_never_dropped(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let scratch = root.join("scratch.txt");
    fs::write(&scratch, "临时\n").unwrap();
    let store = scanned_store(vec![root.clone()], cx);
    assert!(store.read_with(cx, |s, _| s.status_for_path(&scratch).is_some()));

    // 1. 全量扫描在途时删除文件并再次请求扫描：补跑必须观察到文件已删除。
    store.update(cx, |s, cx| s.schedule_scan(cx));
    let running = store.read_with(cx, |s, _| s.pending_jobs[&GitJobKey::ReloadGitState]);
    store.update(cx, |s, cx| s.set_in_flight(running, cx));
    fs::remove_file(&scratch).unwrap();
    store.update(cx, |s, cx| s.schedule_scan(cx));
    assert_ne!(
        running,
        store.read_with(cx, |s, _| s.pending_jobs[&GitJobKey::ReloadGitState])
    );
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert!(s.status_for_path(&scratch).is_none());
        assert!(s.jobs.is_empty() && s.pending_jobs.is_empty());
    });

    // 2. 增量刷新在途时修改文件并再次请求刷新：补跑消费累积路径并更新状态。
    let tracked = root.join("tracked.txt");
    store.update(cx, |s, cx| {
        s.refresh_statuses_for_paths(std::slice::from_ref(&tracked), cx)
    });
    let running = store.read_with(cx, |s, _| s.pending_jobs[&GitJobKey::RefreshStatuses]);
    store.update(cx, |s, cx| s.set_in_flight(running, cx));
    fs::write(&tracked, "第一行\n第二行（改）\n").unwrap();
    store.update(cx, |s, cx| {
        s.refresh_statuses_for_paths(std::slice::from_ref(&tracked), cx)
    });
    assert_ne!(
        running,
        store.read_with(cx, |s, _| s.pending_jobs[&GitJobKey::RefreshStatuses])
    );
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert!(s.status_for_path(&tracked).unwrap().status.is_modified());
        assert!(s.jobs.is_empty() && s.pending_jobs.is_empty());
    });
}

#[gpui::test]
fn incremental_refresh_updates_statuses_and_index_metadata(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = scanned_store(vec![root.clone()], cx);

    fs::write(&path, "第一行\n第二行\n第三行\n").unwrap();
    refresh_paths(&store, std::slice::from_ref(&path), cx);
    store.read_with(cx, |s, _| {
        let entry = s.status_for_path(&path).unwrap();
        assert!(entry.status.is_modified());
        assert_eq!(entry.diff_stat.added, 1);
        assert_eq!(s.current_branch(), Some("master"));
    });

    // .git/index 元数据事件刷新暂存态。
    run_git(&root, &["add", "tracked.txt"]);
    refresh_paths(&store, &[root.join(".git/index")], cx);
    let status = store.read_with(cx, |s, _| s.status_for_path(&path).map(|e| e.status));
    assert!(status.is_some_and(|st| st.has_staged() && !st.has_unstaged()));

    // 还原到 HEAD 后增量刷新移除条目。
    run_git(&root, &["reset", "-q", "HEAD", "tracked.txt"]);
    fs::write(&path, "第一行\n第二行\n").unwrap();
    refresh_paths(&store, &[root.join(".git/index"), path.clone()], cx);
    assert!(store.read_with(cx, |s, _| s.status_for_path(&path).is_none()));
}

#[gpui::test]
fn git_init_then_scan_discovers_repository(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let store = scanned_store(vec![temp.path().to_path_buf()], cx);
    assert!(!store.read_with(cx, |s, _| s.has_repositories()));

    store.update(cx, |s, cx| s.git_init(cx));
    cx.run_until_parked();
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        assert!(s.has_repositories());
        assert_eq!(s.repositories().count(), 1);
    });
}

#[gpui::test]
fn active_repository_selection_precedence_and_fallback(cx: &mut TestAppContext) {
    // 1. 嵌套仓库场景：初始 active 为首个发现仓库，显式选择跨扫描保持，消失后回退。
    let (root, _temp) = test_git_repo();
    let nested = root.join("nested");
    init_git_repo(&nested, "feature", "n.txt", "嵌套\n");
    let store = scanned_store(vec![root.clone()], cx);

    let root_abs = absolute(root);
    let nested_abs = absolute(nested.clone());
    let active_and_branch = |cx: &TestAppContext| {
        store.read_with(cx, |s, _| {
            (
                s.active_repository_workdir().map(Path::to_path_buf),
                s.current_branch().map(str::to_string),
            )
        })
    };
    assert_eq!(
        active_and_branch(cx),
        (
            Some(root_abs.as_path().to_path_buf()),
            Some("master".into())
        )
    );

    store.update(cx, |s, cx| s.set_active_repository(nested_abs.clone(), cx));
    assert_eq!(
        active_and_branch(cx),
        (
            Some(nested_abs.as_path().to_path_buf()),
            Some("feature".into())
        )
    );

    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();
    assert_eq!(
        active_and_branch(cx).0.as_deref(),
        Some(nested_abs.as_path())
    );

    fs::remove_dir_all(&nested).unwrap();
    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();
    assert_eq!(
        active_and_branch(cx),
        (
            Some(root_abs.as_path().to_path_buf()),
            Some("master".into())
        )
    );

    // 2. 项目根位于外层仓库子目录且内含嵌套仓库：祖先前置，初始 active 为外层仓库。
    let (outer, _outer_temp) = test_git_repo();
    let proj = outer.join("proj");
    init_git_repo(&proj.join("nested"), "feature", "n.txt", "嵌套\n");
    let outer_store = scanned_store(vec![proj], cx);
    assert_eq!(
        outer_store
            .read_with(cx, |s, _| s.current_branch().map(str::to_owned))
            .as_deref(),
        Some("master")
    );
}

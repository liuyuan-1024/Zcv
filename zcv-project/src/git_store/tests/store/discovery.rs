use std::fs;

use gpui::{AppContext, TestAppContext};

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

#[test]
fn refresh_paths_merge_ancestors_without_dropping_siblings() {
    let relative = |path: &str| RelativePathBuf::from_path(Path::new(path)).unwrap();
    let paths = vec![
        relative("src/a.rs"),
        relative("src-old/b.rs"),
        relative("src"),
        relative("src/nested/c.rs"),
        relative("docs/readme.md"),
        relative("src"),
    ];
    assert_eq!(
        coalesce_refresh_paths(paths),
        vec![
            relative("docs/readme.md"),
            relative("src"),
            relative("src-old/b.rs")
        ]
    );
    assert_eq!(
        coalesce_refresh_paths(vec![relative("src/a.rs"), RelativePathBuf::empty()]),
        vec![RelativePathBuf::empty()]
    );
}

#[gpui::test]
fn scan_discovers_repository_and_reports_status(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "已修改\n").expect("应修改文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let entry = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&root.join("tracked.txt")).cloned()
    });
    let entry = entry.expect("应有 tracked.txt 的状态");
    assert!(entry.status.is_modified());
    assert!(entry.diff_stat.added >= 1);

    // 汇总行数：未暂存修改计 2 增（第一行改写为已修改 → 1 删 1 增？numstat 按行粒度），
    // 这里只断言 added 不为零且 deleted 反映改写。
    let total = cx.read_entity(&git_store, |store, _| {
        store.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert!(total.added >= 1, "未暂存新增应计入汇总");
}

#[gpui::test]
fn repository_discovery_precedes_status_loading(cx: &mut TestAppContext) {
    use std::{cell::RefCell, rc::Rc};

    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    let status_at_discovery = Rc::new(RefCell::new(None));
    let observed = status_at_discovery.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&git_store, move |store, event, cx| {
            if matches!(event, GitStoreEvent::Repositories) {
                let store = store.read(cx);
                assert_eq!(store.repository_discovery(), &GitScanState::Ready(()));
                assert!(store.active_repository_workdir().is_some());
                *observed.borrow_mut() = Some(matches!(
                    store.active_repository_status(),
                    Some(GitScanState::Pending)
                ));
            }
        })
    });

    assert_eq!(
        cx.read_entity(&git_store, |store, _| store.repository_discovery().clone()),
        GitScanState::Pending
    );
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    assert_eq!(*status_at_discovery.borrow(), Some(true));
    cx.read_entity(&git_store, |store, _| {
        assert!(matches!(
            store.active_repository_status(),
            Some(GitScanState::Ready(_))
        ));
        assert_eq!(store.current_branch(), Some("master"));
    });
}

#[gpui::test]
fn discovery_failure_is_distinct_from_confirmed_empty_roots(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时项目目录");
    let root = absolute(temp.path().to_path_buf());
    let git_store =
        cx.new(|cx| GitStore::new(vec![root.as_path().to_path_buf()], test_registry(), cx));
    temp.close().expect("应删除临时项目目录");
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    cx.read_entity(&git_store, |store, _| {
        assert!(matches!(
            store.repository_discovery(),
            GitScanState::Failed(_)
        ));
        assert!(!store.has_repositories());
    });

    cx.update_entity(&git_store, |store, cx| store.set_roots(Vec::new(), cx));
    cx.run_until_parked();
    cx.read_entity(&git_store, |store, _| {
        assert_eq!(store.repository_discovery(), &GitScanState::Ready(()));
        assert!(!store.has_repositories());
    });
}

#[gpui::test]
fn initial_status_failure_preserves_discovered_repository_and_can_recover(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let root = temp.path();
    fs::create_dir(root.join(".git")).expect("应创建缺少 Git 元数据的目录");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.to_path_buf()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    cx.read_entity(&git_store, |store, _| {
        assert_eq!(store.repository_discovery(), &GitScanState::Ready(()));
        assert_eq!(store.repositories().count(), 1);
        assert!(matches!(
            store.active_repository_status(),
            Some(GitScanState::Failed(_))
        ));
    });

    run_git(root, &["init", "-q"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git").join("HEAD")], cx);
    });
    cx.run_until_parked();
    cx.read_entity(&git_store, |store, _| {
        assert!(matches!(
            store.active_repository_status(),
            Some(GitScanState::Ready(_))
        ));
    });
}

#[gpui::test]
fn failed_git_status_scan_keeps_last_valid_snapshot(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "已修改\n").expect("应修改文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let before = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&root.join("tracked.txt")).cloned()
    });
    assert!(before.is_some());
    let root = absolute(root);
    cx.update_entity(&git_store, |store, cx| {
        store.commit_job(
            &GitJob::ReloadGitState,
            JobResult::Reload(vec![Err((root.clone(), "无效的 Git 状态路径".into()))]),
            cx,
        );
    });
    let after = cx.read_entity(&git_store, |store, _| {
        store
            .status_for_path(&root.as_path().join("tracked.txt"))
            .cloned()
    });
    assert_eq!(after, before);

    cx.update_entity(&git_store, |store, cx| {
        store.commit_job(
            &GitJob::RefreshStatuses,
            JobResult::Refresh(vec![(0, Err("无效的 Git 状态路径".into()))]),
            cx,
        );
    });
    let after_refresh = cx.read_entity(&git_store, |store, _| {
        store
            .status_for_path(&root.as_path().join("tracked.txt"))
            .cloned()
    });
    assert_eq!(after_refresh, before);
}

/// 回归：全量扫描执行期间到达的新扫描请求不得被丢弃。
/// 丢弃会让在途扫描装回事件之前的旧快照（已删除文件永久留在变更树），
/// 因此同 key 合并必须是「跳过旧任务、补跑最新请求」。
#[gpui::test]
fn scan_request_during_running_scan_is_never_dropped(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("scratch.txt"), "临时\n").expect("应写入未跟踪文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let entry = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&root.join("scratch.txt")).cloned()
    });
    assert!(entry.is_some(), "初始扫描应收进未跟踪文件");

    // 模拟一个正在执行的全量扫描（已越过弹出时的合并判定）。
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    let running = cx.read_entity(&git_store, |store, _| {
        *store
            .pending_jobs
            .get(&GitJobKey::ReloadGitState)
            .expect("应已登记扫描任务")
    });
    cx.update_entity(&git_store, |store, cx| store.set_in_flight(running, cx));

    // 执行期间文件被删除：结构性事件再次请求扫描，必须入队等待补跑。
    fs::remove_file(root.join("scratch.txt")).expect("应删除文件");
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    let trailing = cx.read_entity(&git_store, |store, _| {
        *store
            .pending_jobs
            .get(&GitJobKey::ReloadGitState)
            .expect("执行中的扫描不得吞掉新的扫描请求")
    });
    assert_ne!(running, trailing);

    cx.run_until_parked();

    // 旧任务被最新请求取代后跳过，最新任务补跑并观察到删除后的磁盘。
    let entry = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&root.join("scratch.txt")).cloned()
    });
    assert!(entry.is_none(), "补跑的扫描应观察到文件已删除");
    let drained = cx.read_entity(&git_store, |store, _| {
        store.jobs.is_empty() && store.pending_jobs.is_empty()
    });
    assert!(drained, "合并后队列应排空：旧任务跳过、最新任务执行");
}

/// 回归：增量刷新执行期间到达的新请求不得被丢弃，执行期间累积的路径
/// 由补跑的刷新任务在 prepare 阶段统一消费（取代原「任务结束后补发」机制）。
#[gpui::test]
fn refresh_request_during_running_refresh_is_never_dropped(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 第一个刷新请求入队后模拟执行中。
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("tracked.txt")], cx)
    });
    let running = cx.read_entity(&git_store, |store, _| {
        *store
            .pending_jobs
            .get(&GitJobKey::RefreshStatuses)
            .expect("应已登记刷新任务")
    });
    cx.update_entity(&git_store, |store, cx| store.set_in_flight(running, cx));

    // 执行期间文件被修改、事件到达：新刷新请求必须入队（不丢弃）。
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("tracked.txt")], cx)
    });
    let trailing = cx.read_entity(&git_store, |store, _| {
        *store
            .pending_jobs
            .get(&GitJobKey::RefreshStatuses)
            .expect("执行中的刷新不得吞掉新的刷新请求")
    });
    assert_ne!(running, trailing);

    cx.run_until_parked();

    // 旧任务被取代后跳过；补跑的任务消费执行期间累积的路径并更新状态。
    let entry = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&root.join("tracked.txt")).cloned()
    });
    let entry = entry.expect("补跑的刷新任务应消费累积路径");
    assert!(entry.status.is_modified());
    let drained = cx.read_entity(&git_store, |store, _| {
        store.jobs.is_empty() && store.pending_jobs.is_empty()
    });
    assert!(drained, "合并后队列应排空");
}

#[gpui::test]
fn incremental_refresh_updates_statuses(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 外部修改文件 → 增量刷新。
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n第三行\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("tracked.txt")], cx)
    });
    cx.run_until_parked();

    let (status, head) = cx.read_entity(&git_store, |store, _| {
        let entry = store.status_for_path(&root.join("tracked.txt")).cloned();
        (entry, store.current_branch().map(str::to_string))
    });
    let entry = status.expect("应有刷新后的状态");
    assert!(entry.status.is_modified());
    assert_eq!(entry.diff_stat.added, 1);
    assert_eq!(head.as_deref(), Some("master"));

    // 文件恢复原样 → 增量刷新应移除条目。
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").expect("应还原文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("tracked.txt")], cx)
    });
    cx.run_until_parked();
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_path(&root.join("tracked.txt")).cloned()
        })
        .is_none()
    );
}

#[gpui::test]
fn index_metadata_event_refreshes_the_repository(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "暂存内容\n").expect("应修改文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    run_git(&root, &["add", "tracked.txt"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
    });
    cx.run_until_parked();

    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_path(&path).map(|entry| entry.status)
    });
    assert!(status.is_some_and(|status| status.has_staged()));
    assert!(!status.is_some_and(|status| status.has_unstaged()));
}

#[gpui::test]
fn git_init_then_scan_discovers_repository(cx: &mut TestAppContext) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path().to_path_buf();

    let git_store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let empty = cx.read_entity(&git_store, |store, _| !store.has_repositories());
    assert!(empty, "无仓库目录首次扫描后应无仓库");

    // git init → 后台 job 完成后触发重扫 → 新仓库被发现。
    git_store.update(cx, |store, cx| store.git_init(cx));
    cx.run_until_parked(); // init job 完成
    cx.run_until_parked(); // 其触发的全量重扫落地

    let ready = cx.read_entity(&git_store, |store, _| store.has_repositories());
    assert!(ready, "git init 后应发现新仓库");
    // init 后为空仓库（无提交），branch/head 按设计为 None，这里只验证仓库被发现。
    let count = cx.read_entity(&git_store, |store, _| store.repositories().count());
    assert_eq!(count, 1, "应恰好发现一个仓库");
}

#[gpui::test]
fn active_repository_is_explicit_and_falls_back_when_missing(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("应创建嵌套目录");
    run_git(&nested, &["init", "-q", "-b", "feature"]);
    run_git(&nested, &["config", "user.email", "test@example.com"]);
    run_git(&nested, &["config", "user.name", "Test User"]);
    fs::write(nested.join("n.txt"), "嵌套\n").expect("应写入嵌套文件");
    run_git(&nested, &["add", "n.txt"]);
    run_git(&nested, &["commit", "-q", "-m", "nested initial"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let active_workdir = |cx: &mut TestAppContext, store: &gpui::Entity<GitStore>| {
        cx.read_entity(store, |store, _| {
            store
                .active_repository_workdir()
                .map(|workdir| workdir.to_path_buf())
        })
    };
    let branch = |cx: &mut TestAppContext, store: &gpui::Entity<GitStore>| {
        cx.read_entity(store, |store, _| store.current_branch().map(str::to_string))
    };
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(absolute(root.clone()).as_path()),
        "初始 active 应为发现顺序中的第一个仓库"
    );
    assert_eq!(branch(cx, &git_store).as_deref(), Some("master"));

    // 显式选择嵌套仓库后，后续扫描不得改变用户选择。
    let nested_workdir = absolute(nested.clone());
    cx.update_entity(&git_store, |store, cx| {
        store.set_active_repository(nested_workdir.clone(), cx);
    });
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(nested_workdir.as_path())
    );
    assert_eq!(branch(cx, &git_store).as_deref(), Some("feature"));

    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(nested_workdir.as_path()),
        "扫描不得把活动仓库重置回第一个仓库"
    );

    // 活动仓库消失后，回退到仍存在的首个仓库。
    fs::remove_dir_all(&nested).expect("应删除嵌套仓库");
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(absolute(root.clone()).as_path()),
        "活动仓库消失后应回退到仍存在的仓库"
    );
    assert_eq!(branch(cx, &git_store).as_deref(), Some("master"));
}

#[gpui::test]
fn initial_scan_sets_active_to_first_repository(cx: &mut TestAppContext) {
    // root 位于外层仓库内且包含嵌套仓库：祖先前置 → 初始 active = 外层仓库。
    let (outer, _temp) = test_git_repo();
    let root = outer.join("proj");
    fs::create_dir(&root).expect("应创建项目目录");
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("应创建嵌套目录");
    run_git(&nested, &["init", "-q", "-b", "feature"]);
    run_git(&nested, &["config", "user.email", "test@example.com"]);
    run_git(&nested, &["config", "user.name", "Test User"]);
    fs::write(nested.join("n.txt"), "嵌套\n").expect("应写入嵌套文件");
    run_git(&nested, &["add", "n.txt"]);
    run_git(&nested, &["commit", "-q", "-m", "nested initial"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let branch = cx.read_entity(&git_store, |store, _| {
        store.current_branch().map(str::to_string)
    });
    assert_eq!(
        branch.as_deref(),
        Some("master"),
        "初始 active 应为外层仓库"
    );
}

use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_git::{FileStatus, StatusCode};

use super::{super::*, support::*};
use crate::test_support::{rev_parse, run_git, test_git_repo};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[gpui::test]
fn run_operation_pushes_to_remote(cx: &mut TestAppContext) {
    // 工作仓库与裸远程共用 temp_dir，保证测试期间目录存活。
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let remote = temp_dir.path().join("remote.git");
    run_git(
        temp_dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp_dir.path().join("work");
    fs::create_dir(&root).expect("应创建工作仓库目录");
    run_git(&root, &["init", "-q", "-b", "master"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "内容\n").expect("应写入初始文件");
    run_git(&root, &["add", "tracked.txt"]);
    run_git(&root, &["commit", "-q", "-m", "initial"]);
    run_git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&root, &["push", "-q", "-u", "origin", "master"]);

    let git_store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked(); // 首次扫描完成，repositories 就绪。
    let ready = cx.read_entity(&git_store, |store, _| !store.repositories.is_empty());
    assert!(ready, "首次扫描后 repositories 应就绪");

    // 本地新提交 → run_operation(Push) → 后台 job 推送。
    fs::write(root.join("new.txt"), "新文件\n").expect("应写入文件");
    run_git(&root, &["add", "new.txt"]);
    run_git(&root, &["commit", "-q", "-m", "新提交"]);
    git_store.update(cx, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
    });
    cx.run_until_parked();
    let job_done = cx.read_entity(&git_store, |store, _| {
        !store
            .pending_jobs
            .contains_key(&GitJobKey::GitOperation(GitOperationKind::Push))
    });
    assert!(job_done, "push job 应已完成");

    // 远程应指向本地 HEAD。
    let rev = rev_parse;
    assert_eq!(rev(&remote), rev(&root), "push 后远程应指向本地 HEAD");
}

#[gpui::test]
fn cancelling_queued_remote_operation_keeps_gate_closed_until_finished(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let git_store = cx.new(|cx| GitStore::new(vec![root], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    git_store.update(cx, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
        let status = store.current_job().expect("推送应立即进入排队状态");
        assert_eq!(status.phase, ActivityPhase::Queued);
        assert_eq!(status.operation, Some(GitOperationKind::Push));

        store.cancel_current_job(cx);
        assert_eq!(
            store.current_job().map(|status| status.phase),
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
                .filter(|job| job.operation.is_some())
                .count(),
            1,
            "取消期间只能保留原任务实例"
        );
    });

    cx.run_until_parked();
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .jobs
            .values()
            .all(|job| job.operation.is_none())),
        "排队任务被 worker 确认取消后应释放远程操作闸门"
    );
}

#[gpui::test]
fn stale_job_completion_does_not_remove_newer_same_key(cx: &mut TestAppContext) {
    let git_store = cx.new(|cx| GitStore::new(Vec::new(), test_registry(), cx));
    git_store.update(cx, |store, cx| {
        let key = GitJobKey::GitOperation(GitOperationKind::Push);
        let old_id = store
            .schedule_job(
                GitJob::GitOperation {
                    operation: GitOperationKind::Push,
                    on_done: None,
                },
                cx,
            )
            .expect("旧任务应成功排队");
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
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let remote = temp_dir.path().join("remote.git");
    run_git(
        temp_dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp_dir.path().join("work");
    fs::create_dir(&root).expect("应创建工作仓库目录");
    run_git(&root, &["init", "-q", "-b", "master"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "初始内容\n").expect("应写入初始文件");
    run_git(&root, &["add", "tracked.txt"]);
    run_git(&root, &["commit", "-q", "-m", "initial"]);
    run_git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&root, &["push", "-q", "-u", "origin", "master"]);
    fs::write(root.join("new.txt"), "待推送内容\n").expect("应写入新文件");
    run_git(&root, &["add", "new.txt"]);
    run_git(&root, &["commit", "-q", "-m", "待取消推送"]);

    let hook_path = root.join(".git/hooks/pre-push");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho '测试推送等待中' >&2\nsleep 30\n",
    )
    .expect("应写入 pre-push 钩子");
    let mut permissions = fs::metadata(&hook_path)
        .expect("应读取钩子权限")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("应设置钩子可执行权限");

    let git_store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let started = Instant::now();
    let cancellation = git_store.update(cx, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
        store
            .jobs
            .values()
            .find_map(|job| job.cancellation.clone())
            .expect("推送任务应持有取消句柄")
    });
    let cancel_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        cancellation.cancel();
    });
    cx.run_until_parked();
    cancel_thread.join().expect("取消线程不应异常");
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "运行中取消应及时结束"
    );
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .jobs
            .values()
            .all(|job| job.operation.is_none())),
        "进程退出并确认状态后应释放远程操作闸门"
    );

    let rev = rev_parse;
    assert_ne!(rev(&remote), rev(&root), "取消后远端不应包含待推送提交");

    fs::remove_file(&hook_path).expect("应移除测试钩子");
    git_store.update(cx, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
    });
    cx.run_until_parked();
    assert_eq!(rev(&remote), rev(&root), "取消完成后再次推送应成功");
}

#[gpui::test]
fn staging_refreshes_only_the_requested_repository_and_paths(cx: &mut TestAppContext) {
    let (root, _directory) = test_git_repo();
    let (other, _other_directory) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "changed\n").unwrap();
    let store = cx.new(|cx| GitStore::new(vec![root.clone(), other.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let unrelated_path = root.join("unrelated.txt");
    let other_path = other.join("untracked.txt");
    fs::write(&unrelated_path, "unobserved\n").unwrap();
    fs::write(&other_path, "unobserved\n").unwrap();
    store.update(cx, |store, cx| {
        store.stage_paths(vec![absolute(path.clone())], cx)
    });
    cx.run_until_parked();
    cx.read_entity(&store, |store, _| {
        assert!(store.status_for_path(&path).unwrap().status.has_staged());
        assert!(
            store.status_for_path(&unrelated_path).is_none(),
            "暂存不能隐式刷新无关路径"
        );
        assert!(
            store.status_for_path(&other_path).is_none(),
            "暂存不能隐式扫描无关仓库"
        );
    });
    store.update(cx, |store, cx| {
        store.unstage_paths(vec![absolute(path.clone())], cx)
    });
    cx.run_until_parked();
    cx.read_entity(&store, |store, _| {
        assert!(store.status_for_path(&path).unwrap().status.has_unstaged());
        assert!(store.status_for_path(&unrelated_path).is_none());
        assert!(store.status_for_path(&other_path).is_none());
    });
}

#[gpui::test]
fn stage_paths_moves_file_between_sections(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "修改后的内容\n").expect("应修改文件");

    let git_store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 修改文件初始为未暂存（index Unmodified、worktree Modified）。
    let unstaged = cx.read_entity(&git_store, |store, _| {
        matches!(
            store
                .status_for_path(&root.join("tracked.txt"))
                .map(|entry| entry.status),
            Some(FileStatus::Tracked {
                index_status: StatusCode::Unmodified,
                worktree_status: StatusCode::Modified
            })
        )
    });
    assert!(unstaged, "修改后应为未暂存状态");
    assert!(
        !cx.read_entity(&git_store, |store, _| store
            .has_staged_changes(absolute(root.clone()).as_path())),
        "只有未暂存改动时不应具备提交资格"
    );

    // 暂存 → 后台 job + 重扫 → index 变为 Modified。
    git_store.update(cx, |store, cx| {
        store.stage_paths(vec![absolute(root.join("tracked.txt"))], cx);
    });
    cx.run_until_parked(); // stage job 完成
    cx.run_until_parked(); // 其触发的重扫落地
    let staged = cx.read_entity(&git_store, |store, _| {
        matches!(
            store
                .status_for_path(&root.join("tracked.txt"))
                .map(|entry| entry.status),
            Some(FileStatus::Tracked {
                index_status: StatusCode::Modified,
                worktree_status: StatusCode::Unmodified
            })
        )
    });
    assert!(staged, "暂存后 index 应为 Modified、worktree 干净");
    let staged_diff_stat = cx.read_entity(&git_store, |store, _| {
        store
            .status_for_path(&root.join("tracked.txt"))
            .map(|entry| entry.staged_diff_stat)
    });
    assert_eq!(
        staged_diff_stat,
        Some(DiffStat {
            added: 1,
            deleted: 2,
        }),
        "整文件暂存后应保留已暂存的增减行数"
    );
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .has_staged_changes(absolute(root.clone()).as_path())),
        "存在已暂存改动时应具备提交资格"
    );

    // 取消暂存 → 回到未暂存。
    git_store.update(cx, |store, cx| {
        store.unstage_paths(vec![absolute(root.join("tracked.txt"))], cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let unstaged_again = cx.read_entity(&git_store, |store, _| {
        matches!(
            store
                .status_for_path(&root.join("tracked.txt"))
                .map(|entry| entry.status),
            Some(FileStatus::Tracked {
                index_status: StatusCode::Unmodified,
                worktree_status: StatusCode::Modified
            })
        )
    });
    assert!(unstaged_again, "取消暂存后应回到未暂存状态");
    assert!(
        !cx.read_entity(&git_store, |store, _| store
            .has_staged_changes(absolute(root.clone()).as_path())),
        "取消全部暂存后应失去提交资格"
    );
}

#[gpui::test]
fn commit_and_uncommit_target_active_repository(cx: &mut TestAppContext) {
    let (root_a, _temp_a) = test_git_repo();
    let (root_b, _temp_b) = test_git_repo();
    fs::write(root_a.join("tracked.txt"), "仓库 A 的修改\n").expect("应修改仓库 A");
    run_git(&root_a, &["add", "tracked.txt"]);
    let before_a = rev_parse(&root_a);
    let before_b = rev_parse(&root_b);

    let git_store =
        cx.new(|cx| GitStore::new(vec![root_a.clone(), root_b.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    git_store.update(cx, |store, cx| {
        store.set_active_repository(absolute(root_a.clone()), cx);
        assert!(store.has_staged_changes(&absolute(root_a.clone()).into_path_buf()));
        assert!(!store.has_staged_changes(&absolute(root_b.clone()).into_path_buf()));
        store.commit(absolute(root_a.clone()), "提交仓库 A 的修改".into(), cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();

    assert_ne!(rev_parse(&root_a), before_a, "提交应落在活动仓库 A");
    assert_eq!(rev_parse(&root_b), before_b, "未选中的仓库 B 不应变化");
    git_store.update(cx, |store, cx| store.uncommit(absolute(root_a.clone()), cx));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(rev_parse(&root_a), before_a, "撤销提交也应作用于活动仓库 A");
    assert_eq!(rev_parse(&root_b), before_b);
}

#[gpui::test]
fn commit_graph_loads_active_repository(cx: &mut TestAppContext) {
    let (root_a, _temp_a) = test_git_repo();
    let (root_b, _temp_b) = test_git_repo();
    run_git(&root_a, &["commit", "--amend", "-m", "仓库 A 的初始提交"]);
    run_git(&root_b, &["commit", "--amend", "-m", "仓库 B 的初始提交"]);

    let git_store =
        cx.new(|cx| GitStore::new(vec![root_a.clone(), root_b.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let graph = git_store.update(cx, |store, cx| {
        store.set_active_repository(absolute(root_a.clone()), cx);
        store.load_commit_graph(None, 10)
    });
    let commits = cx.foreground_executor().block_test(graph);
    let commits = commits.expect("应读取仓库 A 的提交图");
    assert_eq!(commits[0].subject, "仓库 A 的初始提交");
    assert!(
        commits
            .iter()
            .all(|commit| commit.subject != "仓库 B 的初始提交")
    );
}

#[gpui::test]
fn stage_paths_expands_directory_to_matching_files(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    // src 下的已跟踪修改 + 未跟踪新文件 + 子目录文件。
    fs::create_dir_all(root.join("src/sub")).expect("应创建目录");
    fs::write(root.join("src/a.txt"), "改动的 a\n").expect("应写入文件");
    fs::write(root.join("src/new.txt"), "新文件\n").expect("应写入文件");
    fs::write(root.join("src/sub/b.txt"), "改动的 b\n").expect("应写入文件");

    let git_store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    git_store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 暂存整个 src 目录：修改 + 未跟踪 + 子目录文件一并进入 index。
    git_store.update(cx, |store, cx| {
        store.stage_paths(vec![absolute(root.join("src"))], cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let staged = cx.read_entity(&git_store, |store, _| {
        ["src/a.txt", "src/new.txt", "src/sub/b.txt"]
            .into_iter()
            .all(|relative| {
                store
                    .status_for_path(&root.join(relative))
                    .is_some_and(|entry| entry.status.has_staged())
            })
    });
    assert!(staged, "目录暂存后其下所有变更文件都应已暂存");

    // 取消暂存整个目录：全部回到未暂存（新文件回到未跟踪）。
    git_store.update(cx, |store, cx| {
        store.unstage_paths(vec![absolute(root.join("src"))], cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let unstaged = cx.read_entity(&git_store, |store, _| {
        ["src/a.txt", "src/new.txt", "src/sub/b.txt"]
            .into_iter()
            .all(|relative| {
                store
                    .status_for_path(&root.join(relative))
                    .is_some_and(|entry| entry.status.has_unstaged())
            })
    });
    assert!(unstaged, "目录取消暂存后其下所有文件都应回到未暂存");
}

#[gpui::test]
fn git_operation_targets_active_repository(cx: &mut TestAppContext) {
    // 根仓库无 remote；嵌套仓库有 remote。active 切到嵌套后 push 应作用于嵌套。
    let (root, _temp) = test_git_repo();
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let remote = temp_dir.path().join("remote.git");
    run_git(
        temp_dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("应创建嵌套目录");
    run_git(&nested, &["init", "-q", "-b", "master"]);
    run_git(&nested, &["config", "user.email", "test@example.com"]);
    run_git(&nested, &["config", "user.name", "Test User"]);
    fs::write(nested.join("n.txt"), "嵌套\n").expect("应写入嵌套文件");
    run_git(&nested, &["add", "n.txt"]);
    run_git(&nested, &["commit", "-q", "-m", "nested initial"]);
    run_git(
        &nested,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&nested, &["push", "-q", "-u", "origin", "master"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // active 切到嵌套仓库，本地新提交后 push。
    cx.update_entity(&git_store, |store, cx| {
        store.set_active_repository(absolute(nested.clone()), cx);
    });
    fs::write(nested.join("new.txt"), "新提交\n").expect("应写入文件");
    run_git(&nested, &["add", "new.txt"]);
    run_git(&nested, &["commit", "-q", "-m", "新提交"]);
    cx.update_entity(&git_store, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
    });
    cx.run_until_parked();
    let job_done = cx.read_entity(&git_store, |store, _| {
        !store
            .pending_jobs
            .contains_key(&GitJobKey::GitOperation(GitOperationKind::Push))
    });
    assert!(job_done, "push job 应已完成");

    // 远端应指向嵌套仓库 HEAD（而非根仓库）。
    let rev = rev_parse;
    assert_eq!(rev(&remote), rev(&nested), "push 应作用于活动仓库（嵌套）");
}

#[gpui::test]
fn remote_operation_state_reflects_push(cx: &mut TestAppContext) {
    // 工作仓库与裸远程共用 temp_dir，保证测试期间目录存活。
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let remote = temp_dir.path().join("remote.git");
    run_git(
        temp_dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp_dir.path().join("work");
    fs::create_dir(&root).expect("应创建工作仓库目录");
    run_git(&root, &["init", "-q", "-b", "master"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "内容\n").expect("应写入初始文件");
    run_git(&root, &["add", "tracked.txt"]);
    run_git(&root, &["commit", "-q", "-m", "initial"]);
    run_git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&root, &["push", "-q", "-u", "origin", "master"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 与远程同步：有 remote，无 ahead/behind。
    let state = cx.read_entity(&git_store, |store, _| store.remote_operation_state());
    assert_eq!(
        state,
        RemoteOperationState {
            has_remote: true,
            ahead: 0,
            behind: 0,
            ..Default::default()
        }
    );

    // 本地新提交 → ahead 1（可推送数）。
    fs::write(root.join("new.txt"), "新提交\n").expect("应写入文件");
    run_git(&root, &["add", "new.txt"]);
    run_git(&root, &["commit", "-q", "-m", "本地提交"]);
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let state = cx.read_entity(&git_store, |store, _| store.remote_operation_state());
    assert_eq!(state.ahead, 1);

    // push 后回到同步（徽标消失链路：ahead 变化必须触发事件）。
    cx.update_entity(&git_store, |store, cx| {
        drop(store.run_operation(GitOperationKind::Push, cx));
    });
    cx.run_until_parked();
    cx.run_until_parked(); // 等 push 完成后触发的重新扫描落地。
    let state = cx.read_entity(&git_store, |store, _| store.remote_operation_state());
    assert_eq!(
        state,
        RemoteOperationState {
            has_remote: true,
            ahead: 0,
            behind: 0,
            ..Default::default()
        },
        "push 后 ahead 应归零"
    );
}

#[gpui::test]
fn remote_operation_state_defaults_without_remote(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let state = cx.read_entity(&git_store, |store, _| store.remote_operation_state());
    assert_eq!(state, RemoteOperationState::default());
}

#[gpui::test]
fn failed_stage_reports_one_path_operation_error(cx: &mut TestAppContext) {
    use std::{cell::RefCell, rc::Rc};
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "修改\n").unwrap();
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let errors = Rc::new(RefCell::new(Vec::new()));
    let observed = errors.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&store, move |_, event, _| {
            if let GitStoreEvent::PathOperationFailed(error) = event {
                observed.borrow_mut().push(error.clone());
            }
        })
    });
    fs::write(root.join(".git/index.lock"), "").unwrap();
    store.update(cx, |store, cx| {
        store.stage_paths(vec![absolute(root.join("tracked.txt"))], cx)
    });
    cx.run_until_parked();
    assert_eq!(errors.borrow().len(), 1);
    assert!(errors.borrow()[0].starts_with("暂存更改失败："));
    fs::remove_file(root.join(".git/index.lock")).unwrap();
}

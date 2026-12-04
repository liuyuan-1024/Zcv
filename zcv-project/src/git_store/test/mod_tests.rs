#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::time::{Duration, Instant};
use std::{fs, slice};
use zcv_language::{FileDiskState, FileHandle};

use gpui::{AppContext, TestAppContext};
use zcv_buffer_diff::BufferDiffInput;
use zcv_git::{FileStatus, RealGitRepository, StatusCode};
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::test_support::{rev_parse, run_git, test_git_repo};

/// 测试用语言注册表；GitStore 的修订文档按它解析语言。
fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

fn absolute(path: PathBuf) -> AbsolutePathBuf {
    AbsolutePathBuf::canonicalize(&path)
        .or_else(|_| AbsolutePathBuf::new(path))
        .expect("测试路径必须是绝对路径")
}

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

impl GitStore {
    fn status_for_directory(&self, path: &Path) -> Option<FileStatus> {
        self.status_index
            .status_for_directory(&normalize_for_comparison(path).expect("测试路径必须可归一化"))
    }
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
fn diff_stat_for_repository_merges_staged_and_unstaged(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    // 先做一次未暂存修改（1 增 1 删：改写第二行内容）。
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n").expect("应写入文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let total = cx.read_entity(&git_store, |store, _| {
        store.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert_eq!((total.added, total.deleted), (1, 1), "未暂存 1 增 1 删");

    // 暂存后再次修改：staged 与 unstaged 各计一份，合并计数。
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n第三行\n").expect("应写入文件");
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let total = cx.read_entity(&git_store, |store, _| {
        store.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert_eq!((total.added, total.deleted), (2, 1), "暂存与未暂存合并计数");

    let branch = cx.read_entity(&git_store, |store, _| {
        store.current_branch().map(str::to_string)
    });
    assert_eq!(branch.as_deref(), Some("master"));
}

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
fn load_revision_text_returns_head_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 修改工作区文件，HEAD 内容应仍是初始版本。
    fs::write(root.join("tracked.txt"), "已修改\n").expect("应修改文件");
    let path = root.join("tracked.txt");
    // 前台任务由测试调度器驱动（block 只跑后台任务，无法推进）。
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Head, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    // 加载结果已由 GitStore 自行回填缓存。
    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Head, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("第一行\n第二行\n"));
}

#[gpui::test]
fn load_revision_text_returns_index_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let unchanged_path = root.join("unchanged.txt");
    fs::write(&unchanged_path, "未变更内容\n").expect("应写入未变更文件");
    run_git(&root, &["add", "unchanged.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add unchanged"]);
    fs::write(root.join("tracked.txt"), "已暂存内容\n").expect("应写入暂存版本");
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "工作区内容\n").expect("应写入工作区版本");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let path = root.join("tracked.txt");
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &unchanged_path, cx)
    })
    .detach();
    cx.run_until_parked();

    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("已暂存内容\n"));

    // 状态类型与增删行统计保持不变时，index 内容变化仍必须被就地重读。
    fs::write(&path, "第二版暂存\n").expect("应更新暂存版本");
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&path, "第二版工作区\n").expect("应更新工作区版本");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &path,
            cx
        ))
        .as_deref(),
        Some("第二版暂存\n"),
        "即使状态枚举与行数未变，刷新路径也必须就地重读 index 文本"
    );
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &unchanged_path,
            cx
        ))
        .as_deref(),
        Some("未变更内容\n"),
        "单路径刷新不应使其他文件的 index 文本失效"
    );

    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let text = cx.read_entity(&git_store, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    assert_eq!(text.as_deref(), Some("第二版暂存\n"));
}

#[gpui::test]
fn status_for_directory_aggregates_children(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("应创建文件");
    run_git(&root, &["add", "src/main.rs"]);
    run_git(&root, &["commit", "-q", "-m", "add src"]);
    fs::create_dir_all(root.join("docs")).expect("应创建目录");
    fs::create_dir_all(root.join("empty")).expect("应创建目录");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 空目录：无子项 → None。
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .status_for_directory(&root.join("empty")))
            .is_none()
    );

    // src 下出现已修改文件 → 目录聚合为 Modified。
    fs::write(root.join("src/main.rs"), "fn main() { println!(); }\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("src/main.rs")], cx)
    });
    cx.run_until_parked();
    let src = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("src"))
    });
    assert!(src.is_some_and(|status| status.is_modified()));

    // docs 下只有未跟踪文件 → 目录聚合为 Untracked（优先级低于 modified）。
    fs::write(root.join("docs/note.md"), "note\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("docs/note.md")], cx)
    });
    cx.run_until_parked();
    let docs = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("docs"))
    });
    assert!(docs.is_some_and(|status| matches!(status, FileStatus::Untracked)));
    // 同一目录下 modified 与 untracked 并存：modified 优先（优先级更高）。
    fs::write(root.join("src/scratch.rs"), "x\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("src/scratch.rs")], cx)
    });
    cx.run_until_parked();
    let src = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("src"))
    });
    assert!(
        src.is_some_and(|status| status.is_modified()),
        "modified 应优先于 untracked"
    );
}

#[gpui::test]
fn revision_refresh_covers_git_metadata_and_same_status_rescan(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, "第一行\n暂存甲\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let initial_status = store.read_with(cx, |store, _| store.status_for_path(&path).cloned());
    let document = store.read_with(cx, |store, _| {
        store.revision_document(GitRevision::Index, &path).unwrap()
    });

    for (text, metadata_event) in [("第一行\n暂存乙\n", true), ("第一行\n暂存丙\n", false)]
    {
        fs::write(&path, text).unwrap();
        run_git(&root, &["add", "tracked.txt"]);
        store.update(cx, |store, cx| {
            if metadata_event {
                store.refresh_statuses_for_paths(&[root.join(".git/index")], cx);
            } else {
                store.schedule_scan(cx);
            }
        });
        cx.run_until_parked();
        store.read_with(cx, |store, cx| {
            assert_eq!(
                store.status_for_path(&path),
                initial_status.as_ref(),
                "用例必须保持状态和行数不变"
            );
            assert_eq!(
                store
                    .revision_text(GitRevision::Index, &path, cx)
                    .as_deref(),
                Some(text),
                "修订刷新不能依赖状态枚举或行数变化"
            );
            assert_eq!(
                store
                    .revision_document(GitRevision::Index, &path)
                    .unwrap()
                    .entity_id(),
                document.entity_id()
            );
        });
    }
}

#[gpui::test]
fn refreshing_one_revision_path_does_not_discard_another_initial_load(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let other = root.join("other.txt");
    fs::write(&other, "另一文件\n").unwrap();
    run_git(&root, &["add", "other.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &other, cx)
        })
        .detach();
    store.update(cx, |store, cx| {
        store.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx);
    });
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert!(
            store.revision_document_loaded(GitRevision::Index, &other),
            "无关文件刷新不能让首次加载永久丢失"
        );
        assert_eq!(
            store
                .revision_text(GitRevision::Index, &other, cx)
                .as_deref(),
            Some("另一文件\n")
        );
    });
}

#[gpui::test]
fn superseded_initial_revision_load_waits_for_the_current_read(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let load = store.update(cx, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    });
    fs::write(&path, "最新暂存\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_revision_documents(GitRevision::Index, &[absolute(path)], cx)
    });
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = completed.clone();
    cx.spawn(async move |cx| {
        let document = load
            .await
            .expect("修订读取应成功")
            .expect("首次加载被刷新取代时仍须等待当前文档就绪");
        cx.update(|cx| {
            assert_eq!(
                snapshot_text(&document.read(cx).text_snapshot()),
                "最新暂存\n"
            )
        });
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
    })
    .detach();
    cx.run_until_parked();
    assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
}

#[gpui::test]
fn failed_revision_read_preserves_cached_text_and_does_not_cache_missing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let original = store.read_with(cx, |store, cx| {
        store.revision_text(GitRevision::Index, &path, cx)
    });
    fs::rename(root.join(".git"), root.join("unavailable-git")).unwrap();
    for revision in [GitRevision::Index, GitRevision::Head] {
        let load = store.update(cx, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        });
        cx.spawn(async move |_| {
            assert!(load.await.is_err(), "Git 读取错误必须与修订缺失明确区分");
        })
        .detach();
    }
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert_eq!(
            store.revision_text(GitRevision::Index, &path, cx),
            original,
            "读取失败保留上一批已确认文本"
        );
        assert!(
            !store.revision_document_loaded(GitRevision::Head, &path),
            "首次读取失败不能永久缓存为修订缺失"
        );
    });
    fs::rename(root.join("unavailable-git"), root.join(".git")).unwrap();
    for revision in [GitRevision::Index, GitRevision::Head] {
        store
            .update(cx, |store, cx| {
                store.load_revision_document(revision, &path, cx)
            })
            .detach();
    }
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert_eq!(
            store.revision_text(GitRevision::Head, &path, cx),
            original,
            "下一次显式读取应能恢复"
        );
    });
}

#[gpui::test]
fn revision_diff_source_survives_missing_and_present_transitions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    let source = store.update(cx, |store, cx| {
        store
            .revision_diff_document(GitRevision::Index, &path, cx)
            .unwrap()
    });
    for text in [None, Some("重新暂存\n")] {
        match text {
            None => run_git(&root, &["rm", "-q", "--cached", "tracked.txt"]),
            Some(text) => {
                fs::write(&path, text).unwrap();
                run_git(&root, &["add", "tracked.txt"]);
            }
        }
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
        });
        cx.run_until_parked();
        store.update(cx, |store, cx| {
            assert_eq!(
                store
                    .revision_text(GitRevision::Index, &path, cx)
                    .as_deref(),
                text
            );
            assert_eq!(
                store
                    .revision_diff_document(GitRevision::Index, &path, cx)
                    .unwrap()
                    .entity_id(),
                source.entity_id(),
                "缺失状态变化必须复用已被组合文档引用的源"
            );
            assert_eq!(
                snapshot_text(&source.read(cx).text_snapshot()),
                text.unwrap_or_default()
            );
        });
    }
}

#[gpui::test]
fn binary_revision_is_not_installed_as_text_and_recovers_after_restage(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let path = root.join("tracked.txt");
    fs::write(&path, b"binary\0content").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    let store = cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx));
    store.update(cx, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    store
        .update(cx, |store, cx| {
            store.load_revision_document(GitRevision::Index, &path, cx)
        })
        .detach();
    cx.run_until_parked();
    store.update(cx, |store, cx| {
        assert!(store.revision_document_loaded(GitRevision::Index, &path));
        assert_eq!(
            store.revision_unsupported_reason(GitRevision::Index, &path),
            Some(UnsupportedTextReason::Binary)
        );
        assert!(store.revision_text(GitRevision::Index, &path, cx).is_none());
        assert!(
            store
                .revision_diff_document(GitRevision::Index, &path, cx)
                .is_none()
        );
    });

    fs::write(&path, "文本修订\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    store.read_with(cx, |store, cx| {
        assert!(
            store
                .revision_unsupported_reason(GitRevision::Index, &path)
                .is_none()
        );
        assert_eq!(
            store
                .revision_text(GitRevision::Index, &path, cx)
                .as_deref(),
            Some("文本修订\n")
        );
    });
}

#[gpui::test]
fn status_for_directory_returns_ignored_for_ignored_directory(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("node_modules/pkg")).expect("应创建目录");
    fs::write(root.join("node_modules/pkg/index.js"), "x\n").expect("应创建文件");
    fs::write(root.join(".gitignore"), "node_modules/\n").expect("应写入 .gitignore");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("node_modules"))
    });
    assert!(status.is_some_and(|status| status.is_ignored()));
}

#[gpui::test]
fn ignored_children_do_not_taint_directory_status(cx: &mut TestAppContext) {
    // 回归：目录内的忽略文件（如 .DS_Store）不应让目录本身淡显。
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), ".DS_Store\n").expect("应写入 .gitignore");
    fs::create_dir_all(root.join("assets")).expect("应创建目录");
    fs::write(root.join("assets/.DS_Store"), "x").expect("应创建忽略文件");
    fs::write(root.join("assets/logo.png"), "x").expect("应创建文件");
    run_git(&root, &["add", "assets/logo.png"]);
    run_git(&root, &["commit", "-q", "-m", "add assets"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 目录自身未被忽略（无 `!! assets/` 条目），子项只有 Ignored → None。
    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("assets"))
    });
    assert!(
        status.is_none(),
        "仅有忽略子项的目录不应淡显，实际 {status:?}"
    );

    // 子项出现修改后，忽略文件不参与聚合，目录仍显示修改状态。
    fs::write(root.join("assets/logo.png"), "x\nx\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("assets/logo.png")], cx)
    });
    cx.run_until_parked();
    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("assets"))
    });
    assert!(status.is_some_and(|status| status.is_modified()));
}

#[gpui::test]
fn ignored_directory_status_propagates_to_descendants(cx: &mut TestAppContext) {
    // `--ignored=matching` 对整棵被忽略子树只报告目录级条目（如 `!! tmp/`），子树内的文件与目录无条目；
    // 查询时应沿祖先链继承忽略状态。
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "tmp/\n").expect("应写入 .gitignore");
    fs::create_dir_all(root.join("tmp")).expect("应创建 tmp 目录");
    let file = root.join("tmp/x.txt");
    fs::write(&file, "x\n").expect("应创建被忽略文件");
    let empty_dir = root.join("tmp/empty");
    fs::create_dir_all(&empty_dir).expect("应创建被忽略目录");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 目录级忽略条目本身。
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_directory(&root.join("tmp"))
        })
        .is_some_and(|status| status.is_ignored())
    );
    // 子树内文件与空目录继承忽略状态。
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_path(&file).map(|entry| entry.status)
        })
        .is_some_and(|status| status.is_ignored())
    );
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_directory(&empty_dir)
        })
        .is_some_and(|status| status.is_ignored())
    );
    // 非忽略路径不受影响（普通未跟踪文件仍为 Untracked）。
    fs::write(root.join("scratch.txt"), "x\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("scratch.txt")], cx)
    });
    cx.run_until_parked();
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store
                .status_for_path(&root.join("scratch.txt"))
                .map(|entry| entry.status)
        })
        .is_some_and(|status| matches!(status, FileStatus::Untracked))
    );
}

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

/// 同一 (working, base, index) 的 diff 实体在 GitStore 中按路径共享，缓存失效后才重建。
#[gpui::test]
fn file_diff_is_shared_by_working_base_and_index(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    for revision in [GitRevision::Head, GitRevision::Index] {
        cx.update_entity(&git_store, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        })
        .detach();
    }
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let spec = |store: &GitStore, cx: &gpui::App| BufferDiffInput {
        working: working.clone(),
        path: native_path.clone(),
        base_text: store
            .revision_text(GitRevision::Head, &path, cx)
            .map(Arc::from),
        index_text: store
            .revision_text(GitRevision::Index, &path, cx)
            .map(Arc::from),
        language_registry: store.language_registry(),
        key: 0,
        operations: None,
    };
    let first = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    let second = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    assert_eq!(
        first.entity_id(),
        second.entity_id(),
        "同一 (working, base, index) 应复用同一 diff 实体"
    );

    // index 文本变化：必须在同一实体上增量安装，而不是丢弃缓存另建实体。
    run_git(&root, &["add", "tracked.txt"]);
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&native_path), cx)
    });
    cx.run_until_parked();
    let third = git_store.update(cx, |store, cx| {
        let input = spec(store, cx);
        store.file_diff(&input, GitRevision::Head, cx)
    });
    assert_eq!(
        first.entity_id(),
        third.entity_id(),
        "修订文本变化必须复用同一 diff 实体"
    );
    assert_eq!(
        first.read_with(cx, |diff, cx| {
            diff.index_source()
                .map(|source| snapshot_text(&source.read(cx).text_snapshot()))
        }),
        Some("第一行\n已修改\n".to_owned()),
        "index 参照文本必须就地在原实体上推进"
    );
}

/// 变更块操作：界面线程从 diff 快照生成确定编辑并立即写入 optimistic pending，后台只应用该编辑写入 index。
#[gpui::test]
fn diff_operations_stage_hunk_suppresses_source_and_marks_uncommitted_diff_pending(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");
    // 无关文件用于验证：暂存一个路径不得让其他路径的 index 文本整体失效。
    fs::write(root.join("other.txt"), "无关文件\n").expect("应写入无关文件");
    run_git(&root, &["add", "other.txt"]);
    run_git(&root, &["commit", "-q", "-m", "add other"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    let other_path =
        normalize_for_comparison(&root.join("other.txt")).expect("测试路径必须可归一化");
    for revision in [GitRevision::Head, GitRevision::Index] {
        cx.update_entity(&git_store, |store, cx| {
            store.load_revision_document(revision, &path, cx)
        })
        .detach();
    }
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &other_path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let uncommitted = git_store.update(cx, |store, cx| {
        store.open_uncommitted_diff(working.clone(), cx)
    });
    cx.run_until_parked();
    let uncommitted_diff = uncommitted.now_or_never().unwrap().unwrap().unwrap();
    let diff = git_store.update(cx, |store, cx| {
        let language_registry = store.language_registry();
        store.file_diff(
            &BufferDiffInput {
                working: working.clone(),
                path: native_path.clone(),
                base_text: store
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                index_text: store
                    .revision_text(GitRevision::Index, &path, cx)
                    .map(Arc::from),
                language_registry,
                key: 1,
                operations: Some(store.diff_operations(GitRevision::Index)),
            },
            GitRevision::Index,
            cx,
        )
    });
    cx.run_until_parked();

    let range = diff.read_with(cx, |diff, _| {
        let hunk = diff.snapshot().hunks().next().expect("必须有一个 hunk");
        assert_eq!(diff.snapshot().hunk_count(), 1);
        hunk.buffer_range.clone()
    });

    // 操作所在的未暂存 diff 立即隐藏该 hunk；完整 HEAD→working diff 显示暂存中状态。
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![range], cx);
    });
    diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        let hunks = diff.snapshot().visible_hunks(&working);
        assert!(hunks.is_empty(), "暂存期间操作视图必须立即隐藏 hunk");
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        let hunks = diff.snapshot().visible_hunks(&working);
        assert_eq!(hunks.len(), 1, "完整差异应继续显示工作区 hunk");
        assert_eq!(
            hunks[0].staging,
            zcv_buffer_diff::DiffHunkStaging::StagingPending
        );
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
    });
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| {
            store.revision_text(GitRevision::Index, &path, cx)
        })
        .as_deref(),
        Some("第一行\n第二行\n"),
        "暂存结果只在权威扫描确认后前进，不提前改写 index 文本"
    );

    cx.run_until_parked();
    // 权威扫描就地重读 index 文本；写入结果不提前，也不靠丢弃文档来触发重载。
    diff.read_with(cx, |diff, _| {
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert!(diff.snapshot().hunks().next().is_none());
    });
    uncommitted_diff.read_with(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert_eq!(
            diff.snapshot().visible_hunks(&working)[0].staging,
            zcv_buffer_diff::DiffHunkStaging::Staged
        );
    });
    assert_eq!(
        cx.read_entity(&git_store, |store, cx| store.revision_text(
            GitRevision::Index,
            &path,
            cx
        ))
        .as_deref(),
        Some("第一行\n已修改\n"),
        "权威扫描必须就地刷新 index 文本"
    );
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":tracked.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "第一行\n已修改\n",
        "后台必须应用确定的编辑结果"
    );
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .revision_document_loaded(GitRevision::Index, &other_path)),
        "未变化路径的 index 文本不得因另一路径暂存而被整体失效"
    );
}

/// 工作区版本在 diff 快照之后前进时，操作锚点必须在当前快照上重新解析，
/// 而不是因版本不相等丢弃并提示用户刷新。
#[gpui::test]
fn staging_resolves_hunk_anchors_on_the_current_working_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n已修改\n").expect("应修改工作区文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("tracked.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text("第一行\n已修改\n".to_owned(), BufferConfig::default())
            .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let operations = git_store.read_with(cx, |store, _| store.diff_operations(GitRevision::Index));
    let diff = cx.update(|cx| {
        cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working.clone(),
                    path: native_path.clone(),
                    base_text: Some(Arc::from("第一行\n第二行\n")),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                    operations: Some(operations),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    let range = diff.read_with(cx, |diff, _| {
        let hunk = diff.snapshot().hunks().next().expect("必须有一个 hunk");
        assert_eq!(diff.snapshot().hunk_count(), 1);
        hunk.buffer_range.clone()
    });

    // 快照之后工作区版本前进：hunk 之后追加一行。
    working.update(cx, |working, cx| {
        working
            .replace_text("第一行\n已修改\n新增行\n".to_owned(), cx)
            .expect("应推进工作区文本版本");
    });
    let working_version = working.read_with(cx, |working, _| working.text_snapshot().version());
    assert_ne!(
        range.start.version(),
        working_version,
        "测试前提：操作锚点版本已落后于工作区"
    );
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![range], cx);
    });
    diff.read_with(cx, |diff, _| {
        assert_eq!(
            diff.snapshot().pending_hunks().len(),
            1,
            "锚点落后必须在当前快照重新解析，不得丢弃操作"
        );
    });
    cx.run_until_parked();
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":tracked.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "第一行\n已修改\n",
        "落后锚点必须按当前快照生成编辑"
    );
}

/// 同文件连续暂存两个 hunk：不等待后台写入完成，编辑必须合并进同一乐观批次，
/// 而不是被在途互斥拒绝。
#[gpui::test]
fn staging_two_hunks_without_waiting_merges_pending_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("two.txt"), "a0\na1\na2\na3\na4\na5\n").expect("应写入初始文件");
    run_git(&root, &["add", "two.txt"]);
    run_git(&root, &["commit", "-q", "-m", "two"]);
    fs::write(root.join("two.txt"), "A0\na1\na2\na3\nA4\na5\n").expect("应修改两处");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let path = normalize_for_comparison(&root.join("two.txt")).expect("测试路径必须可归一化");
    let native_path = path.clone().into_path_buf();
    cx.update_entity(&git_store, |store, cx| {
        store.load_revision_document(GitRevision::Index, &path, cx)
    })
    .detach();
    cx.run_until_parked();
    let working = cx.update(|cx| {
        let buffer = Buffer::from_text(
            "A0\na1\na2\na3\nA4\na5\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer");
        cx.new(|cx| {
            LanguageBuffer::new(
                buffer,
                Some(FileHandle::new(
                    native_path.clone(),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    });
    let operations = git_store.read_with(cx, |store, _| store.diff_operations(GitRevision::Index));
    let diff = cx.update(|cx| {
        cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working.clone(),
                    path: native_path.clone(),
                    base_text: Some(Arc::from("a0\na1\na2\na3\na4\na5\n")),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                    operations: Some(operations),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    let ranges = diff.read_with(cx, |diff, _| {
        let hunks = diff.snapshot().hunks().cloned().collect::<Vec<_>>();
        assert_eq!(hunks.len(), 2, "应有两个 hunk");
        hunks
            .iter()
            .map(|hunk| hunk.buffer_range.clone())
            .collect::<Vec<_>>()
    });

    // 两笔连续发起，不等待第一笔后台写入。
    cx.update(|cx| {
        let operations = diff.read(cx).operations().expect("应有操作实现");
        operations.stage(diff.clone(), vec![ranges[0].clone()], cx);
        operations.stage(diff.clone(), vec![ranges[1].clone()], cx);
    });
    diff.read_with(cx, |diff, _| {
        assert_eq!(
            diff.snapshot().pending_hunks().len(),
            2,
            "同文件两笔操作都必须写入 pending，不因在途而被拒绝"
        );
    });
    cx.run_until_parked();
    let repository = RealGitRepository::open(&root.join(".git")).expect("应打开工作仓库");
    let index = repository
        .load_revisions(&[":two.txt"])
        .expect("应读取 index")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index).expect("index 应为 UTF-8"),
        "A0\na1\na2\na3\nA4\na5\n",
        "两笔编辑必须合并落盘"
    );
}

#[gpui::test]
fn status_entries_are_scoped_to_their_owning_repository(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("应创建嵌套仓库目录");
    run_git(&nested, &["init", "-q", "-b", "feature"]);
    fs::write(nested.join("new.txt"), "嵌套未跟踪\n").expect("应写入嵌套未跟踪文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let outer = absolute(root.clone());
    let outer_paths = cx.read_entity(&git_store, |store, _| {
        store
            .statuses_for_repository(outer.as_path())
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        outer_paths
            .iter()
            .all(|path| !path.as_path().starts_with("nested")),
        "外层仓库不能包含嵌套仓库的状态：{outer_paths:?}"
    );

    let nested_workdir = absolute(nested.clone());
    let nested_paths = cx.read_entity(&git_store, |store, _| {
        store
            .statuses_for_repository(nested_workdir.as_path())
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        nested_paths
            .iter()
            .any(|path| path.as_path() == Path::new("new.txt")),
        "嵌套仓库应包含自己的未跟踪文件：{nested_paths:?}"
    );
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

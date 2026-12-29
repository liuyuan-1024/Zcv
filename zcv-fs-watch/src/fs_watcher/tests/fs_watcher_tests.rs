use super::*;
use std::{fs, thread};

/// 将简写路径锚定到当前目录，避免把 Unix 根路径误当作 Windows 上的绝对路径。
fn test_absolute_path(path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        let relative = path
            .to_string_lossy()
            .trim_start_matches(&['/', '\\'][..])
            .to_owned();
        std::env::current_dir()
            .expect("测试应能取得当前目录")
            .join(relative)
    }
}

fn event(path: &str, kind: PathEventKind) -> PathEvent {
    PathEvent {
        path: absolute_event_path(test_absolute_path(path)),
        kind: Some(kind),
    }
}

fn rescan(path: &str) -> PathEvent {
    event(path, PathEventKind::Rescan)
}

fn changed(path: &str) -> PathEvent {
    event(path, PathEventKind::Changed)
}

fn os_watch_users(path: &Path) -> Option<usize> {
    let canonical = canonical_watch_path(path);
    let case_sensitive = platform::path_case_sensitive(&canonical).unwrap();
    let owner_key = WatchKey::for_path(&canonical, !case_sensitive);
    global_watcher()
        .state
        .lock()
        .unwrap()
        .path_registrations
        .0
        .get(&owner_key)
        .map(|registration| registration.os_watch_users)
}

fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(temp.path())
        .unwrap()
        .into_path_buf();
    (temp, root)
}

fn block_on_with_timeout<T>(
    future: impl std::future::Future<Output = Option<T>>,
    timeout: Duration,
) -> Option<T> {
    futures::executor::block_on(async {
        let future = std::pin::pin!(future);
        let timer = std::pin::pin!(sleep_async(timeout));
        match futures::future::select(future, timer).await {
            futures::future::Either::Left((value, _)) => value,
            futures::future::Either::Right(((), _)) => None,
        }
    })
}

#[test]
fn watch_key_and_path_matching() {
    let mixed = Path::new("/Repo/Proj");
    let lower = Path::new("/repo/proj");

    assert_eq!(WatchKey::folded(mixed), WatchKey::folded(lower));
    assert_ne!(WatchKey::exact(mixed), WatchKey::exact(lower));
    assert_ne!(WatchKey::exact(mixed), WatchKey::folded(mixed));
    assert_ne!(
        WatchKey::folded(lower),
        WatchKey::folded(Path::new("/repo/project"))
    );
    assert_ne!(
        WatchKey::folded(lower),
        WatchKey::folded(Path::new("/repo/proj-child"))
    );
    assert!(PathEvent::new(PathBuf::from("relative/file.txt"), None).is_err());

    let event_path = Path::new("/repo/proj/src/Main.rs");
    assert_eq!(
        path_relative_to_root(event_path, mixed, true),
        Some(PathBuf::from("/Repo/Proj/src/Main.rs"))
    );
    assert_eq!(path_relative_to_root(event_path, mixed, false), None);
}

#[test]
fn rescan_event_keeps_affected_subtree_and_pathless_rescans_cover_root() {
    let root = test_absolute_path("/watch-root");
    let (signal_tx, _) = async_channel::unbounded();
    let pending = Arc::new(Mutex::new(Vec::new()));

    let scoped = notify::Event::new(EventKind::Other)
        .add_path(root.join("nested"))
        .set_flag(notify::event::Flag::Rescan);
    push_notify_event(&signal_tx, &pending, &root, false, &scoped);
    assert_eq!(
        std::mem::take(&mut *pending.lock().unwrap()),
        vec![rescan("/watch-root/nested")]
    );

    let pathless = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
    push_notify_event(&signal_tx, &pending, &root, false, &pathless);
    assert_eq!(
        std::mem::take(&mut *pending.lock().unwrap()),
        vec![rescan("/watch-root")]
    );
}

#[test]
fn coalesce_pending_rescans_cases() {
    let cases = [
        // 子路径 Rescan 被 pending 中的祖先覆盖
        (
            vec![rescan("/root")],
            vec![rescan("/root/child"), rescan("/root/child/grandchild")],
            vec![rescan("/root")],
            vec![],
        ),
        // 新祖先 Rescan 替换 pending 中的子 Rescan
        (
            vec![changed("/other"), rescan("/root/child")],
            vec![rescan("/root")],
            vec![changed("/other")],
            vec![rescan("/root")],
        ),
        // 同一 batch 内祖先覆盖子路径
        (
            vec![],
            vec![rescan("/root/child"), rescan("/root")],
            vec![],
            vec![rescan("/root")],
        ),
        // 不相交 Rescan 各自保留
        (
            vec![rescan("/root-a")],
            vec![rescan("/root-b")],
            vec![rescan("/root-a")],
            vec![rescan("/root-b")],
        ),
    ];
    for (mut pending, mut events, expected_pending, expected_events) in cases {
        coalesce_pending_rescans(&mut pending, &mut events);
        assert_eq!(pending, expected_pending);
        assert_eq!(events, expected_events);
    }
}

#[test]
fn extend_sorted_dedups_and_preserves_structural_and_rescan_hints() {
    let mut dst = vec![changed("/a"), changed("/c")];
    extend_sorted(&mut dst, vec![changed("/b"), changed("/c")]);
    assert_eq!(dst, vec![changed("/a"), changed("/b"), changed("/c")]);

    extend_sorted(&mut dst, vec![changed("/b")]);
    assert_eq!(dst, vec![changed("/a"), changed("/b"), changed("/c")]);

    let created = event("/root/batch.txt", PathEventKind::Created);
    let mut same_batch = Vec::new();
    extend_sorted(
        &mut same_batch,
        vec![created.clone(), changed("/root/batch.txt")],
    );
    assert_eq!(same_batch, vec![created]);

    let mut pending = vec![event("/root/new.txt", PathEventKind::Created)];
    extend_sorted(&mut pending, vec![changed("/root/new.txt")]);
    assert_eq!(pending[0].kind, Some(PathEventKind::Created));

    extend_sorted(&mut pending, vec![rescan("/root/new.txt")]);
    extend_sorted(&mut pending, vec![changed("/root/new.txt")]);
    assert_eq!(pending[0].kind, Some(PathEventKind::Rescan));

    let mut replaced = vec![event("/root/replaced.txt", PathEventKind::Removed)];
    extend_sorted(
        &mut replaced,
        vec![event("/root/replaced.txt", PathEventKind::Created)],
    );
    assert_eq!(replaced[0].kind, Some(PathEventKind::Rescan));
}

#[test]
fn path_case_sensitivity_matches_existing_directory() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("ZcvCaseProbe");
    fs::create_dir(&first).unwrap();
    let second = temp.path().join("zcvcaseprobe");
    let expected = match fs::create_dir(&second) {
        Ok(()) => {
            fs::remove_dir(&second).unwrap();
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => panic!("创建大小写探测目录失败：{error}"),
    };
    fs::remove_dir(&first).unwrap();

    assert_eq!(
        platform::path_case_sensitive(temp.path()).unwrap(),
        expected
    );
}

#[test]
fn fs_watcher_lifecycle_pending_path_and_canonical_registration() {
    let temp = tempfile::tempdir().unwrap();
    let watcher = FsWatcher::new();

    // 存在的目录应以规范化路径注册
    watcher.add(temp.path()).unwrap();
    let canonical = canonical_watch_path(temp.path());
    {
        let registrations = watcher.registrations.lock().unwrap();
        let has = |path: &Path| {
            registrations.contains_key(&WatchKey::exact(path))
                || registrations.contains_key(&WatchKey::folded(path))
        };
        assert!(has(&canonical));
        if canonical != temp.path() {
            assert!(!has(temp.path()), "非规范路径不应成为注册键");
        }
    }
    watcher.remove(temp.path()).unwrap();

    // 不存在的路径进入 pending 轮询并可立即取消
    let nonexistent = temp.path().join("nonexistent");
    watcher.add(&nonexistent).unwrap();
    watcher.remove(&nonexistent).unwrap();

    // 释放 watcher 后关闭事件流
    let mut events = watcher.watch(Duration::ZERO);
    drop(watcher);
    assert!(futures::executor::block_on(events.next()).is_none());
}

#[test]
fn parent_os_watch_survives_until_last_child_registration_leaves() {
    let temp = tempfile::tempdir().unwrap();
    let child = temp.path().join("child");
    fs::create_dir(&child).unwrap();

    // 同一 watcher 内移除父目录，子路径仍保留父目录的 OS 监听
    let watcher = FsWatcher::new();
    watcher.add(temp.path()).unwrap();
    watcher.add(&child).unwrap();
    assert_eq!(watcher.registrations.lock().unwrap().len(), 2);
    watcher.remove(temp.path()).unwrap();
    assert_eq!(watcher.registrations.lock().unwrap().len(), 1);
    assert_eq!(
        os_watch_users(temp.path()),
        Some(1),
        "子路径的逻辑注册必须保留父目录的 OS 监听"
    );
    drop(watcher);

    // 跨 watcher 交叠订阅，直到最后一个子订阅释放才撤销 OS 监听
    let parent_watcher = FsWatcher::new();
    let child_watcher = FsWatcher::new();
    parent_watcher.add(temp.path()).unwrap();
    child_watcher.add(&child).unwrap();
    assert_eq!(os_watch_users(temp.path()), Some(2));

    drop(parent_watcher);
    assert_eq!(
        os_watch_users(temp.path()),
        Some(1),
        "子项目仍借用父目录的 OS 监听"
    );

    drop(child_watcher);
    assert_eq!(
        os_watch_users(temp.path()),
        None,
        "最后一个订阅释放后撤销 OS 监听"
    );
}

#[test]
fn concurrent_add_of_same_path_keeps_one_registration() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let watcher = Arc::new(FsWatcher::new());
    let start = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (watcher, root, start) = (watcher.clone(), root.clone(), start.clone());
            thread::spawn(move || {
                start.wait();
                watcher.add(&root).unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }

    assert_eq!(watcher.registrations.lock().unwrap().len(), 1);
    let registered_path = canonical_watch_path(&root);
    let registrations = global_watcher().state.lock().unwrap();
    assert_eq!(
        registrations
            .watchers
            .values()
            .filter(|registration| {
                registration.key == WatchKey::exact(&registered_path)
                    || registration.key == WatchKey::folded(&registered_path)
            })
            .count(),
        1
    );
}

#[test]
fn watch_stream_delivery_and_latency_coalescing() {
    let cases = [
        (
            Duration::ZERO,
            vec![vec![changed("/root/settings.json")]],
            vec![changed("/root/settings.json")],
        ),
        (
            Duration::from_millis(10),
            vec![vec![changed("/root/a.json")], vec![changed("/root/b.json")]],
            vec![changed("/root/a.json"), changed("/root/b.json")],
        ),
    ];
    for (latency, batches, expected) in cases {
        let watcher = FsWatcher::new();
        let mut events = watcher.watch(latency);
        for batch in batches {
            enqueue_path_events(&watcher.signal_tx, &watcher.pending_path_events, batch);
        }
        assert_eq!(futures::executor::block_on(events.next()), Some(expected));
    }
}

// 真实 OS 事件依赖宿主权限与调度；单独运行以验证交叠项目的监听生命周期。
#[test]
#[ignore]
fn child_watcher_receives_changes_after_parent_watcher_closes() {
    let (_temp, root) = canonical_tempdir();
    let child = root.join("child");
    fs::create_dir(&child).unwrap();
    let parent_watcher = FsWatcher::new();
    let child_watcher = FsWatcher::new();
    let mut events = child_watcher.watch(Duration::ZERO);
    parent_watcher.add(&root).unwrap();
    child_watcher.add(&child).unwrap();
    drop(parent_watcher);
    thread::sleep(Duration::from_millis(500));

    let file = child.join("changed.txt");
    fs::write(&file, "外部写入").unwrap();
    let batch = block_on_with_timeout(events.next(), Duration::from_secs(5))
        .expect("父项目关闭后子项目仍应收到系统事件");
    assert!(batch.iter().any(|event| event.path.as_path() == file));
}

// 真实 OS 事件受宿主调度影响；单独运行以核对原生后端到 PathEvent 流的链路。
#[test]
#[ignore]
fn real_file_change_reaches_registered_watcher() {
    let (_temp, root) = canonical_tempdir();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    let watcher = FsWatcher::new();
    let mut events = watcher.watch(Duration::ZERO);
    watcher.add(&root).unwrap();
    thread::sleep(Duration::from_millis(500));

    let file = nested.join("changed.txt");
    fs::write(&file, "外部写入").unwrap();
    let batch = block_on_with_timeout(events.next(), Duration::from_secs(5))
        .expect("文件变化应触发系统事件");
    assert!(batch.iter().any(|event| event.path.starts_with(&nested)));
}

// 需要等待路径探测周期和真实系统事件，单独验证从待注册到原生监听的交接。
#[test]
#[ignore]
fn pending_directory_receives_native_changes_after_creation() {
    let (_temp, root) = canonical_tempdir();
    let root = root.join("pending");
    let watcher = FsWatcher::new();
    let mut events = watcher.watch(Duration::ZERO);
    watcher.add(&root).unwrap();
    fs::create_dir(&root).unwrap();

    block_on_with_timeout(
        async {
            let batch = events.next().await.expect("路径出现后应通知重新扫描");
            assert!(batch.iter().any(|event| {
                event.path.as_path() == root && event.kind == Some(PathEventKind::Rescan)
            }));
            let file = root.join("changed.txt");
            fs::write(&file, "外部写入").unwrap();
            while let Some(batch) = events.next().await {
                if batch.iter().any(|event| event.path.as_path() == file) {
                    return Some(());
                }
            }
            panic!("收到新文件事件前监听流已结束");
        },
        Duration::from_secs(8),
    )
    .expect("等待路径出现或后续原生文件事件超时");
}

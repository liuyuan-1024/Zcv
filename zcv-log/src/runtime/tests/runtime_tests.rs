use super::*;
use crate::{Session, cleanup};
use log::Level;
use std::collections::BTreeMap;

fn policy() -> Policy {
    Policy {
        level: LevelFilter::Info,
        modules: BTreeMap::from([("target".into(), LevelFilter::Debug)]),
        file_bytes: 1024,
        event_bytes: 512,
        log_budget_bytes: 2048,
        log_days: 14,
        crash_budget_bytes: 4096,
        crash_days: 30,
        repeat_interval_ms: 1000,
    }
}

fn prepare(root: &Path) -> PreparedSession {
    PreparedSession::new(root, &Session::new("1", "c", "b")).unwrap()
}

fn start_runtime(policy: Policy) -> (tempfile::TempDir, Runtime) {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(prepare(temp.path()), policy).unwrap();
    (temp, runtime)
}

fn write_event(backend: &Backend, level: Level, args: fmt::Arguments<'_>) -> Result<()> {
    backend.write(
        &Record::builder()
            .level(level)
            .target("test")
            .args(args)
            .build(),
    )
}

fn read_log(runtime: &Runtime, index: u64) -> String {
    fs::read_to_string(runtime.directory().join(format!("app-{index:06}.log"))).unwrap()
}

#[test]
fn module_filter_respects_boundaries() {
    let p = policy();
    for (target, enabled) in [("target::child", true), ("targeted", false)] {
        assert_eq!(
            p.enabled(
                &Metadata::builder()
                    .level(Level::Debug)
                    .target(target)
                    .build()
            ),
            enabled
        );
    }
}

#[test]
fn bounded_utf8_events_rotate_and_truncate_cleanly() {
    let (_temp, runtime) = start_runtime(policy());
    for index in 0..30 {
        write_event(
            &runtime.backend,
            Level::Info,
            format_args!("{index} {}", "文\u{1b}\n".repeat(1000)),
        )
        .unwrap();
    }
    runtime.flush().unwrap();
    let mut size = 0;
    for entry in fs::read_dir(runtime.directory()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "log") {
            let text = fs::read_to_string(path).unwrap();
            assert!(text.contains("[已截断]"));
            assert!(!text.contains('\u{1b}'));
            assert!(text.lines().all(|line| line.len() < 512));
            size += text.len();
        }
    }
    assert!(size <= 2048);

    // 截断后不得在后续格式参数处恢复写入
    let (_temp, runtime) = start_runtime(policy());
    write_event(
        &runtime.backend,
        Level::Info,
        format_args!("{} 后续片段", "文".repeat(200)),
    )
    .unwrap();
    let text = read_log(&runtime, 0);
    assert!(text.contains("[已截断]"));
    assert!(!text.contains("后续片段"));
}

#[test]
fn concurrent_events_have_a_single_order() {
    let mut p = policy();
    p.file_bytes = 100_000;
    p.log_budget_bytes = 100_000;
    let (_temp, runtime) = start_runtime(p);
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let backend = &runtime.backend;
            scope.spawn(move || {
                for index in 0..20 {
                    write_event(backend, Level::Info, format_args!("事件 {worker}/{index}"))
                        .unwrap();
                }
            });
        }
    });
    let text = read_log(&runtime, 0);
    assert_eq!(text.lines().count(), 80);
    for (index, line) in text.lines().enumerate() {
        assert!(line.contains(&format!(" #{} ", index + 1)));
    }
}

#[test]
fn message_formatting_can_record_another_event() {
    struct NestedEvent<'a>(&'a Backend);
    impl fmt::Display for NestedEvent<'_> {
        fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            assert!(self.0.writer.try_lock().is_ok(), "格式化不能持有日志写入锁");
            write_event(self.0, Level::Info, format_args!("内部事件")).unwrap();
            output.write_str("外部事件")
        }
    }
    let (_temp, runtime) = start_runtime(policy());
    write_event(
        &runtime.backend,
        Level::Info,
        format_args!("{}", NestedEvent(&runtime.backend)),
    )
    .unwrap();
    let text = read_log(&runtime, 0);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("内部事件"));
    assert!(lines[1].contains("外部事件"));
}

#[test]
fn failed_rotation_does_not_skip_or_duplicate_segments() {
    let mut p = policy();
    p.file_bytes = 512;
    let (_temp, runtime) = start_runtime(p);
    let write = |index| {
        write_event(
            &runtime.backend,
            Level::Info,
            format_args!("{index} {}", "字".repeat(200)),
        )
    };
    write(0).unwrap();
    let blocked = runtime.directory().join("app-000001.log");
    fs::create_dir(&blocked).unwrap();
    assert!(write(1).is_err());
    fs::remove_dir(&blocked).unwrap();
    write(2).unwrap();
    assert!(blocked.is_file());
    assert!(!runtime.directory().join("app-000002.log").exists());
    assert!(read_log(&runtime, 1).contains("2 "));
}

#[test]
fn repeat_deduplication_is_scoped_per_thread() {
    let (_temp, runtime) = start_runtime(policy());
    for _ in 0..8 {
        write_event(&runtime.backend, Level::Warn, format_args!("重复异常")).unwrap();
    }
    runtime.flush().unwrap();
    let text = read_log(&runtime, 0);
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("count=7"));

    // 不同线程的相同事件必须各自保留
    let (_temp, runtime) = start_runtime(policy());
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let backend = &runtime.backend;
            scope.spawn(move || {
                write_event(backend, Level::Info, format_args!("相同异常")).unwrap();
            });
        }
    });
    runtime.flush().unwrap();
    let text = read_log(&runtime, 0);
    assert_eq!(text.lines().count(), 2);
    assert!(text.lines().all(|line| line.contains("相同异常")));
    assert!(!text.contains("重复合并"));
}

#[test]
fn io_and_rotation_failures_are_exposed_as_health_errors() {
    let (_temp, runtime) = start_runtime(policy());
    fs::create_dir(runtime.directory().join("app-000001.log")).unwrap();
    let facade = Facade(runtime.backend.clone());
    for index in 0..10 {
        facade.log(
            &Record::builder()
                .args(format_args!("{index} {}", "字".repeat(1000)))
                .level(Level::Error)
                .target("test")
                .build(),
        );
    }
    assert!(runtime.failure().unwrap().contains("日志写入失败"));

    let (temp, runtime) = start_runtime(policy());
    let file = tempfile::NamedTempFile::new_in(temp.path()).unwrap();
    runtime.backend.writer.lock().unwrap().file = fs::File::open(file.path()).unwrap();
    Facade(runtime.backend.clone()).log(
        &Record::builder()
            .args(format_args!("事件"))
            .level(Level::Error)
            .target("test")
            .build(),
    );
    assert!(runtime.failure().is_some());
}

#[test]
fn retention_protects_active_and_reclaims_inactive_sessions() {
    // 活跃会话受保护，结束后立即回收
    let (temp, runtime) = start_runtime(policy());
    let path = runtime.directory().join("app-old.log");
    fs::write(&path, vec![0; 3000]).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(path.exists());
    drop(runtime);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!path.exists());

    // 空会话在所有保护者退出后回收，且不可再加入
    let temp = tempfile::tempdir().unwrap();
    let prepared = prepare(temp.path());
    let directory = prepared.directory().to_path_buf();
    let collector = SessionLease::protect(&directory).unwrap();
    drop(prepared);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(directory.exists());
    drop(collector);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.exists());
    assert!(SessionLease::protect(&directory).is_err());

    // 已标记 retired 的会话不可再加入，清理可恢复中断
    let temp = tempfile::tempdir().unwrap();
    let prepared = prepare(temp.path());
    let directory = prepared.directory().to_path_buf();
    fs::write(directory.join("retired"), "").unwrap();
    drop(prepared);
    assert!(SessionLease::protect(&directory).is_err());
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.exists());

    // 未发布会话创建中不被回收；非目录根路径显式失败
    let temp = tempfile::tempdir().unwrap();
    let preparing = temp.path().join("preparing");
    fs::create_dir(&preparing).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(preparing.exists());
    assert!(!preparing.join("active.lock").exists());

    let file = tempfile::NamedTempFile::new().unwrap();
    assert!(PreparedSession::new(file.path(), &Session::new("1", "c", "b")).is_err());
}

#[test]
fn retention_keeps_the_latest_incident_and_protects_shared_collectors() {
    let temp = tempfile::tempdir().unwrap();
    for (name, size) in [("old", 4096), ("new", 5000)] {
        let directory = temp.path().join(name);
        fs::create_dir_all(directory.join("incident")).unwrap();
        fs::write(directory.join("session.json"), "{}").unwrap();
        fs::write(directory.join("active.lock"), "").unwrap();
        fs::write(directory.join("incident/dump.dmp"), vec![0; size]).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    let old = temp.path().join("old");
    let lease = SessionLease::protect(&old).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(old.join("incident").exists());
    drop(lease);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!old.join("incident").exists());

    let retained = temp.path().join("new");
    assert!(retained.join("incident/dump.dmp").exists());
    assert!(retained.join("session.json").exists());
    assert!(SessionLease::protect(&retained).is_err());
}

#[test]
fn retention_reclaims_hundreds_of_historical_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let active = prepare(temp.path());
    let active_log = active.directory().join("app-000000.log");
    fs::write(&active_log, vec![0; 2048]).unwrap();

    let history: Vec<_> = (0..300)
        .map(|_| {
            let session = prepare(temp.path());
            fs::write(session.directory().join("app-000000.log"), "历史日志").unwrap();
            session.directory().to_path_buf()
        })
        .collect();

    cleanup(temp.path(), &policy()).unwrap();
    assert!(active_log.exists());
    assert!(history.iter().all(|directory| !directory.exists()));
}

#[test]
fn maintenance_failures_do_not_break_current_logging() {
    // 历史目录损坏不影响当前会话写入与轮转
    let temp = tempfile::tempdir().unwrap();
    let broken = temp.path().join("broken");
    fs::create_dir_all(broken.join("active.lock")).unwrap();
    fs::write(broken.join("session.json"), "{}").unwrap();
    let runtime = Runtime::start(prepare(temp.path()), policy()).unwrap();
    assert!(cleanup(temp.path(), &policy()).is_err());
    for index in 0..20 {
        write_event(
            &runtime.backend,
            Level::Info,
            format_args!("{index} {}", "字".repeat(200)),
        )
        .unwrap();
    }
    runtime.flush().unwrap();
    assert!(runtime.failure().is_none());
    let index = runtime.backend.writer.lock().unwrap().index;
    assert!(read_log(&runtime, index).contains("19"));

    // 维护锁不可用时仍可创建会话、加入保护与记录日志
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("maintenance.lock")).unwrap();
    let prepared = prepare(temp.path());
    let _collector = SessionLease::protect(prepared.directory()).unwrap();
    let runtime = Runtime::start(prepared, policy()).unwrap();
    assert!(cleanup(temp.path(), &policy()).is_err());
    write_event(
        &runtime.backend,
        Level::Info,
        format_args!("维护锁不可用时仍然记录"),
    )
    .unwrap();
    runtime.flush().unwrap();
    assert!(read_log(&runtime, 0).contains("维护锁不可用时仍然记录"));
}

#[test]
fn collector_process_holds_session_until_exit() {
    use std::{
        io::{BufRead as _, Write as _},
        process::{Command, Stdio},
    };
    let temp = tempfile::tempdir().unwrap();
    let prepared = prepare(temp.path());
    let directory = prepared.directory().to_path_buf();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime::tests::session_protector_child",
            "--nocapture",
        ])
        .env("ZCV_TEST_SESSION_DIRECTORY", &directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim() != "会话保护已就绪" {
        line.clear();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "保护子进程提前退出"
        );
    }
    drop(prepared);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(directory.exists());
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(child.wait().unwrap().success());
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.exists());
}

#[test]
fn session_protector_child() {
    use std::io::{Read as _, Write as _};
    let Some(directory) = std::env::var_os("ZCV_TEST_SESSION_DIRECTORY") else {
        return;
    };
    let _lease = SessionLease::protect(Path::new(&directory)).unwrap();
    println!("会话保护已就绪");
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_exact(&mut [0]).unwrap();
}

use super::*;
use log::Level;
#[cfg(target_os = "linux")]
use std::fs::OpenOptions;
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
fn bounded_utf8_events_rotate_without_control_characters() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "commit", "build")).unwrap(),
        policy(),
    )
    .unwrap();
    for index in 0..30 {
        runtime
            .backend
            .write(
                &Record::builder()
                    .level(Level::Info)
                    .target("test")
                    .args(format_args!("{index} {}", "文\u{1b}\n".repeat(1000)))
                    .build(),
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
}
#[test]
fn sessions_cannot_share_a_lease_and_cleanup_protects_active_files() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    assert!(
        SessionLease::acquire(runtime.directory())
            .unwrap()
            .is_none()
    );
    let path = runtime.directory().join("app-old.log");
    fs::write(&path, vec![0; 3000]).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(path.exists());
    drop(runtime);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!path.exists());
}
#[test]
fn concurrent_events_have_a_single_order() {
    let temp = tempfile::tempdir().unwrap();
    let mut p = policy();
    p.file_bytes = 100000;
    p.log_budget_bytes = 100000;
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        p,
    )
    .unwrap();
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let backend = &runtime.backend;
            scope.spawn(move || {
                for index in 0..20 {
                    backend
                        .write(
                            &Record::builder()
                                .args(format_args!("事件 {worker}/{index}"))
                                .level(Level::Info)
                                .target("test")
                                .build(),
                        )
                        .unwrap();
                }
            });
        }
    });
    let text = fs::read_to_string(runtime.directory().join("app-000000.log")).unwrap();
    assert_eq!(text.lines().count(), 80);
    for (index, line) in text.lines().enumerate() {
        assert!(line.contains(&format!(" #{} ", index + 1)));
    }
}

#[test]
fn repeated_events_are_counted_and_flushed() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    for _ in 0..8 {
        runtime
            .backend
            .write(
                &Record::builder()
                    .args(format_args!("重复异常"))
                    .level(Level::Warn)
                    .target("test")
                    .build(),
            )
            .unwrap();
    }
    runtime.flush().unwrap();
    let text = fs::read_to_string(runtime.directory().join("app-000000.log")).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("count=7"));
}
#[test]
fn rotation_failure_is_exposed_without_recursive_logging() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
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
    let directory = temp.path().join("old");
    let lease = SessionLease::protect(&directory).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(directory.join("incident").exists());
    drop(lease);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.join("incident").exists());
    assert!(temp.path().join("new/incident/dump.dmp").exists());
}
#[test]
fn non_directory_root_fails_explicitly() {
    let temp = tempfile::NamedTempFile::new().unwrap();
    assert!(PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).is_err());
}
#[cfg(target_os = "linux")]
#[test]
fn device_write_failure_is_a_health_error() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
    runtime.backend.writer.lock().unwrap().file = full;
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
fn historical_maintenance_failure_does_not_break_current_logging() {
    let temp = tempfile::tempdir().unwrap();
    let broken = temp.path().join("broken");
    fs::create_dir(&broken).unwrap();
    fs::create_dir(broken.join("active.lock")).unwrap();
    fs::write(broken.join("session.json"), "{}").unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    assert!(cleanup(temp.path(), &policy()).is_err());
    for index in 0..20 {
        runtime
            .backend
            .write(
                &Record::builder()
                    .level(Level::Info)
                    .target("test")
                    .args(format_args!("{index} {}", "字".repeat(200)))
                    .build(),
            )
            .unwrap();
    }
    runtime.flush().unwrap();
    assert!(runtime.failure().is_none());
    assert!(
        fs::read_to_string(runtime.directory().join(format!(
            "app-{:06}.log",
            runtime.backend.writer.lock().unwrap().index
        )))
        .unwrap()
        .contains("19")
    );
}

#[test]
fn empty_session_is_reclaimed_after_all_protectors_leave() {
    let temp = tempfile::tempdir().unwrap();
    let prepared = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let directory = prepared.directory().to_path_buf();
    let collector = SessionLease::protect(&directory).unwrap();
    drop(prepared);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(directory.exists());
    drop(collector);
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.exists());
    assert!(SessionLease::protect(&directory).is_err());
}

#[test]
fn collector_process_holds_session_until_exit() {
    use std::{
        io::{BufRead as _, Write as _},
        process::{Command, Stdio},
    };
    let temp = tempfile::tempdir().unwrap();
    let prepared = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let directory = prepared.directory().to_path_buf();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::session_protector_child", "--nocapture"])
        .env("ZCV_TEST_SESSION_DIRECTORY", &directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "保护子进程提前退出"
        );
        if line.trim() == "会话保护已就绪" {
            break;
        }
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

#[test]
fn maintenance_lock_failure_does_not_prevent_session_creation_or_joining() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("maintenance.lock")).unwrap();
    let prepared = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let _collector = SessionLease::protect(prepared.directory()).unwrap();
    let runtime = Runtime::start(prepared, policy()).unwrap();
    assert!(cleanup(temp.path(), &policy()).is_err());
    runtime
        .backend
        .write(
            &Record::builder()
                .level(Level::Info)
                .target("test")
                .args(format_args!("维护锁不可用时仍然记录"))
                .build(),
        )
        .unwrap();
    runtime.flush().unwrap();
    assert!(
        fs::read_to_string(runtime.directory().join("app-000000.log"))
            .unwrap()
            .contains("维护锁不可用时仍然记录")
    );
}

#[test]
fn retired_session_cannot_be_joined_and_cleanup_resumes_after_interruption() {
    let temp = tempfile::tempdir().unwrap();
    let prepared = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let directory = prepared.directory().to_path_buf();
    fs::write(directory.join("retired"), "").unwrap();
    drop(prepared);
    assert!(SessionLease::protect(&directory).is_err());
    cleanup(temp.path(), &policy()).unwrap();
    assert!(!directory.exists());
}

#[test]
fn unpublished_session_is_not_reclaimed_during_creation() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("preparing");
    fs::create_dir(&directory).unwrap();
    cleanup(temp.path(), &policy()).unwrap();
    assert!(directory.exists());
    assert!(!directory.join("active.lock").exists());
}

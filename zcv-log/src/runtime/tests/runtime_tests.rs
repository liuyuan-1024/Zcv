use super::*;
use crate::{Session, cleanup};
use log::Level;
use std::collections::BTreeMap;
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
fn retention_protects_active_logs_until_session_ends() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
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
fn message_formatting_can_record_another_event() {
    struct NestedEvent<'a>(&'a Backend);
    impl fmt::Display for NestedEvent<'_> {
        fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            assert!(self.0.writer.try_lock().is_ok(), "格式化不能持有日志写入锁");
            self.0
                .write(
                    &Record::builder()
                        .args(format_args!("内部事件"))
                        .target("test")
                        .build(),
                )
                .unwrap();
            output.write_str("外部事件")
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    runtime
        .backend
        .write(
            &Record::builder()
                .args(format_args!("{}", NestedEvent(&runtime.backend)))
                .target("test")
                .build(),
        )
        .unwrap();
    let text = fs::read_to_string(runtime.directory().join("app-000000.log")).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.lines().next().unwrap().contains("内部事件"));
    assert!(text.lines().nth(1).unwrap().contains("外部事件"));
}

#[test]
fn failed_rotation_does_not_skip_or_duplicate_segments() {
    let temp = tempfile::tempdir().unwrap();
    let mut p = policy();
    p.file_bytes = 512;
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        p,
    )
    .unwrap();
    let write = |index| {
        runtime.backend.write(
            &Record::builder()
                .args(format_args!("{index} {}", "字".repeat(200)))
                .target("test")
                .build(),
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
    assert!(fs::read_to_string(blocked).unwrap().contains("2 "));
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
fn identical_events_from_different_threads_are_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let backend = &runtime.backend;
            scope.spawn(move || {
                backend
                    .write(
                        &Record::builder()
                            .args(format_args!("相同异常"))
                            .target("test")
                            .build(),
                    )
                    .unwrap()
            });
        }
    });
    runtime.flush().unwrap();
    let text = fs::read_to_string(runtime.directory().join("app-000000.log")).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.lines().all(|line| line.contains("相同异常")));
    assert!(!text.contains("重复合并"));
}

#[test]
fn truncated_events_do_not_resume_at_later_format_arguments() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = Runtime::start(
        PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap(),
        policy(),
    )
    .unwrap();
    runtime
        .backend
        .write(
            &Record::builder()
                .args(format_args!("{} 后续片段", "文".repeat(200)))
                .target("test")
                .build(),
        )
        .unwrap();
    let text = fs::read_to_string(runtime.directory().join("app-000000.log")).unwrap();
    assert!(text.contains("[已截断]"));
    assert!(!text.contains("后续片段"));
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
    let retained = temp.path().join("new");
    assert!(retained.join("incident/dump.dmp").exists());
    assert!(retained.join("session.json").exists());
    assert!(SessionLease::protect(&retained).is_err());
}

#[test]
fn retention_reclaims_hundreds_of_historical_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let active = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let active_log = active.directory().join("app-000000.log");
    fs::write(&active_log, vec![0; 2048]).unwrap();

    let history: Vec<_> = (0..300)
        .map(|_| {
            let session = PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
            fs::write(session.directory().join("app-000000.log"), "历史日志").unwrap();
            session.directory().to_path_buf()
        })
        .collect();

    cleanup(temp.path(), &policy()).unwrap();

    assert!(active_log.exists());
    assert!(history.iter().all(|directory| !directory.exists()));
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

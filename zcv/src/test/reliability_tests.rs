use super::*;

#[test]
fn session_storage_failure_keeps_application_bootstrap_available() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("logs");
    std::fs::write(&root, "此处不是目录").unwrap();
    let policy = Policy {
        level: log::LevelFilter::Info,
        modules: Default::default(),
        file_bytes: 1024,
        event_bytes: 512,
        log_budget_bytes: 2048,
        log_days: 14,
        crash_budget_bytes: 4096,
        crash_days: 30,
        repeat_interval_ms: 1000,
    };
    let diagnostics =
        Reliability::prepare(root.clone(), policy, Session::new("1", "c", "b")).unwrap();
    assert!(diagnostics.0.session.is_none());
    let error = diagnostics.0.log.as_ref().err().unwrap();
    assert!(error.contains("创建日志根目录失败"));
    assert!(error.contains(root.to_str().unwrap()));
    assert!(diagnostics.0.emergency.is_err());
    assert!(diagnostics.0.crash.borrow().is_err());
    diagnostics.shutdown().unwrap();
}

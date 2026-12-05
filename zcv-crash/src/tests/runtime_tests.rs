use super::*;

#[test]
fn report_publishes_missing_diagnostic_capabilities_explicitly() {
    let temp = tempfile::tempdir().unwrap();
    let session = zcv_log::PreparedSession::new(temp.path(), &Session::new("1", "c", "b")).unwrap();
    let directory = session.directory();
    fs::create_dir(directory.join("incident")).unwrap();
    publish_report(directory, Err("模拟转储失败".into())).unwrap();
    let summary = fs::read_to_string(directory.join("incident/摘要.txt")).unwrap();
    assert!(summary.contains("panic 元数据缺失"));
    assert!(summary.contains("无法核对事故预算"));
    assert!(summary.contains("模拟转储失败"));
    assert!(!summary.contains("类型：Rust panic"));
    assert!(!directory.join("logging-policy.json").exists());
    assert!(!directory.join("incident/panic.txt").exists());
}

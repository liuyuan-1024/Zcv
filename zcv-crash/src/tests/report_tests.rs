use super::*;
#[test]
fn incomplete_dump_fails_explicitly() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"MDMP").unwrap();
    assert!(exception_summary(file.path()).is_err());
}
#[test]
fn exception_stream_exposes_thread_and_raw_address() {
    let mut bytes = vec![0u8; 32 + 12 + 168];
    bytes[0..4].copy_from_slice(b"MDMP");
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&32u32.to_le_bytes());
    bytes[32..36].copy_from_slice(&6u32.to_le_bytes());
    bytes[36..40].copy_from_slice(&168u32.to_le_bytes());
    bytes[40..44].copy_from_slice(&44u32.to_le_bytes());
    bytes[44..48].copy_from_slice(&42u32.to_le_bytes());
    bytes[52..56].copy_from_slice(&0xc0000005u32.to_le_bytes());
    bytes[68..76].copy_from_slice(&0x1234u64.to_le_bytes());
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    let summary = exception_summary(file.path()).unwrap();
    assert!(summary.contains("故障线程：42"));
    assert!(summary.contains("0xc0000005"));
    assert!(summary.contains("0x1234（尚未符号化）"));
}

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

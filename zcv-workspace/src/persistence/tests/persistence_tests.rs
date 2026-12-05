use std::fs;

use super::{atomic_write, platform};

#[test]
fn atomic_write_creates_and_replaces_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/state.json");
    atomic_write(&path, b"old").unwrap();
    atomic_write(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(!path.with_extension("json.tmp").exists());
}

#[test]
fn failed_file_commit_preserves_existing_destination() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.json");
    fs::write(&path, "旧状态").unwrap();
    assert!(platform::replace_file(&directory.path().join("missing.tmp"), &path).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "旧状态");
}

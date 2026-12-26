use super::atomic_write;
use std::fs;

#[test]
fn atomic_write_creates_and_replaces_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/state.json");
    atomic_write(&path, b"old", None).unwrap();
    atomic_write(&path, b"new", None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn failed_file_commit_preserves_existing_destination() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.json");
    fs::create_dir(&path).unwrap();
    let sentinel = path.join("keep");
    fs::write(&sentinel, "旧状态").unwrap();
    assert!(atomic_write(&path, b"new", None).is_err());
    assert!(sentinel.is_file());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

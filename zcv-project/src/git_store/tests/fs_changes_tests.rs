use super::*;

fn event(path: &str, kind: PathEventKind) -> PathEvent {
    PathEvent::new(std::env::current_dir().unwrap().join(path), Some(kind)).unwrap()
}

#[test]
fn lock_removal_explains_parent_git_directory_change() {
    let parent = event("repo/.git", PathEventKind::Changed);
    let lock = event("repo/.git/index.lock", PathEventKind::Removed);
    for events in [[&parent, &lock], [&lock, &parent]] {
        let changes = GitFsChanges::new(&events, &[]);
        assert!(!changes.rediscover);
        assert!(changes.paths.is_empty());
    }
}

#[test]
fn index_replacement_refreshes_status_without_repository_discovery_or_metadata() {
    for kind in [
        PathEventKind::Created,
        PathEventKind::Changed,
        PathEventKind::Removed,
    ] {
        let parent = event("repo/.git", PathEventKind::Changed);
        let index = event("repo/.git/index", kind);
        let changes = GitFsChanges::new(&[&parent, &index], &[]);
        assert!(!changes.rediscover);
        assert_eq!(changes.paths, vec![index.path.into_path_buf()]);
    }
    let scope = RefreshScope::new(&[RelativePathBuf::from_path(Path::new(".git/index")).unwrap()]);
    assert!(!scope.metadata);
    assert_eq!(scope.paths[0].as_path(), Path::new(""));
}

#[test]
fn head_and_reference_deletions_refresh_metadata_without_discovery() {
    for path in [".git/HEAD", ".git/refs/heads/main", ".git/packed-refs"] {
        let changed = event(path, PathEventKind::Removed);
        let changes = GitFsChanges::new(&[&changed], &[]);
        assert!(!changes.rediscover);
        assert_eq!(changes.paths.len(), 1);
        let scope = RefreshScope::new(&[RelativePathBuf::from_path(Path::new(path)).unwrap()]);
        assert!(scope.metadata);
    }
}

#[test]
fn standalone_git_directory_and_lost_events_keep_required_refreshes() {
    let directory = event("repo/.git", PathEventKind::Changed);
    let changes = GitFsChanges::new(&[&directory], &[]);
    assert!(!changes.rediscover);
    assert_eq!(changes.paths.len(), 1);
    let lost = event("repo", PathEventKind::Rescan);
    assert!(GitFsChanges::new(&[&lost], &[]).rediscover);
    let removed = event("repo/.git", PathEventKind::Removed);
    assert!(GitFsChanges::new(&[&removed], &[]).rediscover);
}

#[test]
fn deleting_working_files_does_not_rediscover_repositories() {
    let removed = event("repo/file.txt", PathEventKind::Removed);
    assert!(!GitFsChanges::new(&[&removed], &[]).rediscover);
    let root = event("repo/nested", PathEventKind::Removed);
    let repository = root.path.as_path().join("child");
    assert!(GitFsChanges::new(&[&root], &[repository]).rediscover);
}

#[test]
fn unrelated_git_writes_do_not_trigger_refreshes() {
    for path in [
        "repo/.git/objects/ab/cd",
        "repo/.git/logs/HEAD",
        "repo/.git/refs/heads/main.lock",
    ] {
        let parent = event("repo/.git", PathEventKind::Changed);
        let removed = event(path, PathEventKind::Removed);
        let changes = GitFsChanges::new(&[&parent, &removed], &[]);
        assert!(!changes.rediscover);
        assert!(changes.paths.is_empty());
    }
}

#[test]
fn merging_index_and_head_requests_keeps_the_broader_scope() {
    let paths = [".git/index", ".git/HEAD", "src/main.rs"]
        .map(|path| RelativePathBuf::from_path(Path::new(path)).unwrap());
    let scope = RefreshScope::new(&paths);
    assert!(scope.metadata);
    assert_eq!(scope.paths.len(), 1);
    assert_eq!(scope.paths[0].as_path(), Path::new(""));
}

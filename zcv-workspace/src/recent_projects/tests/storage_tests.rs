use std::{env, fs, path::Path, slice};

use crate::persistence::tests::block_file_write;
use zcv_path::AbsolutePathBuf;

use super::{
    ProjectEntry, RecentProjectsFile, canonical_project_path, replace_recent_project_at,
    valid_project_paths,
};

#[test]
fn recent_project_rejects_root_relative_and_missing_paths() {
    assert!(canonical_project_path(Path::new("/")).is_none());
    assert!(canonical_project_path(Path::new(".")).is_none());
    assert!(canonical_project_path(Path::new("/definitely/missing/zcv-project")).is_none());
}

#[test]
fn recent_project_canonicalizes_parent_components() {
    let current = AbsolutePathBuf::canonicalize(&env::current_dir().expect("应有当前目录"))
        .expect("当前目录应可规范化")
        .into_path_buf();
    let with_parent = current
        .join("..")
        .join(current.file_name().expect("当前目录应有名称"));
    assert_eq!(canonical_project_path(&with_parent), Some(current));
}

#[test]
fn valid_project_paths_keeps_valid_subset_in_order() {
    let current = env::current_dir().expect("应有当前目录");
    let entry = ProjectEntry {
        paths: vec![
            "/definitely/missing/zcv-project".into(),
            current.to_string_lossy().to_string(),
        ],
    };
    assert_eq!(valid_project_paths(&entry), Some(vec![current]));
}

#[test]
fn valid_project_paths_returns_none_when_all_stale() {
    let entry = ProjectEntry {
        paths: vec![
            "/definitely/missing/a".into(),
            "/definitely/missing/b".into(),
        ],
    };
    assert_eq!(valid_project_paths(&entry), None);
}

#[test]
fn project_entries_round_trip_current_format() {
    let entry = ProjectEntry {
        paths: vec!["/tmp/a".into(), "/tmp/b".into()],
    };
    let restored: ProjectEntry =
        serde_json::from_str(&serde_json::to_string(&entry).unwrap()).unwrap();
    assert_eq!(restored, entry);
}

#[test]
fn multi_root_entries_join_root_names_in_label() {
    let entry = ProjectEntry {
        paths: vec!["/tmp/workspace-a".into(), "/tmp/workspace-b".into()],
    };
    assert_eq!(entry.label(), "workspace-a、workspace-b");
    assert_eq!(entry.search_text(), "/tmp/workspace-a /tmp/workspace-b");
}

#[test]
fn replacing_recent_roots_deduplicates_and_preserves_other_entries() {
    let directory = tempfile::tempdir().unwrap();
    let a = directory.path().join("a");
    let b = directory.path().join("b");
    let c = directory.path().join("c");
    for path in [&a, &b, &c] {
        fs::create_dir(path).unwrap();
    }
    let a = AbsolutePathBuf::canonicalize(&a).unwrap().into_path_buf();
    let b = AbsolutePathBuf::canonicalize(&b).unwrap().into_path_buf();
    let c = AbsolutePathBuf::canonicalize(&c).unwrap().into_path_buf();
    let path = directory.path().join("recent.json");
    replace_recent_project_at(&path, &[], slice::from_ref(&a)).unwrap();
    replace_recent_project_at(&path, &[], slice::from_ref(&c)).unwrap();
    replace_recent_project_at(&path, &[], &[a.clone(), b.clone()]).unwrap();
    replace_recent_project_at(&path, slice::from_ref(&a), &[a.clone(), b]).unwrap();
    let saved: RecentProjectsFile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved.recent.len(), 2);
    assert_eq!(saved.recent[0].paths.len(), 2);
    assert_eq!(saved.recent[1].paths, [c.to_string_lossy()]);
}

#[test]
fn replacing_renamed_roots_removes_old_record_and_empty_roots_remove_new_record() {
    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join("old");
    let new = directory.path().join("new");
    fs::create_dir(&old).unwrap();
    let old = AbsolutePathBuf::canonicalize(&old).unwrap().into_path_buf();
    let path = directory.path().join("recent.json");
    replace_recent_project_at(&path, &[], slice::from_ref(&old)).unwrap();
    fs::rename(&old, &new).unwrap();
    let new = AbsolutePathBuf::canonicalize(&new).unwrap().into_path_buf();
    replace_recent_project_at(&path, &[old], slice::from_ref(&new)).unwrap();
    let saved: RecentProjectsFile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved.recent.len(), 1);
    assert_eq!(saved.recent[0].paths, [new.to_string_lossy()]);
    replace_recent_project_at(&path, &[new], &[]).unwrap();
    let saved: RecentProjectsFile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(saved.recent.is_empty());
}

#[test]
fn failed_recent_replacement_preserves_previous_file() {
    let directory = tempfile::tempdir().unwrap();
    let old = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let new = directory.path().join("new");
    fs::create_dir(&new).unwrap();
    let path = directory.path().join("recent.json");
    replace_recent_project_at(&path, &[], slice::from_ref(&old)).unwrap();
    let before = fs::read(&path).unwrap();
    // 阻止写入目标路径，验证替换失败时旧记录尚未被删除。
    let _blocked = block_file_write(&path);
    assert!(replace_recent_project_at(&path, &[old], &[new]).is_err());
    drop(_blocked);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn malformed_recent_file_is_not_overwritten_by_replacement() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("recent.json");
    fs::write(&path, "无效的持久化数据").unwrap();
    assert!(replace_recent_project_at(&path, &[], &[directory.path().to_path_buf()]).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "无效的持久化数据");
}

#[gpui::test]
fn recent_projects_are_isolated_between_apps(cx: &mut gpui::TestAppContext) {
    let other = cx.new_app();
    let first_directory = tempfile::tempdir().unwrap();
    let second_directory = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let roots = vec![
        AbsolutePathBuf::canonicalize(root.path())
            .unwrap()
            .into_path_buf(),
    ];
    cx.update(|cx| {
        cx.set_global(crate::WorkspaceStorage::new(
            first_directory.path().to_path_buf(),
        ));
        assert!(super::load_recent_projects(cx).is_empty());
        super::add_to_recent(&roots, cx).unwrap();
        assert_eq!(super::most_recent_valid_project(cx), Some(roots.clone()));
        assert_eq!(
            super::recent_path(cx),
            first_directory.path().join("recent_projects.json")
        );
        assert_eq!(
            crate::layout_state::directory(cx),
            first_directory.path().join("workspaces")
        );
        assert_eq!(
            crate::window_bounds::window_bounds_path(cx),
            first_directory.path().join("window_bounds.json")
        );
    });
    let saved = fs::read(first_directory.path().join("recent_projects.json")).unwrap();
    other.update(|cx| {
        cx.set_global(crate::WorkspaceStorage::new(
            second_directory.path().to_path_buf(),
        ));
        assert!(
            super::load_recent_projects(cx).is_empty(),
            "新 App 不得读取另一 App 的最近项目"
        );
        super::add_to_recent(&roots, cx).unwrap();
        let paths = super::load_recent_projects(cx).remove(0).paths;
        super::remove_from_recent(&paths, cx).unwrap();
        assert!(super::load_recent_projects(cx).is_empty());
    });
    assert_eq!(
        fs::read(first_directory.path().join("recent_projects.json")).unwrap(),
        saved,
        "另一 App 的增删操作不得改变原记录"
    );
    cx.update(|cx| assert_eq!(super::most_recent_valid_project(cx), Some(roots)));
    other.quit();
}

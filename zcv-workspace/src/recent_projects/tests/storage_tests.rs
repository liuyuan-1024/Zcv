use std::{env, fs, path::Path, slice};

use crate::persistence::tests::block_file_write;
use zcv_path::AbsolutePathBuf;

use super::{
    ProjectEntry, RecentProjectsFile, canonical_project_path, replace_recent_project_at,
    valid_project_paths,
};

fn read_recent(path: &Path) -> RecentProjectsFile {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn canonical_and_valid_project_paths() {
    for invalid in ["/", ".", "/definitely/missing/zcv-project"] {
        assert!(canonical_project_path(Path::new(invalid)).is_none());
    }

    let current = AbsolutePathBuf::canonicalize(&env::current_dir().unwrap())
        .unwrap()
        .into_path_buf();
    let with_parent = current.join("..").join(current.file_name().unwrap());
    assert_eq!(canonical_project_path(&with_parent), Some(current));

    let cwd = env::current_dir().unwrap();
    let mixed = ProjectEntry {
        paths: vec![
            "/definitely/missing/zcv-project".into(),
            cwd.to_string_lossy().into_owned(),
        ],
    };
    assert_eq!(valid_project_paths(&mixed), Some(vec![cwd]));

    let all_stale = ProjectEntry {
        paths: vec![
            "/definitely/missing/a".into(),
            "/definitely/missing/b".into(),
        ],
    };
    assert_eq!(valid_project_paths(&all_stale), None);
}

#[test]
fn project_entry_serialization_and_multi_root_formatting() {
    let entry = ProjectEntry {
        paths: vec!["/tmp/workspace-a".into(), "/tmp/workspace-b".into()],
    };
    let restored: ProjectEntry =
        serde_json::from_str(&serde_json::to_string(&entry).unwrap()).unwrap();
    assert_eq!(restored, entry);
    assert_eq!(entry.label(), "workspace-a、workspace-b");
    assert_eq!(entry.search_text(), "/tmp/workspace-a /tmp/workspace-b");
}

#[test]
fn replacing_recent_roots_deduplicates_renames_and_removes() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        let p = dir.path().join(name);
        fs::create_dir(&p).unwrap();
        AbsolutePathBuf::canonicalize(&p).unwrap().into_path_buf()
    });
    let path = dir.path().join("recent.json");

    replace_recent_project_at(&path, &[], slice::from_ref(&a)).unwrap();
    replace_recent_project_at(&path, &[], slice::from_ref(&c)).unwrap();
    replace_recent_project_at(&path, &[], &[a.clone(), b.clone()]).unwrap();
    replace_recent_project_at(&path, slice::from_ref(&a), &[a.clone(), b]).unwrap();
    let saved = read_recent(&path);
    assert_eq!(saved.recent.len(), 2);
    assert_eq!(saved.recent[0].paths.len(), 2);
    assert_eq!(saved.recent[1].paths, [c.to_string_lossy()]);

    // 重命名后移除旧记录，置空后移除新记录。
    let path2 = dir.path().join("recent2.json");
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    fs::create_dir(&old).unwrap();
    let old = AbsolutePathBuf::canonicalize(&old).unwrap().into_path_buf();
    replace_recent_project_at(&path2, &[], slice::from_ref(&old)).unwrap();
    fs::rename(&old, &new).unwrap();
    let new = AbsolutePathBuf::canonicalize(&new).unwrap().into_path_buf();
    replace_recent_project_at(&path2, &[old], slice::from_ref(&new)).unwrap();
    let saved = read_recent(&path2);
    assert_eq!(saved.recent.len(), 1);
    assert_eq!(saved.recent[0].paths, [new.to_string_lossy()]);
    replace_recent_project_at(&path2, &[new], &[]).unwrap();
    assert!(read_recent(&path2).recent.is_empty());
}

#[test]
fn failed_or_malformed_recent_replacement_preserves_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let old = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let new = dir.path().join("new");
    fs::create_dir(&new).unwrap();
    let path = dir.path().join("recent.json");
    replace_recent_project_at(&path, &[], slice::from_ref(&old)).unwrap();
    let before = fs::read(&path).unwrap();
    let blocked = block_file_write(&path);
    assert!(replace_recent_project_at(&path, &[old], &[new]).is_err());
    drop(blocked);
    assert_eq!(fs::read(&path).unwrap(), before);

    let malformed = dir.path().join("malformed.json");
    fs::write(&malformed, "无效的持久化数据").unwrap();
    assert!(replace_recent_project_at(&malformed, &[], &[dir.path().to_path_buf()]).is_err());
    assert_eq!(fs::read_to_string(malformed).unwrap(), "无效的持久化数据");
}

#[gpui::test]
fn recent_projects_are_isolated_between_apps(cx: &mut gpui::TestAppContext) {
    let other = cx.new_app();
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let roots = vec![
        AbsolutePathBuf::canonicalize(root.path())
            .unwrap()
            .into_path_buf(),
    ];

    cx.update(|cx| {
        cx.set_global(crate::WorkspaceStorage::new(first_dir.path().to_path_buf()));
        assert!(super::load_recent_projects(cx).is_empty());
        super::add_to_recent(&roots, cx).unwrap();
        assert_eq!(super::most_recent_valid_project(cx), Some(roots.clone()));
        assert_eq!(
            super::recent_path(cx),
            first_dir.path().join("recent_projects.json")
        );
        assert_eq!(
            crate::layout_state::directory(cx),
            first_dir.path().join("workspaces")
        );
        assert_eq!(
            crate::window_bounds::window_bounds_path(cx),
            first_dir.path().join("window_bounds.json")
        );
    });
    let saved = fs::read(first_dir.path().join("recent_projects.json")).unwrap();
    other.update(|cx| {
        cx.set_global(crate::WorkspaceStorage::new(
            second_dir.path().to_path_buf(),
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
        fs::read(first_dir.path().join("recent_projects.json")).unwrap(),
        saved,
        "另一 App 的增删操作不得改变原记录"
    );
    cx.update(|cx| assert_eq!(super::most_recent_valid_project(cx), Some(roots)));
    other.quit();
}

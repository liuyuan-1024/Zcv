use std::fs;

use zcv_git::GitRepository;
use zcv_path::AbsolutePathBuf;

use super::*;
use crate::test_support::{run_git, test_git_repo};

fn absolute(path: &Path) -> AbsolutePathBuf {
    AbsolutePathBuf::new(path.to_path_buf()).unwrap()
}

fn canonical_path(path: &Path) -> PathBuf {
    AbsolutePathBuf::canonicalize(path).unwrap().into_path_buf()
}

#[test]
fn children_return_sorted_entries_in_tree_order() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("zebra_dir")).unwrap();
    fs::create_dir(dir.path().join("Zoo")).unwrap();
    for name in ["apple.rs", "banana.rs", "file10.rs", "File3.rs", "file2.rs"] {
        fs::write(dir.path().join(name), name).unwrap();
    }

    let worktree = Worktree::new(absolute(dir.path()));
    let entries = children_sorted(dir.path(), dir.path(), &worktree.filter()).unwrap();
    // 目录优先、自然大小写不敏感顺序。
    assert_eq!(
        entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        [
            "zebra_dir",
            "Zoo",
            "apple.rs",
            "banana.rs",
            "file2.rs",
            "File3.rs",
            "file10.rs"
        ]
    );
    assert!(
        children_sorted(&dir.path().join("missing"), dir.path(), &worktree.filter())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn file_scan_exclusions_hide_entries_and_their_children() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    fs::write(target.join("debug/app"), "binary").unwrap();
    let visible = dir.path().join("main.rs");
    fs::write(&visible, "fn main() {}").unwrap();

    let mut worktree = Worktree::new(absolute(dir.path()));
    worktree.set_exclusions(&["**/target".to_string()]);
    let root_entries = children_sorted(dir.path(), dir.path(), &worktree.filter()).unwrap();
    assert!(!root_entries.iter().any(|e| e.path.as_path() == target));
    assert!(root_entries.iter().any(|e| e.path.as_path() == visible));
    assert!(
        children_sorted(&target, dir.path(), &worktree.filter())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn collect_visible_entries_returns_root_then_expanded_descendants() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let feature = src.join("feature");
    fs::create_dir_all(&feature).unwrap();
    fs::write(feature.join("mod.rs"), "x").unwrap();
    fs::write(dir.path().join("root.rs"), "x").unwrap();

    let mut worktree = Worktree::new(absolute(dir.path()));
    worktree.set_exclusions(&["**/root.rs".to_string()]);
    let root = absolute(dir.path());
    worktree.apply_scan(
        root.clone(),
        children_sorted(root.as_path(), root.as_path(), &worktree.filter()).unwrap(),
    );

    // 仅展开根：root.rs 被排除，src 折叠不深入。
    let rows = worktree.visible_entries(&HashSet::from([root.clone()]));
    assert_eq!(rows.len(), 2);
    assert!(rows[0].is_dir);
    assert_eq!(rows[0].path.as_path(), dir.path());
    assert_eq!(rows[1].path.as_path(), src);

    // 展开整条链：顺序为 [根, src, feature, mod.rs]。
    for sub in [&src, &feature] {
        worktree.apply_scan(
            absolute(sub),
            children_sorted(sub, root.as_path(), &worktree.filter()).unwrap(),
        );
    }
    let expanded = HashSet::from([root.clone(), absolute(&src), absolute(&feature)]);
    let paths: Vec<_> = worktree
        .visible_entries(&expanded)
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(
        paths,
        vec![
            root,
            absolute(&src),
            absolute(&feature),
            absolute(&feature.join("mod.rs"))
        ]
    );
}

#[test]
fn path_helpers_validate_names_translate_and_pick_innermost_root() {
    let source = Path::new("/project/src/main.rs");
    assert_eq!(
        rename_destination(source, "lib.rs").unwrap(),
        Path::new("/project/src/lib.rs")
    );
    for invalid in ["", ".", "..", "nested/lib.rs", "nested\\lib.rs"] {
        assert!(rename_destination(source, invalid).is_err());
    }

    for (path, from, to, expected) in [
        (
            "/project/src/main.rs",
            "/project/src/main.rs",
            "/project/src/lib.rs",
            "/project/src/lib.rs",
        ),
        (
            "/project/src/main.rs",
            "/project/src",
            "/project/lib",
            "/project/lib/main.rs",
        ),
        (
            "/project/other.rs",
            "/project/src",
            "/project/lib",
            "/project/other.rs",
        ),
    ] {
        assert_eq!(
            translate_path(Path::new(path), Path::new(from), Path::new(to)),
            PathBuf::from(expected)
        );
    }

    let parent = Path::new("/project");
    assert_eq!(
        new_entry_destination(parent, "src/components/button.rs").unwrap(),
        NewEntryDestination {
            path: PathBuf::from("/project/src/components/button.rs"),
            is_dir: false
        }
    );
    assert_eq!(
        new_entry_destination(parent, "assets/icons/").unwrap(),
        NewEntryDestination {
            path: PathBuf::from("/project/assets/icons"),
            is_dir: true
        }
    );
    for invalid in [
        "",
        "/absolute",
        "src//main.rs",
        "../outside",
        "src\\main.rs",
    ] {
        assert!(new_entry_destination(parent, invalid).is_err());
    }

    let roots = [PathBuf::from("/proj"), PathBuf::from("/proj/sub")];
    assert_eq!(
        owning_workspace_root(Path::new("/proj/sub/a.rs"), &roots),
        Some(roots[1].as_path())
    );
    assert_eq!(
        owning_workspace_root(Path::new("/proj/top.rs"), &roots),
        Some(roots[0].as_path())
    );
    assert_eq!(
        owning_workspace_root(Path::new("/other/a.rs"), &roots),
        None
    );
}

#[test]
fn discover_git_repository_walks_ancestors_and_skips_submodules() {
    let (root, _temp) = test_git_repo();
    let expected = canonical_path(&root);
    let nested = root.join("src/deep/nested");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(
        discover_git_repository(&nested)
            .unwrap()
            .unwrap()
            .working_directory(),
        expected
    );

    // 子模块 .git 文件应跳过并向上命中外层仓库。
    let submodule = root.join("submodule");
    fs::create_dir_all(&submodule).unwrap();
    fs::write(
        submodule.join(".git"),
        "gitdir: ../.git/modules/submodule\n",
    )
    .unwrap();
    assert_eq!(
        discover_git_repository(&submodule)
            .unwrap()
            .unwrap()
            .working_directory(),
        expected
    );

    let outside = tempfile::tempdir().unwrap();
    assert!(discover_git_repository(outside.path()).unwrap().is_none());
    assert!(discover_repositories(outside.path()).unwrap().is_empty());
}

#[test]
fn discover_and_find_repositories_dedup_prepend_ancestor_and_skip_heavy_dirs() {
    let (root, _temp) = test_git_repo();
    let expected_root = canonical_path(&root);

    // 单仓库不重复；重叠多根按仓库去重。
    let plain_sub = root.join("plain");
    fs::create_dir_all(&plain_sub).unwrap();
    let dedup = discover_repositories(&root).unwrap();
    assert_eq!(dedup.len(), 1);
    assert_eq!(dedup[0].working_directory(), expected_root.as_path());
    let multi = discover_repositories_for_roots(&[absolute(&root), absolute(&plain_sub)]).unwrap();
    assert_eq!(multi.len(), 1);
    assert_eq!(multi[0].working_directory(), expected_root.as_path());

    // 含嵌套仓库 + node_modules 忽略目录。
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    run_git(&nested, &["init", "-q"]);
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    run_git(&root.join("node_modules/pkg"), &["init", "-q"]);

    let found = find_git_repositories(&root).unwrap();
    assert_eq!(found.len(), 2);
    let work_dirs: Vec<_> = found.iter().map(|r| r.working_directory()).collect();
    assert!(work_dirs.contains(&expected_root.as_path()));
    assert!(work_dirs.contains(&canonical_path(&nested).as_path()));

    let discovered = discover_repositories(&root).unwrap();
    assert_eq!(discovered.len(), 2);
    assert_eq!(discovered[0].working_directory(), expected_root.as_path());

    // 非仓库子目录位于外层仓库内且包含嵌套仓库：外层祖先前置。
    let proj = root.join("proj");
    let proj_nested = proj.join("inner");
    fs::create_dir_all(&proj_nested).unwrap();
    run_git(&proj_nested, &["init", "-q"]);
    let with_ancestor = discover_repositories(&proj).unwrap();
    assert_eq!(with_ancestor.len(), 2);
    assert_eq!(
        with_ancestor[0].working_directory(),
        expected_root.as_path()
    );
}

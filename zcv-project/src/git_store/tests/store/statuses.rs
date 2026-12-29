use std::fs;

use gpui::TestAppContext;
use zcv_git::FileStatus;

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

impl GitStore {
    fn status_for_directory(&self, path: &Path) -> Option<FileStatus> {
        self.status_index
            .status_for_directory(&normalize_for_comparison(path).unwrap())
    }
}

#[gpui::test]
fn diff_stat_for_repository_merges_staged_and_unstaged(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n").unwrap();
    let store = scanned_store(vec![root.clone()], cx);
    let total = store.read_with(cx, |s, _| {
        s.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert_eq!((total.added, total.deleted), (1, 1));

    run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n第三行\n").unwrap();
    store.update(cx, |s, cx| s.schedule_scan(cx));
    cx.run_until_parked();
    store.read_with(cx, |s, _| {
        let total = s.diff_stat_for_repository(absolute(root.clone()).as_path());
        assert_eq!((total.added, total.deleted), (2, 1));
        assert_eq!(s.current_branch(), Some("master"));
    });
}

#[gpui::test]
fn status_for_directory_aggregates_children(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    run_git(&root, &["add", "src/main.rs"]);
    run_git(&root, &["commit", "-q", "-m", "add src"]);
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();

    let store = scanned_store(vec![root.clone()], cx);
    assert!(
        store
            .read_with(cx, |s, _| s.status_for_directory(&root.join("empty")))
            .is_none()
    );

    fs::write(root.join("src/main.rs"), "fn main() { println!(); }\n").unwrap();
    refresh_paths(&store, &[root.join("src/main.rs")], cx);
    assert!(
        store
            .read_with(cx, |s, _| s.status_for_directory(&root.join("src")))
            .is_some_and(|st| st.is_modified())
    );

    fs::write(root.join("docs/note.md"), "note\n").unwrap();
    refresh_paths(&store, &[root.join("docs/note.md")], cx);
    assert!(matches!(
        store.read_with(cx, |s, _| s.status_for_directory(&root.join("docs"))),
        Some(FileStatus::Untracked)
    ));

    // modified 优先于 untracked。
    fs::write(root.join("src/scratch.rs"), "x\n").unwrap();
    refresh_paths(&store, &[root.join("src/scratch.rs")], cx);
    assert!(
        store
            .read_with(cx, |s, _| s.status_for_directory(&root.join("src")))
            .is_some_and(|st| st.is_modified())
    );
}

#[gpui::test]
fn ignored_directory_and_child_status_propagation(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "node_modules/\ntmp/\n.DS_Store\n").unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), "x\n").unwrap();
    fs::create_dir_all(root.join("tmp/empty")).unwrap();
    let tmp_file = root.join("tmp/x.txt");
    fs::write(&tmp_file, "x\n").unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets/.DS_Store"), "x").unwrap();
    fs::write(root.join("assets/logo.png"), "x").unwrap();
    run_git(&root, &["add", "assets/logo.png"]);
    run_git(&root, &["commit", "-q", "-m", "add assets"]);

    let store = scanned_store(vec![root.clone()], cx);
    store.read_with(cx, |s, _| {
        // 被忽略目录自身及其子树后代均继承忽略状态。
        assert!(
            s.status_for_directory(&root.join("node_modules"))
                .is_some_and(|st| st.is_ignored())
        );
        assert!(
            s.status_for_directory(&root.join("tmp"))
                .is_some_and(|st| st.is_ignored())
        );
        assert!(
            s.status_for_path(&tmp_file)
                .map(|e| e.status)
                .is_some_and(|st| st.is_ignored())
        );
        assert!(
            s.status_for_directory(&root.join("tmp/empty"))
                .is_some_and(|st| st.is_ignored())
        );
        // 仅含被忽略子项（如 .DS_Store）的普通目录不应淡显。
        assert!(s.status_for_directory(&root.join("assets")).is_none());
    });

    // 普通目录子项修改后显示修改状态；普通未跟踪文件不受忽略目录影响。
    fs::write(root.join("assets/logo.png"), "x\nx\n").unwrap();
    fs::write(root.join("scratch.txt"), "x\n").unwrap();
    refresh_paths(
        &store,
        &[root.join("assets/logo.png"), root.join("scratch.txt")],
        cx,
    );
    store.read_with(cx, |s, _| {
        assert!(
            s.status_for_directory(&root.join("assets"))
                .is_some_and(|st| st.is_modified())
        );
        assert!(matches!(
            s.status_for_path(&root.join("scratch.txt"))
                .map(|e| e.status),
            Some(FileStatus::Untracked)
        ));
    });
}

#[gpui::test]
fn status_entries_are_scoped_to_their_owning_repository(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    run_git(&nested, &["init", "-q", "-b", "feature"]);
    fs::write(nested.join("new.txt"), "嵌套未跟踪\n").unwrap();

    let store = scanned_store(vec![root.clone()], cx);
    let outer_paths: Vec<_> = store.read_with(cx, |s, _| {
        s.statuses_for_repository(absolute(root).as_path())
            .map(|(p, _)| p.clone())
            .collect()
    });
    assert!(
        outer_paths
            .iter()
            .all(|p| p.as_str() != "nested" && !p.as_str().starts_with("nested/"))
    );

    let nested_paths: Vec<_> = store.read_with(cx, |s, _| {
        s.statuses_for_repository(absolute(nested).as_path())
            .map(|(p, _)| p.clone())
            .collect()
    });
    assert!(nested_paths.iter().any(|p| p.as_str() == "new.txt"));
}

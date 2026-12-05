use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_git::FileStatus;

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo};

impl GitStore {
    fn status_for_directory(&self, path: &Path) -> Option<FileStatus> {
        self.status_index
            .status_for_directory(&normalize_for_comparison(path).expect("测试路径必须可归一化"))
    }
}

#[gpui::test]
fn diff_stat_for_repository_merges_staged_and_unstaged(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    // 先做一次未暂存修改（1 增 1 删：改写第二行内容）。
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n").expect("应写入文件");
    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let total = cx.read_entity(&git_store, |store, _| {
        store.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert_eq!((total.added, total.deleted), (1, 1), "未暂存 1 增 1 删");

    // 暂存后再次修改：staged 与 unstaged 各计一份，合并计数。
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行（改）\n第三行\n").expect("应写入文件");
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();
    let total = cx.read_entity(&git_store, |store, _| {
        store.diff_stat_for_repository(absolute(root.clone()).as_path())
    });
    assert_eq!((total.added, total.deleted), (2, 1), "暂存与未暂存合并计数");

    let branch = cx.read_entity(&git_store, |store, _| {
        store.current_branch().map(str::to_string)
    });
    assert_eq!(branch.as_deref(), Some("master"));
}

#[gpui::test]
fn status_for_directory_aggregates_children(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("应创建文件");
    run_git(&root, &["add", "src/main.rs"]);
    run_git(&root, &["commit", "-q", "-m", "add src"]);
    fs::create_dir_all(root.join("docs")).expect("应创建目录");
    fs::create_dir_all(root.join("empty")).expect("应创建目录");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 空目录：无子项 → None。
    assert!(
        cx.read_entity(&git_store, |store, _| store
            .status_for_directory(&root.join("empty")))
            .is_none()
    );

    // src 下出现已修改文件 → 目录聚合为 Modified。
    fs::write(root.join("src/main.rs"), "fn main() { println!(); }\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("src/main.rs")], cx)
    });
    cx.run_until_parked();
    let src = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("src"))
    });
    assert!(src.is_some_and(|status| status.is_modified()));

    // docs 下只有未跟踪文件 → 目录聚合为 Untracked（优先级低于 modified）。
    fs::write(root.join("docs/note.md"), "note\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("docs/note.md")], cx)
    });
    cx.run_until_parked();
    let docs = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("docs"))
    });
    assert!(docs.is_some_and(|status| matches!(status, FileStatus::Untracked)));
    // 同一目录下 modified 与 untracked 并存：modified 优先（优先级更高）。
    fs::write(root.join("src/scratch.rs"), "x\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("src/scratch.rs")], cx)
    });
    cx.run_until_parked();
    let src = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("src"))
    });
    assert!(
        src.is_some_and(|status| status.is_modified()),
        "modified 应优先于 untracked"
    );
}

#[gpui::test]
fn status_for_directory_returns_ignored_for_ignored_directory(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    fs::create_dir_all(root.join("node_modules/pkg")).expect("应创建目录");
    fs::write(root.join("node_modules/pkg/index.js"), "x\n").expect("应创建文件");
    fs::write(root.join(".gitignore"), "node_modules/\n").expect("应写入 .gitignore");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("node_modules"))
    });
    assert!(status.is_some_and(|status| status.is_ignored()));
}

#[gpui::test]
fn ignored_children_do_not_taint_directory_status(cx: &mut TestAppContext) {
    // 回归：目录内的忽略文件（如 .DS_Store）不应让目录本身淡显。
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), ".DS_Store\n").expect("应写入 .gitignore");
    fs::create_dir_all(root.join("assets")).expect("应创建目录");
    fs::write(root.join("assets/.DS_Store"), "x").expect("应创建忽略文件");
    fs::write(root.join("assets/logo.png"), "x").expect("应创建文件");
    run_git(&root, &["add", "assets/logo.png"]);
    run_git(&root, &["commit", "-q", "-m", "add assets"]);

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 目录自身未被忽略（无 `!! assets/` 条目），子项只有 Ignored → None。
    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("assets"))
    });
    assert!(
        status.is_none(),
        "仅有忽略子项的目录不应淡显，实际 {status:?}"
    );

    // 子项出现修改后，忽略文件不参与聚合，目录仍显示修改状态。
    fs::write(root.join("assets/logo.png"), "x\nx\n").expect("应修改文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("assets/logo.png")], cx)
    });
    cx.run_until_parked();
    let status = cx.read_entity(&git_store, |store, _| {
        store.status_for_directory(&root.join("assets"))
    });
    assert!(status.is_some_and(|status| status.is_modified()));
}

#[gpui::test]
fn ignored_directory_status_propagates_to_descendants(cx: &mut TestAppContext) {
    // `--ignored=matching` 对整棵被忽略子树只报告目录级条目（如 `!! tmp/`），子树内的文件与目录无条目；
    // 查询时应沿祖先链继承忽略状态。
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "tmp/\n").expect("应写入 .gitignore");
    fs::create_dir_all(root.join("tmp")).expect("应创建 tmp 目录");
    let file = root.join("tmp/x.txt");
    fs::write(&file, "x\n").expect("应创建被忽略文件");
    let empty_dir = root.join("tmp/empty");
    fs::create_dir_all(&empty_dir).expect("应创建被忽略目录");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    // 目录级忽略条目本身。
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_directory(&root.join("tmp"))
        })
        .is_some_and(|status| status.is_ignored())
    );
    // 子树内文件与空目录继承忽略状态。
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_path(&file).map(|entry| entry.status)
        })
        .is_some_and(|status| status.is_ignored())
    );
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store.status_for_directory(&empty_dir)
        })
        .is_some_and(|status| status.is_ignored())
    );
    // 非忽略路径不受影响（普通未跟踪文件仍为 Untracked）。
    fs::write(root.join("scratch.txt"), "x\n").expect("应创建文件");
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join("scratch.txt")], cx)
    });
    cx.run_until_parked();
    assert!(
        cx.read_entity(&git_store, |store, _| {
            store
                .status_for_path(&root.join("scratch.txt"))
                .map(|entry| entry.status)
        })
        .is_some_and(|status| matches!(status, FileStatus::Untracked))
    );
}

#[gpui::test]
fn status_entries_are_scoped_to_their_owning_repository(cx: &mut TestAppContext) {
    let (root, _temp) = test_git_repo();
    let nested = root.join("nested");
    fs::create_dir(&nested).expect("应创建嵌套仓库目录");
    run_git(&nested, &["init", "-q", "-b", "feature"]);
    fs::write(nested.join("new.txt"), "嵌套未跟踪\n").expect("应写入嵌套未跟踪文件");

    let git_store =
        cx.update(|cx| cx.new(|cx| GitStore::new(vec![root.clone()], test_registry(), cx)));
    cx.update_entity(&git_store, |store, cx| store.schedule_scan(cx));
    cx.run_until_parked();

    let outer = absolute(root.clone());
    let outer_paths = cx.read_entity(&git_store, |store, _| {
        store
            .statuses_for_repository(outer.as_path())
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        outer_paths
            .iter()
            .all(|path| !path.as_path().starts_with("nested")),
        "外层仓库不能包含嵌套仓库的状态：{outer_paths:?}"
    );

    let nested_workdir = absolute(nested.clone());
    let nested_paths = cx.read_entity(&git_store, |store, _| {
        store
            .statuses_for_repository(nested_workdir.as_path())
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        nested_paths
            .iter()
            .any(|path| path.as_path() == Path::new("new.txt")),
        "嵌套仓库应包含自己的未跟踪文件：{nested_paths:?}"
    );
}

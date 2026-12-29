use std::{fs, path::PathBuf};

use gpui::{AppContext as _, Entity, TestAppContext};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, SearchQuery, TextRange};

use crate::{
    Project,
    search::FileSearchResult,
    test_support::{run_git, test_project},
};

fn setup_root(cx: &mut TestAppContext) -> (tempfile::TempDir, PathBuf) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    (dir, root)
}

async fn collect_search(
    project: &Entity<Project>,
    query: SearchQuery,
    cx: &mut TestAppContext,
) -> Vec<FileSearchResult> {
    let stream = project.update(cx, |project, cx| project.search(query, cx));
    let mut results = Vec::new();
    while let Ok(item) = stream.rx.recv().await {
        results.push(item);
    }
    stream.task.await;
    results
}

fn match_count(results: &[FileSearchResult]) -> usize {
    results
        .iter()
        .flat_map(|file| file.excerpts.iter().map(|e| e.matches.len()))
        .sum()
}

fn text_query(query: &str) -> SearchQuery {
    SearchQuery {
        query: query.to_owned(),
        ..Default::default()
    }
}

#[gpui::test]
async fn searches_file_contents_in_natural_path_order(cx: &mut TestAppContext) {
    let (_dir, root) = setup_root(cx);
    fs::create_dir_all(root.join("src")).unwrap();
    for (rel, body) in [
        ("src/a.rs", "first\nneedle one\nlast\n"),
        ("src/b.rs", "needle two\n"),
        ("src/c.rs", "nothing\n"),
        ("file10.txt", "needle\n"),
        ("file2.txt", "needle\n"),
    ] {
        fs::write(root.join(rel), body).unwrap();
    }

    let project = test_project(root, cx);
    let results = collect_search(&project, text_query("needle"), cx).await;
    assert_eq!(results.len(), 4);
    assert_eq!(match_count(&results), 4);
    assert_eq!(
        results
            .iter()
            .map(|f| f.display_path.relative().as_str())
            .collect::<Vec<_>>(),
        ["file2.txt", "file10.txt", "src/a.rs", "src/b.rs"]
    );
    assert!(
        results
            .iter()
            .all(|f| f.excerpts.iter().any(|e| e.matches.len() == 1))
    );
}

#[gpui::test]
async fn search_honors_exclusions_and_rejects_invalid_regex(cx: &mut TestAppContext) {
    let (_dir, root) = setup_root(cx);
    fs::create_dir_all(root.join("target")).unwrap();
    fs::write(root.join("target/hidden.txt"), "needle").unwrap();
    fs::write(root.join("visible.txt"), "needle").unwrap();

    let project = test_project(root.clone(), cx);
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/target".to_owned()],
        ..UserSettings::default()
    }));
    cx.run_until_parked();

    let files = project
        .read_with(cx, |p, cx| p.searchable_file_paths(cx))
        .await;
    assert_eq!(files, vec![root.join("visible.txt")]);

    let results = collect_search(&project, text_query("needle"), cx).await;
    assert_eq!(results.len(), 1);
    assert_eq!(match_count(&results), 1);

    let invalid = collect_search(
        &project,
        SearchQuery {
            query: "(".to_owned(),
            regex: true,
            ..Default::default()
        },
        cx,
    )
    .await;
    assert!(invalid.is_empty());
}

/// 回归：未打开文件先被搜索解码时须走 Project 文件边界剥离 BOM，与 open_buffer 一致。
#[gpui::test]
async fn search_decodes_unopened_files_through_the_project_boundary(cx: &mut TestAppContext) {
    let (_dir, root) = setup_root(cx);
    let path = root.join("bom.txt");
    fs::write(&path, b"\xEF\xBB\xBFneedle\n").unwrap();

    let project = test_project(root, cx);
    let results = collect_search(&project, text_query("needle"), cx).await;
    assert_eq!(results.len(), 1);
    let matched = results[0].excerpts[0].matches[0];
    assert_eq!((matched.start().get(), matched.end().get()), (0, 6));

    let buffer = project
        .update(cx, |p, cx| p.open_buffer(&path, cx))
        .unwrap();
    let snapshot = cx.read_entity(&buffer, |b, _| b.text_snapshot());
    let text = snapshot
        .slice_text(TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).unwrap())
        .unwrap()
        .to_string();
    assert_eq!(text, "needle\n");
    assert!(!text.starts_with('\u{FEFF}'));
}

#[gpui::test]
async fn git_search_skips_ignored_build_outputs(cx: &mut TestAppContext) {
    let (_dir, root) = setup_root(cx);
    run_git(&root, &["init", "--quiet"]);
    fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    fs::write(root.join("visible.md"), "文本引擎\n").unwrap();
    fs::create_dir_all(root.join("target/deep")).unwrap();
    fs::write(root.join("target/deep/generated.txt"), "生成引擎\n").unwrap();

    let project = test_project(root, cx);
    let results = collect_search(&project, text_query("引擎"), cx).await;
    assert_eq!(results.len(), 1);
    assert_eq!(match_count(&results), 1);
}

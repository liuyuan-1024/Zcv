use crate::{
    Project,
    search::{FileSearchResult, SearchQuery},
    test_support::test_project,
};
use gpui::{AppContext as _, Entity, TestAppContext};
use std::{fs, path::PathBuf, process::Command};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, TextRange};

/// 收集一次流式搜索的全部命中（直到后台关闭通道）。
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
        .flat_map(|file| file.excerpts.iter().map(|excerpt| excerpt.matches.len()))
        .sum()
}

#[gpui::test]
async fn file_candidates_share_project_search_exclusions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    fs::create_dir_all(root.join("target")).expect("应创建排除目录");
    fs::create_dir_all(root.join("src")).expect("应创建源码目录");
    fs::write(root.join("target/hidden.rs"), "hidden").expect("应创建排除文件");
    fs::write(root.join("src/main.rs"), "main").expect("应创建源码文件");

    let project = test_project(root.clone(), cx);
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/target".to_owned()],
        ..UserSettings::default()
    }));
    cx.run_until_parked();
    let files = project.read_with(cx, |project, cx| project.searchable_file_paths(cx));
    assert_eq!(files.await, vec![root.join("src/main.rs")]);
}

#[gpui::test]
async fn searches_file_contents_and_builds_ordered_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    fs::create_dir_all(root.join("src")).expect("应创建源码目录");
    fs::write(root.join("src/a.rs"), "first\nneedle one\nlast\n").expect("应创建文件");
    fs::write(root.join("src/b.rs"), "needle two\n").expect("应创建文件");
    fs::write(root.join("src/c.rs"), "nothing\n").expect("应创建文件");

    let project = test_project(root, cx);
    let results = collect_search(
        &project,
        SearchQuery {
            query: "needle".to_string(),
            ..Default::default()
        },
        cx,
    )
    .await;

    assert_eq!(results.len(), 2);
    assert_eq!(match_count(&results), 2);
    assert_eq!(
        results
            .iter()
            .map(|file| file.display_path.relative().as_path().to_path_buf())
            .collect::<Vec<_>>(),
        vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")],
        "并行扫描必须仍按工作区路径顺序交付结果"
    );
    assert!(
        results.iter().all(|file| file
            .excerpts
            .iter()
            .any(|excerpt| excerpt.matches.len() == 1)),
        "每个文件应产出带单个命中的上下文块"
    );
}

#[gpui::test]
async fn search_results_follow_natural_project_path_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    fs::write(root.join("file10.txt"), "needle\n").expect("应创建文件");
    fs::write(root.join("file2.txt"), "needle\n").expect("应创建文件");
    let project = test_project(root, cx);

    let results = collect_search(
        &project,
        SearchQuery {
            query: "needle".to_string(),
            ..Default::default()
        },
        cx,
    )
    .await;
    assert_eq!(
        results
            .iter()
            .map(|file| file.display_path.relative().as_path().to_path_buf())
            .collect::<Vec<_>>(),
        vec![PathBuf::from("file2.txt"), PathBuf::from("file10.txt")],
        "搜索流须与组合文档的自然路径顺序一致"
    );
}

#[gpui::test]
async fn honors_exclusions_and_reports_invalid_regex(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    fs::create_dir_all(root.join("target")).expect("应创建排除目录");
    fs::write(root.join("target/hidden.txt"), "needle").expect("应创建文件");
    fs::write(root.join("visible.txt"), "needle").expect("应创建文件");

    let project = test_project(root, cx);
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/target".to_owned()],
        ..UserSettings::default()
    }));
    cx.run_until_parked();
    let results = collect_search(
        &project,
        SearchQuery {
            query: "needle".to_string(),
            ..Default::default()
        },
        cx,
    )
    .await;
    assert_eq!(results.len(), 1);
    assert_eq!(match_count(&results), 1);

    // 非法正则不产出任何命中，流正常关闭且不 panic。
    let invalid = collect_search(
        &project,
        SearchQuery {
            query: "(".to_string(),
            regex: true,
            ..Default::default()
        },
        cx,
    )
    .await;
    assert!(invalid.is_empty());
}

/// 回归（E-G）：未被打开的文件先被项目搜索解码时，必须走 Project 文件边界，
/// 与 `open_buffer` 首次打开一致地剥离 BOM，而不是绕过解码边界保留 U+FEFF。
#[gpui::test]
async fn search_decodes_unopened_files_through_the_project_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    let path = root.join("bom.txt");
    fs::write(&path, b"\xEF\xBB\xBFneedle\n").expect("应创建带 BOM 的文件");

    let project = test_project(root, cx);
    // 搜索是该路径的首个物化者：命中范围必须相对剥离 BOM 后的文本。
    let results = collect_search(
        &project,
        SearchQuery {
            query: "needle".to_string(),
            ..Default::default()
        },
        cx,
    )
    .await;
    assert_eq!(results.len(), 1);
    let matched = results[0].excerpts[0].matches[0];
    assert_eq!(
        (matched.start().get(), matched.end().get()),
        (0, 6),
        "搜索必须先剥离 BOM，命中从文本首字符开始"
    );

    // 权威文档仍由 Project 文件边界创建；内容与搜索使用的文本一致。
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .expect("应打开带 BOM 的文件");
    let snapshot = cx.read_entity(&buffer, |buffer, _cx| buffer.text_snapshot());
    let full = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("全文范围必须有效");
    let text = snapshot
        .slice_text(full)
        .expect("文本快照必须可切片")
        .to_string();
    assert_eq!(text, "needle\n", "权威文档应剥离 BOM 且与搜索视图一致");
    assert!(!text.starts_with('\u{FEFF}'));
}

#[gpui::test]
async fn git_search_skips_ignored_build_outputs(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("项目根应可规范化")
        .into_path_buf();
    assert!(
        Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status()
            .expect("测试环境应能启动 git")
            .success()
    );
    fs::write(root.join(".gitignore"), "/target/\n").expect("应创建 .gitignore");
    fs::write(root.join("visible.md"), "文本引擎\n").expect("应创建可搜索文件");
    fs::create_dir_all(root.join("target/deep")).expect("应创建忽略目录");
    fs::write(root.join("target/deep/generated.txt"), "生成引擎\n").expect("应创建被忽略文件");

    let project = test_project(root, cx);
    let results = collect_search(
        &project,
        SearchQuery {
            query: "引擎".to_string(),
            ..Default::default()
        },
        cx,
    )
    .await;

    assert_eq!(results.len(), 1);
    assert_eq!(match_count(&results), 1);
}

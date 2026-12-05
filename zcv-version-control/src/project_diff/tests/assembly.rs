use std::fs;

use gpui::TestAppContext;

use zcv_multi_buffer::{ExcerptDiffKind, MultiBufferOffset};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, TextRange};

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn project_diff_keeps_hunk_interest_while_its_multibuffer_is_empty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("tracked.txt");
    fs::write(&path, "line0\nline1\nline2\n原内容\nline4\nline5\nline6\n").expect("应创建文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&path, "line0\nline1\nline2\n新内容\nline4\nline5\nline6\n").expect("应修改文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));

    // DiffView 创建时 MultiBuffer 仍为空，但应立即向 GitStore 声明文件 hunk 需求。
    cx.run_until_parked();
    cx.run_until_parked();

    cx.update_entity(&view, |view, cx| {
        let multi_buffer = view.multi_buffer(cx).expect("项目差异应提供组合文档");
        let text = String::from_utf8(
            multi_buffer.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("投影文本应为 UTF-8");
        assert_eq!(text, "line1\nline2\n原内容\n新内容\nline4\nline5\n");
        assert_eq!(
            multi_buffer.update(cx, display_hunks).len(),
            1,
            "组合文档最初为空时，GitStore 的 hunk 请求仍应产出可见 hunk"
        );
    });
}

/// 端到端：git 删除文件中间一行后，展开的旧侧行保持原始位置；折叠时只移除旧侧内容。
#[gpui::test]
fn deleted_middle_row_projects_to_its_original_position(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("readme.md");
    let original = (1..=20)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>();
    fs::write(&path, original.join("\n")).expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    // 删除第 17 行（1-based）。
    let mut changed = original.clone();
    changed.remove(16);
    fs::write(&path, changed.join("\n")).expect("应写入删除后的文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    // 默认只显示 hunk 上下各两行上下文，并将被删旧侧行放回原始位置。
    cx.update_entity(&view, |view, cx| {
        let text = String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("投影应为 UTF-8");
        let text_lines = text.lines().collect::<Vec<_>>();
        assert_eq!(text_lines.len(), 5, "展开后只显示 hunk 与两行上下文");
        assert_eq!(text_lines[0], "line 15", "上下文从 hunk 前两行开始");
        assert_eq!(text_lines[1], "line 16", "第 16 行顺序保持");
        assert_eq!(
            text_lines[2], "line 17",
            "被删行应投影到 line 16 之后（原始位置）"
        );
        assert_eq!(text_lines[3], "line 18", "被删行后的行顺序保持");
        assert_eq!(text_lines[4], "line 19", "上下文包含 hunk 后两行");
    });

    // 折叠删除块时旧侧内容消失，不在人为插入占位行。
    cx.update_entity(&view, |view, cx| {
        let editor = view.editor.clone();
        editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    });
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        let text = String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("投影应为 UTF-8");
        let text_lines = text.lines().collect::<Vec<_>>();
        assert_eq!(text_lines.len(), 4, "折叠后仍只显示 hunk 上下文：{text:?}");
        assert!(!text_lines.contains(&"line 17"), "折叠后旧侧行应消失");
        assert_eq!(text_lines[0], "line 15", "折叠后仍从两行上下文开始");
        assert_eq!(text_lines[1], "line 16", "折叠后第 16 行保持");
        assert_eq!(text_lines[2], "line 18", "折叠后原第 18 行紧随第 16 行");
        assert_eq!(text_lines[3], "line 19", "折叠后保留 hunk 后两行上下文");
        // 折叠删除块保留一个 hunk（显示坐标为组合坐标，不在此断言源行号）。
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 1, "应保留一个删除 hunk");
    });
}

#[gpui::test]
fn git_status_drives_one_ordered_excerpt_per_changed_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("deleted.txt"), "将被删除\n").expect("应创建文件");
    fs::write(
        root.join("modified.txt"),
        "line0\nline1\nline2\nline3\n修改前\nline5\nline6\nline7\n",
    )
    .expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::remove_file(root.join("deleted.txt")).expect("应删除文件");
    fs::write(
        root.join("modified.txt"),
        "line0\nline1\nline2\nline3\n修改后\nline5\nline6\nline7\n",
    )
    .expect("应修改文件");
    fs::write(root.join("untracked.txt"), "新增\n").expect("应创建未跟踪文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    let (paths, text) = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let paths = snapshot
            .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=snapshot.len_bytes())
            .map(|boundary| {
                boundary
                    .next()
                    .path()
                    .file_name()
                    .expect("变更应有文件名")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        (paths, String::from_utf8(snapshot.text_bytes()).unwrap())
    });
    assert_eq!(paths, vec!["deleted.txt", "modified.txt", "untracked.txt"]);
    assert_eq!(
        text,
        "将被删除\n\nline2\nline3\n修改前\n修改后\nline5\nline6\n\n新增\n"
    );
}

/// 从删除输出区域打开文件时，换算到工作区文件中的真实行列。
#[gpui::test]
fn deleted_output_region_maps_to_working_tree_hunk_position(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let modified_path = root.join("modified.txt");
    fs::write(
        &modified_path,
        "line0\nline1\nline2\nline3\n修改前\nline5\nline6\nline7\n",
    )
    .expect("应创建文件");
    fs::write(root.join("removed.txt"), "将被删除\n").expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    // 工作区：修改第 5 行（0-based 4），并删除 removed.txt。
    fs::write(
        &modified_path,
        "line0\nline1\nline2\nline3\n修改后\nline5\nline6\nline7\n",
    )
    .expect("应修改文件");
    fs::remove_file(root.join("removed.txt")).expect("应删除文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    // 工作区文件文本（与磁盘内容一致），供换算钳制行列。
    let working_text = Buffer::from_text(
        "line0\nline1\nline2\nline3\n修改后\nline5\nline6\nline7\n".to_owned(),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建")
    .snapshot();

    cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        // 删除区域首行（旧侧 "修改前"）→ 工作区第 5 行（0-based 4）。
        let modified_region = snapshot
            .regions_for_path(&modified_path)
            .find(|region| region.diff_kind() == Some(ExcerptDiffKind::Deleted))
            .expect("修改行应有删除输出区域");
        let location = ExcerptLocation {
            path: modified_path.clone(),
            source_range: modified_region.source_range(),
        };
        let target = view
            .deleted_navigation_target(&location, &working_text, cx)
            .expect("Deleted 片段应能换算到工作区行列");
        assert_eq!(target.0, modified_path);
        assert_eq!(target.1, 4, "修改行映射到工作区第 5 行（0-based 4）");
        assert_eq!(target.2, 0);
        // 行内位置：旧行 "修改前" 第 2 个字符（逻辑列 1）→ 工作区同列。
        let inner_location = ExcerptLocation {
            path: modified_path.clone(),
            source_range: TextRange::new(ByteOffset::new(27), ByteOffset::new(34))
                .expect("旧行内范围"),
        };
        let inner_target = view
            .deleted_navigation_target(&inner_location, &working_text, cx)
            .expect("Deleted 片段行内位置应能换算");
        assert_eq!(
            (inner_target.1, inner_target.2),
            (4, 1),
            "修订行内列应映射到工作区同列"
        );
        assert_eq!(
            modified_region.source_range(),
            TextRange::new(ByteOffset::new(24), ByteOffset::new(34),).expect("旧侧第 5 行范围"),
            "删除输出区域应覆盖被修改的旧行（含行尾换行）"
        );
        // 整文件删除：纯删除 hunk 的 range 为空，锚定到变更块起点（0-based 0）。
        let removed_region = snapshot
            .regions_for_path(&root.join("removed.txt"))
            .find(|region| region.diff_kind() == Some(ExcerptDiffKind::Deleted))
            .expect("删除文件应有删除输出区域");
        let removed_location = ExcerptLocation {
            path: removed_region.path().to_path_buf(),
            source_range: removed_region.source_range(),
        };
        // 已删除文件的工作区文本为空。
        let empty_text = Buffer::from_text(String::new(), BufferConfig::default())
            .expect("空 Buffer 应能创建")
            .snapshot();
        let removed_target = view
            .deleted_navigation_target(&removed_location, &empty_text, cx)
            .expect("删除片段应锚定到变更块起点");
        assert_eq!(removed_target.1, 0);
        assert_eq!(removed_target.2, 0);
    });
}

#[gpui::test]
fn unchanged_members_refresh_keeps_ready_documents_and_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let path = root.join("text.txt");
    fs::write(&path, "changed\n").unwrap();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    let (source, topology) = view.update(cx, |view, cx| {
        let source = view
            .file_buffers(cx)
            .into_iter()
            .find(|(_, file)| file == &path)
            .unwrap()
            .0;
        let topology = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx).topology_version());
        view.refresh_files(cx);
        assert_eq!(
            view.document.content(&path),
            Some(&FileContent::Text),
            "未变化的刷新不得退回加载页面"
        );
        (source, topology)
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.file_buffers(cx)
                .into_iter()
                .find(|(_, file)| file == &path)
                .unwrap()
                .0,
            source
        );
        assert_eq!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).topology_version()),
            topology
        );
    });
}

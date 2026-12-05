use std::fs;

use gpui::{AvailableSpace, TestAppContext, point, px};

use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};

#[gpui::test]
#[ignore]
fn project_tree_visible_render_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use std::time::Instant;

    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let project = test_project(root.clone(), cx);
    let (tree, visual) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    visual.run_until_parked();
    tree.update(&mut *visual, |tree, cx| {
        let rows = (0..8_192)
            .map(|index| ProjectTreeRow {
                path: abs(root.join(format!("file_{index:05}.rs"))),
                name: format!("file_{index:05}.rs"),
                depth: 1,
                is_dir: false,
                expanded: false,
                is_new: false,
                is_ignored: false,
                git_status: None,
            })
            .collect::<Vec<_>>();
        let mut state = tree.state.borrow_mut();
        state.replace_rows(rows);
        for index in (0..8_192).step_by(1_024) {
            let key = state.rows()[index].path.clone();
            state.toggle_selection(&key);
        }
        cx.notify();
    });
    let mut render = || {
        visual.draw(
            point(px(0.), px(0.)),
            gpui::size(
                AvailableSpace::Definite(px(400.)),
                AvailableSpace::Definite(px(600.)),
            ),
            |_, _| tree.clone().into_any_element(),
        );
    };
    for _ in 0..5 {
        render();
    }
    let mut samples = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        render();
        samples.push(start.elapsed().as_secs_f64() * 1_000.);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "项目树 8192 行 / 8 个标记，刷新中位数 {:.3} ms，范围 {:.3}..{:.3} ms",
        samples[15], samples[0], samples[29]
    );
}

#[test]
fn rows_are_cached_until_rebuild_reinjects_them() {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("cached.txt");
    fs::write(&file, "content").expect("应创建测试文件");
    let mut state = TreeState::new(|row: &ProjectTreeRow| Some(row.path.clone()));
    let rows = vec![
        ProjectTreeRow {
            path: abs(root.clone()),
            name: root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            depth: 0,
            is_dir: true,
            expanded: true,
            is_new: false,
            is_ignored: false,
            git_status: None,
        },
        ProjectTreeRow {
            path: abs(file.clone()),
            name: "cached.txt".to_string(),
            depth: 1,
            is_dir: false,
            expanded: false,
            is_new: false,
            is_ignored: false,
            git_status: None,
        },
    ];
    state.replace_rows(rows);

    // 渲染读取的是注入的缓存：文件系统变化不影响行模型。
    fs::remove_file(&file).expect("应删除测试文件");
    assert!(state.rows().iter().any(|row| row.path.as_path() == file));

    // 只有显式重建（由 ProjectTreePanel 调 worktree 遍历）才会反映文件系统。
    state.replace_rows(vec![ProjectTreeRow {
        path: abs(root),
        name: "root".to_string(),
        depth: 0,
        is_dir: true,
        expanded: true,
        is_new: false,
        is_ignored: false,
        git_status: None,
    }]);
    assert!(!state.rows().iter().any(|row| row.path.as_path() == file));
}

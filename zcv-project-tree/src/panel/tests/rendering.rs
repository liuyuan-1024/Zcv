use std::{fs, path::Path, time::Instant};

use gpui::{AvailableSpace, TestAppContext, point, px};

use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};

fn make_row(path: &Path, name: impl Into<String>, depth: usize, is_dir: bool) -> ProjectTreeRow {
    ProjectTreeRow {
        path: abs(path),
        name: name.into(),
        depth,
        is_dir,
        expanded: is_dir,
        is_new: false,
        is_ignored: false,
        git_status: None,
    }
}

#[gpui::test]
#[ignore]
fn project_tree_visible_render_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let project = test_project(root.clone(), cx);
    let (tree, visual) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    visual.run_until_parked();
    tree.update(&mut *visual, |tree, cx| {
        let rows = (0..8_192)
            .map(|i| {
                let name = format!("file_{i:05}.rs");
                make_row(&root.join(&name), name, 1, false)
            })
            .collect();
        let mut state = tree.state.borrow_mut();
        state.replace_rows(rows);
        for i in (0..8_192).step_by(1_024) {
            let key = state.rows()[i].path.clone();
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
    let mut samples = (0..30)
        .map(|_| {
            let start = Instant::now();
            render();
            start.elapsed().as_secs_f64() * 1_000.
        })
        .collect::<Vec<_>>();
    samples.sort_by(f64::total_cmp);
    println!(
        "项目树 8192 行 / 8 个标记，刷新中位数 {:.3} ms，范围 {:.3}..{:.3} ms",
        samples[15], samples[0], samples[29]
    );
}

#[test]
fn rows_are_cached_until_rebuild_reinjects_them() {
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let file = root.join("cached.txt");
    fs::write(&file, "content").unwrap();
    let mut state = TreeState::new(|row: &ProjectTreeRow| Some(row.path.clone()));
    state.replace_rows(vec![
        make_row(&root, "root", 0, true),
        make_row(&file, "cached.txt", 1, false),
    ]);

    // 渲染读取缓存：文件系统变化不影响行模型，直到显式重建。
    fs::remove_file(&file).unwrap();
    assert!(state.rows().iter().any(|r| r.path.as_path() == file));
    state.replace_rows(vec![make_row(&root, "root", 0, true)]);
    assert!(!state.rows().iter().any(|r| r.path.as_path() == file));
}

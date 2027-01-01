use std::fs;

use gpui::TestAppContext;
use tempfile::tempdir;
use zcv_editor::DiffLayout;
use zcv_project::ProjectDiffKind;
use zcv_settings::DiffViewStyle;

use super::support::{canonical_root, init_settings, open_diff, park, run_in};

#[gpui::test]
fn dual_mode_switches_between_unified_and_split_on_single_editor(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempdir().unwrap();
    let root = canonical_root(dir.path());
    run_in(&root, &["git", "init"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test"]);

    let file_path = root.join("sample.rs");
    fs::write(&file_path, "line1\nline2\nold_line\nline4\nline5\n").unwrap();
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-m", "initial"]);

    // 1 行旧内容替换为 4 行新内容。
    fs::write(
        &file_path,
        "line1\nline2\nnew_a\nnew_b\nnew_c\nnew_d\nline4\nline5\n",
    )
    .unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);

    // 默认上下对照（Unified）模式：单一 Editor 处于 Unified 布局，单流中包含旧侧删除行和新侧新增行。
    let editor_id = view.update(cx, |view, cx| {
        assert_eq!(view.effective_style(), DiffViewStyle::Unified);
        assert_eq!(view.editor.read(cx).diff_layout(cx), DiffLayout::Unified);
        let text = String::from_utf8(
            view.multi_buffer
                .update(cx, |b, cx| b.snapshot(cx).text_bytes()),
        )
        .unwrap();
        assert!(text.contains("old_line"));
        assert!(text.contains("new_a"));
        view.editor.entity_id()
    });

    // 切换到左右对比（Split）模式：原地复用同一个 Editor，工作区组合文档不再内联旧侧删除行。
    view.update(cx, |view, cx| {
        view.set_diff_view_style(DiffViewStyle::Split, cx);
    });
    park(cx);

    view.update(cx, |view, cx| {
        assert_eq!(view.effective_style(), DiffViewStyle::Split);
        assert_eq!(view.editor.entity_id(), editor_id);
        assert_eq!(view.editor.read(cx).diff_layout(cx), DiffLayout::Split);

        let right_text = String::from_utf8(
            view.multi_buffer
                .update(cx, |b, cx| b.snapshot(cx).text_bytes()),
        )
        .unwrap();
        assert!(right_text.contains("new_a"));
        assert!(right_text.contains("new_d"));
        assert!(!right_text.contains("old_line"));
    });

    // 连续来回切换多次，滚动位置必须严格可逆，不发生逐次漂移。
    let initial_scroll = view.read_with(cx, |view, cx| {
        view.editor
            .read(cx)
            .capture_scroll_preservation(cx)
            .map(|(_, top, _)| top)
    });
    for _ in 0..5 {
        view.update(cx, |view, cx| {
            view.set_diff_view_style(DiffViewStyle::Split, cx);
        });
        park(cx);
        view.update(cx, |view, cx| {
            view.set_diff_view_style(DiffViewStyle::Unified, cx);
        });
        park(cx);
    }
    let final_scroll = view.read_with(cx, |view, cx| {
        view.editor
            .read(cx)
            .capture_scroll_preservation(cx)
            .map(|(_, top, _)| top)
    });
    assert_eq!(
        final_scroll, initial_scroll,
        "连续反复切换上下/左右模式后滚动位置不得发生漂移"
    );
}

#[gpui::test]
fn split_mode_preserves_file_folding_and_narrow_fallback(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempdir().unwrap();
    let root = canonical_root(dir.path());
    run_in(&root, &["git", "init"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test"]);

    let file_path = root.join("main.rs");
    fs::write(&file_path, "fn main() {\n    println!(\"old\");\n}\n").unwrap();
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-m", "initial"]);
    fs::write(&file_path, "fn main() {\n    println!(\"new\");\n}\n").unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    view.update(cx, |view, cx| {
        view.set_diff_view_style(DiffViewStyle::Split, cx);
    });
    park(cx);

    // 单一 Editor 原生维护文件折叠状态，切换模式后保持一致。
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_file_folded(&file_path, true, cx)
        });
    });
    park(cx);
    view.read_with(cx, |view, cx| {
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 窄屏自动回退：列宽低于 minimum_split_diff_width（默认 100）时自动回退为 Unified，拉宽后自动恢复 Split。
    view.update(cx, |view, cx| {
        view.update_viewport_columns(60, cx);
    });
    park(cx);
    view.read_with(cx, |view, cx| {
        assert_eq!(view.effective_style(), DiffViewStyle::Unified);
        assert_eq!(view.editor.read(cx).diff_layout(cx), DiffLayout::Unified);
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    view.update(cx, |view, cx| {
        view.update_viewport_columns(140, cx);
    });
    park(cx);
    view.read_with(cx, |view, cx| {
        assert_eq!(view.effective_style(), DiffViewStyle::Split);
        assert_eq!(view.editor.read(cx).diff_layout(cx), DiffLayout::Split);
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
    });
}

#[gpui::test]
fn conflict_diff_view_stays_unified(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempdir().unwrap();
    let root = canonical_root(dir.path());
    run_in(&root, &["git", "init"]);

    let (_project, view) = open_diff(ProjectDiffKind::Conflict, root, cx);
    view.update(cx, |view, cx| {
        view.set_diff_view_style(DiffViewStyle::Split, cx);
        view.toggle_diff_view_style(cx);
        assert_eq!(view.effective_style(), DiffViewStyle::Unified);
        assert_eq!(view.editor.read(cx).diff_layout(cx), DiffLayout::Unified);
    });
}

#[gpui::test]
fn split_mode_renders_full_window_without_panic(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempdir().unwrap();
    let root = canonical_root(dir.path());
    run_in(&root, &["git", "init"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test"]);

    let file_path = root.join("sample.rs");
    fs::write(
        &file_path,
        "fn main() {\n    // 中文注释测试\n    let old_val = 1;\n    let removed = 2;\n    println!(\"{}\", old_val);\n}\n",
    )
    .unwrap();
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-m", "initial"]);

    fs::write(
        &file_path,
        "fn main() {\n    // 中文注释测试\n    let new_val = 100;\n    let extra = 200;\n    let more = 300;\n    println!(\"{}\", new_val);\n}\n",
    )
    .unwrap();

    struct DiffViewHost(gpui::Entity<super::super::DiffView>);
    impl gpui::Render for DiffViewHost {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            self.0.clone()
        }
    }

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let (_window_view, visual) = cx.add_window_view(|_, _| DiffViewHost(view.clone()));
    let draw_frame = |visual: &mut gpui::VisualTestContext| {
        visual.draw(
            gpui::point(gpui::px(0.), gpui::px(0.)),
            gpui::size(
                gpui::AvailableSpace::Definite(gpui::px(1200.)),
                gpui::AvailableSpace::Definite(gpui::px(700.)),
            ),
            |_, _| gpui::IntoElement::into_any_element(view.clone()),
        );
    };

    // 先绘制一帧 Unified。
    draw_frame(visual);

    // 切换为 Split 并绘制。
    visual.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_diff_view_style(DiffViewStyle::Split, cx);
        });
    });
    visual.run_until_parked();
    draw_frame(visual);

    // 再切回 Unified 并绘制。
    visual.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_diff_view_style(DiffViewStyle::Unified, cx);
        });
    });
    visual.run_until_parked();
    draw_frame(visual);
}

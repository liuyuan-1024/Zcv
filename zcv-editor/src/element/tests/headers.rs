use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext, Empty, MouseButton, TestAppContext};

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::{
    display_map::{
        DisplayBlockKind,
        test_support::{TextBlockSource, project_display_snapshot},
    },
    element::header::sticky_buffer_header_origin_y,
    view::EditorPresentation,
};

fn single_excerpt_multi(
    abs_path: PathBuf,
    display_path: PathBuf,
    text: &str,
    cx: &mut TestAppContext,
) -> gpui::Entity<MultiBuffer> {
    let source = lang_buffer(Some(abs_path), text, Arc::new(LanguageRegistry::new()), cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![
                ExcerptRange::new(
                    source,
                    MultiBufferRange::new(
                        MultiBufferOffset::ZERO,
                        MultiBufferOffset::new(text.len()),
                    )
                    .unwrap()
                    .into(),
                    Vec::new(),
                )
                .with_display_path(display_path),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    combined
}

#[gpui::test]
fn multibuffer_header_can_start_above_viewport(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = PathBuf::from("文档/引擎.md");
    let combined = single_excerpt_multi(path.clone(), path, "引擎\n", cx);
    let multi_snapshot = combined.update(cx, |combined, cx| combined.snapshot(cx));
    let display_snapshot = project_display_snapshot(cx, multi_snapshot.clone());

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let dimensions = GutterDimensions {
                crease_width: px(8.),
                left_padding: px(8.),
                right_padding: px(8.),
                width: px(56.),
                margin: px(3.),
            };
            let gutter_bounds = Bounds::new(point(px(0.), px(0.)), size(dimensions.width, px(80.)));
            // 视口从两行文件标题的第二行开始：起点位于 viewport 上方一行（合法负偏移）。
            let layout = layout_visible_lines(
                display_snapshot,
                None,
                EditorPresentation::new(&multi_snapshot, None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(59.), px(0.)), size(px(341.), px(80.))),
                        text_clip_bounds: Bounds::new(
                            point(px(56.), px(0.)),
                            size(px(344.), px(80.)),
                        ),
                        gutter: Some((gutter_bounds, dimensions)),
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::new(1),
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );

            assert_eq!(layout.blocks.len(), 1);
            assert_eq!(layout.blocks[0].row, DisplayRow::ZERO);
            assert_eq!(layout.blocks[0].origin.x, px(0.));
            assert_eq!(layout.blocks[0].origin.y, px(-20.));
            assert_eq!(layout.block_clip_bounds.size.width, px(400.));
            assert_eq!(layout.lines[0].line.text.as_str(), "引擎");
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn sticky_buffer_header_follows_visible_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let first = lang_buffer(
        Some(PathBuf::from("src/a.rs")),
        "a0\na1\na2\na3\na4\na5\na6\na7\n",
        registry.clone(),
        cx,
    );
    let second = lang_buffer(Some(PathBuf::from("src/b.rs")), "b0\nb1\n", registry, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(first.clone(), 0..2, cx),
                ExcerptRange::line_range(first, 5..7, cx),
            ],
            cx,
        );
        combined.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..2, cx)], cx);
    });
    cx.run_until_parked();

    let snap = combined.update(cx, |c, cx| c.snapshot(cx));
    let display = project_display_snapshot(cx, snap);
    let mut cursor = display.rows(DisplayRow::ZERO, display.line_count());
    let blocks: Vec<_> = iter::from_fn(|| cursor.next())
        .filter_map(|row| {
            row.block().map(|block| {
                (
                    row.index(),
                    block.kind,
                    block.source.text_excerpt().source_start_line(),
                )
            })
        })
        .collect();
    assert_eq!(
        blocks.iter().map(|(_, kind, _)| *kind).collect::<Vec<_>>(),
        vec![
            DisplayBlockKind::BufferHeader,
            DisplayBlockKind::ExcerptBoundary,
            DisplayBlockKind::ExcerptEnd,
            DisplayBlockKind::BufferHeader,
        ]
    );

    let first_header = display
        .sticky_buffer_header(DisplayRow::new(blocks[0].0.get() + FILE_HEADER_HEIGHT))
        .expect("第一个文件正文应有悬浮标题");
    assert_eq!(
        first_header.source.text_excerpt().path(),
        Path::new("src/a.rs")
    );
    assert_eq!(first_header.source.text_excerpt().source_start_line(), 1);

    let later_excerpt = display
        .sticky_buffer_header(blocks[1].0)
        .expect("同文件后续 excerpt 应更新悬浮标题目标");
    assert_eq!(
        later_excerpt.source.text_excerpt().path(),
        Path::new("src/a.rs")
    );
    assert_eq!(later_excerpt.source.text_excerpt().source_start_line(), 6);

    let second_header = display
        .sticky_buffer_header(blocks[3].0)
        .expect("到达下一个文件后应切换悬浮标题");
    assert_eq!(
        second_header.source.text_excerpt().path(),
        Path::new("src/b.rs")
    );
}

#[test]
fn next_file_header_pushes_sticky_header_out() {
    let start = DisplayRow::new(10);
    let next = Some(DisplayRow::new(12));
    assert_eq!(
        sticky_buffer_header_origin_y(px(100.), px(20.), start, px(0.), next),
        px(100.)
    );
    assert_eq!(
        sticky_buffer_header_origin_y(px(100.), px(20.), start, px(10.), next),
        px(90.)
    );
    assert_eq!(
        sticky_buffer_header_origin_y(px(100.), px(20.), start, px(10.), None),
        px(100.)
    );
}

#[gpui::test]
fn file_header_right_click_opens_context_menu_and_copies_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    #[cfg(target_os = "windows")]
    let abs_path = PathBuf::from(r"C:\workspace\src\main.rs");
    #[cfg(unix)]
    let abs_path = PathBuf::from("/workspace/src/main.rs");
    let combined = single_excerpt_multi(
        abs_path.clone(),
        PathBuf::from("src/main.rs"),
        "fn main() {}\n",
        cx,
    );

    let (_editor, cx) = cx.add_window_view(|_, cx| Editor::for_multi_buffer(combined, cx));
    cx.run_until_parked();

    let header_bounds = cx
        .debug_bounds("file-header")
        .expect("组合文档文件头应已布局");
    cx.simulate_mouse_down(
        header_bounds.center(),
        MouseButton::Right,
        gpui::Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| cx.read_from_clipboard()).is_none(),
        "右键文件头只应部署菜单，不应直接写入剪贴板"
    );

    // 菜单顺序：0=打开文件，1=复制绝对路径，2=复制相对路径，3=在系统文件管理器中打开。
    for (steps, expected) in [(2, abs_path.to_str()), (3, Some("src/main.rs"))] {
        if steps > 2 {
            cx.simulate_mouse_down(
                header_bounds.center(),
                MouseButton::Right,
                gpui::Modifiers::default(),
            );
            cx.run_until_parked();
        }
        for _ in 0..steps {
            cx.dispatch_action(zcv_actions::menu::SelectNext);
        }
        cx.dispatch_action(zcv_actions::menu::Confirm);
        cx.run_until_parked();
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), expected);
    }
}

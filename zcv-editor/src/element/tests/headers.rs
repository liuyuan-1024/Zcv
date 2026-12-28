use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext, Empty, MouseButton, TestAppContext};

use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::{super::*, support::*};
use crate::{
    display_map::{
        DisplayBlockKind,
        test_support::{TextBlockSource, project_display_snapshot},
    },
    element::header::sticky_buffer_header_origin_y,
    view::EditorPresentation,
};

#[gpui::test]
fn multibuffer_header_can_start_above_viewport(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "引擎\n";
    let source_text =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建源 Buffer");
    let source = cx.new({
        move |cx| {
            LanguageBuffer::new(
                source_text,
                Some(FileHandle::new(
                    PathBuf::from("文档/引擎.md"),
                    FileDiskState::Historic,
                )),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![
                ExcerptRange::new(
                    source,
                    MultiBufferRange::new(
                        MultiBufferOffset::ZERO,
                        MultiBufferOffset::new(text.len()),
                    )
                    .expect("片段范围应有效")
                    .into(),
                    Vec::new(),
                )
                .with_display_path(PathBuf::from("文档/引擎.md")),
            ],
            cx,
        );
    });
    cx.run_until_parked();

    let multi_snapshot = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx));
    let text_snapshot = multi_snapshot.clone();
    let display_snapshot = project_display_snapshot(cx, multi_snapshot);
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
            // 文件标题占两行。视口从标题的第二行开始时，标题真实起点在
            // viewport 上方一行；这是合法的负布局偏移，不能用 usize 相减。
            let layout = layout_visible_lines(
                display_snapshot,
                None,
                EditorPresentation::new(&text_snapshot, None),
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
    let first_text = "a0\na1\na2\na3\na4\na5\na6\na7\n";
    let first_buffer = Buffer::from_text(first_text.to_owned(), BufferConfig::default())
        .expect("应创建第一个源 Buffer");
    let first = cx.new(move |cx| {
        LanguageBuffer::new(
            first_buffer,
            Some(FileHandle::new(
                PathBuf::from("src/a.rs"),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });

    let second_text = "b0\nb1\n";
    let second_buffer = Buffer::from_text(second_text.to_owned(), BufferConfig::default())
        .expect("应创建第二个源 Buffer");
    let second = cx.new(move |cx| {
        LanguageBuffer::new(
            second_buffer,
            Some(FileHandle::new(
                PathBuf::from("src/b.rs"),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });

    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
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

    let snapshot = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx));
    let display = project_display_snapshot(cx, snapshot);
    let mut cursor = display.rows(DisplayRow::ZERO, display.line_count());
    let rows: Vec<_> = iter::from_fn(|| cursor.next()).collect();
    let blocks = rows
        .iter()
        .filter_map(|row| {
            row.block().map(|block| {
                (
                    row.index(),
                    block.kind,
                    block.source.text_excerpt().source_start_line(),
                )
            })
        })
        .collect::<Vec<_>>();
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
    let rel_path = PathBuf::from("src/main.rs");
    let source_text = Buffer::from_text("fn main() {}\n".to_owned(), BufferConfig::default())
        .expect("应创建源 Buffer");
    let source = cx.new({
        let abs_path = abs_path.clone();
        move |cx| {
            LanguageBuffer::new(
                source_text,
                Some(FileHandle::new(abs_path, FileDiskState::Historic)),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![
                ExcerptRange::new(
                    source,
                    MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(13))
                        .expect("片段范围应有效")
                        .into(),
                    Vec::new(),
                )
                .with_display_path(rel_path.clone()),
            ],
            cx,
        );
    });
    cx.run_until_parked();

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
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    let copied_abs = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied_abs.as_deref(), abs_path.to_str());

    cx.simulate_mouse_down(
        header_bounds.center(),
        MouseButton::Right,
        gpui::Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    let copied_rel = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied_rel.as_deref(), Some("src/main.rs"));
}

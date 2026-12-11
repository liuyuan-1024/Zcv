//! 文件头、粘性标题与文件块元素。

use gpui::{
    AnyElement, App, AvailableSpace, Context, ElementId, Entity, InteractiveElement, IntoElement,
    MouseButton, Pixels, Point, Window, div, point, prelude::*, size,
};

use zcv_actions::OpenExcerpts;
use zcv_keymap::display_shortcut;
use zcv_theme::{color, fixed, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, FileHeader};

use super::EditorLayout;
use crate::{
    display_map::{
        DisplayBlock, DisplayBlockKind, DisplayBlockSource, DisplayRow, FILE_HEADER_HEIGHT,
        StickyBufferHeader,
    },
    view::Editor,
};

/// 普通文件标题与悬浮文件标题共用的唯一渲染入口。
fn buffer_header_element(
    block: &DisplayBlock,
    row: DisplayRow,
    sticky: bool,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let colors = *color::current(cx);
    let typography = zcv_workspace::typography_for_window(window, cx);
    let block_id: ElementId = if sticky {
        ("sticky-buffer-header-block", row.get()).into()
    } else {
        ("buffer-header-block", row.get()).into()
    };
    let header_id: ElementId = if sticky {
        ("sticky-buffer-header", row.get()).into()
    } else {
        ("buffer-header", row.get()).into()
    };
    let path = block.source.path().to_path_buf();
    let folded = editor.read(cx).is_file_folded(&path, cx);
    let fold_path = path.clone();
    let fold_editor = editor.clone();
    let mut header = FileHeader::new(header_id, block.source.display_path(), typography)
        .start_slot(
            Button::icon(
                (
                    if sticky {
                        "sticky-buffer-header-chevron"
                    } else {
                        "buffer-header-chevron"
                    },
                    row.get(),
                ),
                if folded {
                    "icons/chevron_right.svg"
                } else {
                    "icons/chevron_down.svg"
                },
            )
            .label(if folded {
                "展开文件"
            } else {
                "折叠文件"
            })
            .on_click(move |_, _, cx| {
                fold_editor.update(cx, |editor, cx| editor.toggle_file_fold(&fold_path, cx))
            }),
        );
    let start = match &block.source {
        DisplayBlockSource::Text(excerpt) => excerpt.source_range().start(),
        DisplayBlockSource::File(_) => zcv_text::ByteOffset::ZERO,
    };
    let open = move |cx: &mut Context<Editor>| {
        cx.emit(crate::EditorEvent::OpenExcerptsRequested {
            locations: vec![zcv_multi_buffer::ExcerptLocation {
                path: path.clone(),
                source_range: zcv_text::TextRange::new(start, start).expect("同点源范围必须有效"),
            }],
            split: false,
        });
    };
    let path_editor = editor.clone();
    let open_path = open.clone();
    let right_click_editor = editor.clone();
    let right_click_path = block.source.path().to_path_buf();
    let right_click_display_path = block.source.display_path().to_path_buf();
    header = header
        .on_path_click(move |_, _, cx| path_editor.update(cx, |_, cx| open_path(cx)))
        .on_right_click(move |event, window, cx| {
            right_click_editor.update(cx, |editor, cx| {
                editor.deploy_file_header_context_menu(
                    &right_click_path,
                    &right_click_display_path,
                    start,
                    event.position,
                    window,
                    cx,
                );
            });
        });
    let open_editor = editor.clone();
    header = header.end_slot(
        Button::text(
            (
                if sticky {
                    "sticky-buffer-header-open"
                } else {
                    "buffer-header-open"
                },
                row.get(),
            ),
            "打开文件",
        )
        .style(ButtonStyle::Solid)
        .size(ButtonSize::Loose)
        .shortcut(display_shortcut(&OpenExcerpts, cx))
        .on_click(move |_, _, cx| open_editor.update(cx, |_, cx| open(cx))),
    );
    let file_id = match &block.source {
        DisplayBlockSource::Text(_) => None,
        DisplayBlockSource::File(file) => Some(file.id),
    };
    let controls = editor.read(cx).diff_hunk_delegate().and_then(|delegate| {
        delegate.render_file_header_controls(
            block.source.path(),
            sticky,
            row.get(),
            editor,
            window,
            cx,
        )
    });
    header = header.when_some(controls, |header, controls| header.start_slot(controls));
    let editor = editor.clone();
    div()
        .id(block_id)
        .w_full()
        .h_full()
        .when(sticky, |header| {
            header.bg(colors.editor_background).occlude()
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if let Some(id) = file_id {
                editor.update(cx, |editor, cx| {
                    editor.activate_file_block(id, cx);
                    window.focus(&editor.focus_handle(), cx);
                });
            }
            if sticky || file_id.is_some() {
                cx.stop_propagation();
            }
        })
        .child(header)
        .into_any_element()
}

/// 把 BlockMap 的虚拟块布局成真实 GPUI 元素。
/// 文件标题属于 Editor 基础设施；
/// 搜索、diff 等宿主只通过 MultiBuffer 元数据参与。
pub(super) fn build_block_elements(
    layout: &EditorLayout,
    sticky_source_row: Option<DisplayRow>,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let colors = *color::current(cx);
    let available_width = layout.block_clip_bounds.size.width;
    let mut elements = Vec::with_capacity(layout.blocks.len());

    for block in &layout.blocks {
        if block.block.kind == DisplayBlockKind::BufferHeader
            && sticky_source_row == Some(block.row)
        {
            continue;
        }
        let height = layout.line_height * block.height as f32;
        let mut element = match block.block.kind {
            DisplayBlockKind::ExcerptBoundary => div()
                .id(("excerpt-boundary", block.row.get()))
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .px(scale::S6)
                .child(div().w_full().h(fixed::HAIRLINE).bg(colors.border))
                .into_any_element(),
            DisplayBlockKind::BufferHeader => {
                buffer_header_element(&block.block, block.row, false, editor, window, cx)
            }
            DisplayBlockKind::FileBody => {
                let DisplayBlockSource::File(file) = &block.block.source else {
                    unreachable!("文件正文块必须有文件身份")
                };
                let file = file.clone();
                let body = file.properties.page.clone();
                let editor = editor.clone();
                div()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.activate_file_block(file.id, cx);
                            window.focus(&editor.focus_handle(), cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(body)
                    .into_any_element()
            }
        };

        let available_space = size(
            AvailableSpace::Definite(available_width),
            AvailableSpace::Definite(height),
        );
        element.layout_as_root(available_space, window, cx);
        element.prepaint_as_root(block.origin, available_space, window, cx);
        elements.push(element);
    }
    elements
}

/// 把当前文件标题固定在视口顶部；
/// 下一个文件标题接近时把它逐行顶出。
pub(super) fn build_sticky_buffer_header(
    layout: &EditorLayout,
    sticky: StickyBufferHeader,
    start_row: DisplayRow,
    scroll_offset: Point<Pixels>,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let width = layout.block_clip_bounds.size.width;
    let height = layout.line_height * FILE_HEADER_HEIGHT as f32;
    // 下一个文件标题来自当前帧的可见块：
    // 只有它能进入把悬浮标题顶出的那一段几何，因而不需要回读投影树，悬浮查询保持 O(log) 而不向前扫描。
    let next_buffer_header_row = layout
        .blocks
        .iter()
        .find(|block| block.row > start_row && block.block.kind == DisplayBlockKind::BufferHeader)
        .map(|block| block.row);
    let origin = point(
        layout.block_clip_bounds.left(),
        sticky_buffer_header_origin_y(
            layout.block_clip_bounds.top(),
            layout.line_height,
            start_row,
            scroll_offset.y,
            next_buffer_header_row,
        ),
    );
    let block = DisplayBlock {
        kind: DisplayBlockKind::BufferHeader,
        source: sticky.source,
    };
    let mut element = buffer_header_element(&block, sticky.source_row, true, editor, window, cx);
    let available_space = size(
        AvailableSpace::Definite(width),
        AvailableSpace::Definite(height),
    );
    element.layout_as_root(available_space, window, cx);
    element.prepaint_as_root(origin, available_space, window, cx);
    element
}

pub(super) fn sticky_buffer_header_origin_y(
    viewport_top: Pixels,
    line_height: Pixels,
    start_row: DisplayRow,
    scroll_offset_y: Pixels,
    next_buffer_header_row: Option<DisplayRow>,
) -> Pixels {
    let height = line_height * FILE_HEADER_HEIGHT as f32;
    let Some(next_row) = next_buffer_header_row else {
        return viewport_top;
    };
    let next_y = viewport_top + line_height * (next_row.get() as f32 - start_row.get() as f32)
        - scroll_offset_y;
    if next_y < viewport_top + height {
        next_y - height
    } else {
        viewport_top
    }
}

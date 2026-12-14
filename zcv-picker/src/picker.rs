//! 通用搜索选择器。
//! 此文件是 `zcv-picker` crate 的公共入口。
//!
//! 消费 `zcv-editor` 作为搜索输入框，供项目选择、最近项目等宿主场景复用。

mod picker_view;

use gpui::{App, DefiniteLength, Div, Entity, Pixels, Window, prelude::*, px};
pub use picker_view::{Picker, PickerDelegate};
use zcv_theme::{radius, scale};
use zcv_ui::{ListItem, OverlayOutside, PopoverHost, Surface, overlay};

/// 选择器打开时聚焦搜索输入，浮层范围仍由选择器自身标识。
pub fn toggle_picker<D: PickerDelegate>(
    host: &PopoverHost,
    picker: &Entity<Picker<D>>,
    window: &mut Window,
    cx: &mut App,
) {
    let picker = picker.read(cx);
    host.toggle(
        picker.focus_handle(),
        picker.search_input().focus_handle(cx),
        window,
        cx,
    );
}

/// 挂载带搜索输入和列表的选择器面板；面板在窗口内收缩，列表区负责滚动。
pub fn picker_popover<D: PickerDelegate>(
    host: &PopoverHost,
    picker: &Entity<Picker<D>>,
    window: &Window,
    cx: &App,
) -> Option<Div> {
    if !host.is_open() {
        return None;
    }
    let max_height = window.viewport_size().height - scale::to_pixels(scale::S6, window) * 2.0;
    Some(
        overlay(window)
            .outside(OverlayOutside::Intercept(Box::new(
                host.dismiss_on_mouse_down(),
            )))
            .child(
                Surface::floating(cx)
                    .shell(radius::outer(ListItem::CORNER_RADIUS, PICKER_LIST_PADDING))
                    .flex()
                    .flex_col()
                    .max_h(max_height)
                    .child(picker.clone()),
            ),
    )
}

/// 选择器列表四周与外框之间的留白，供宿主推导同心外圆角与内容对齐基准。
pub const PICKER_LIST_PADDING: DefiniteLength = scale::S4;

/// 浮层默认宽度，宿主不指定时统一取此值。
pub const PICKER_WIDTH: Pixels = px(360.0);

/// 浮层高度上限（内容超出时列表滚动）。
pub(crate) const PICKER_MAX_HEIGHT: Pixels = px(420.0);

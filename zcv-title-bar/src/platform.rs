//! 系统窗口控制的平台入口。

use gpui::{AnyElement, App, Div, Stateful, Window};

#[cfg(not(target_os = "macos"))]
use gpui::Pixels;

#[cfg(target_os = "macos")]
use gpui::prelude::*;

#[cfg(not(target_os = "macos"))]
use zcv_theme::scale;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
pub(super) use macos::{WindowControls, leading_inset};

pub(super) fn top_bar_interaction(bar: Stateful<Div>) -> Stateful<Div> {
    #[cfg(target_os = "macos")]
    {
        bar.on_click(|event, window, _| {
            if event.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        bar
    }
}

#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub(super) struct WindowControls;

#[cfg(not(target_os = "macos"))]
impl WindowControls {
    pub(super) fn align(&mut self, _: &Window, _: Pixels) {}
}

#[cfg(not(target_os = "macos"))]
pub(super) fn leading_inset(window: &Window, _: Pixels) -> Pixels {
    scale::to_pixels(scale::S6, window)
}

#[cfg(target_os = "windows")]
pub(super) fn trailing(window: &Window, cx: &App) -> Option<AnyElement> {
    Some(windows::render(window, cx))
}

#[cfg(not(target_os = "windows"))]
pub(super) fn trailing(_: &Window, _: &App) -> Option<AnyElement> {
    None
}

use std::sync::Arc;

use gpui::{App, Context, FocusHandle, Render, TestAppContext, Window, div};
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::{Panel, PanelEvent, PanelHandle};

macro_rules! test_panel {
    ($name:ident, $persistent_name:literal) => {
        struct $name(FocusHandle);
        impl EventEmitter<PanelEvent> for $name {}
        impl Panel for $name {
            fn icon() -> &'static str {
                "icons/list_tree.svg"
            }
            fn label(_cx: &App) -> &'static str {
                $persistent_name
            }
            fn persistent_name() -> &'static str {
                $persistent_name
            }
            fn focus_handle(&self, _: &App) -> FocusHandle {
                self.0.clone()
            }
        }
        impl Render for $name {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().track_focus(&self.0)
            }
        }
    };
}

test_panel!(FirstPanel, "first");
test_panel!(SecondPanel, "second");

struct InputPanel {
    focus: FocusHandle,
    input_focus: FocusHandle,
}

impl EventEmitter<PanelEvent> for InputPanel {}
impl Panel for InputPanel {
    fn icon() -> &'static str {
        "icons/list_tree.svg"
    }
    fn label(_cx: &App) -> &'static str {
        "输入面板"
    }
    fn persistent_name() -> &'static str {
        "input-panel"
    }
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
    fn activation_focus_handle(&self, _: &App) -> FocusHandle {
        self.input_focus.clone()
    }
}
impl Render for InputPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .child(div().track_focus(&self.input_focus))
    }
}

#[gpui::test]
fn focusing_dock_enters_the_active_panel_input(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let panel = cx.new(|cx| InputPanel {
        focus: cx.focus_handle(),
        input_focus: cx.focus_handle(),
    });
    let input_focus = cx.read_entity(&panel, |p, _| p.input_focus.clone());
    let handle: Arc<dyn PanelHandle> = Arc::new(panel);
    let (dock, cx) = cx.add_window_view(move |window, cx| {
        let mut dock = Dock::new(DockPosition::Bottom, Vec::new(), None, window, cx);
        dock.add_panel(handle, window, cx);
        dock.set_open(true, window, cx);
        dock
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, _| assert!(window.is_window_active()));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let dock_focus = cx.read_entity(&dock, |dock, cx| dock.focus_handle(cx));
    cx.update(|window, cx| window.focus(&dock_focus, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.update(|window, _| {
        assert!(!dock_focus.is_focused(window), "Dock 根焦点应转发给面板");
        assert!(input_focus.is_focused(window));
    });
}

/// 延迟注册恢复活动面板、visible=true 重启恢复展开，以及按稳定面板名捕获状态。
#[gpui::test]
fn dock_state_restoration_and_stable_capture(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 延迟注册目标面板后才恢复展开并激活对应索引。
    let first: Arc<dyn PanelHandle> = Arc::new(cx.new(|cx| FirstPanel(cx.focus_handle())));
    let second: Arc<dyn PanelHandle> = Arc::new(cx.new(|cx| SecondPanel(cx.focus_handle())));
    let state = SerializedDockState {
        visible: true,
        active_panel: Some("second".into()),
        size: Some(333.0),
    };
    let (dock, visual) = cx.add_window_view(move |window, cx| {
        let mut dock = Dock::new(DockPosition::Left, Vec::new(), Some(state), window, cx);
        dock.add_panel(first, window, cx);
        assert!(!dock.is_open());
        dock.add_panel(second, window, cx);
        dock
    });
    visual.read_entity(&dock, |dock, _| {
        assert!(dock.is_open());
        assert_eq!(dock.active_panel_index(), Some(1));
        assert_eq!(dock.capture_state().active_panel.as_deref(), Some("second"));
        assert_eq!(dock.capture_state().size, Some(333.0));
    });

    // 2. 序列化 visible=true 的底部 dock 随面板注册恢复打开（回归：终端面板重启不展开）。
    let panel: Arc<dyn PanelHandle> = Arc::new(cx.new(|cx| FirstPanel(cx.focus_handle())));
    let serialized = SerializedDockState {
        visible: true,
        active_panel: Some("first".into()),
        size: Some(200.0),
    };
    let (dock, visual) = cx.add_window_view(move |window, cx| {
        let mut dock = Dock::new(
            DockPosition::Bottom,
            Vec::new(),
            Some(serialized),
            window,
            cx,
        );
        dock.add_panel(panel, window, cx);
        dock
    });
    visual.read_entity(&dock, |dock, _| {
        assert!(dock.is_open(), "可见的 dock 应随面板注册恢复打开");
    });

    // 3. 捕获状态使用稳定面板名而非注册索引。
    let panel: Arc<dyn PanelHandle> = Arc::new(cx.new(|cx| SecondPanel(cx.focus_handle())));
    let (dock, visual) = cx.add_window_view(move |window, cx| {
        let mut dock = Dock::new(DockPosition::Bottom, Vec::new(), None, window, cx);
        dock.add_panel(panel, window, cx);
        dock.set_open(true, window, cx);
        dock
    });
    visual.read_entity(&dock, |dock, _| {
        assert_eq!(dock.capture_state().active_panel.as_deref(), Some("second"));
    });
}

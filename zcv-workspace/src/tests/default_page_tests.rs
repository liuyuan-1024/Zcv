use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, FocusHandle, Modifiers, Render, TestAppContext, Window, div, prelude::*};
use zcv_actions::{FocusCommands, FocusQuickAccess};
use zcv_settings::{SettingsStore, UserSettings};

use super::DefaultPage;

struct DefaultPageHost {
    focus: FocusHandle,
    quick_access_triggered: Arc<AtomicBool>,
    commands_triggered: Arc<AtomicBool>,
}

impl Render for DefaultPageHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let quick_access = self.quick_access_triggered.clone();
        let commands = self.commands_triggered.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_action(move |_: &FocusQuickAccess, _, _| {
                quick_access.store(true, Ordering::SeqCst);
            })
            .on_action(move |_: &FocusCommands, _, _| {
                commands.store(true, Ordering::SeqCst);
            })
            .child(DefaultPage::empty())
    }
}

#[gpui::test]
fn empty_default_page_renders_shortcuts_and_dispatches_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        zcv_keymap::init(cx).expect("内置快捷键应加载成功");
    });

    let quick_access_triggered = Arc::new(AtomicBool::new(false));
    let commands_triggered = Arc::new(AtomicBool::new(false));
    let (host, visual) = cx.add_window_view(|_, cx| DefaultPageHost {
        focus: cx.focus_handle(),
        quick_access_triggered: quick_access_triggered.clone(),
        commands_triggered: commands_triggered.clone(),
    });
    host.update_in(visual, |host, window, cx| {
        window.focus(&host.focus, cx);
    });
    visual.run_until_parked();

    for (entry_selector, shortcut_selector) in [
        (
            "default-page-entry-quick-access",
            "default-page-shortcut-quick-access",
        ),
        (
            "default-page-entry-commands",
            "default-page-shortcut-commands",
        ),
        (
            "default-page-entry-project-search",
            "default-page-shortcut-project-search",
        ),
        (
            "default-page-entry-settings",
            "default-page-shortcut-settings",
        ),
    ] {
        assert!(
            visual.debug_bounds(entry_selector).is_some(),
            "空默认页应展示入口 {entry_selector}"
        );
        assert!(
            visual.debug_bounds(shortcut_selector).is_some(),
            "加载默认快捷键后入口 {shortcut_selector} 应展示对应快捷键"
        );
    }

    let quick_access_bounds = visual
        .debug_bounds("default-page-entry-quick-access")
        .unwrap();
    visual.simulate_click(quick_access_bounds.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(quick_access_triggered.load(Ordering::SeqCst));

    let commands_bounds = visual.debug_bounds("default-page-entry-commands").unwrap();
    visual.simulate_click(commands_bounds.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(commands_triggered.load(Ordering::SeqCst));
}

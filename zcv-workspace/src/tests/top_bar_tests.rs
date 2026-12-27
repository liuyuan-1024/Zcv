use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{Modifiers, Render, TestAppContext, px, size};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::test_support::empty_workspace;

struct TopBarHost {
    bar: Entity<TopBar>,
    _workspace: Entity<Workspace>,
}

impl Render for TopBarHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full().flex().flex_col().child(self.bar.clone())
    }
}

#[gpui::test]
fn quick_access_leaves_room_for_top_bar_buttons_at_large_ui_sizes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    let settings_opened = Rc::new(Cell::new(false));
    let opened = settings_opened.clone();
    cx.update(|cx| {
        zcv_editor::init(cx, languages.clone());
        cx.on_action(move |_: &OpenSettings, _| opened.set(true));
        #[cfg(not(target_os = "macos"))]
        crate::set_application_menu(vec![crate::AppMenuItem::action("设置", OpenSettings)], cx);
        #[cfg(target_os = "macos")]
        cx.set_menus([
            gpui::Menu::new("应用").items([gpui::MenuItem::action("设置", OpenSettings)])
        ]);
    });
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        let pane = workspace.read(cx).active_pane().clone();
        let bar = cx.new(|cx| {
            TopBar::new(
                Rc::new(|_, _, _| gpui::Task::ready(())),
                workspace.downgrade(),
                project,
                pane,
                window,
                cx,
            )
        });
        TopBarHost {
            bar,
            _workspace: workspace,
        }
    });
    let window = visual.windows()[0];
    let bar = visual.read_entity(&host, |host, _| host.bar.clone());
    let bounds = |visual: &mut gpui::VisualTestContext, selector| {
        visual.debug_bounds(selector).expect("顶栏区域应完成布局")
    };
    for (width, ui_size, centered) in [(1200., 14., true), (760., 28., false), (580., 28., false)] {
        visual.simulate_window_resize(window, size(px(width), px(600.)));
        visual.update(|window, _| {
            window.set_rem_size(px(ui_size));
            window.refresh();
        });
        visual.run_until_parked();
        let gap = visual.update(|window, _| scale::to_pixels(scale::S6, window));
        let project = bounds(visual, "recent-projects-button");
        #[cfg(not(target_os = "macos"))]
        {
            let button = bounds(visual, "application-menu-trigger");
            assert_eq!(
                button.size.width, button.size.height,
                "应用图标按钮应为方形"
            );
            visual.simulate_click(button.center(), Modifiers::default());
            visual.run_until_parked();
            assert!(visual.debug_bounds("overlay-panel").is_some());
            assert_eq!(bounds(visual, "recent-projects-button"), project);
            visual.simulate_click(button.center(), Modifiers::default());
            visual.run_until_parked();
            assert!(visual.debug_bounds("overlay-panel").is_none());
        }
        let settings = bounds(visual, "top-bar-settings");
        let trigger = bounds(visual, "quick-access-input");
        assert!(
            project.right() <= trigger.left() && trigger.right() <= settings.left(),
            "触发条应留在两侧按钮之间，窗口宽度 {width}，字号 {ui_size}"
        );
        if centered {
            let center_delta = (f32::from(trigger.center().x) - width / 2.0).abs();
            assert!(
                center_delta <= 1.0,
                "空间充裕时触发条应落在窗口水平中轴，实际偏移 {center_delta}px"
            );
        } else {
            let leading_gap = (f32::from(trigger.left() - project.right()) - f32::from(gap)).abs();
            let trailing_gap =
                (f32::from(settings.left() - trigger.right()) - f32::from(gap)).abs();
            assert!(
                leading_gap <= 1.0 && trailing_gap <= 1.0,
                "空间紧张时触发条两侧应仅保留单个标准间距，窗口宽度 {width}，字号 {ui_size}，实际左右间距偏差 {leading_gap}px / {trailing_gap}px"
            );
        }

        bar.update_in(visual, |bar, window, cx| bar.focus_quick_access(window, cx));
        visual.run_until_parked();
        let palette = bounds(visual, "quick-access-palette");
        assert!(
            project.right() <= palette.left() && palette.right() <= settings.left(),
            "浮层应留在两侧按钮之间，窗口宽度 {width}，字号 {ui_size}"
        );
        assert_eq!(
            trigger.left(),
            palette.left(),
            "收起时的触发条应贴合浮层左侧"
        );
        assert_eq!(trigger.right(), palette.right(), "浮层右侧不应留出透明占位");

        visual.simulate_click(settings.center(), Modifiers::default());
        assert!(
            settings_opened.replace(false),
            "快速访问展开时仍应能点击设置"
        );
        assert!(visual.debug_bounds("quick-access-palette").is_none());

        bar.update_in(visual, |bar, window, cx| bar.focus_quick_access(window, cx));
        visual.run_until_parked();
        visual.simulate_click(project.center(), Modifiers::default());
        assert!(visual.debug_bounds("quick-access-palette").is_none());
        assert!(
            visual.debug_bounds("overlay-panel").is_some(),
            "快速访问展开时仍应能点击项目选择器"
        );
        visual.dispatch_action(zcv_actions::picker::Cancel);
    }
}

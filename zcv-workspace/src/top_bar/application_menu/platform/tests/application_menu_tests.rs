use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, FocusHandle, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext,
    Window, point, px, size,
};
use zcv_actions::{About, CheckForUpdates, Undo, menu};
use zcv_theme::color;

use super::*;

/// 把菜单视图挂进窗口根节点，使菜单面板参与真实布局。
struct MenuHost {
    menu: Entity<ApplicationMenuView>,
}

impl Render for MenuHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_start()
            .child(self.menu.clone())
    }
}

fn install_menus(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::set_application_menu(
            vec![
                AppMenuItem::Submenu {
                    label: "分类一".into(),
                    disabled: false,
                    items: vec![
                        AppSubmenuItem::Action {
                            label: "关于".into(),
                            action: Box::new(About),
                            checked: false,
                            disabled: false,
                        },
                        AppSubmenuItem::Separator,
                        AppSubmenuItem::Action {
                            label: "撤销".into(),
                            action: Box::new(Undo),
                            checked: false,
                            disabled: false,
                        },
                    ]
                    .into(),
                },
                AppMenuItem::Submenu {
                    label: "帮助".into(),
                    disabled: false,
                    items: vec![
                        AppSubmenuItem::Action {
                            label: "不可用".into(),
                            action: Box::new(About),
                            checked: false,
                            disabled: true,
                        },
                        AppSubmenuItem::Separator,
                        AppSubmenuItem::Action {
                            label: "帮助信息".into(),
                            action: Box::new(About),
                            checked: false,
                            disabled: false,
                        },
                    ]
                    .into(),
                },
                AppMenuItem::separator(),
                AppMenuItem::info("版本 1.0.0"),
                AppMenuItem::action("检查更新", CheckForUpdates),
            ],
            cx,
        );
    });
}

/// 安装应用菜单并点击顶栏按钮，返回菜单视图与窗口级上下文。
fn open_application_menu(
    cx: &mut TestAppContext,
) -> (
    Entity<ApplicationMenuView>,
    &mut VisualTestContext,
    FocusHandle,
) {
    install_menus(cx);
    let (host, visual) = cx.add_window_view(|_, cx| {
        let menu = cx.new(|cx| ApplicationMenuView::new(PopoverLayer::default(), cx));
        MenuHost { menu }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let menu = visual.read_entity(&host, |host, _| host.menu.clone());
    let previous = visual.update(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        focus
    });
    let trigger = visual.debug_bounds("application-menu-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    visual.run_until_parked();
    (menu, visual, previous)
}

/// 菜单关闭后焦点归还打开前的位置。
#[gpui::test]
fn application_menu_restores_focus_after_close(cx: &mut TestAppContext) {
    let (_, visual, previous) = open_application_menu(cx);
    visual.dispatch_action(menu::Cancel);
    visual.run_until_parked();

    visual.update(|window, _| assert!(previous.is_focused(window)));
}

/// 悬停切换顶层菜单：面板重建为对应菜单，禁用项不可被键盘选中。
#[gpui::test]
fn application_menu_switches_on_hover(cx: &mut TestAppContext) {
    let (_, visual, _) = open_application_menu(cx);
    let root = visual.debug_bounds("context-menu").unwrap();
    let trigger = visual.debug_bounds("application-menu-trigger").unwrap();
    assert!(root.top() >= trigger.bottom());
    for selector in ["context-menu-item-0", "context-menu-item-1"] {
        let row = visual.debug_bounds(selector).unwrap();
        visual.simulate_mouse_move(row.center(), None, Modifiers::default());
        visual.run_until_parked();
        let child = visual.debug_bounds("submenu-panel").unwrap();
        assert!(child.left() > row.center().x);
        assert_eq!(visual.debug_bounds("context-menu"), Some(root));
    }
    let row = visual
        .debug_bounds("submenu-item-2")
        .expect("应显示帮助信息");
    visual.update(|window, cx| {
        let center = row.center().scale(window.scale_factor());
        let highlight = color::current(cx).element_selected.into();
        assert!(
            window.painted_quads().iter().any(|quad| {
                quad.background == highlight
                    && quad.bounds.contains(&center)
                    && quad.content_mask.bounds.contains(&center)
            }),
            "键盘应跳过禁用项与分隔线"
        );
    });
}

/// 确认菜单项：派发 action 并关闭浮层会话。
#[gpui::test]
fn application_menu_dispatches_confirmed_action(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(false));
    let invoked_by_action = invoked.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &About, _| invoked_by_action.set(true));
    });

    let (menu, visual, _) = open_application_menu(cx);
    visual.dispatch_action(menu::OpenSubmenu);
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_some());
    visual.dispatch_action(menu::CloseSubmenu);
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_none());
    visual.dispatch_action(menu::Confirm);
    assert!(!invoked.get());
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();

    assert!(invoked.get(), "确认应派发菜单项 action");
    assert!(
        visual.debug_bounds("overlay-panel").is_none(),
        "确认后面板应消失"
    );
    menu.update_in(visual, |menu, _, _| {
        assert!(!menu.host.is_open(), "确认后浮层会话应关闭");
    });
}

#[gpui::test]
fn application_menu_clicks_inside_child_and_outside_session(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(false));
    let action = invoked.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &About, _| action.set(true));
    });
    let (_, visual, _) = open_application_menu(cx);
    let row = visual.debug_bounds("context-menu-item-0").unwrap();
    visual.simulate_mouse_move(row.center(), None, Modifiers::default());
    visual.run_until_parked();
    let child = visual.debug_bounds("submenu-item-0").unwrap();
    visual.simulate_click(child.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(invoked.get());
    assert!(visual.debug_bounds("overlay-panel").is_none());
    let trigger = visual.debug_bounds("application-menu-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("overlay-panel").is_some());
    visual.simulate_click(point(px(680.), px(550.)), Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("overlay-panel").is_none());
}

#[gpui::test]
fn application_menu_exposes_update_at_root(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(false));
    let action = invoked.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &CheckForUpdates, _| action.set(true));
    });
    let (_, visual, _) = open_application_menu(cx);
    visual.dispatch_action(menu::SelectLast);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert!(invoked.get());
}

#[gpui::test]
fn application_menu_dispatches_edit_action_to_previous_focus_chain(cx: &mut TestAppContext) {
    install_menus(cx);
    let undo_count = Rc::new(Cell::new(0usize));

    struct FocusChainMenuHost {
        menu: Entity<ApplicationMenuView>,
        target_focus: FocusHandle,
        undo_count: Rc<Cell<usize>>,
    }

    impl Render for FocusChainMenuHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let undo_count = self.undo_count.clone();
            div()
                .size_full()
                .flex()
                .items_start()
                .child(self.menu.clone())
                .child(
                    div()
                        .track_focus(&self.target_focus)
                        .on_action(cx.listener(move |_, _: &Undo, _, _| {
                            undo_count.set(undo_count.get() + 1);
                        }))
                        .size(px(20.0)),
                )
        }
    }

    let (host, visual) = cx.add_window_view(|_, cx| {
        let menu = cx.new(|cx| ApplicationMenuView::new(PopoverLayer::default(), cx));
        FocusChainMenuHost {
            menu,
            target_focus: cx.focus_handle(),
            undo_count: undo_count.clone(),
        }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let target_focus = visual.read_entity(&host, |host, _| host.target_focus.clone());
    visual.update(|window, cx| {
        window.focus(&target_focus, cx);
    });

    let trigger = visual.debug_bounds("application-menu-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    visual.run_until_parked();

    visual.dispatch_action(menu::OpenSubmenu);
    visual.run_until_parked();
    // 跳过第 0 项（关于）和第 1 项（分隔线），选中第 2 项（撤销）。
    visual.dispatch_action(menu::SelectNext);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();

    assert_eq!(
        undo_count.get(),
        1,
        "编辑类 Action 应派发到打开菜单前的焦点链"
    );
    visual.update(|window, _| {
        assert!(
            target_focus.is_focused(window),
            "执行命令后应把焦点归还给打开前的焦点链"
        );
    });
}

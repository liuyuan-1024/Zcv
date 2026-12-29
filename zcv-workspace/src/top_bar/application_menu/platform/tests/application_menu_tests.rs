use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, Context, FocusHandle, IntoElement, Modifiers, Render, TestAppContext,
    VisualTestContext, Window, point, px, size,
};
use zcv_actions::{About, CheckForUpdates, Undo, menu};
use zcv_theme::color;

use super::*;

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

fn sub_action(label: &str, action: impl Action, disabled: bool) -> AppSubmenuItem {
    AppSubmenuItem::Action {
        label: label.to_owned().into(),
        action: action.boxed_clone(),
        checked: false,
        disabled,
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
                        sub_action("关于", About, false),
                        AppSubmenuItem::Separator,
                        sub_action("撤销", Undo, false),
                    ]
                    .into(),
                },
                AppMenuItem::Submenu {
                    label: "帮助".into(),
                    disabled: false,
                    items: vec![
                        sub_action("不可用", About, true),
                        AppSubmenuItem::Separator,
                        sub_action("帮助信息", About, false),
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

fn open_application_menu(
    cx: &mut TestAppContext,
) -> (
    Entity<ApplicationMenuView>,
    &mut VisualTestContext,
    FocusHandle,
) {
    install_menus(cx);
    let (host, visual) = cx.add_window_view(|_, cx| MenuHost {
        menu: cx.new(|cx| ApplicationMenuView::new(PopoverLayer::default(), cx)),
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

/// 取消恢复焦点、悬停切换子菜单、跳过禁用项/分隔线、键盘与鼠标确认及根级命令派发。
#[gpui::test]
fn application_menu_navigation_hover_and_dispatch(cx: &mut TestAppContext) {
    let about_invoked = Rc::new(Cell::new(false));
    let update_invoked = Rc::new(Cell::new(false));
    cx.update(|cx| {
        let (a, u) = (about_invoked.clone(), update_invoked.clone());
        cx.on_action(move |_: &About, _| a.set(true));
        cx.on_action(move |_: &CheckForUpdates, _| u.set(true));
    });

    // 1. 取消后焦点归还打开前的位置。
    let (_, visual, previous) = open_application_menu(cx);
    visual.dispatch_action(menu::Cancel);
    visual.run_until_parked();
    visual.update(|window, _| assert!(previous.is_focused(window)));

    // 2. 悬停切换子菜单，键盘跳过禁用项与分隔线。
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

    // 3. 键盘展开/收起子菜单并确认派发 action，关闭浮层会话。
    let (menu, visual, _) = open_application_menu(cx);
    visual.dispatch_action(menu::OpenSubmenu);
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_some());
    visual.dispatch_action(menu::CloseSubmenu);
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_none());
    visual.dispatch_action(menu::Confirm);
    assert!(!about_invoked.get());
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert!(about_invoked.replace(false));
    assert!(visual.debug_bounds("overlay-panel").is_none());
    menu.update_in(visual, |menu, _, _| assert!(!menu.host.is_open()));

    // 4. 鼠标点击子菜单项及点击外部关闭会话。
    let (_, visual, _) = open_application_menu(cx);
    let row = visual.debug_bounds("context-menu-item-0").unwrap();
    visual.simulate_mouse_move(row.center(), None, Modifiers::default());
    visual.run_until_parked();
    let child = visual.debug_bounds("submenu-item-0").unwrap();
    visual.simulate_click(child.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(about_invoked.replace(false));
    assert!(visual.debug_bounds("overlay-panel").is_none());

    let trigger = visual.debug_bounds("application-menu-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("overlay-panel").is_some());
    visual.simulate_click(point(px(680.), px(550.)), Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("overlay-panel").is_none());

    // 5. 根级「检查更新」命令可直接选中并派发。
    let (_, visual, _) = open_application_menu(cx);
    visual.dispatch_action(menu::SelectLast);
    visual.dispatch_action(menu::Confirm);
    visual.run_until_parked();
    assert!(update_invoked.get());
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

    let (host, visual) = cx.add_window_view(|_, cx| FocusChainMenuHost {
        menu: cx.new(|cx| ApplicationMenuView::new(PopoverLayer::default(), cx)),
        target_focus: cx.focus_handle(),
        undo_count: undo_count.clone(),
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let target_focus = visual.read_entity(&host, |host, _| host.target_focus.clone());
    visual.update(|window, cx| window.focus(&target_focus, cx));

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

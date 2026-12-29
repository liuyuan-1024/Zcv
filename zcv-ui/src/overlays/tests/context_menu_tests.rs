use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Context, DismissEvent, Entity, Modifiers, Pixels, Render, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};
use zcv_actions::{About, menu};
use zcv_theme::scale;

use super::*;

struct MenuHost {
    menu: Entity<ContextMenu>,
    anchored: bool,
}

impl Render for MenuHost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.anchored {
            let viewport = window.viewport_size();
            div().size_full().child(
                crate::overlay(window)
                    .anchor(crate::OverlayAnchor::AtPosition(point(
                        viewport.width - px(12.0),
                        viewport.height - px(12.0),
                    )))
                    .child(self.menu.clone()),
            )
        } else {
            // flex 容器提供与 anchored 绝对定位同等的内容收缩上下文。
            div().size_full().flex().child(self.menu.clone())
        }
    }
}

fn assert_close(actual: Pixels, expected: Pixels, what: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() < 0.5,
        "{what} 应在布局取整容差内：实际 {actual:?}，期望 {expected:?}"
    );
}

fn open_menu_with(
    cx: &mut TestAppContext,
    anchored: bool,
    build: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
) -> (Entity<ContextMenu>, &mut VisualTestContext) {
    let (host, visual) = cx.add_window_view(move |window, cx| MenuHost {
        menu: ContextMenu::build(window, cx, build),
        anchored,
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let menu = visual.read_entity(&host, |host, _| host.menu.clone());
    (menu, visual)
}

fn open_menu(
    cx: &mut TestAppContext,
    build: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
) -> (Entity<ContextMenu>, &mut VisualTestContext) {
    open_menu_with(cx, false, build)
}

fn watch_dismiss(visual: &mut VisualTestContext, menu: &Entity<ContextMenu>) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0usize));
    let target = count.clone();
    visual.update(|_, cx| {
        cx.subscribe(
            menu,
            move |_: Entity<ContextMenu>, _: &DismissEvent, _: &mut App| {
                target.set(target.get() + 1);
            },
        )
        .detach();
    });
    count
}

fn selected(visual: &VisualTestContext, menu: &Entity<ContextMenu>) -> Option<usize> {
    visual.read_entity(menu, |m, _| m.root.state.selected_index)
}

fn submenu_trigger(visual: &VisualTestContext, menu: &Entity<ContextMenu>) -> Option<usize> {
    visual.read_entity(menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index))
}

fn bounds(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} 应参与布局"))
}

#[gpui::test]
fn long_context_menu_stays_inside_window_and_scrolls_to_keyboard_selection(
    cx: &mut TestAppContext,
) {
    let (menu, visual) = open_menu_with(cx, true, |mut menu, _, _| {
        for index in 0..100 {
            menu = menu.entry(ContextMenuEntry::new(format!("文件-{index:03}.rs")));
        }
        menu
    });
    let window = *visual.windows().last().unwrap();
    for viewport in [size(px(720.0), px(600.0)), size(px(320.0), px(180.0))] {
        visual.simulate_window_resize(window, viewport);
        visual.run_until_parked();
        let panel = bounds(visual, "context-menu");
        let scrollbar = bounds(visual, "context-menu-scrollbar");
        assert!(scrollbar.size.height > px(0.0) && scrollbar.bottom() <= panel.bottom());
        assert!(
            (panel.right() - scrollbar.right() - px(1.0)).abs() < px(0.1),
            "滚动条轨道应贴菜单边框内侧，不叠加内容内边距"
        );
        assert!(panel.top() >= px(0.0) && panel.bottom() <= viewport.height);
        assert!(panel.left() >= px(0.0) && panel.right() <= viewport.width);
        assert!(
            panel.size.height <= viewport.height * 0.75 + px(1.0),
            "长菜单最多占窗口高度的四分之三"
        );
        menu.read_with(visual, |menu, _| {
            let max_y = menu.root.state.scroll_handle.max_offset().y;
            assert!(max_y > px(0.0), "长列表必须有真实滚动范围");
            assert!(
                crate::thumb_geometry(
                    menu.root.state.scroll_handle.bounds().size.height,
                    max_y,
                    px(0.0)
                )
                .is_some(),
                "溢出时必须能显示滚动滑块"
            );
        });
        menu.update_in(visual, |m, w, cx| {
            m.handle_select_last(&menu::SelectLast, w, cx)
        });
        visual.run_until_parked();
        let row = bounds(visual, "context-menu-item-99");
        let rows = bounds(visual, "context-menu-rows");
        assert!(
            row.top() >= rows.top() - px(1.0) && row.bottom() <= rows.bottom() + px(1.0),
            "键盘选中的最后一项必须可见：{row:?} / {rows:?}"
        );
        menu.update_in(visual, |m, w, cx| m.select_first(&menu::SelectFirst, w, cx));
        visual.run_until_parked();
    }
}

#[gpui::test]
fn confirm_and_cancel_dispatch_actions_and_emit_dismiss(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(0usize));
    let invoked_by_action = invoked.clone();
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new("ctrl-alt-a", About, None)]);
        cx.on_action(move |_: &About, _| invoked_by_action.set(invoked_by_action.get() + 1));
    });

    for (boxed, expect_shortcut) in [(false, false), (true, true)] {
        let (menu, visual) = open_menu(cx, move |menu, _, _| {
            let entry = if boxed {
                ContextMenuEntry::boxed_action("关于", Box::new(About))
            } else {
                ContextMenuEntry::action("关于", About)
            };
            menu.entry(entry)
        });
        visual.run_until_parked();
        if expect_shortcut {
            assert!(
                visual.debug_bounds("context-menu-shortcut-0").is_some(),
                "boxed_action 应从 keymap 自动解析并渲染快捷键"
            );
        }
        let dismissed = watch_dismiss(visual, &menu);
        menu.update_in(visual, |m, w, cx| {
            m.select_first(&menu::SelectFirst, w, cx);
            m.confirm(&menu::Confirm, w, cx);
        });
        cx.run_until_parked();
        assert_eq!(dismissed.get(), 1, "确认后应发出 DismissEvent");
    }
    assert_eq!(invoked.get(), 2, "普通 action 与 boxed_action 均应派发");

    // 取消与无选中项的确认都只关闭菜单，不执行条目。
    let (menu, visual) = open_menu(cx, |menu, _, _| menu.entry(ContextMenuEntry::new("甲")));
    let dismissed = watch_dismiss(visual, &menu);
    menu.update_in(visual, |m, w, cx| {
        m.confirm(&menu::Confirm, w, cx);
        m.cancel(&menu::Cancel, w, cx);
    });
    cx.run_until_parked();
    assert_eq!(dismissed.get(), 2, "无选中的确认与取消都应发出关闭事件");
}

#[gpui::test]
fn keyboard_and_mouse_navigation_skip_non_interactive_items(cx: &mut TestAppContext) {
    // 展开时高亮已勾选项并可直接确认。
    let confirmed = Rc::new(Cell::new(false));
    let target = confirmed.clone();
    let (menu, visual) = open_menu(cx, move |menu, _, _| {
        menu.entry(ContextMenuEntry::new("浅色"))
            .entry(
                ContextMenuEntry::new("深色")
                    .checked(true)
                    .handler(move |_, _, _| target.set(true)),
            )
            .select_checked_or_first()
    });
    assert_eq!(selected(visual, &menu), Some(1));
    menu.update_in(visual, |m, w, cx| m.confirm(&menu::Confirm, w, cx));
    assert!(confirmed.get());

    // 键盘导航跳过分隔线与禁用项，并在首尾环绕。
    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("甲"))
            .separator()
            .entry(ContextMenuEntry::new("乙").disabled(true))
            .entry(ContextMenuEntry::new("丙"))
    });
    menu.update_in(visual, |m, w, cx| {
        m.select_first(&menu::SelectFirst, w, cx);
        assert_eq!(m.root.state.selected_index, Some(0));
        m.select_next(&menu::SelectNext, w, cx);
        assert_eq!(m.root.state.selected_index, Some(3));
        m.select_next(&menu::SelectNext, w, cx);
        assert_eq!(m.root.state.selected_index, Some(0));
        m.select_previous(&menu::SelectPrevious, w, cx);
        assert_eq!(m.root.state.selected_index, Some(3));
    });

    // 鼠标与键盘共享高亮；禁用项不可被鼠标选中。
    let confirmed = Rc::new(Cell::new(false));
    let target = confirmed.clone();
    let (menu, visual) = open_menu(cx, move |menu, _, _| {
        menu.entry(ContextMenuEntry::new("甲").checked(true))
            .entry(ContextMenuEntry::new("乙").disabled(true))
            .entry(ContextMenuEntry::new("丙").handler(move |_, _, _| target.set(true)))
            .entry(ContextMenuEntry::new("丁"))
            .select_checked_or_first()
    });
    visual.update(|window, cx| window.focus(&menu.focus_handle(cx), cx));

    let item2 = bounds(visual, "context-menu-item-2").center();
    visual.simulate_mouse_move(item2, None, Modifiers::default());
    assert_eq!(selected(visual, &menu), Some(2));
    assert!(!confirmed.get(), "移动鼠标只改变高亮");

    visual.dispatch_action(menu::SelectNext);
    assert_eq!(selected(visual, &menu), Some(3));

    let disabled = bounds(visual, "context-menu-item-1").center();
    visual.simulate_mouse_move(disabled, None, Modifiers::default());
    assert_eq!(selected(visual, &menu), Some(3), "禁用项不可被鼠标选中");

    visual.simulate_mouse_move(item2, None, Modifiers::default());
    visual.dispatch_action(menu::Confirm);
    assert!(confirmed.get(), "确认应执行鼠标选中的项");
}

#[gpui::test]
fn rows_align_label_end_slot_and_check_column(cx: &mut TestAppContext) {
    let (_, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("保存").end_slot_text("Ctrl-S"))
            .separator()
            .entry(ContextMenuEntry::new("关于 Zcv"))
    });
    let padding = scale::to_pixels_at(scale::S6, visual.update(|w, _| w.rem_size()));
    let rows = bounds(visual, "context-menu-rows");
    let row = bounds(visual, "context-menu-item-0");
    let label = bounds(visual, "context-menu-label-0");
    let shortcut = bounds(visual, "context-menu-shortcut-0");
    assert_close(label.left(), row.left() + padding, "名称左边缘应贴行内边距");
    assert_close(
        shortcut.right(),
        row.right() - padding,
        "行尾说明应贴行内边距",
    );
    assert_close(row.size.width, rows.size.width, "菜单行应铺满面板宽度");
    assert!(visual.debug_bounds("context-menu-shortcut-2").is_none());

    // 勾选列只在菜单含勾选项时占用，且同列名称左对齐。
    let (_, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("显示缩进参考线").checked(true))
            .entry(ContextMenuEntry::new("展开全部折叠"))
    });
    let checked_row = bounds(visual, "context-menu-item-0");
    let checked_label = bounds(visual, "context-menu-label-0");
    let plain_label = bounds(visual, "context-menu-label-1");
    assert!(visual.debug_bounds("context-menu-check-0").is_some());
    assert_close(
        checked_label.left(),
        plain_label.left(),
        "同一菜单内的名称应左对齐",
    );
    assert!(
        checked_label.left() > checked_row.left() + padding,
        "含勾选项的菜单应为勾选列留出缩进"
    );
}

#[gpui::test]
fn submenu_pointer_protection_category_switching_and_left_flip(cx: &mut TestAppContext) {
    // 1. 垂直移动立即切换分类。
    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.submenu(ContextMenuSubmenu::new(
            "分类一",
            vec![ContextMenuEntry::new("子项一").into()],
        ))
        .submenu(ContextMenuSubmenu::new(
            "分类二",
            vec![ContextMenuEntry::new("子项二").into()],
        ))
    });
    let item0 = bounds(visual, "context-menu-item-0");
    let item1 = bounds(visual, "context-menu-item-1");
    visual.simulate_mouse_move(item0.center(), None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(submenu_trigger(visual, &menu), Some(0));
    visual.simulate_mouse_move(
        point(item0.center().x, item1.center().y),
        None,
        Modifiers::default(),
    );
    visual.run_until_parked();
    assert_eq!(submenu_trigger(visual, &menu), Some(1));

    // 2. 斜向朝子菜单移动途径相邻分类时保持当前子菜单，点击子项执行命令。
    let executed = Rc::new(Cell::new(0usize));
    let exec = executed.clone();
    let (menu, visual) = open_menu(cx, move |menu, _, _| {
        menu.submenu(ContextMenuSubmenu::new(
            "分类一",
            vec![
                ContextMenuEntry::new("子项一").into(),
                ContextMenuEntry::new("子项二").into(),
                ContextMenuEntry::new("子项三")
                    .handler(move |_, _, _| exec.set(exec.get() + 1))
                    .into(),
            ],
        ))
        .submenu(ContextMenuSubmenu::new(
            "分类二",
            vec![ContextMenuEntry::new("另一子项").into()],
        ))
    });
    let item0 = bounds(visual, "context-menu-item-0");
    let item1 = bounds(visual, "context-menu-item-1");
    let start = point(item0.left() + px(24.0), item0.center().y);
    visual.simulate_mouse_move(start, None, Modifiers::default());
    visual.run_until_parked();
    let sub_bounds = bounds(visual, "submenu-panel");
    assert_eq!(submenu_trigger(visual, &menu), Some(0));

    let diagonal = point((start.x + sub_bounds.left()) * 0.5, item1.center().y);
    visual.simulate_mouse_move(diagonal, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        submenu_trigger(visual, &menu),
        Some(0),
        "斜向移动应保护当前子菜单"
    );

    let child2 = bounds(visual, "submenu-item-2").center();
    visual.simulate_mouse_move(child2, None, Modifiers::default());
    visual.simulate_click(child2, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(executed.get(), 1);

    // 3. 右边界向左翻转时的斜向保护及窄窗口大字号边界约束。
    let (menu, visual) = open_menu_with(cx, true, |menu, _, _| {
        menu.submenu(ContextMenuSubmenu::new(
            "右侧分类一",
            vec![
                ContextMenuEntry::new("子项 A").into(),
                ContextMenuEntry::new("子项 B").into(),
                ContextMenuEntry::new("子项 C").into(),
            ],
        ))
        .submenu(ContextMenuSubmenu::new(
            "右侧分类二",
            vec![ContextMenuEntry::new("子项 D").into()],
        ))
    });
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(500.0), px(400.0)));
    visual.run_until_parked();

    let item0 = bounds(visual, "context-menu-item-0");
    let item1 = bounds(visual, "context-menu-item-1");
    let start = point(item0.right() - px(24.0), item0.center().y);
    visual.simulate_mouse_move(start, None, Modifiers::default());
    visual.run_until_parked();

    let sub_bounds = bounds(visual, "submenu-panel");
    assert!(
        sub_bounds.right() <= item0.left() + px(1.0),
        "靠近右边界时子菜单应向左展开"
    );

    let diagonal = point(start.x * 0.25 + sub_bounds.right() * 0.75, item1.center().y);
    visual.simulate_mouse_move(diagonal, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(submenu_trigger(visual, &menu), Some(0));

    visual.simulate_window_resize(window, size(px(260.0), px(220.0)));
    visual.update(|window, _| {
        window.set_rem_size(px(20.0));
        window.refresh();
    });
    visual.run_until_parked();
    let sub = bounds(visual, "submenu-panel");
    assert!(sub.left() >= px(0.0) && sub.right() <= px(260.0));
    assert!(sub.top() >= px(0.0) && sub.bottom() <= px(220.0));
}

#[gpui::test]
fn submenu_keyboard_navigation_and_scroll_close(cx: &mut TestAppContext) {
    // 禁用分类、Info 与 Separator 不可选中；左右方向键开关子菜单。
    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.submenu(ContextMenuSubmenu::new(
            "可用分类",
            vec![
                SubmenuItem::Info("只读说明".into()),
                SubmenuItem::Separator,
                ContextMenuEntry::new("禁用命令").disabled(true).into(),
                ContextMenuEntry::new("可用命令").into(),
            ],
        ))
        .submenu(
            ContextMenuSubmenu::new("禁用分类", vec![ContextMenuEntry::new("不可达").into()])
                .disabled(true),
        )
        .info("版本 1.0.0")
    });
    visual.update(|window, cx| window.focus(&menu.focus_handle(cx), cx));
    visual.dispatch_action(menu::SelectFirst);
    assert_eq!(selected(visual, &menu), Some(0));
    visual.dispatch_action(menu::SelectNext);
    assert_eq!(selected(visual, &menu), Some(0));

    visual.dispatch_action(menu::OpenSubmenu);
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m
            .submenu
            .as_ref()
            .and_then(|s| s.state.selected_index)),
        Some(3)
    );
    visual.dispatch_action(menu::CloseSubmenu);
    visual.run_until_parked();
    assert_eq!(submenu_trigger(visual, &menu), None);
    assert_eq!(selected(visual, &menu), Some(0));

    // 父菜单锚点滚出可见区后子菜单自动关闭。
    let (menu, visual) = open_menu(cx, |mut menu, _, _| {
        menu = menu.submenu(ContextMenuSubmenu::new(
            "第一项分类",
            vec![ContextMenuEntry::new("子项").into()],
        ));
        for index in 1..40 {
            menu = menu.entry(ContextMenuEntry::new(format!("条目-{index:02}")));
        }
        menu
    });
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(640.0), px(220.0)));
    visual.run_until_parked();

    let item0 = bounds(visual, "context-menu-item-0");
    visual.simulate_mouse_move(item0.center(), None, Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_some());

    menu.read_with(visual, |m, _| m.root.state.scroll_handle.scroll_to_item(39));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    assert_eq!(
        submenu_trigger(visual, &menu),
        None,
        "锚点滚出可见区后子菜单应自动关闭"
    );
}

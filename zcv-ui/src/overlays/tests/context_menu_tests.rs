use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Context, DismissEvent, Entity, Modifiers, Pixels, Render, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};
use zcv_actions::{About, menu};
use zcv_theme::scale;

use super::*;

/// 把菜单面板挂进窗口根节点，使菜单行的实际布局可被测量。
struct MenuHost {
    menu: Entity<ContextMenu>,
}

struct AnchoredMenuHost {
    menu: Entity<ContextMenu>,
}

impl Render for AnchoredMenuHost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        div().size_full().child(
            crate::overlay(window)
                .anchor(crate::OverlayAnchor::AtPosition(gpui::point(
                    viewport.width - px(12.0),
                    viewport.height - px(12.0),
                )))
                .child(self.menu.clone()),
        )
    }
}

#[gpui::test]
fn long_context_menu_stays_inside_window_and_scrolls_to_keyboard_selection(
    cx: &mut TestAppContext,
) {
    let (host, visual) = cx.add_window_view(|window, cx| {
        let menu = ContextMenu::build(window, cx, |mut menu, _, _| {
            for index in 0..100 {
                menu = menu.entry(ContextMenuEntry::new(format!("文件-{index:03}.rs")));
            }
            menu
        });
        AnchoredMenuHost { menu }
    });
    let menu = host.read_with(visual, |host, _| host.menu.clone());
    let window = *visual.windows().last().unwrap();
    for viewport in [size(px(720.0), px(600.0)), size(px(320.0), px(180.0))] {
        visual.simulate_window_resize(window, viewport);
        visual.run_until_parked();
        let bounds = visual.debug_bounds("context-menu").unwrap();
        let scrollbar = visual
            .debug_bounds("context-menu-scrollbar")
            .expect("长菜单应挂载滚动条");
        assert!(scrollbar.size.height > px(0.0) && scrollbar.bottom() <= bounds.bottom());
        assert!(
            (bounds.right() - scrollbar.right() - px(1.0)).abs() < px(0.1),
            "滚动条轨道应贴菜单边框内侧，不叠加内容内边距"
        );
        assert!(
            bounds.top() >= px(0.0) && bounds.bottom() <= viewport.height,
            "菜单外框必须完整位于窗口内：{bounds:?}"
        );
        assert!(bounds.left() >= px(0.0) && bounds.right() <= viewport.width);
        assert!(
            bounds.size.height <= viewport.height * 0.75 + px(1.0),
            "长菜单最多占窗口高度的四分之三"
        );
        menu.read_with(visual, |menu, _| {
            assert!(
                menu.root.state.scroll_handle.max_offset().y > px(0.0),
                "长列表必须有真实滚动范围"
            );
            assert!(
                crate::thumb_geometry(
                    menu.root.state.scroll_handle.bounds().size.height,
                    menu.root.state.scroll_handle.max_offset().y,
                    px(0.0)
                )
                .is_some(),
                "溢出时必须能显示滚动滑块"
            );
        });
        menu.update_in(visual, |menu, window, cx| {
            menu.handle_select_last(&menu::SelectLast, window, cx)
        });
        visual.run_until_parked();
        let row = visual.debug_bounds("context-menu-item-99").unwrap();
        let rows = visual.debug_bounds("context-menu-rows").unwrap();
        assert!(
            row.top() >= rows.top() - px(1.0) && row.bottom() <= rows.bottom() + px(1.0),
            "键盘选中的最后一项必须可见：{row:?} / {rows:?}"
        );
        menu.update_in(visual, |menu, window, cx| {
            menu.select_first(&menu::SelectFirst, window, cx)
        });
        visual.run_until_parked();
    }
}

impl Render for MenuHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // 真实挂载（anchored 绝对定位）下面板宽度收缩到内容；
        // flex 容器在测试里提供同等的收缩上下文。
        div().size_full().flex().child(self.menu.clone())
    }
}

/// 结构尺寸是 rem 派生的分数值，布局会取整到像素；断言留半像素容差。
fn assert_close(actual: Pixels, expected: Pixels, what: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() < 0.5,
        "{what} 应在布局取整容差内：实际 {actual:?}，期望 {expected:?}"
    );
}

/// 构建菜单面板并挂进窗口，返回面板实体与窗口级上下文。
fn open_menu(
    cx: &mut TestAppContext,
    build: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
) -> (Entity<ContextMenu>, &mut VisualTestContext) {
    let (host, visual) = cx.add_window_view(move |window, cx| {
        let menu = ContextMenu::build(window, cx, build);
        MenuHost { menu }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let menu = visual.read_entity(&host, |host, _| host.menu.clone());
    (menu, visual)
}

/// 确认选中项：派发菜单项的 action 并发出关闭事件供宿主关闭浮层。
#[gpui::test]
fn confirm_dispatches_action_and_emits_dismiss(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(false));
    let invoked_by_action = invoked.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &About, _| invoked_by_action.set(true));
    });

    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::action("关于", About))
    });

    let dismissed = Rc::new(Cell::new(false));
    let dismissed_by_event = dismissed.clone();
    visual.update(|_, cx| {
        cx.subscribe(
            &menu,
            move |_: Entity<ContextMenu>, _: &DismissEvent, _: &mut App| {
                dismissed_by_event.set(true);
            },
        )
        .detach();
    });

    menu.update_in(visual, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();

    assert!(invoked.get(), "确认应派发菜单项的 action");
    assert!(dismissed.get(), "确认后应发出 DismissEvent");
}

#[gpui::test]
fn dropdown_initially_selects_the_checked_choice(cx: &mut TestAppContext) {
    let confirmed = Rc::new(Cell::new(false));
    let target = confirmed.clone();
    let (menu, visual) = open_menu(cx, move |menu, _, _| {
        menu.entry(ContextMenuEntry::new("浅色"))
            .entry(
                ContextMenuEntry::new("深色")
                    .checked(true)
                    .handler(move |_, _, _| {
                        target.set(true);
                    }),
            )
            .select_checked_or_first()
    });

    assert_eq!(
        visual.read_entity(&menu, |menu, _| menu.root.state.selected_index),
        Some(1),
        "展开时应高亮已勾选的选项",
    );
    menu.update_in(visual, |menu, window, cx| {
        menu.confirm(&menu::Confirm, window, cx)
    });
    assert!(confirmed.get(), "展开后可直接确认当前高亮项");
}

/// 键盘导航跳过分隔线与禁用项，并在首尾环绕。
#[gpui::test]
fn navigation_skips_separators_disabled_and_wraps(cx: &mut TestAppContext) {
    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("甲"))
            .separator()
            .entry(ContextMenuEntry::new("乙").disabled(true))
            .entry(ContextMenuEntry::new("丙"))
    });

    menu.update_in(visual, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        assert_eq!(menu.root.state.selected_index, Some(0), "第一项应被选中");

        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.root.state.selected_index,
            Some(3),
            "下一项应跳过分隔线与禁用项"
        );

        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.root.state.selected_index,
            Some(0),
            "末尾后应环绕回首项"
        );

        menu.select_previous(&menu::SelectPrevious, window, cx);
        assert_eq!(
            menu.root.state.selected_index,
            Some(3),
            "首项之前应环绕到末项"
        );
    });
}

#[gpui::test]
fn mouse_and_keyboard_share_the_highlight_and_confirmation(cx: &mut TestAppContext) {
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

    let pointer = visual
        .debug_bounds("context-menu-item-2")
        .expect("第三项应显示")
        .center();
    visual.simulate_mouse_move(pointer, None, gpui::Modifiers::default());
    assert_eq!(
        visual.read_entity(&menu, |menu, _| menu.root.state.selected_index),
        Some(2)
    );
    assert!(!confirmed.get(), "移动鼠标只改变高亮");

    visual.dispatch_action(menu::SelectNext);
    assert_eq!(
        visual.read_entity(&menu, |menu, _| menu.root.state.selected_index),
        Some(3),
        "方向键从鼠标选中的项继续移动高亮",
    );

    let disabled = visual
        .debug_bounds("context-menu-item-1")
        .expect("禁用项应显示")
        .center();
    visual.simulate_mouse_move(disabled, None, gpui::Modifiers::default());
    assert_eq!(
        visual.read_entity(&menu, |menu, _| menu.root.state.selected_index),
        Some(3),
        "禁用项不可被鼠标选中",
    );
    visual.simulate_mouse_move(pointer, None, gpui::Modifiers::default());
    visual.dispatch_action(menu::Confirm);
    assert!(confirmed.get(), "确认应执行鼠标选中的项");
}

/// 取消与无选中项的确认都只关闭菜单，不执行任何条目。
#[gpui::test]
fn cancel_and_confirm_without_selection_only_dismiss(cx: &mut TestAppContext) {
    let (menu, visual) = open_menu(cx, |menu, _, _| menu.entry(ContextMenuEntry::new("甲")));

    let dismiss_count = Rc::new(Cell::new(0usize));
    let count_by_event = dismiss_count.clone();
    visual.update(|_, cx| {
        cx.subscribe(
            &menu,
            move |_: Entity<ContextMenu>, _: &DismissEvent, _: &mut App| {
                count_by_event.set(count_by_event.get() + 1)
            },
        )
        .detach();
    });

    menu.update_in(visual, |menu, window, cx| {
        menu.confirm(&menu::Confirm, window, cx);
        menu.cancel(&menu::Cancel, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(dismiss_count.get(), 2, "无选中的确认与取消都应发出关闭事件");
}

/// 菜单项名称贴行首、行尾说明贴行尾；没有说明的项不留占位，
/// 面板宽度由行内容撑开而不是固定值。
#[gpui::test]
fn rows_align_label_and_end_slot_without_reserved_blank(cx: &mut TestAppContext) {
    let (_, cx) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("保存").end_slot_text("Ctrl-S"))
            .separator()
            .entry(ContextMenuEntry::new("关于 Zcv"))
    });

    let rem_size = cx.update(|window, _| window.rem_size());
    let padding = scale::to_pixels_at(scale::S6, rem_size);
    let rows = cx
        .debug_bounds("context-menu-rows")
        .expect("菜单面板应参与布局");
    let row = cx
        .debug_bounds("context-menu-item-0")
        .expect("菜单行应参与布局");
    let label = cx
        .debug_bounds("context-menu-label-0")
        .expect("菜单名称应参与布局");
    let shortcut = cx
        .debug_bounds("context-menu-shortcut-0")
        .expect("带行尾说明的菜单项应显示说明");

    assert_close(label.left(), row.left() + padding, "名称左边缘应贴行内边距");
    assert_close(
        shortcut.right(),
        row.right() - padding,
        "行尾说明应贴住行内边距，不残留空白",
    );
    assert_close(row.size.width, rows.size.width, "菜单行应铺满面板宽度");
    assert!(
        cx.debug_bounds("context-menu-shortcut-2").is_none(),
        "没有行尾说明的菜单项不应留出空白占位"
    );
}

/// 勾选列只在菜单确实含勾选项时占用；含勾选项时同列名称保持左对齐。
#[gpui::test]
fn check_column_is_reserved_only_for_checked_items(cx: &mut TestAppContext) {
    let (_, cx) = open_menu(cx, |menu, _, _| menu.entry(ContextMenuEntry::new("撤销")));
    let rem_size = cx.update(|window, _| window.rem_size());
    let padding = scale::to_pixels_at(scale::S6, rem_size);
    let plain_row = cx
        .debug_bounds("context-menu-item-0")
        .expect("菜单行应参与布局");
    let plain_label = cx
        .debug_bounds("context-menu-label-0")
        .expect("菜单名称应参与布局");
    assert_close(
        plain_label.left(),
        plain_row.left() + padding,
        "没有可勾选项的菜单不预留勾选列",
    );

    let (_, cx) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::new("显示缩进参考线").checked(true))
            .entry(ContextMenuEntry::new("展开全部折叠"))
    });
    let checked_row = cx
        .debug_bounds("context-menu-item-0")
        .expect("勾选行应参与布局");
    let checked_label = cx
        .debug_bounds("context-menu-label-0")
        .expect("勾选项名称应参与布局");
    let plain_label = cx
        .debug_bounds("context-menu-label-1")
        .expect("普通项名称应参与布局");

    assert!(
        cx.debug_bounds("context-menu-check-0").is_some(),
        "勾选项应显示勾选图标"
    );
    assert_close(
        checked_label.left(),
        plain_label.left(),
        "同一菜单内的名称应左对齐",
    );
    assert!(
        checked_label.left() > checked_row.left() + padding,
        "含勾选项的菜单应为勾选列留出缩进：名称 {:?}，行 {:?}",
        checked_label.left(),
        checked_row.left(),
    );
}

#[gpui::test]
fn submenu_pointer_protection_and_category_switching(cx: &mut TestAppContext) {
    let executed = Rc::new(Cell::new(0usize));
    let exec_a = executed.clone();
    let (menu, visual) = open_menu(cx, move |menu, _, _| {
        menu.submenu(ContextMenuSubmenu::new(
            "分类一",
            vec![
                ContextMenuEntry::new("子项一").into(),
                ContextMenuEntry::new("子项二").into(),
                ContextMenuEntry::new("子项三")
                    .handler(move |_, _, _| exec_a.set(exec_a.get() + 1))
                    .into(),
            ],
        ))
        .submenu(ContextMenuSubmenu::new(
            "分类二",
            vec![ContextMenuEntry::new("另一子项").into()],
        ))
    });

    let item0 = visual.debug_bounds("context-menu-item-0").unwrap();
    let item1 = visual.debug_bounds("context-menu-item-1").unwrap();

    // 悬停分类一打开子菜单，并记录起点。
    let start = point(item0.left() + px(24.0), item0.center().y);
    visual.simulate_mouse_move(start, None, Modifiers::default());
    visual.run_until_parked();
    let submenu_bounds = visual.debug_bounds("submenu-panel").unwrap();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index)),
        Some(0)
    );

    // 从分类一斜向朝子菜单底部移动，途径分类二但应保持分类一子菜单打开。
    let diagonal = point((start.x + submenu_bounds.left()) * 0.5, item1.center().y);
    visual.simulate_mouse_move(diagonal, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index)),
        Some(0),
        "斜向朝子菜单移动经过相邻分类时，应保护当前子菜单"
    );

    // 进入子菜单点击第三项，应执行命令并关闭整个菜单。
    let child2 = visual.debug_bounds("submenu-item-2").unwrap();
    visual.simulate_mouse_move(child2.center(), None, Modifiers::default());
    visual.simulate_click(child2.center(), Modifiers::default());
    visual.run_until_parked();
    assert_eq!(executed.get(), 1);
}

#[gpui::test]
fn submenu_switches_when_moving_vertically_to_other_category(cx: &mut TestAppContext) {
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

    let item0 = visual.debug_bounds("context-menu-item-0").unwrap();
    let item1 = visual.debug_bounds("context-menu-item-1").unwrap();
    visual.simulate_mouse_move(item0.center(), None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index)),
        Some(0)
    );

    // 垂直向下移动到分类二，不朝向子菜单，应立即切换。
    visual.simulate_mouse_move(
        point(item0.center().x, item1.center().y),
        None,
        Modifiers::default(),
    );
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index)),
        Some(1)
    );
}

#[gpui::test]
fn left_flipped_submenu_protects_diagonal_pointer_and_stays_in_narrow_window(
    cx: &mut TestAppContext,
) {
    let (host, visual) = cx.add_window_view(|window, cx| {
        let menu = ContextMenu::build(window, cx, |menu, _, _| {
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
        AnchoredMenuHost { menu }
    });
    let menu = host.read_with(visual, |h, _| h.menu.clone());
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(500.0), px(400.0)));
    visual.run_until_parked();

    let item0 = visual.debug_bounds("context-menu-item-0").unwrap();
    let item1 = visual.debug_bounds("context-menu-item-1").unwrap();
    let start = point(item0.right() - px(24.0), item0.center().y);
    visual.simulate_mouse_move(start, None, Modifiers::default());
    visual.run_until_parked();

    let submenu_bounds = visual.debug_bounds("submenu-panel").unwrap();
    assert!(
        submenu_bounds.right() <= item0.left() + px(1.0),
        "靠近右边界时子菜单应向左展开"
    );

    // 向左斜向移动到子菜单底部，途径分类二应受保护。
    let diagonal = point(
        start.x * 0.25 + submenu_bounds.right() * 0.75,
        item1.center().y,
    );
    visual.simulate_mouse_move(diagonal, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.submenu.as_ref().map(|s| s.trigger_index)),
        Some(0),
    );

    // 窄窗口和大字号下，父菜单与子菜单均不超出窗口。
    visual.simulate_window_resize(window, size(px(260.0), px(220.0)));
    visual.update(|window, _| {
        window.set_rem_size(px(20.0));
        window.refresh();
    });
    visual.run_until_parked();
    let sub = visual.debug_bounds("submenu-panel").unwrap();
    assert!(sub.left() >= px(0.0) && sub.right() <= px(260.0));
    assert!(sub.top() >= px(0.0) && sub.bottom() <= px(220.0));
}

#[gpui::test]
fn info_items_and_disabled_submenus_are_not_selectable_and_keyboard_navigates_cleanly(
    cx: &mut TestAppContext,
) {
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
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.root.state.selected_index),
        Some(0)
    );
    // 禁用分类与只读信息均应跳过，Next 仍停在 0。
    visual.dispatch_action(menu::SelectNext);
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.root.state.selected_index),
        Some(0)
    );

    // 展开可用分类，子菜单跳过 Info、Separator 与 disabled，直接选中第 3 项。
    visual.dispatch_action(menu::OpenSubmenu);
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&menu, |m, _| m
            .submenu
            .as_ref()
            .and_then(|s| s.state.selected_index)),
        Some(3)
    );

    // 左方向键关闭子菜单并保留在原触发分类上。
    visual.dispatch_action(menu::CloseSubmenu);
    visual.run_until_parked();
    assert!(visual.read_entity(&menu, |m, _| m.submenu.is_none()));
    assert_eq!(
        visual.read_entity(&menu, |m, _| m.root.state.selected_index),
        Some(0)
    );
}

#[gpui::test]
fn scrolling_parent_menu_closes_submenu_when_anchor_leaves_viewport(cx: &mut TestAppContext) {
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

    let item0 = visual.debug_bounds("context-menu-item-0").unwrap();
    visual.simulate_mouse_move(item0.center(), None, Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("submenu-panel").is_some());

    // 滚动父菜单到底部，第 0 项完全离开可见区域，子菜单应自动关闭。
    menu.read_with(visual, |menu, _| {
        menu.root.state.scroll_handle.scroll_to_item(39);
    });
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    assert!(
        visual.read_entity(&menu, |m, _| m.submenu.is_none()),
        "锚点滚出可见区后子菜单应自动关闭"
    );
}

#[gpui::test]
fn boxed_action_dispatches_action_and_renders_shortcut(cx: &mut TestAppContext) {
    let invoked = Rc::new(Cell::new(false));
    let invoked_by_action = invoked.clone();
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new("ctrl-alt-a", About, None)]);
        cx.on_action(move |_: &About, _| invoked_by_action.set(true));
    });

    let (menu, visual) = open_menu(cx, |menu, _, _| {
        menu.entry(ContextMenuEntry::boxed_action("关于", Box::new(About)))
    });
    visual.run_until_parked();

    assert!(
        visual.debug_bounds("context-menu-shortcut-0").is_some(),
        "boxed_action 应从 keymap 自动解析并渲染快捷键"
    );

    let dismissed = Rc::new(Cell::new(false));
    let dismissed_by_event = dismissed.clone();
    visual.update(|_, cx| {
        cx.subscribe(
            &menu,
            move |_: Entity<ContextMenu>, _: &DismissEvent, _: &mut App| {
                dismissed_by_event.set(true);
            },
        )
        .detach();
    });

    menu.update_in(visual, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();

    assert!(invoked.get(), "确认应派发 boxed_action 绑定的 action");
    assert!(dismissed.get(), "确认后应发出 DismissEvent");
}

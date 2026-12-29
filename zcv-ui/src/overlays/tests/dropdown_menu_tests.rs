use std::{cell::Cell, rc::Rc};

use gpui::{
    Entity, KeyBinding, KeyUpEvent, Keystroke, Modifiers, Pixels, Render, Size, TestAppContext,
    VisualTestContext, point, px, size,
};
use zcv_actions::menu;

use super::*;

struct DropdownExample {
    layer: PopoverLayer,
    chosen: Rc<Cell<usize>>,
    trigger_y: Pixels,
}

impl Render for DropdownExample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let labels = ["竖线", "实心方块", "下划线", "空心方块"];
        let current = self.chosen.get();
        let entries = labels
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let chosen = self.chosen.clone();
                ContextMenuEntry::new(label)
                    .checked(index == current)
                    .handler(move |_, _, _| chosen.set(index))
            })
            .collect();
        div()
            .size_full()
            .p(scale::S16)
            .pt(self.trigger_y)
            .child(DropdownMenu::new(
                "cursor",
                labels[current],
                entries,
                self.layer.clone(),
            ))
    }
}

fn open_dropdown(
    cx: &mut TestAppContext,
    initial: usize,
    trigger_y: Pixels,
    window_size: Option<Size<Pixels>>,
) -> (
    Entity<DropdownExample>,
    Rc<Cell<usize>>,
    &mut VisualTestContext,
) {
    let chosen = Rc::new(Cell::new(initial));
    let (example, visual) = cx.add_window_view(|_, _| DropdownExample {
        layer: PopoverLayer::default(),
        chosen: chosen.clone(),
        trigger_y,
    });
    if let Some(win_size) = window_size {
        let window = *visual.windows().last().expect("窗口应已创建");
        visual.simulate_window_resize(window, win_size);
    }
    (example, chosen, visual)
}

fn press_enter(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("Enter 应能解析"),
    });
}

#[gpui::test]
fn trigger_width_and_keyboard_mouse_commit_flow(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([
            KeyBinding::new("down", menu::SelectNext, Some("menu")),
            KeyBinding::new("enter", menu::Confirm, Some("menu")),
            KeyBinding::new("escape", menu::Cancel, Some("menu")),
        ]);
    });

    // 触发按钮宽度随当前值文本变化。
    let (example, chosen, visual) = open_dropdown(cx, 0, px(16.0), None);
    let short = visual.debug_bounds("dropdown-trigger").unwrap().size.width;
    example.update(visual, |_, cx| {
        chosen.set(1);
        cx.notify();
    });
    assert!(
        visual.debug_bounds("dropdown-trigger").unwrap().size.width > short,
        "较长的当前值应撑宽按钮"
    );

    // 展开后从当前值导航，仅确认或点击条目时提交。
    let (_, chosen, visual) = open_dropdown(cx, 1, px(16.0), Some(size(px(720.0), px(600.0))));
    let trigger = visual.debug_bounds("dropdown-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    let panel = visual.debug_bounds("overlay-panel").unwrap();
    assert!(panel.top() >= trigger.bottom() - px(1.0));

    visual.simulate_keystrokes("down");
    assert_eq!(chosen.get(), 1, "移动高亮不应提交新值");
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("overlay-panel").is_none());
    assert_eq!(chosen.get(), 1);

    press_enter(visual);
    assert!(
        visual.debug_bounds("overlay-panel").is_some(),
        "焦点应返回按钮"
    );
    visual.simulate_keystrokes("down enter");
    assert_eq!(chosen.get(), 2);
    assert!(visual.debug_bounds("overlay-panel").is_none());

    press_enter(visual);
    assert!(visual.debug_bounds("overlay-panel").is_some());
    visual.simulate_click(point(px(600.0), px(500.0)), Modifiers::default());
    assert!(visual.debug_bounds("overlay-panel").is_none());
    assert_eq!(chosen.get(), 2);

    visual.simulate_click(trigger.center(), Modifiers::default());
    let row = visual.debug_bounds("context-menu-item-3").unwrap();
    visual.simulate_click(row.center(), Modifiers::default());
    assert_eq!(chosen.get(), 3);
    assert!(visual.debug_bounds("overlay-panel").is_none());
}

#[gpui::test]
fn dropdown_surface_flip_above_and_short_window_scroll_fit(cx: &mut TestAppContext) {
    // 1. 面板保留圆角背景且不被锚点裁剪。
    let (_, _, visual) = open_dropdown(cx, 0, px(80.0), None);
    let trigger = visual.debug_bounds("dropdown-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    let panel = visual.debug_bounds("overlay-panel").unwrap();
    visual.update(|window, cx| {
        let bounds = panel.scale(window.scale_factor());
        let background = color::current(cx).elevated.into();
        let surfaces: Vec<_> = window
            .painted_quads()
            .into_iter()
            .filter(|q| q.bounds == bounds && q.background == background)
            .collect();
        assert!(
            surfaces
                .iter()
                .any(|s| s.corner_radii.top_left.as_f32() > 0.0)
        );
        let visible = surfaces
            .iter()
            .map(|s| s.bounds.intersect(&s.content_mask.bounds))
            .reduce(|a, b| a.union(&b))
            .expect("应绘制菜单面板背景");
        assert_eq!(visible, bounds, "菜单面板不应被锚点裁剪");
    });

    // 2. 靠近底部时向上展开并与按钮左对齐。
    let (_, _, visual) = open_dropdown(cx, 0, px(240.0), Some(size(px(320.0), px(300.0))));
    let trigger = visual.debug_bounds("dropdown-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    let panel = visual.debug_bounds("overlay-panel").unwrap();
    assert!(panel.bottom() < trigger.top() && panel.top() > px(0.0));
    assert_eq!(panel.left(), trigger.left());

    // 3. 矮窗口下收缩到窗口内且滚动条贴边框内侧。
    let (_, _, visual) = open_dropdown(cx, 0, px(48.0), Some(size(px(320.0), px(145.0))));
    let trigger = visual.debug_bounds("dropdown-trigger").unwrap();
    visual.simulate_click(trigger.center(), Modifiers::default());
    let panel = visual.debug_bounds("overlay-panel").unwrap();
    let rows = visual.debug_bounds("context-menu-rows").unwrap();
    assert!(panel.top() > trigger.bottom() && panel.bottom() < px(145.0));
    assert!(rows.top() > panel.top() && rows.bottom() < panel.bottom());
    let scrollbar = visual.debug_bounds("context-menu-scrollbar").unwrap();
    let menu = visual.debug_bounds("context-menu").unwrap();
    assert!(
        (menu.right() - scrollbar.right() - px(1.0)).abs() < px(0.1)
            && (scrollbar.top() - menu.top() - px(1.0)).abs() < px(0.1)
            && (menu.bottom() - scrollbar.bottom() - px(1.0)).abs() < px(0.1),
        "滚动条轨道应贴收缩后的菜单边框内侧"
    );
}

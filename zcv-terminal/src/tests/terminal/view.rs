use std::time::{Duration, Instant};

use super::super::super::*;
use crate::{
    TerminalView,
    tests::support::{display_only_terminal, write_output},
};
use gpui::{
    BorrowAppContext as _, ClipboardItem, Context, Entity, EntityInputHandler, IntoElement,
    KeyBinding, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, Window, div,
    point, prelude::*, px, size,
};
use zcv_actions::{Copy, Interrupt, Paste};
use zcv_settings::{SettingsStore, UserSettings};

#[derive(Default)]
struct EmptyView;

impl Render for EmptyView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn build_terminal(cx: &mut TestAppContext) -> Entity<Terminal> {
    cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx))
}

fn open_terminal_view(
    cx: &mut TestAppContext,
) -> (
    Entity<Terminal>,
    Entity<TerminalView>,
    &mut VisualTestContext,
) {
    let terminal = build_terminal(cx);
    let for_view = terminal.clone();
    let (view, cx) = cx.add_window_view(move |_, cx| TerminalView::new(for_view, cx));
    cx.run_until_parked();
    (terminal, view, cx)
}

async fn wait_for_content(
    cx: &mut VisualTestContext,
    terminal: &Entity<Terminal>,
    mut predicate: impl FnMut(&Content) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let matched = cx.update(|_, cx| {
            terminal.update(cx, |t, cx| t.sync(cx));
            predicate(terminal.read(cx).last_content())
        });
        if matched {
            return;
        }
        assert!(Instant::now() < deadline, "等待终端内容超时");
        cx.background_executor
            .timer(Duration::from_millis(20))
            .await;
        cx.run_until_parked();
    }
}

fn scroll_away_from_bottom(cx: &mut VisualTestContext, terminal: &Entity<Terminal>) {
    cx.update(|_, cx| {
        terminal.update(cx, |t, cx| {
            let mut output = Vec::new();
            for i in 0..500 {
                output.extend_from_slice(format!("line-{i:03}\r\n").as_bytes());
            }
            write_output(t, &output, cx);
            t.sync(cx);
            t.scroll_lines(3, cx);
            t.sync(cx);
        });
    });
    assert!(
        cx.update(|_, cx| terminal.read(cx).last_content().display_offset > 0),
        "按键前应已滚离底部"
    );
}

fn set_cursor_shape(cx: &mut TestAppContext, shape: &str) {
    cx.update(|cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(&format!(r#"{{"terminal_cursor_shape":"{shape}"}}"#))
                .unwrap();
        });
    });
    cx.run_until_parked();
}

/// 模拟器输出投影到快照；像素高度变化时模型立即持有最新边界，不等待 PTY resize。
#[gpui::test]
async fn terminal_output_and_size_snapshot_updates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let terminal = build_terminal(cx);
    let (_, cx) = cx.add_window_view(|_, _| EmptyView);

    cx.update(|_, cx| {
        terminal.update(cx, |t, cx| write_output(t, b"zcv-terminal-ok\r\n", cx));
    });
    wait_for_content(cx, &terminal, |c| {
        c.cells
            .iter()
            .map(|ic| ic.cell.character())
            .collect::<String>()
            .contains("zcv-terminal-ok")
    })
    .await;

    let first_bounds = TerminalBounds::new(px(8.), px(16.), size(px(100.), px(100.)));
    let pixel_changed_bounds = TerminalBounds::new(px(8.), px(16.), size(px(101.), px(101.)));
    cx.update(|_, cx| {
        terminal.update(cx, |t, cx| {
            t.set_size(first_bounds, cx);
            t.sync(cx);
            t.set_size(pixel_changed_bounds, cx);
            t.sync(cx);
        });
    });
    assert_eq!(
        cx.update(|_, cx| terminal.read(cx).last_content().terminal_bounds),
        pixel_changed_bounds
    );
}

/// 焦点先于首次挂载到达视图时同步到终端状态机；验证光标焦点绑定、IME 候选窗定位与渲染冒烟。
#[gpui::test]
async fn terminal_view_focus_cursor_ime_and_render(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let terminal = build_terminal(cx);
    let for_view = terminal.clone();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let view = TerminalView::new(for_view, cx);
        let focus = view.focus_handle();
        window.focus(&focus, cx);
        view
    });
    cx.run_until_parked();

    assert!(
        cx.read_entity(&terminal, |t, _| t.term.lock().is_focused),
        "终端状态机应从首次挂载时的权威焦点句柄同步聚焦状态"
    );

    let (unfocused, focused) = cx.update(|_, cx| {
        (
            view.read(cx).should_show_cursor(false, cx),
            view.read(cx).should_show_cursor(true, cx),
        )
    });
    assert!(!unfocused, "失焦时不应显示光标");
    assert!(focused, "聚焦时应显示光标");

    cx.background_executor
        .timer(Duration::from_millis(100))
        .await;
    cx.run_until_parked();

    let bounds = cx
        .update(|window, cx| {
            view.update(cx, |v, cx| {
                v.bounds_for_range(0..0, window.bounds(), window, cx)
            })
        })
        .expect("渲染后候选窗位置应有效");
    assert!(f32::from(bounds.origin.x) >= 0. && f32::from(bounds.origin.y) >= 0.);

    // 渲染冒烟：输入写入不依赖 PTY 且再次渲染不 panic。
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.terminal
                .update(cx, |t, cx| t.write_input(b"echo rendered\n".to_vec(), cx));
        });
    });
    cx.run_until_parked();
}

/// 空终端首次渲染前可建立选区手势；选区设置后反映到快照，输入后清除。
#[gpui::test]
async fn selection_lifecycle_and_pre_output_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let terminal = build_terminal(cx);
    let (_, cx) = cx.add_window_view(|_, _| EmptyView);

    let started = cx.update(|_, cx| {
        terminal.update(cx, |t, cx| {
            let event = gpui::MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(16.), px(16.)),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: true,
            };
            let geometry = SelectionGeometry {
                origin: point(px(0.), px(0.)),
                cell_width: px(8.),
                line_height: px(16.),
                screen_lines: 30,
            };
            let ok = t.mouse_down(&event, geometry, cx);
            t.sync(cx);
            ok && t.selection_started()
        })
    });
    assert!(started, "空终端首次渲染前也应能开始选区");

    wait_for_content(cx, &terminal, |c| !c.cells.is_empty()).await;
    let has_selection = cx.update(|window, cx| {
        terminal.update(cx, |t, cx| {
            t.set_size(
                TerminalBounds::new(px(8.), px(16.), window.bounds().size),
                cx,
            );
            t.select_range(
                SelectionType::Simple,
                SelectionPoint {
                    point: Point { line: 0, column: 0 },
                    side: SelectionSide::Left,
                },
                Some(SelectionPoint {
                    point: Point { line: 0, column: 3 },
                    side: SelectionSide::Right,
                }),
                cx,
            );
            t.sync(cx);
        });
        terminal.read(cx).last_content().selection.is_some()
    });
    assert!(has_selection, "设置选择后内容快照应携带选择");

    let cleared = cx.update(|_, cx| {
        terminal.update(cx, |t, cx| {
            t.write_input(Vec::new(), cx);
            t.sync(cx);
        });
        terminal.read(cx).last_content().selection.is_none()
    });
    assert!(cleared, "清除选择后内容快照不应再有选择");
}

/// 拖拽选择可在视口外释放；释放后移回终端不能继续改写已完成的选择。
#[gpui::test]
async fn releasing_selection_outside_the_terminal_ends_the_pointer_gesture(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (terminal, _view, cx) = open_terminal_view(cx);
    cx.refresh().expect("测试窗口应可刷新");

    let (start, outside, return_to_terminal) = cx.update(|window, _| {
        let bounds = window.bounds();
        (
            point(bounds.left() + px(16.), bounds.top() + px(16.)),
            point(bounds.right() + px(160.), bounds.bottom() + px(160.)),
            point(bounds.left() + px(48.), bounds.top() + px(16.)),
        )
    });

    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.refresh().expect("按下后应能刷新选择锚点");
    cx.simulate_mouse_move(outside, Some(MouseButton::Left), Modifiers::default());
    cx.refresh().expect("拖出视口后应能刷新选择");
    let before = cx
        .read_entity(&terminal, |t, _| t.last_content().selection)
        .expect("拖拽后应存在选择范围");

    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(
        !cx.read_entity(&terminal, |t, _| t.selection_started()),
        "视口外释放也应结束终端指针手势"
    );

    cx.simulate_mouse_move(return_to_terminal, None, Modifiers::default());
    cx.refresh().expect("无按键移动后应能刷新");
    let after = cx
        .read_entity(&terminal, |t, _| t.last_content().selection)
        .expect("释放后选择范围应保留以供复制");
    assert_eq!(after, before, "释放后无按键移动不得继续扩展选择");
}

/// 验证 ctrl-c（有选区复制、无选区中断）与 ctrl-v（空剪贴板无副作用、非空剪贴板粘贴回底）。
#[gpui::test]
async fn ctrl_c_and_ctrl_v_keybindings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|app| {
        app.bind_keys([
            KeyBinding::new("ctrl-c", Interrupt, Some("Terminal")),
            KeyBinding::new("ctrl-c", Copy, Some("Terminal && selection")),
            KeyBinding::new("ctrl-v", Paste, Some("Terminal")),
        ]);
    });

    // 1. 无选区时 ctrl-c 触发 Interrupt（滚回底部）且不写剪贴板；空剪贴板 ctrl-v 无副作用。
    let (terminal, view, vcx) = open_terminal_view(cx);
    scroll_away_from_bottom(vcx, &terminal);
    vcx.update(|window, cx| window.focus(&view.read(cx).focus_handle(), cx));
    vcx.refresh().expect("聚焦后应能刷新");

    vcx.simulate_keystrokes("ctrl-v");
    vcx.update(|_, cx| terminal.update(cx, |t, cx| t.sync(cx)));
    assert!(
        vcx.update(|_, cx| terminal.read(cx).last_content().display_offset > 0),
        "空剪贴板时粘贴不应改变视口"
    );

    vcx.simulate_keystrokes("ctrl-c");
    vcx.run_until_parked();
    let (offset, clipboard) = vcx.update(|_, cx| {
        terminal.update(cx, |t, cx| t.sync(cx));
        (
            terminal.read(cx).last_content().display_offset,
            cx.read_from_clipboard().and_then(|item| item.text()),
        )
    });
    assert_eq!(offset, 0, "无选区时 ctrl-c 应分发 Interrupt 滚回底部");
    assert!(clipboard.is_none(), "无选区时 ctrl-c 不应写剪贴板");

    // 2. 非空剪贴板 ctrl-v 写入输入并滚回底部。
    scroll_away_from_bottom(vcx, &terminal);
    vcx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("pasted text".to_string()));
    });
    vcx.simulate_keystrokes("ctrl-v");
    vcx.update(|_, cx| terminal.update(cx, |t, cx| t.sync(cx)));
    assert_eq!(
        vcx.update(|_, cx| terminal.read(cx).last_content().display_offset),
        0,
        "粘贴应把视口带回底部"
    );

    // 3. 有选区时 ctrl-c 命中复制，写入剪贴板且保留选区。
    let (terminal, view, vcx) = open_terminal_view(cx);
    vcx.update(|_, cx| {
        terminal.update(cx, |t, cx| {
            write_output(t, b"hello terminal\r\n", cx);
            t.select_range(
                SelectionType::Simple,
                SelectionPoint {
                    point: Point { line: 0, column: 0 },
                    side: SelectionSide::Left,
                },
                Some(SelectionPoint {
                    point: Point { line: 0, column: 5 },
                    side: SelectionSide::Left,
                }),
                cx,
            );
            t.sync(cx);
        });
    });
    assert_eq!(
        vcx.update(|_, cx| terminal.read(cx).last_content().selection_text.clone())
            .as_deref(),
        Some("hello")
    );
    vcx.update(|window, cx| window.focus(&view.read(cx).focus_handle(), cx));
    vcx.refresh().expect("建立选区后应能刷新");
    vcx.simulate_keystrokes("ctrl-c");
    vcx.run_until_parked();
    let (clipboard, has_selection) = vcx.update(|_, cx| {
        (
            cx.read_from_clipboard().and_then(|item| item.text()),
            terminal.update(cx, |t, cx| {
                t.sync(cx);
                t.last_content().selection.is_some()
            }),
        )
    });
    assert_eq!(clipboard.as_deref(), Some("hello"));
    assert!(has_selection, "复制不应清除选区");
}

/// 修改光标设置后更新所有已打开会话，同时保留程序指定的光标样式与隐藏状态。
#[gpui::test]
fn terminal_cursor_configuration_updates_and_preserves_program_style(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let terminals = [build_terminal(cx), build_terminal(cx)];
    for (setting, expected) in [
        ("underline", CursorShape::Underline),
        ("bar", CursorShape::Beam),
        ("hollow", CursorShape::HollowBlock),
        ("block", CursorShape::Block),
    ] {
        set_cursor_shape(cx, setting);
        for terminal in &terminals {
            terminal.update(cx, |t, cx| {
                t.sync(cx);
                assert_eq!(t.last_content().cursor.shape, expected);
            });
        }
    }

    let terminal = &terminals[0];
    terminal.update(cx, |t, cx| write_output(t, b"\x1b[3 q", cx));
    set_cursor_shape(cx, "bar");
    terminal.update(cx, |t, cx| {
        t.sync(cx);
        assert_eq!(t.last_content().cursor.shape, CursorShape::Underline);
        write_output(t, b"\x1b[0 q", cx);
        t.sync(cx);
        assert_eq!(t.last_content().cursor.shape, CursorShape::Beam);
        write_output(t, b"\x1b[?25l", cx);
    });
    set_cursor_shape(cx, "hollow");
    terminal.update(cx, |t, cx| {
        t.sync(cx);
        assert_eq!(t.last_content().cursor.shape, CursorShape::Hidden);
        write_output(t, b"\x1b[?25h", cx);
        t.sync(cx);
        assert_eq!(t.last_content().cursor.shape, CursorShape::HollowBlock);
    });
}

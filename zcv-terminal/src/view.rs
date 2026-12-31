//! 终端视图：焦点管理、键盘/滚轮输入与渲染元素的组装。

use std::ops::Range;

use anyhow::Context as _;
use gpui::{
    App, Bounds, Context, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyContext, KeyDownEvent, Pixels, Point, Render, ScrollEvent, SharedString,
    Subscription, UTF16Selection, Window, div, prelude::*, px,
};

use crate::{
    Event, Modes, Terminal, TerminalBuilder,
    element::TerminalElement,
    mappings::{keys, mouse},
    terminal_scrollbar::TerminalScrollHandle,
};

use zcv_actions::{
    Clear, CloseTab, Copy, DecreaseFontSize, IncreaseFontSize, Interrupt, Paste, ResetFontSize,
};
use zcv_i18n::{fmt, key, t};
use zcv_theme::{color, scale};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, ContextMenu, ContextMenuEntry, ContextMenuHost, Scrollbar,
    Text, content_inset,
};
use zcv_workspace::{Item, ItemEvent, SerializedPaneItem};

pub(crate) struct TerminalView {
    pub(crate) terminal: Entity<Terminal>,
    focus: FocusHandle,
    context_menu: ContextMenuHost,
    /// 输入法合成中的 marked 文本。
    ime_marked_text: Option<String>,
    /// 光标格的像素 bounds（元素相对坐标），IME 候选窗定位用。
    last_cursor_bounds: Option<Bounds<Pixels>>,
    /// 终端回看状态在滚动条组件中的投影。
    scroll_handle: TerminalScrollHandle,
    /// 与终端视图同生命周期的滚动条，保留跨帧的拖拽状态。
    scrollbar: Scrollbar<TerminalScrollHandle>,
    initialized: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalView {
    pub(crate) fn new(terminal: Entity<Terminal>, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let scroll_handle = TerminalScrollHandle::new();
        let context_menu = ContextMenuHost::new(focus.clone(), cx.entity_id());
        let mut view = TerminalView {
            terminal,
            focus,
            context_menu,
            ime_marked_text: None,
            last_cursor_bounds: None,
            scrollbar: Scrollbar::vertical(scroll_handle.clone(), cx.entity_id()),
            scroll_handle,
            initialized: false,
            _subscriptions: Vec::new(),
        };
        view.subscribe_terminal_events(cx);
        view
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 终端字体大小（像素）。
    pub(crate) fn font_size(&self, cx: &App) -> Pixels {
        px(self.terminal.read(cx).settings(cx).font_size)
    }

    /// 终端行高（像素），字体大小 × 行高倍率。
    pub(crate) fn line_height(&self, cx: &App) -> Pixels {
        let settings = self.terminal.read(cx).settings(cx);
        px(settings.font_size * settings.line_height)
    }

    /// 输入法组合中的 marked 文本（供渲染预览）。
    pub(crate) fn marked_text(&self) -> Option<&str> {
        self.ime_marked_text.as_deref()
    }

    /// 记录光标格像素位置（渲染元素每帧更新，供 IME 候选窗定位）。
    pub(crate) fn set_ime_cursor_bounds(&mut self, bounds: Bounds<Pixels>) {
        self.last_cursor_bounds = Some(bounds);
    }

    /// 排空终端事件队列并刷新渲染快照（渲染元素每帧调用）。
    pub(crate) fn sync(&mut self, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| terminal.sync(cx));
    }

    fn subscribe_terminal_events(&mut self, cx: &mut Context<Self>) {
        self._subscriptions.clear();
        let subscription =
            cx.subscribe(&self.terminal, |_view, _, event: &Event, cx| match event {
                // 标题变化时通知 Pane 刷新标签栏标题。
                Event::TitleChanged(_) => cx.emit(ItemEvent::UpdateTab),
                Event::Error(message) => cx.emit(ItemEvent::Error(message.clone())),
                Event::Wakeup
                | Event::Bell
                | Event::SelectionsChanged
                | Event::ProcessExited(_) => {
                    cx.notify();
                }
            });
        // 观察 Terminal 的 notify（滚动、选择、输入等触发），保证视图重绘。
        let observe = cx.observe(&self.terminal, |_, _, cx| cx.notify());
        self._subscriptions.push(subscription);
        self._subscriptions.push(observe);
    }

    /// 按当前工作目录重新启动终端进程，替换内部实体并重建订阅。
    pub(crate) fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self
            .terminal
            .read(cx)
            .working_directory()
            .map(std::path::Path::to_path_buf);
        let prepared = match TerminalBuilder::new().set_cwd(cwd).build(cx) {
            Ok(prepared) => prepared,
            Err(error) => {
                cx.emit(ItemEvent::Error(fmt::terminal::restart_failed(
                    cx,
                    format_args!("{error:#}"),
                )));
                return;
            }
        };
        let next_terminal = cx.new(|cx| prepared.activate(cx));
        let _ = self.terminal.update(cx, |terminal, _| terminal.close());
        self.terminal = next_terminal;
        self.ime_marked_text = None;
        self.subscribe_terminal_events(cx);
        let focused = self.focus.is_focused(window);
        self.terminal
            .update(cx, |terminal, cx| terminal.focus_terminal(focused, cx));
        cx.emit(ItemEvent::UpdateTab);
        cx.notify();
    }

    pub(crate) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (has_selection, exited) = {
            let terminal = self.terminal.read(cx);
            (
                terminal.last_content().selection.is_some(),
                terminal.is_exited(),
            )
        };
        let focus = self.focus.clone();
        let weak = cx.weak_entity();
        let menu = ContextMenu::build(window, cx, move |menu, _, cx| {
            let entry =
                |label: &'static str,
                 disabled: bool,
                 action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                    let view = weak.clone();
                    ContextMenuEntry::new(label)
                        .disabled(disabled)
                        .handler(move |_, window, cx| {
                            let _ = view.update(cx, |view, cx| action(view, window, cx));
                        })
                };
            fn action_entry<A: gpui::Action + 'static>(
                weak: &gpui::WeakEntity<TerminalView>,
                label: &'static str,
                action: A,
                disabled: bool,
                handler: fn(&mut TerminalView, &mut Window, &mut Context<TerminalView>),
            ) -> ContextMenuEntry {
                let view = weak.clone();
                ContextMenuEntry::action_handler(label, action, move |_, window, cx| {
                    let _ = view.update(cx, |view, cx| handler(view, window, cx));
                })
                .disabled(disabled)
            }
            let mut menu = menu
                .context(focus)
                .entry(action_entry(
                    &weak,
                    t(cx, key::terminal::COPY),
                    Copy,
                    !has_selection,
                    |v, w, cx| v.handle_copy(&Copy, w, cx),
                ))
                .entry(action_entry(
                    &weak,
                    t(cx, key::terminal::PASTE),
                    Paste,
                    exited,
                    |v, w, cx| v.handle_paste(&Paste, w, cx),
                ))
                .separator()
                .entry(action_entry(
                    &weak,
                    t(cx, key::terminal::CLEAR),
                    Clear,
                    exited,
                    |v, w, cx| v.handle_clear(&Clear, w, cx),
                ))
                .entry(action_entry(
                    &weak,
                    t(cx, key::terminal::INTERRUPT),
                    Interrupt,
                    exited,
                    |v, w, cx| v.handle_interrupt(&Interrupt, w, cx),
                ));
            if exited {
                menu = menu.separator().entry(entry(
                    t(cx, key::terminal::RESTART),
                    false,
                    Self::restart,
                ));
            }
            menu
        });
        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    fn set_focused(&mut self, focused: bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, cx| terminal.focus_terminal(focused, cx));
        cx.notify();
    }

    /// 光标是否绘制：与焦点绑定（失焦隐藏；聚焦恒显示，终端光标不闪烁）。
    /// 实时查询焦点状态。
    pub(crate) fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub(crate) fn should_show_cursor(&self, focused: bool, _cx: &App) -> bool {
        focused
    }

    /// 终端焦点的按键分发上下文。
    ///
    /// 基础上下文为 Terminal，存在选区时追加 selection。
    /// 终端中存在选区时，复制优先于中止。
    /// 选区变化经 SelectionsChanged 触发重绘，每帧重新求值。
    pub(crate) fn dispatch_context(&self, cx: &App) -> KeyContext {
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("Terminal");
        if self.terminal.read(cx).last_content().selection.is_some() {
            context.add("selection");
        }
        context
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal.read(cx).is_exited() {
            return;
        }
        let mode = self.terminal.read(cx).last_content().mode;
        let option_as_meta = self.terminal.read(cx).settings(cx).option_as_meta;
        if let Some(input) = keys::to_esc_str(&event.keystroke, &mode, option_as_meta) {
            self.terminal.update(cx, |terminal, cx| {
                terminal.write_input(input.into_bytes(), cx)
            });
            // 已作为终端输入处理的键停止事件传播：否则平台会继续走文本输入通道（replace_text_in_range）导致同一按键写入两次（空格、alt+字符等）。
            cx.stop_propagation();
        }
    }

    /// 复制选择到系统剪贴板（复用 editor::Copy 动作名，keymap 与编辑器一致）。
    fn handle_copy(&mut self, _: &Copy, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, cx| terminal.copy(window, cx));
    }

    /// 粘贴剪贴板内容到终端（复用 editor::Paste 动作名）。
    fn handle_paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.terminal
                .update(cx, |terminal, cx| terminal.paste(&text, cx));
        }
    }

    /// 清屏。
    fn handle_clear(&mut self, _: &Clear, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| terminal.clear(cx));
    }

    /// 向前台进程发送 ETX（0x03），由终端驱动解释为 SIGINT。
    fn handle_interrupt(&mut self, _: &Interrupt, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, cx| terminal.write_input(vec![0x03], cx));
        cx.stop_propagation();
    }

    fn handle_increase_font_size(
        &mut self,
        _: &IncreaseFontSize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal.update(cx, |terminal, cx| {
            let font_size = terminal.settings(cx).font_size;
            terminal.set_font_size_override(Some(font_size + 1.), cx);
        });
    }

    fn handle_decrease_font_size(
        &mut self,
        _: &DecreaseFontSize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal.update(cx, |terminal, cx| {
            let font_size = terminal.settings(cx).font_size;
            terminal.set_font_size_override(Some((font_size - 1.).max(8.)), cx);
        });
    }

    fn handle_reset_font_size(
        &mut self,
        _: &ResetFontSize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal
            .update(cx, |terminal, cx| terminal.set_font_size_override(None, cx));
    }

    /// 滚轮先累积成整行，再由终端模式决定报告、方向键或历史滚动。
    pub(crate) fn handle_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        point: Option<crate::Point>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.terminal.read(cx).last_content().clone();
        let mode = content.mode;
        let line_height = self.line_height(cx);
        let delta = event.delta.pixel_delta(line_height);
        let scroll_lines = self.terminal.update(cx, |terminal, _| {
            terminal.scroll_lines_for_pixels(event.touch_phase, delta.y, line_height)
        });
        if scroll_lines == 0 {
            return;
        }
        let display_offset = content.display_offset;
        let screen_lines = content.screen_lines;

        // 鼠标报告模式：滚轮逐行上报。
        if mode.intersects(Modes::MOUSE_MODE)
            && let Some(point) = point
            && let Some(reports) =
                mouse::scroll_report(scroll_lines, point, display_offset, screen_lines, &mode)
        {
            for report in reports {
                self.terminal.update(cx, |terminal, _| {
                    terminal.write_to_pty(report);
                });
            }
            return;
        }

        // 备用屏幕（vim 等）且开启 alternate scroll：转方向键，按住 shift 时例外。
        if mode.contains(Modes::ALT_SCREEN)
            && mode.contains(Modes::ALTERNATE_SCROLL)
            && !event.modifiers.shift
        {
            self.terminal.update(cx, |terminal, _| {
                terminal.write_to_pty(mouse::alt_scroll(scroll_lines))
            });
            return;
        }

        self.terminal
            .update(cx, |terminal, cx| terminal.scroll_lines(scroll_lines, cx));
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.ime_marked_text.as_deref()?;
        actual_range.replace(range_utf16.clone());
        Some(
            text.chars()
                .take(range_utf16.end)
                .skip(range_utf16.start)
                .collect(),
        )
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.ime_marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _replacement_range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 输入法确认提交（含无合成时的普通字符输入）：清 marked 并写入终端。
        self.ime_marked_text = None;
        if self.terminal.read(cx).is_exited() {
            cx.notify();
            return;
        }
        self.terminal.update(cx, |terminal, cx| {
            terminal.write_input(text.as_bytes().to_vec(), cx)
        });
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 组合预览：只更新 marked 文本，不写入终端。
        self.ime_marked_text = Some(new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 光标格元素相对位置 + 元素窗口偏移 = 候选窗屏幕位置。
        self.last_cursor_bounds
            .map(|bounds| bounds + element_bounds.origin)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<ItemEvent> for TerminalView {}

// ═══ Item：终端作为标签页接入 Pane ═══════════════════════════════

impl Item for TerminalView {
    type Event = ItemEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        SharedString::from(self.terminal.read(cx).tab_title(cx))
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from("icons/terminal.svg"))
    }

    fn show_pane_toolbar(&self) -> bool {
        false
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        let cwd = self
            .terminal
            .read(cx)
            .working_directory()
            .map(std::path::Path::to_path_buf);
        Some(SerializedPaneItem::Custom {
            kind: crate::panel::TERMINAL_ITEM_KIND.to_owned(),
            state: serde_json::json!({ "cwd": cwd }),
        })
    }

    fn close(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.terminal
            .update(cx, |terminal, _| terminal.close())
            .context("关闭终端失败")
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 首次渲染时注册焦点事件（构造函数中没有 Window）。
        if !self.initialized {
            let focus = self.focus.clone();
            let focused = focus.is_focused(window);
            cx.on_focus(&focus, window, |view, window, cx| {
                view.set_focused(true, window, cx);
            })
            .detach();
            cx.on_blur(&focus, window, |view, window, cx| {
                view.set_focused(false, window, cx);
            })
            .detach();
            cx.observe_window_activation(window, |view, window, cx| {
                let focused = view.focus.is_focused(window);
                view.set_focused(focused, window, cx);
            })
            .detach();
            self.initialized = true;
            self.set_focused(focused, window, cx);
        }

        let content = Some(self.terminal.read(cx).last_content().clone());
        self.scroll_handle.update(content.as_ref());
        if let Some(display_offset) = self.scroll_handle.take_requested_display_offset()
            && let Some(current_offset) = content.as_ref().map(|content| content.display_offset)
        {
            let delta = display_offset as i32 - current_offset as i32;
            if delta != 0 {
                self.terminal.update(cx, |terminal, cx| {
                    terminal.scroll_lines(delta, cx);
                });
            }
        }

        let (exited, exit_status) = {
            let terminal = self.terminal.read(cx);
            (terminal.is_exited(), terminal.exit_status())
        };
        let exit_banner = exited.then(|| {
            let colors = *color::current(cx);
            let message = match exit_status.flatten() {
                Some(code) => fmt::terminal::exited_with_code(cx, code),
                None => t(cx, key::terminal::EXITED).to_owned(),
            };
            div()
                .debug_selector(|| "terminal-exit-banner".into())
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(scale::S6)
                .px(content_inset(window, cx))
                .py(scale::S4)
                .border_t_1()
                .border_color(colors.border)
                .bg(colors.canvas_secondary)
                .child(Text::sm_muted(window, cx).child(message))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(scale::S4)
                        .child(
                            Button::text(
                                "terminal-restart",
                                t(cx, key::terminal::RESTART),
                                ButtonSize::Compact,
                            )
                            .style(ButtonStyle::Solid)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.restart(window, cx);
                                },
                            )),
                        )
                        .child(
                            Button::text(
                                "terminal-close-exited",
                                t(cx, key::common::CLOSE),
                                ButtonSize::Compact,
                            )
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(CloseTab), cx);
                            }),
                        ),
                )
        });

        div()
            .track_focus(&self.focus)
            .key_context(self.dispatch_context(cx))
            .tab_index(0)
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(Self::handle_copy))
            .on_action(cx.listener(Self::handle_paste))
            .on_action(cx.listener(Self::handle_clear))
            .on_action(cx.listener(Self::handle_interrupt))
            .on_action(cx.listener(Self::handle_increase_font_size))
            .on_action(cx.listener(Self::handle_decrease_font_size))
            .on_action(cx.listener(Self::handle_reset_font_size))
            .relative()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .px(content_inset(window, cx))
                    .py(scale::S8)
                    .child(TerminalElement::new(cx.entity()))
                    .child(self.scrollbar.overlay()),
            )
            .children(exit_banner)
            .children(self.context_menu.render_right_click(window))
    }
}

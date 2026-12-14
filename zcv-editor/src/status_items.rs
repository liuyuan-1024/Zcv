//! 编辑器状态项：把 Editor 状态投影到底栏。
//!
//! 宿主只调用 [`install_status_items`] 完成注册，不直接依赖具体状态项类型；
//! 状态项在 `set_active_pane_item` 中订阅 Editor 并在没有活动编辑器时隐藏。

use std::{num::NonZeroUsize, time::Duration};

use gpui::{
    Context, DismissEvent, Entity, EventEmitter, FocusHandle, IntoElement, Render, Subscription,
    WeakEntity, Window, div, prelude::*,
};
use zcv_actions::FocusLineColumn;
use zcv_keymap::display_shortcut;
use zcv_language::LanguageBuffer;
use zcv_settings::TabConfig;
use zcv_text::LineEnding;
use zcv_theme::{radius, scale};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, Checkbox, ContextMenu, ContextMenuEntry, ContextMenuHost,
    Divider, OverlayAnchor, OverlayOutside, PopoverHost, PopoverLayer, Stepper, Surface, Text,
    TextSize, TextTone, ToastKind, overlay,
};
use zcv_workspace::{ItemHandle, StatusItemView, Workspace};

use crate::Editor;

/// 底栏光标位置显示。
struct CursorPosition {
    cursor_text: String,
    can_navigate: bool,
    _subscription: Option<Subscription>,
}

impl CursorPosition {
    fn new() -> Self {
        Self {
            cursor_text: String::new(),
            can_navigate: false,
            _subscription: None,
        }
    }
}

impl StatusItemView for CursorPosition {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self._subscription = None;
        self.can_navigate = item.is_some_and(|item| item.can_navigate_to_line_column(cx));

        if let Some(editor) = item.and_then(|item| item.act_as::<Editor>(cx)) {
            self._subscription = Some(cx.observe(&editor, |this, editor, cx| {
                this.cursor_text = editor.read(cx).cursor_text(cx);
                cx.notify();
            }));
            self.cursor_text = editor.read(cx).cursor_text(cx);
        } else {
            self.cursor_text = String::new();
        }

        cx.notify();
    }
}

impl Render for CursorPosition {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 无活动编辑器时隐藏（终端、空工作区等场景不显示空按钮）。
        if self.cursor_text.is_empty() {
            return div().into_any_element();
        }
        if !self.can_navigate {
            return div().child(self.cursor_text.clone()).into_any_element();
        }
        Button::text("status-bar.cursor", self.cursor_text.clone())
            .label("跳转到行/列")
            .shortcut(display_shortcut(&FocusLineColumn, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(FocusLineColumn), cx))
            .into_any_element()
    }
}

/// 底栏当前语言显示。
struct ActiveBufferLanguage {
    language: String,
    _subscription: Option<Subscription>,
}

impl ActiveBufferLanguage {
    fn new() -> Self {
        Self {
            language: String::new(),
            _subscription: None,
        }
    }

    fn sync_language(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        self.language = editor
            .read(cx)
            .language_name(cx)
            .map(|name| name.to_owned())
            .unwrap_or_default();
    }
}

impl StatusItemView for ActiveBufferLanguage {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self._subscription = None;

        let editor = item
            .filter(|item| item.as_preview_item(cx).is_none())
            .and_then(|item| item.act_as::<Editor>(cx));
        if let Some(editor) = editor {
            self._subscription = Some(cx.observe(&editor, |this, editor, cx| {
                this.sync_language(&editor, cx);
                cx.notify();
            }));
            self.sync_language(&editor, cx);
        } else {
            self.language = String::new();
        }

        cx.notify();
    }
}

impl Render for ActiveBufferLanguage {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // 无活动编辑器或无语言时隐藏（终端、预览、空工作区等场景不显示空按钮）。
        if self.language.is_empty() {
            return div().into_any_element();
        }
        Button::text("status-bar.language", self.language.clone())
            .label("当前语言")
            .into_any_element()
    }
}

/// 当前源文档的快捷设置；文档事实按需读取，不在状态栏保存可写副本。
struct BufferSettings {
    editor: Option<WeakEntity<Editor>>,
    menu: ContextMenuHost,
    indentation: PopoverHost,
    indentation_panel: Option<(Entity<IndentationSettings>, Subscription)>,
    _subscription: Option<Subscription>,
}

impl BufferSettings {
    fn new(cx: &mut Context<Self>) -> Self {
        let layer = PopoverLayer::default();
        Self {
            editor: None,
            menu: ContextMenuHost::in_layer(cx.focus_handle(), layer.clone()),
            indentation: PopoverHost::new(cx.focus_handle(), layer),
            indentation_panel: None,
            _subscription: None,
        }
    }

    fn active_buffer(&self, cx: &gpui::App) -> Option<(Entity<LanguageBuffer>, bool)> {
        self.editor.as_ref()?.upgrade()?.read(cx).active_buffer(cx)
    }

    fn editable_buffer(&self, cx: &gpui::App) -> Option<Entity<LanguageBuffer>> {
        let (buffer, editable) = self.active_buffer(cx)?;
        (editable && !buffer.read(cx).is_read_only()).then_some(buffer)
    }

    fn deploy_line_ending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_open() {
            self.menu.dismiss(window, cx);
            return;
        }
        let Some(buffer) = self.editable_buffer(cx) else {
            return;
        };
        let ending = buffer.read(cx).line_ending();
        let target = buffer.downgrade();
        let menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for value in [LineEnding::Lf, LineEnding::Crlf] {
                let target = target.clone();
                menu = menu.entry(
                    ContextMenuEntry::new(value.label())
                        .checked(ending == value)
                        .end_slot_text("保存时生效")
                        .handler(move |_, window, cx| {
                            if let Ok(Err(error)) =
                                target.update(cx, |buffer, cx| buffer.set_line_ending(value, cx))
                                && let Some(workspace) = window.root::<Workspace>().flatten()
                            {
                                workspace.update(cx, |workspace, cx| {
                                    workspace.show_toast(
                                        ToastKind::Error,
                                        format!("切换换行符失败：{error:#}"),
                                        vec![],
                                        Some(Duration::from_secs(5)),
                                        cx,
                                    );
                                });
                            }
                        }),
                );
            }
            menu.select_checked_or_first()
        });
        self.indentation_panel = None;
        self.menu.deploy(
            menu,
            OverlayAnchor::AtTrigger,
            |this, window, cx| this.menu.dismiss(window, cx),
            window,
            cx,
        );
    }

    fn dismiss_indentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.indentation.dismiss(window, cx);
        self.indentation_panel = None;
        cx.notify();
    }

    fn toggle_indentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.indentation.is_open() {
            self.dismiss_indentation(window, cx);
            return;
        }
        let Some(source) = self.editable_buffer(cx) else {
            return;
        };
        let panel = cx.new(|cx| IndentationSettings::new(source, window, cx));
        let focus = panel.read(cx).focus.clone();
        let dismiss = cx.subscribe_in(&panel, window, |this, _, _: &DismissEvent, window, cx| {
            this.dismiss_indentation(window, cx);
        });
        self.indentation_panel = Some((panel, dismiss));
        self.indentation.toggle(focus.clone(), focus, window, cx);
        cx.notify();
    }

    fn render_indentation(&self, window: &Window) -> Option<gpui::Div> {
        if !self.indentation.is_open() {
            return None;
        }
        let panel = self.indentation_panel.as_ref()?.0.clone();
        let weak = panel.downgrade();
        Some(
            overlay(window)
                .anchor(OverlayAnchor::AtTrigger)
                .outside(OverlayOutside::Intercept(Box::new(move |_, _, cx| {
                    let _ = weak.update(cx, |_, cx| cx.emit(DismissEvent));
                })))
                .child(panel),
        )
    }
}

impl StatusItemView for BufferSettings {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        let editor = item
            .filter(|item| item.as_preview_item(cx).is_none())
            .and_then(|item| item.act_as::<Editor>(cx));
        if self.editor.as_ref().map(|editor| editor.entity_id())
            == editor.as_ref().map(Entity::entity_id)
        {
            return;
        }
        self._subscription = None;
        let layer = PopoverLayer::default();
        self.menu = ContextMenuHost::in_layer(cx.focus_handle(), layer.clone());
        self.indentation = PopoverHost::new(cx.focus_handle(), layer);
        self.indentation_panel = None;
        self.editor = editor.as_ref().map(Entity::downgrade);
        if let Some(editor) = editor {
            self._subscription = Some(cx.observe(&editor, |_, _, cx| cx.notify()));
        }
        cx.notify();
    }
}

impl Render for BufferSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((buffer, editable)) = self.active_buffer(cx) else {
            return div().into_any_element();
        };
        let source = buffer.read(cx);
        let tab = source.snapshot().settings.tab;
        let disabled = !editable || source.is_read_only();
        let indentation = format!("缩进:{}", tab.tab_size);
        let ending = source.line_ending().label();
        div()
            .relative()
            .flex()
            .items_center()
            .gap(scale::S6)
            .child(
                div()
                    .relative()
                    .child(
                        Button::text("status-bar.indentation", indentation)
                            .label("设置当前文档的缩进")
                            .disabled(disabled)
                            .keyboard_focusable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_indentation(window, cx)
                            })),
                    )
                    .children(self.render_indentation(window)),
            )
            .child(
                div()
                    .relative()
                    .child(
                        Button::text("status-bar.line-ending", ending)
                            .label("设置当前文档的换行符")
                            .disabled(disabled)
                            .keyboard_focusable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.deploy_line_ending(window, cx)
                            })),
                    )
                    .children(self.menu.render_right_click(window)),
            )
            .into_any_element()
    }
}

/// 缩进浮层只持有源句柄；所有设置值直接从源文档派生。
struct IndentationSettings {
    source: WeakEntity<LanguageBuffer>,
    focus: FocusHandle,
    _source: Subscription,
    _blur: Subscription,
}

impl EventEmitter<DismissEvent> for IndentationSettings {}

impl IndentationSettings {
    fn update_width(
        target: &WeakEntity<LanguageBuffer>,
        text: &str,
        direction: i8,
        cx: &mut gpui::App,
    ) -> Result<(), gpui::SharedString> {
        let value = text
            .trim()
            .parse::<usize>()
            .map_err(|_| gpui::SharedString::from("请输入 1–8 的整数"))?;
        if !(1..=8).contains(&value) {
            return Err("缩进宽度须为 1–8".into());
        }
        let value = if direction < 0 {
            value.saturating_sub(1).max(1)
        } else if direction > 0 {
            value.saturating_add(1).min(8)
        } else {
            value
        };
        target
            .update(cx, |source, cx| {
                if source.is_read_only() {
                    return Err("当前内容只读".into());
                }
                let tab = source.snapshot().settings.tab;
                source.set_tab_override(
                    Some(TabConfig {
                        tab_size: NonZeroUsize::new(value).expect("宽度已验证为正数"),
                        ..tab
                    }),
                    cx,
                );
                Ok(())
            })
            .map_err(|_| gpui::SharedString::from("当前文档已关闭"))?
    }

    fn new(source: Entity<LanguageBuffer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscription = cx.observe(&source, |_, _, cx| cx.notify());
        let blur = cx.on_focus_out(&focus, window, |_, _, _, cx| cx.emit(DismissEvent));
        Self {
            source: source.downgrade(),
            focus,
            _source: subscription,
            _blur: blur,
        }
    }
}

impl Render for IndentationSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(source) = self.source.upgrade() else {
            return div().into_any_element();
        };
        let buffer = source.read(cx);
        let tab = buffer.snapshot().settings.tab;
        let inherited = buffer.tab_override().is_none();
        let read_only = buffer.is_read_only();
        let mut stepper = Stepper::new("indent-width", "缩进宽度", format!("{} 列", tab.tab_size));
        if !read_only {
            let target = source.downgrade();
            stepper = stepper.on_submit(tab.tab_size.to_string(), move |text, _, cx| {
                Self::update_width(&target, text, 0, cx)
            });
            if tab.tab_size.get() > 1 {
                let target = source.downgrade();
                stepper = stepper
                    .on_decrease(move |text, _, cx| Self::update_width(&target, text, -1, cx));
            }
            if tab.tab_size.get() < 8 {
                let target = source.downgrade();
                stepper = stepper
                    .on_increase(move |text, _, cx| Self::update_width(&target, text, 1, cx));
            }
        }
        let mode_switch = Surface::inline(cx)
            .nested(ButtonSize::Compact.corner_radius(), scale::S2)
            .flex()
            .flex_none()
            .items_center()
            .gap(scale::S2)
            .children(
                [
                    (true, "indent-spaces", "空格"),
                    (false, "indent-tabs", "Tab"),
                ]
                .into_iter()
                .map(|(spaces, id, label)| {
                    let target = source.downgrade();
                    let selected = tab.insert_spaces == spaces;
                    Button::text(id, label)
                        .style(if selected {
                            ButtonStyle::Solid
                        } else {
                            ButtonStyle::Ghost
                        })
                        .selected(selected)
                        .disabled(read_only)
                        .keyboard_focusable()
                        .on_click(move |_, _, cx| {
                            let _ = target.update(cx, |source, cx| {
                                let tab = source.snapshot().settings.tab;
                                source.set_tab_override(
                                    Some(TabConfig {
                                        insert_spaces: spaces,
                                        ..tab
                                    }),
                                    cx,
                                );
                            });
                        })
                }),
            );
        let mut inherit_checkbox =
            Checkbox::new("indent-inherit", inherited).tooltip(if inherited {
                "当前跟随语言默认缩进设置"
            } else {
                "恢复跟随语言默认缩进设置"
            });
        if !read_only {
            let target = source.downgrade();
            inherit_checkbox = inherit_checkbox.on_click(move |_, cx| {
                let _ = target.update(cx, |source, cx| {
                    let override_tab = source
                        .tab_override()
                        .is_none()
                        .then(|| source.snapshot().settings.tab);
                    source.set_tab_override(override_tab, cx);
                });
            });
        }
        let row = |title: &'static str, control: gpui::AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(scale::S16)
                .child(
                    Text::styled(TextSize::Base, TextTone::Primary, window, cx)
                        .whitespace_nowrap()
                        .child(title),
                )
                .child(control)
        };
        Surface::floating(cx)
            .nested(radius::R4, scale::S10)
            .id("indentation-settings")
            .debug_selector(|| "indentation-settings".into())
            .min_w(scale::structural(220.0))
            .track_focus(&self.focus)
            .key_context("IndentationSettings")
            .on_action(cx.listener(|_, _: &zcv_actions::menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                    cx.stop_propagation();
                }
                if event.keystroke.key == "tab" {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .gap(scale::S8)
            .child(row("缩进方式", mode_switch.into_any_element()))
            .child(row("缩进宽度", stepper.into_any_element()))
            .child(Divider::horizontal(cx))
            .child(row(
                "跟随语言设置",
                div()
                    .debug_selector(|| "indent-inherit".into())
                    .child(inherit_checkbox)
                    .into_any_element(),
            ))
            .into_any_element()
    }
}

/// 把编辑器状态项注册到工作区底栏右侧。
pub fn install_status_items(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    let status_bar = workspace.status_bar().clone();
    status_bar.update(cx, |bar, cx| {
        bar.add_right_item(cx.new(|_| CursorPosition::new()), cx);
        bar.add_right_item(cx.new(BufferSettings::new), cx);
        bar.add_right_item(cx.new(|_| ActiveBufferLanguage::new()), cx);
    });
}

#[cfg(test)]
#[path = "tests/status_items_tests.rs"]
mod tests;

//! 编辑器状态项：把 Editor 状态投影到底栏。
//!
//! 宿主只调用 [`install_status_items`] 完成注册，不直接依赖具体状态项类型；
//! 状态项在 `set_active_pane_item` 中订阅 Editor 并在没有活动编辑器时隐藏。

use std::num::NonZeroUsize;

use gpui::{
    AnyElement, App, Context, DismissEvent, Div, Empty, Entity, EventEmitter, FocusHandle,
    IntoElement, Render, SharedString, Subscription, WeakEntity, Window, div, prelude::*,
};
use zcv_actions::{FocusLineColumn, picker};
use zcv_language::LanguageBuffer;
use zcv_project::Project;
use zcv_settings::TabConfig;
use zcv_text::{LineEnding, TextEncoding};
use zcv_theme::scale;
use zcv_ui::{
    Button, ButtonSize, Checkbox, ContextMenu, ContextMenuEntry, ContextMenuHost, Divider,
    FocusTrap, ListItem, OverlayAnchor, PICKER_WIDTH, Picker, PickerDelegate, PickerPopover,
    PopoverHost, PopoverLayer, SegmentedControl, Shortcut, Stepper, Surface, Text, TextSize,
    TextTone, active_check_icon, overlay,
};
use zcv_workspace::{ItemHandle, StatusItemView, Workspace};

use crate::Editor;
use zcv_i18n::{fmt, key, t};

fn active_source_editor(item: Option<&dyn ItemHandle>, cx: &App) -> Option<Entity<Editor>> {
    item.filter(|item| item.as_preview_item(cx).is_none())
        .and_then(|item| item.act_as::<Editor>(cx))
}

fn bind_source_text<T: 'static>(
    view: &mut T,
    editor: Option<Entity<Editor>>,
    cx: &mut Context<T>,
    sync: impl Fn(&mut T, Option<&Editor>, &App) + 'static,
) -> Option<Subscription> {
    sync(view, editor.as_ref().map(|editor| editor.read(cx)), cx);
    cx.notify();
    editor.map(|editor| {
        cx.observe(&editor, move |view, editor, cx| {
            sync(view, Some(editor.read(cx)), cx);
            cx.notify();
        })
    })
}

/// 底栏光标位置显示。
#[derive(Default)]
struct CursorPosition {
    cursor_text: String,
    can_navigate: bool,
    workspace_focus: Option<FocusHandle>,
    _subscription: Option<Subscription>,
}

impl CursorPosition {
    fn new(workspace_focus: FocusHandle) -> Self {
        Self {
            workspace_focus: Some(workspace_focus),
            ..Self::default()
        }
    }
}

impl StatusItemView for CursorPosition {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        let editor = active_source_editor(item, cx);
        let item_handle = item.map(ItemHandle::boxed_clone);

        self._subscription = bind_source_text(self, editor, cx, move |this, editor, cx| {
            this.cursor_text = editor
                .map(|editor| editor.cursor_text(cx))
                .unwrap_or_default();
            this.can_navigate = editor.is_some()
                && item_handle
                    .as_deref()
                    .is_some_and(|item| item.can_navigate_to_line_column(cx));
        });
    }
}

impl Render for CursorPosition {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 无活动编辑器时隐藏（终端、空工作区等场景不显示空按钮）。
        if self.cursor_text.is_empty() {
            return Empty.into_any_element();
        }
        let button = Button::text(
            "status-bar.cursor",
            self.cursor_text.clone(),
            ButtonSize::Compact,
        )
        .label(t(cx, key::editor::GO_TO_LINE_COLUMN))
        .disabled(!self.can_navigate);
        match &self.workspace_focus {
            Some(focus) => button.on_action_in(focus, FocusLineColumn),
            None => button.on_action(FocusLineColumn),
        }
        .into_any_element()
    }
}

/// 底栏当前语言显示。
#[derive(Default)]
struct ActiveBufferLanguage {
    language: String,
    _subscription: Option<Subscription>,
}

impl StatusItemView for ActiveBufferLanguage {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        let editor = active_source_editor(item, cx);
        self._subscription = bind_source_text(self, editor, cx, |this, editor, cx| {
            this.language = editor
                .and_then(|editor| editor.language_name(cx))
                .map(str::to_owned)
                .unwrap_or_default();
        });
    }
}

impl Render for ActiveBufferLanguage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 无活动编辑器或无语言时隐藏（终端、预览、空工作区等场景不显示空按钮）。
        if self.language.is_empty() {
            return Empty.into_any_element();
        }
        Button::text(
            "status-bar.language",
            self.language.clone(),
            ButtonSize::Compact,
        )
        .label(t(cx, key::editor::CURRENT_LANGUAGE))
        .into_any_element()
    }
}

/// 当前源文档的快捷设置；文档事实按需读取，不在状态栏保存可写副本。
struct BufferSettings {
    editor: Option<WeakEntity<Editor>>,
    project: Option<WeakEntity<Project>>,
    layer: PopoverLayer,
    menu: ContextMenuHost,
    indentation: PopoverHost,
    indentation_panel: Option<(Entity<IndentationSettings>, Subscription)>,
    encoding: Option<PickerPopover<EncodingPickerDelegate>>,
    _subscription: Option<Subscription>,
}

impl BufferSettings {
    fn new(project: Option<WeakEntity<Project>>, cx: &mut Context<Self>) -> Self {
        let layer = PopoverLayer::default();
        Self {
            editor: None,
            project,
            menu: ContextMenuHost::in_layer(cx.focus_handle(), cx.entity_id(), layer.clone()),
            indentation: PopoverHost::new(cx.focus_handle(), cx.entity_id(), layer.clone()),
            indentation_panel: None,
            encoding: None,
            layer,
            _subscription: None,
        }
    }

    fn active_buffer(&self, cx: &App) -> Option<(Entity<LanguageBuffer>, bool)> {
        self.editor.as_ref()?.upgrade()?.read(cx).active_buffer(cx)
    }

    fn editable_buffer(&self, cx: &App) -> Option<Entity<LanguageBuffer>> {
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
        let menu = ContextMenu::build(window, cx, move |mut menu, _, cx| {
            for value in [LineEnding::Lf, LineEnding::Crlf] {
                let target = target.clone();
                menu = menu.entry(
                    ContextMenuEntry::new(value.label())
                        .checked(ending == value)
                        .end_slot_text(t(cx, key::editor::EFFECTIVE_ON_SAVE))
                        .handler(move |_, window, cx| {
                            if let Ok(Err(error)) =
                                target.update(cx, |buffer, cx| buffer.set_line_ending(value, cx))
                            {
                                show_status_error(
                                    window,
                                    fmt::editor::change_line_ending_failed(
                                        cx,
                                        format_args!("{error:#}"),
                                    ),
                                    cx,
                                );
                            }
                        }),
                );
            }
            menu.select_checked_or_first()
        });
        self.indentation_panel = None;
        self.encoding = None;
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
        self.encoding = None;
        self.indentation_panel = Some((panel, dismiss));
        self.indentation.toggle(focus.clone(), focus, window, cx);
        cx.notify();
    }

    fn dismiss_encoding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popover) = self.encoding.take() {
            popover.dismiss(window, cx);
        }
        cx.notify();
    }

    fn can_reopen_buffer(&self, buffer: &Entity<LanguageBuffer>, cx: &App) -> bool {
        self.project
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_some()
            && buffer.read(cx).file_path().is_some()
    }

    fn encoding_buffer(&self, cx: &App) -> Option<Entity<LanguageBuffer>> {
        let (buffer, editable) = self.active_buffer(cx)?;
        ((editable && !buffer.read(cx).is_read_only()) || self.can_reopen_buffer(&buffer, cx))
            .then_some(buffer)
    }

    fn toggle_encoding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.encoding.as_ref().is_some_and(PickerPopover::is_open) {
            self.dismiss_encoding(window, cx);
            return;
        }
        let Some(source) = self.encoding_buffer(cx) else {
            return;
        };
        let project = self.project.clone().or_else(|| {
            window
                .root::<Workspace>()
                .flatten()
                .map(|workspace| workspace.read(cx).project().downgrade())
        });
        let delegate = EncodingPickerDelegate::new(source, project, cx);
        let picker = cx.new(|cx| Picker::new(delegate, PICKER_WIDTH, window, cx));
        let popover = PickerPopover::with_on_dismiss(
            picker,
            self.layer.clone(),
            Self::dismiss_encoding,
            window,
            cx,
        );
        self.indentation_panel = None;
        popover.toggle(window, cx);
        self.encoding = Some(popover);
        cx.notify();
    }

    fn render_indentation(&self, window: &Window) -> Option<Div> {
        if !self.indentation.is_open() {
            return None;
        }
        let panel = self.indentation_panel.as_ref()?.0.clone();
        let weak = panel.downgrade();
        Some(
            overlay(window)
                .anchor(OverlayAnchor::AtTrigger)
                .on_dismiss(move |_, _, cx| {
                    let _ = weak.update(cx, |_, cx| cx.emit(DismissEvent));
                })
                .child(panel),
        )
    }
}

impl StatusItemView for BufferSettings {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        let editor = active_source_editor(item, cx);
        if self.editor.as_ref().map(|editor| editor.entity_id())
            == editor.as_ref().map(Entity::entity_id)
        {
            return;
        }
        self._subscription = None;
        let layer = PopoverLayer::default();
        self.menu = ContextMenuHost::in_layer(cx.focus_handle(), cx.entity_id(), layer.clone());
        self.indentation = PopoverHost::new(cx.focus_handle(), cx.entity_id(), layer.clone());
        self.indentation_panel = None;
        self.encoding = None;
        self.layer = layer;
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
            return Empty.into_any_element();
        };
        let source = buffer.read(cx);
        let tab = source.snapshot().settings.tab;
        let disabled = !editable || source.is_read_only();
        let encoding_disabled = disabled && !self.can_reopen_buffer(&buffer, cx);
        let indentation = if tab.insert_spaces {
            fmt::editor::spaces_count(cx, tab.tab_size)
        } else {
            format!("Tab: {}", tab.tab_size)
        };
        let encoding = source.encoding().label();
        let ending = source.line_ending().label();
        let encoding_button = Button::text("status-bar.encoding", encoding, ButtonSize::Compact)
            .label(t(cx, key::editor::SET_ENCODING))
            .disabled(encoding_disabled)
            .keyboard_focusable()
            .on_click(cx.listener(|this, _, window, cx| this.toggle_encoding(window, cx)));
        let encoding_slot = if let Some(popover) = self.encoding.as_ref() {
            popover.render_anchored(encoding_button, window, cx)
        } else {
            div().relative().child(encoding_button)
        };
        div()
            .flex()
            .items_center()
            .gap(scale::S6)
            .child(
                div()
                    .relative()
                    .child(
                        Button::text("status-bar.indentation", indentation, ButtonSize::Compact)
                            .label(t(cx, key::editor::SET_INDENTATION))
                            .disabled(disabled)
                            .keyboard_focusable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_indentation(window, cx)
                            })),
                    )
                    .children(self.render_indentation(window)),
            )
            .child(encoding_slot)
            .child(
                div()
                    .relative()
                    .child(
                        Button::text("status-bar.line-ending", ending, ButtonSize::Compact)
                            .label(t(cx, key::editor::SET_LINE_ENDING))
                            .disabled(disabled)
                            .keyboard_focusable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.deploy_line_ending(window, cx)
                            })),
                    )
                    .children(self.menu.render_dropdown(window)),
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
        cx: &mut App,
    ) -> Result<(), SharedString> {
        let value = text
            .trim()
            .parse::<usize>()
            .map_err(|_| SharedString::from(t(cx, key::editor::INVALID_INDENT_WIDTH_INT)))?;
        if !(1..=8).contains(&value) {
            return Err(t(cx, key::editor::INVALID_INDENT_WIDTH_RANGE).into());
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
                    return Err(t(cx, key::editor::CONTENT_READ_ONLY).into());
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
            .map_err(|_| SharedString::from(t(cx, key::editor::DOCUMENT_CLOSED)))?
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
            return Empty.into_any_element();
        };
        let buffer = source.read(cx);
        let tab = buffer.snapshot().settings.tab;
        let inherited = buffer.tab_override().is_none();
        let read_only = buffer.is_read_only();
        let mut stepper = Stepper::new(
            "indent-width",
            t(cx, key::editor::INDENT_WIDTH),
            fmt::editor::columns_value(cx, tab.tab_size),
        );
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
        let mode_switch = [
            (true, "indent-spaces", t(cx, key::editor::SPACES)),
            (false, "indent-tabs", "Tab"),
        ]
        .into_iter()
        .fold(
            SegmentedControl::new().disabled(read_only),
            |control, (spaces, id, label)| {
                let target = source.downgrade();
                control.option(id, label, tab.insert_spaces == spaces, move |_, _, cx| {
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
            },
        );
        let mut inherit_checkbox = Checkbox::new("indent-inherit", inherited)
            .keyboard_focusable()
            .tooltip(if inherited {
                t(cx, key::editor::FOLLOWING_LANGUAGE_INDENT)
            } else {
                t(cx, key::editor::RESET_TO_LANGUAGE_INDENT)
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
        let row = |title: &'static str, control: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(scale::S16)
                .child(
                    Text::styled(TextSize::Base, TextTone::Muted, window, cx)
                        .whitespace_nowrap()
                        .child(title),
                )
                .child(control)
        };
        let panel = Surface::floating(cx)
            .panel_shell()
            .p(scale::S10)
            .id("indentation-settings")
            .debug_selector(|| "indentation-settings".into())
            .min_w(scale::structural(220.0))
            .flex()
            .flex_col()
            .gap(scale::S8)
            .child(row(
                t(cx, key::editor::INDENT_MODE),
                mode_switch.into_any_element(),
            ))
            .child(row(
                t(cx, key::editor::INDENT_WIDTH),
                stepper.into_any_element(),
            ))
            .child(Divider::horizontal(cx))
            .child(row(
                t(cx, key::editor::FOLLOW_LANGUAGE_SETTING),
                div()
                    .debug_selector(|| "indent-inherit".into())
                    .child(inherit_checkbox)
                    .into_any_element(),
            ));
        div()
            .on_action(cx.listener(|_, _: &zcv_actions::Cancel, _, cx| cx.emit(DismissEvent)))
            .child(FocusTrap::new(
                "indentation-settings-trap",
                self.focus.clone(),
                panel,
            ))
            .into_any_element()
    }
}

/// 编码选择器数据源：支持按编码名称或别名过滤，底部提供重开与转换保存操作。
struct EncodingPickerDelegate {
    source: WeakEntity<LanguageBuffer>,
    project: Option<WeakEntity<Project>>,
    matches: Vec<TextEncoding>,
    selected: usize,
}

impl EncodingPickerDelegate {
    fn new(source: Entity<LanguageBuffer>, project: Option<WeakEntity<Project>>, cx: &App) -> Self {
        let current = source.read(cx).encoding();
        let matches = TextEncoding::ALL.to_vec();
        let selected = matches
            .iter()
            .position(|&encoding| encoding == current)
            .unwrap_or(0);
        Self {
            source: source.downgrade(),
            project,
            matches,
            selected,
        }
    }

    fn selected_encoding(&self) -> Option<TextEncoding> {
        self.matches.get(self.selected).copied()
    }

    fn can_save(&self, cx: &App) -> bool {
        self.selected_encoding().is_some()
            && self
                .source
                .upgrade()
                .is_some_and(|buffer| !buffer.read(cx).is_read_only())
    }

    fn can_reopen(&self, cx: &App) -> bool {
        self.selected_encoding().is_some()
            && self
                .project
                .as_ref()
                .and_then(WeakEntity::upgrade)
                .is_some()
            && self
                .source
                .upgrade()
                .is_some_and(|buffer| buffer.read(cx).file_path().is_some())
    }

    fn save_with_selected(&self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(encoding) = self.selected_encoding() else {
            return;
        };
        let Some(source) = self.source.upgrade() else {
            cx.emit(DismissEvent);
            return;
        };
        if let Err(error) = source.update(cx, |buffer, cx| buffer.set_encoding(encoding, cx)) {
            show_status_error(
                window,
                fmt::editor::change_encoding_failed(cx, format_args!("{error:#}")),
                cx,
            );
            return;
        }
        cx.emit(DismissEvent);
    }

    fn reopen_with_selected(&self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(encoding) = self.selected_encoding() else {
            return;
        };
        let Some(source) = self.source.upgrade() else {
            cx.emit(DismissEvent);
            return;
        };
        let Some(project) = self.project.as_ref().and_then(WeakEntity::upgrade) else {
            show_status_error(
                window,
                t(cx, key::editor::CANNOT_REOPEN_DOCUMENT).to_owned(),
                cx,
            );
            return;
        };
        let task = project.update(cx, |project, cx| {
            project.reopen_buffer_with_encoding(source, encoding, cx)
        });
        cx.spawn_in(window, async move |picker, cx| {
            let result = task.await;
            let _ = picker.update_in(cx, |_, window, cx| match result {
                Ok(()) => cx.emit(DismissEvent),
                Err(error) => {
                    show_status_error(
                        window,
                        fmt::editor::reopen_with_encoding_failed(cx, format_args!("{error:#}")),
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}

impl PickerDelegate for EncodingPickerDelegate {
    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected = ix;
    }

    fn placeholder_text(&self, cx: &App) -> SharedString {
        t(cx, key::picker::SEARCH_ENCODINGS).into()
    }

    fn update_matches(&mut self, query: String, cx: &mut Context<Picker<Self>>) {
        let normalized = normalize_encoding_query(&query);
        self.matches = if normalized.is_empty() {
            TextEncoding::ALL.to_vec()
        } else {
            TextEncoding::ALL
                .iter()
                .copied()
                .filter(|encoding| {
                    let label = normalize_encoding_query(encoding.label());
                    let aliases = normalize_encoding_query(encoding.search_aliases());
                    label.contains(&normalized) || aliases.contains(&normalized)
                })
                .collect()
        };
        let current = self
            .source
            .upgrade()
            .map(|source| source.read(cx).encoding());
        self.selected = current
            .and_then(|current| self.matches.iter().position(|&item| item == current))
            .unwrap_or(0);
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if self.can_save(cx) {
            self.save_with_selected(window, cx);
        }
    }

    fn confirm_secondary(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if self.can_reopen(cx) {
            self.reopen_with_selected(window, cx);
        }
    }

    fn render_match(
        &self,
        ix: usize,
        selected: bool,
        _window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        let encoding = self.matches[ix];
        let is_current = self
            .source
            .upgrade()
            .is_some_and(|source| source.read(cx).encoding() == encoding);
        ListItem::new(("encoding-match", ix))
            .toggle_state(selected)
            .child(encoding.label())
            .when(is_current, |item| {
                item.end_slot(active_check_icon(
                    ("encoding", ix),
                    t(cx, key::editor::CURRENT_ENCODING),
                    cx,
                ))
            })
            .into_any_element()
    }

    fn footer_count(&self) -> usize {
        2
    }

    fn render_footer_item(
        &self,
        ix: usize,
        selected: bool,
        _window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        let (id, label, enabled, shortcut) = match ix {
            0 => (
                "encoding-save",
                t(cx, key::editor::SAVE_WITH_ENCODING),
                self.can_save(cx),
                Shortcut::for_action(&picker::Confirm, cx),
            ),
            _ => (
                "encoding-reopen",
                t(cx, key::editor::REOPEN_WITH_ENCODING),
                self.can_reopen(cx),
                Shortcut::for_action(&picker::SecondaryConfirm, cx),
            ),
        };
        div()
            .debug_selector(move || id.into())
            .child(
                ListItem::new(id)
                    .toggle_state(selected)
                    .disabled(!enabled)
                    .child(label)
                    .when_some(shortcut, |item, shortcut| {
                        item.end_slot(shortcut.disabled(!enabled))
                    }),
            )
            .into_any_element()
    }

    fn confirm_footer_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) {
        match ix {
            0 if self.can_save(cx) => self.save_with_selected(window, cx),
            1 if self.can_reopen(cx) => self.reopen_with_selected(window, cx),
            _ => {}
        }
    }
}

fn normalize_encoding_query(text: &str) -> String {
    text.chars()
        .filter(|ch| !matches!(ch, '-' | '_' | ' '))
        .flat_map(char::to_lowercase)
        .collect()
}

fn show_status_error(window: &mut Window, message: String, cx: &mut App) {
    Workspace::show_error_toast_in_window(message, window, cx);
}

/// 把编辑器状态项注册到工作区底栏右侧。
pub fn install_status_items(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    let project = workspace.project().downgrade();
    let workspace_focus = workspace.focus_handle().clone();
    let status_bar = workspace.status_bar().clone();
    status_bar.update(cx, |bar, cx| {
        bar.add_right_item(cx.new(|_| CursorPosition::new(workspace_focus)), cx);
        bar.add_right_item(cx.new(|cx| BufferSettings::new(Some(project), cx)), cx);
        bar.add_right_item(cx.new(|_| ActiveBufferLanguage::default()), cx);
    });
}

#[cfg(test)]
#[path = "tests/status_items_tests.rs"]
mod tests;

//! 可视化设置页与窗口导航。

use std::{
    num::{NonZeroU64, NonZeroUsize},
    ops::RangeInclusive,
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, App, Bounds, Context, DisplayId, Div, Entity, FocusHandle, Focusable, IntoElement,
    Modifiers, Pixels, Render, ScrollHandle, SharedString, Size, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use zcv_actions::{CloseWindow, MinimizeWindow, OpenSettingsFile, ToggleMaximizeWindow};
use zcv_i18n::{Locale, LocaleSource, TextKey, fmt, key, t};
use zcv_settings::{
    AutosaveSetting, CursorShape, DarkThemeId, IndentGuideSettingsContent, LightThemeId,
    LocaleSetting, SettingsStore, SoftWrapMode, TerminalCursorShape, ThemeMode,
    UserSettingsContent, update_user_settings,
};
use zcv_theme::{color, fixed, scale, typography};
use zcv_ui::{
    Button, ButtonSize, ContextMenuEntry, DividerTone, DropdownMenu, ListItem, MouseInteraction,
    OUTER_INSET, PopoverLayer, Scrollbar, Stepper, Surface, SvgIcon, Switch, Text, TextSize,
    TextTone, TitleBar, ToastKind, ToastLayer, content_inset,
};

const DEFAULT_SIZE: Size<Pixels> = size(px(900.0), px(680.0));
const MIN_SIZE: Size<Pixels> = size(px(680.0), px(520.0));

const SIDEBAR_BASE_WIDTH: f32 = 160.0;
const SIDEBAR_MAX_WIDTH: f32 = 200.0;

fn format_columns(source: &(impl LocaleSource + ?Sized), count: usize) -> String {
    if count == 1 {
        t(source, key::settings::COLUMNS_ONE).to_owned()
    } else {
        fmt::settings::columns_many(source, count)
    }
}

fn format_override_count(source: &(impl LocaleSource + ?Sized), count: usize) -> String {
    if count == 1 {
        t(source, key::settings::OVERRIDE_COUNT_ONE).to_owned()
    } else {
        fmt::settings::override_count_many(source, count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    Appearance,
    Editor,
    Terminal,
}

impl SettingsPage {
    const ALL: [Self; 3] = [Self::Appearance, Self::Editor, Self::Terminal];

    fn key(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Editor => "editor",
            Self::Terminal => "terminal",
        }
    }

    fn label_key(self) -> TextKey {
        match self {
            Self::Appearance => key::settings::PAGE_APPEARANCE,
            Self::Editor => key::settings::PAGE_EDITOR,
            Self::Terminal => key::settings::PAGE_TERMINAL,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "icons/eye.svg",
            Self::Editor => "icons/text_snippet.svg",
            Self::Terminal => "icons/terminal.svg",
        }
    }
}

/// 独立设置窗口；设置值由 `SettingsStore` 持有，窗口只负责呈现与提交修改。
pub(crate) struct SettingsWindow {
    focus: FocusHandle,
    scroll_handle: ScrollHandle,
    scrollbar: Scrollbar<ScrollHandle>,
    active_page: SettingsPage,
    toast_layer: Entity<ToastLayer>,
    title_bar: TitleBar,
    popovers: PopoverLayer,
    /// 手工编辑 settings.jsonc 后由设置 global 通知窗口重新渲染。
    _settings_subscription: Subscription,
    _typography_subscription: Subscription,
    _locale_subscription: Subscription,
}

impl SettingsWindow {
    pub(crate) fn options(display_id: Option<DisplayId>, cx: &App) -> WindowOptions {
        let bounds = Bounds::centered(display_id, DEFAULT_SIZE, cx);
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some(t(cx, key::settings::WINDOW_TITLE).into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: true,
            show: true,
            window_min_size: Some(MIN_SIZE.min(&bounds.size)),
            ..Default::default()
        }
    }

    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_rem_size(typography::current(cx).ui_size());
        let settings_subscription = cx.observe_global::<SettingsStore>(|_, cx| cx.notify());
        let typography_subscription = typography::observe_in(window, cx, |_, window, cx| {
            window.set_rem_size(typography::current(cx).ui_size());
            cx.notify();
        });
        let locale_subscription = zcv_i18n::observe_in(window, cx, |_, window, cx| {
            window.set_window_title(t(cx, key::settings::WINDOW_TITLE));
            cx.notify();
        });
        let scroll_handle = ScrollHandle::new();
        Self {
            focus: cx.focus_handle(),
            scrollbar: Scrollbar::vertical(scroll_handle.clone(), cx.entity_id()),
            scroll_handle,
            active_page: SettingsPage::Appearance,
            toast_layer: cx.new(|_| ToastLayer::default()),
            title_bar: TitleBar::default(),
            popovers: PopoverLayer::default(),
            _settings_subscription: settings_subscription,
            _typography_subscription: typography_subscription,
            _locale_subscription: locale_subscription,
        }
    }

    fn update_setting(
        &mut self,
        cx: &mut Context<Self>,
        title_key: TextKey,
        change: impl FnOnce(&mut UserSettingsContent),
    ) {
        let title = t(cx, title_key);
        match update_user_settings(cx, change) {
            Ok(result) => {
                if let Some(warning) = result.warning {
                    self.show_message(
                        ToastKind::Warning,
                        fmt::settings::saved_with_warning(cx, title, warning),
                        cx,
                    );
                }
            }
            Err(error) => self.show_error(
                fmt::settings::save_failed(cx, title, format_args!("{error:#}")),
                cx,
            ),
        }
    }

    pub(crate) fn show_error(&self, message: String, cx: &mut Context<Self>) {
        self.show_message(ToastKind::Error, message, cx);
    }

    fn show_message(&self, kind: ToastKind, message: String, cx: &mut Context<Self>) {
        self.toast_layer.update(cx, |layer, cx| {
            layer.show(kind, message, vec![], Some(Duration::from_secs(8)), cx);
        });
    }

    fn set_active_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.active_page = page;
        self.scroll_handle.set_offset(Default::default());
        cx.notify();
    }

    fn render_top_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open_file = Button::icon(
            "settings-open-file",
            "icons/file_text_outlined.svg",
            ButtonSize::Compact,
        )
        .label(t(cx, key::settings::OPEN_FILE))
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(OpenSettingsFile), cx);
        });

        let content = div()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t(cx, key::settings::TOP_BAR_TITLE)),
            )
            .child(div().flex_1())
            .child(open_file);
        self.title_bar
            .render("settings-top_bar", content, window, cx)
            .into_any_element()
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .pr(OUTER_INSET)
            .pb(OUTER_INSET)
            .child(self.render_sidebar(window, cx))
            .child(
                Surface::canvas(cx)
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.render_settings_page(window, cx))
                    .child(self.scrollbar.overlay()),
            )
    }

    fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let colors = *color::current(cx);
        let width = scale::to_pixels(scale::structural(SIDEBAR_BASE_WIDTH), window)
            .clamp(px(SIDEBAR_BASE_WIDTH), px(SIDEBAR_MAX_WIDTH));
        let rows = SettingsPage::ALL.map(|page| {
            let id = format!("settings-nav-{}", page.key());
            let selected = self.active_page == page;
            ListItem::interactive(id.clone(), selected, cx)
                .debug_selector(move || id)
                .gap(scale::S6)
                .px(scale::S6)
                .py(scale::S4)
                .child(
                    SvgIcon::new(page.icon())
                        .size(window.rem_size())
                        .when(selected, |icon| icon.color(colors.icon_accent)),
                )
                .child(t(cx, page.label_key()))
                .on_action_click(
                    cx.listener(move |settings, _, _, cx| settings.set_active_page(page, cx)),
                )
        });

        div()
            .debug_selector(|| "settings-sidebar".into())
            .w(width)
            .flex_shrink_0()
            .h_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(scale::S2)
                    .px(OUTER_INSET)
                    .pb(OUTER_INSET)
                    .children(rows),
            )
    }

    fn render_settings_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let settings = SettingsStore::get(cx);
        let overrides = SettingsStore::user_settings_content(cx);
        let ui_size = window.rem_size();
        let theme = settings.theme;
        let ui_font_size_setting = settings.ui_font_size;
        let content_font_size = settings.content_font_size;
        let content_line_height = settings.content_line_height;
        let tab_size = settings.tab.tab_size();
        let insert_spaces = settings.tab.insert_spaces;
        let indent_guides_enabled = settings.indent_guides.enabled;
        let indent_guide_width = settings.indent_guides.line_width;
        let cursor_shape = settings.cursor_shape;
        let cursor_blink = settings.cursor_blink;
        let terminal_font_size = settings.terminal_font_size;
        let terminal_line_height = settings.terminal_line_height;
        let terminal_cursor_shape = settings.terminal_cursor_shape;

        let rows = match self.active_page {
            SettingsPage::Appearance => {
                let selected_theme = match theme.mode {
                    ThemeMode::System => ThemeOption::System,
                    ThemeMode::Light => ThemeOption::Light(theme.light),
                    ThemeMode::Dark => ThemeOption::Dark(theme.dark),
                };
                let theme_options =
                    std::iter::once((ThemeOption::System, t(cx, key::common::FOLLOW_SYSTEM)))
                        .chain(
                            DarkThemeId::available().map(|id| (ThemeOption::Dark(id), id.label())),
                        )
                        .chain(
                            LightThemeId::available()
                                .map(|id| (ThemeOption::Light(id), id.label())),
                        );
                let locale_options = [
                    (LocaleSetting::System, t(cx, key::common::FOLLOW_SYSTEM)),
                    (LocaleSetting::ZhCn, Locale::ZhCn.native_name()),
                    (LocaleSetting::EnUs, Locale::EnUs.native_name()),
                ];
                let mut rows = vec![
                    self.render_dropdown_row(
                        (
                            "locale",
                            key::settings::LOCALE_TITLE,
                            key::settings::LOCALE_DESC,
                        ),
                        settings.locale,
                        locale_options,
                        |content, value| content.locale = Some(value),
                        ui_size,
                        cx,
                    ),
                    self.render_dropdown_row(
                        (
                            "theme",
                            key::settings::THEME_TITLE,
                            key::settings::THEME_DESC,
                        ),
                        selected_theme,
                        theme_options,
                        |content, value| match value {
                            ThemeOption::System => {
                                update_theme(content, Some(ThemeMode::System), None, None)
                            }
                            ThemeOption::Light(id) => {
                                update_theme(content, Some(ThemeMode::Light), Some(id), None)
                            }
                            ThemeOption::Dark(id) => {
                                update_theme(content, Some(ThemeMode::Dark), None, Some(id))
                            }
                        },
                        ui_size,
                        cx,
                    ),
                ];
                if theme.mode == ThemeMode::System {
                    rows.push(render_dependent_row(
                        self.render_dropdown_row(
                            (
                                "theme-light",
                                key::settings::THEME_LIGHT_TITLE,
                                key::settings::THEME_LIGHT_DESC,
                            ),
                            theme.light,
                            LightThemeId::available().map(|id| (id, id.label())),
                            |content, value| update_theme(content, None, Some(value), None),
                            ui_size,
                            cx,
                        ),
                        cx,
                    ));
                    rows.push(render_dependent_row(
                        self.render_dropdown_row(
                            (
                                "theme-dark",
                                key::settings::THEME_DARK_TITLE,
                                key::settings::THEME_DARK_DESC,
                            ),
                            theme.dark,
                            DarkThemeId::available().map(|id| (id, id.label())),
                            |content, value| update_theme(content, None, None, Some(value)),
                            ui_size,
                            cx,
                        ),
                        cx,
                    ));
                }
                rows.extend([
                    render_number_row(
                        "ui-font-size",
                        key::settings::UI_FONT_SIZE_TITLE,
                        key::settings::UI_FONT_SIZE_DESC,
                        NumberAdjustment::stepped(
                            ui_font_size_setting,
                            format!("{ui_font_size_setting} px"),
                            1.0,
                            11.0..=24.0,
                            |content, value| content.ui_font_size = Some(value),
                        ),
                        ui_size,
                        cx,
                    ),
                    render_number_row(
                        "content-font-size",
                        key::settings::CONTENT_FONT_SIZE_TITLE,
                        key::settings::CONTENT_FONT_SIZE_DESC,
                        NumberAdjustment::stepped(
                            content_font_size,
                            format!("{content_font_size} px"),
                            1.0,
                            10.0..=32.0,
                            |content, value| content.content_font_size = Some(value),
                        ),
                        ui_size,
                        cx,
                    ),
                    render_number_row(
                        "content-line-height",
                        key::settings::CONTENT_LINE_HEIGHT_TITLE,
                        key::settings::CONTENT_LINE_HEIGHT_DESC,
                        NumberAdjustment::stepped(
                            content_line_height,
                            format!("{content_line_height} ×"),
                            0.1,
                            1.0..=3.0,
                            |content, value| content.content_line_height = Some(value),
                        ),
                        ui_size,
                        cx,
                    ),
                ]);
                rows
            }

            SettingsPage::Editor => self
                .render_autosave_group(settings.autosave, ui_size, cx)
                .into_iter()
                .chain(self.render_wrapping_group(
                    settings.soft_wrap,
                    settings.preferred_line_length,
                    ui_size,
                    cx,
                ))
                .chain([
                    render_number_row(
                        "tab-size",
                        key::settings::TAB_SIZE_TITLE,
                        key::settings::TAB_SIZE_DESC,
                        NumberAdjustment {
                            value: format_columns(cx, tab_size),
                            input: tab_size.to_string(),
                            parse: Box::new(|text, cx| parse_number(text, 1usize, 8, cx)),
                            adjust: Box::new(|value, direction| {
                                value
                                    .saturating_add_signed(isize::from(direction))
                                    .clamp(1, 8)
                            }),
                            can_decrease: tab_size > 1,
                            can_increase: tab_size < 8,
                            write: |content, value| content.tab_size = NonZeroUsize::new(value),
                        },
                        ui_size,
                        cx,
                    ),
                    render_switch_row(
                        "insert-spaces",
                        key::settings::INSERT_SPACES_TITLE,
                        key::settings::INSERT_SPACES_DESC,
                        insert_spaces,
                        |content, enabled| content.insert_spaces = Some(enabled),
                        ui_size,
                        cx,
                    ),
                ])
                .chain(self.render_indent_guides_group(
                    indent_guides_enabled,
                    indent_guide_width,
                    ui_size,
                    cx,
                ))
                .chain([
                    self.render_dropdown_row(
                        (
                            "cursor-shape",
                            key::settings::CURSOR_SHAPE_TITLE,
                            key::settings::CURSOR_SHAPE_DESC,
                        ),
                        cursor_shape,
                        [
                            (CursorShape::Bar, t(cx, key::settings::CURSOR_BAR)),
                            (CursorShape::Block, t(cx, key::settings::CURSOR_BLOCK)),
                            (
                                CursorShape::Underline,
                                t(cx, key::settings::CURSOR_UNDERLINE),
                            ),
                            (CursorShape::Hollow, t(cx, key::settings::CURSOR_HOLLOW)),
                        ],
                        |content, value| content.cursor_shape = Some(value),
                        ui_size,
                        cx,
                    ),
                    render_switch_row(
                        "cursor-blink",
                        key::settings::CURSOR_BLINK_TITLE,
                        key::settings::CURSOR_BLINK_DESC,
                        cursor_blink,
                        |content, enabled| content.cursor_blink = Some(enabled),
                        ui_size,
                        cx,
                    ),
                ])
                .collect(),

            SettingsPage::Terminal => vec![
                render_number_row(
                    "terminal-font-size",
                    key::settings::TERMINAL_FONT_SIZE_TITLE,
                    key::settings::TERMINAL_FONT_SIZE_DESC,
                    NumberAdjustment::stepped(
                        terminal_font_size,
                        format!("{terminal_font_size} px"),
                        1.0,
                        10.0..=32.0,
                        |content, value| content.terminal_font_size = Some(value),
                    ),
                    ui_size,
                    cx,
                ),
                render_number_row(
                    "terminal-line-height",
                    key::settings::TERMINAL_LINE_HEIGHT_TITLE,
                    key::settings::TERMINAL_LINE_HEIGHT_DESC,
                    NumberAdjustment::stepped(
                        terminal_line_height,
                        format!("{terminal_line_height} ×"),
                        0.1,
                        1.0..=3.0,
                        |content, value| content.terminal_line_height = Some(value),
                    ),
                    ui_size,
                    cx,
                ),
                self.render_dropdown_row(
                    (
                        "terminal-cursor-shape",
                        key::settings::TERMINAL_CURSOR_SHAPE_TITLE,
                        key::settings::TERMINAL_CURSOR_SHAPE_DESC,
                    ),
                    terminal_cursor_shape,
                    [
                        (TerminalCursorShape::Bar, t(cx, key::settings::CURSOR_BAR)),
                        (
                            TerminalCursorShape::Block,
                            t(cx, key::settings::CURSOR_BLOCK),
                        ),
                        (
                            TerminalCursorShape::Underline,
                            t(cx, key::settings::CURSOR_UNDERLINE),
                        ),
                        (
                            TerminalCursorShape::Hollow,
                            t(cx, key::settings::CURSOR_HOLLOW),
                        ),
                    ],
                    |content, value| content.terminal_cursor_shape = Some(value),
                    ui_size,
                    cx,
                ),
            ],
        };

        let override_note = Text::at(TextSize::Sm, TextTone::Muted, ui_size, cx).child(
            format_override_count(cx, explicit_override_count(&overrides)),
        );

        let inset = content_inset(window, cx);
        let body = div()
            .id("settings-scroll")
            .debug_selector(|| "settings-scroll".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .p(inset)
            // 布局会对齐像素，向上取整以完整留出滑块命中区。
            .pr(inset.ceil())
            .flex()
            .flex_col()
            .gap(scale::S16)
            .child(override_note);
        body.child(div().flex().flex_col().gap(scale::S4).children(rows))
    }

    fn render_autosave_group(
        &self,
        autosave: AutosaveSetting,
        ui_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let delay = match autosave {
            AutosaveSetting::AfterDelay { milliseconds } => Some(milliseconds),
            _ => None,
        };
        let choices = [
            (AutosaveSetting::Off, t(cx, key::settings::AUTOSAVE_OFF)),
            (
                AutosaveSetting::AfterDelay {
                    milliseconds: delay
                        .unwrap_or(NonZeroU64::new(1000).expect("初始延迟必须大于零")),
                },
                t(cx, key::settings::AUTOSAVE_AFTER_DELAY),
            ),
            (
                AutosaveSetting::OnFocusChange,
                t(cx, key::settings::AUTOSAVE_ON_FOCUS_CHANGE),
            ),
            (
                AutosaveSetting::OnWindowChange,
                t(cx, key::settings::AUTOSAVE_ON_WINDOW_CHANGE),
            ),
        ];
        let mut rows = vec![self.render_dropdown_row(
            (
                "autosave",
                key::settings::AUTOSAVE_TITLE,
                key::settings::AUTOSAVE_DESC,
            ),
            autosave,
            choices,
            |content, value| content.autosave = Some(value),
            ui_size,
            cx,
        )];

        if let Some(milliseconds) = delay {
            rows.push(render_dependent_row(
                render_number_row(
                    "autosave-delay",
                    key::settings::AUTOSAVE_DELAY_TITLE,
                    key::settings::AUTOSAVE_DELAY_DESC,
                    autosave_delay_stepper(milliseconds),
                    ui_size,
                    cx,
                ),
                cx,
            ));
        }
        rows
    }

    fn render_indent_guides_group(
        &self,
        indent_guides_enabled: bool,
        indent_guide_width: u32,
        ui_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut rows = vec![render_switch_row(
            "indent-guides",
            key::settings::INDENT_GUIDES_TITLE,
            key::settings::INDENT_GUIDES_DESC,
            indent_guides_enabled,
            |content, enabled| update_indent_guides(content, Some(enabled), None),
            ui_size,
            cx,
        )];
        if indent_guides_enabled {
            rows.push(render_dependent_row(
                render_number_row(
                    "indent-guide-width",
                    key::settings::INDENT_GUIDE_WIDTH_TITLE,
                    key::settings::INDENT_GUIDE_WIDTH_DESC,
                    NumberAdjustment {
                        value: format!("{indent_guide_width} px"),
                        input: indent_guide_width.to_string(),
                        parse: Box::new(|text, cx| parse_number(text, 1u32, 10, cx)),
                        adjust: Box::new(|value, direction| {
                            value
                                .saturating_add_signed(i32::from(direction))
                                .clamp(1, 10)
                        }),
                        can_decrease: indent_guide_width > 1,
                        can_increase: indent_guide_width < 10,
                        write: |content, value| update_indent_guides(content, None, Some(value)),
                    },
                    ui_size,
                    cx,
                ),
                cx,
            ));
        }
        rows
    }

    fn render_wrapping_group(
        &self,
        soft_wrap: SoftWrapMode,
        preferred_line_length: usize,
        ui_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut rows = vec![self.render_dropdown_row(
            (
                "soft-wrap",
                key::settings::SOFT_WRAP_TITLE,
                key::settings::SOFT_WRAP_DESC,
            ),
            soft_wrap,
            [
                (SoftWrapMode::None, t(cx, key::settings::SOFT_WRAP_NONE)),
                (
                    SoftWrapMode::EditorWidth,
                    t(cx, key::settings::SOFT_WRAP_EDITOR_WIDTH),
                ),
                (
                    SoftWrapMode::Bounded,
                    t(cx, key::settings::SOFT_WRAP_BOUNDED),
                ),
            ],
            |content, value| content.soft_wrap = Some(value),
            ui_size,
            cx,
        )];

        if soft_wrap == SoftWrapMode::Bounded {
            rows.push(render_dependent_row(
                render_number_row(
                    "preferred-line-length",
                    key::settings::PREFERRED_LINE_LENGTH_TITLE,
                    key::settings::PREFERRED_LINE_LENGTH_DESC,
                    preferred_line_length_stepper(preferred_line_length, cx),
                    ui_size,
                    cx,
                ),
                cx,
            ));
        }
        rows
    }

    fn render_dropdown_row<T: Copy + PartialEq + 'static>(
        &self,
        (key, title_key, desc_key): (&'static str, TextKey, TextKey),
        current: T,
        choices: impl IntoIterator<Item = (T, &'static str)>,
        write: fn(&mut UserSettingsContent, T),
        ui_size: Pixels,
        cx: &Context<SettingsWindow>,
    ) -> Div {
        let entity = cx.entity().downgrade();
        let mut current_label = None;
        let entries = choices
            .into_iter()
            .map(|(value, label)| {
                let checked = value == current;
                if checked {
                    current_label = Some(label);
                }
                let entity = entity.clone();
                ContextMenuEntry::new(label)
                    .checked(checked)
                    .handler(move |_, _, cx| {
                        // 当前显示的是生效值，磁盘上的无效覆盖也可通过重选该值修复。
                        entity
                            .update(cx, |settings, cx| {
                                settings
                                    .update_setting(cx, title_key, |content| write(content, value));
                            })
                            .ok();
                    })
            })
            .collect();
        let control = DropdownMenu::new(
            key,
            current_label.expect("下拉选项必须包含当前设置值"),
            entries,
            self.popovers.clone(),
        )
        .into_any_element();
        render_setting_row(key, title_key, desc_key, control, ui_size, cx)
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let ui_size = window.rem_size();
        div()
            .size_full()
            .flex()
            .flex_col()
            .font(typography::ui_font())
            .line_height(typography::ui_line_at(ui_size, cx))
            .text_size(ui_size)
            .key_context("SettingsWindow")
            .track_focus(&self.focus)
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ToggleMaximizeWindow, window, _| window.zoom_window())
            .on_key_down(|event, window, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "tab"
                    && let Modifiers {
                        shift,
                        control: false,
                        alt: false,
                        platform: false,
                        function: false,
                    } = stroke.modifiers
                {
                    if shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .bg(colors.shell)
            .child(self.render_top_bar(window, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_body(window, cx))
                    .child(self.toast_layer.clone()),
            )
    }
}

fn render_dependent_row(row: Div, cx: &App) -> Div {
    row.relative().pl(scale::S12).child(
        div()
            .absolute()
            .left_0()
            .top(scale::S4)
            .bottom(scale::S4)
            .w(fixed::HAIRLINE)
            .bg(DividerTone::Subtle.color(cx)),
    )
}

fn render_setting_row(
    key: &'static str,
    title_key: TextKey,
    desc_key: TextKey,
    control: AnyElement,
    ui_size: Pixels,
    cx: &App,
) -> Div {
    div()
        .debug_selector(move || format!("settings-row-{key}"))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(scale::S8)
        .gap_y(scale::S4)
        .py(scale::S6)
        .child(
            div()
                .debug_selector(move || format!("settings-label-{key}"))
                .flex_1()
                .min_w(scale::structural(104.0))
                .flex()
                .flex_col()
                .gap(scale::S2)
                .child(
                    div()
                        .text_color(TextTone::Primary.color(cx))
                        .child(t(cx, title_key)),
                )
                .child(Text::at(TextSize::Sm, TextTone::Muted, ui_size, cx).child(t(cx, desc_key))),
        )
        .child(
            div()
                .debug_selector(move || format!("settings-control-{key}"))
                .ml_auto()
                .flex_none()
                .child(control),
        )
}

fn parse_number<T: std::str::FromStr + PartialOrd + std::fmt::Display>(
    text: &str,
    min: T,
    max: T,
    source: &(impl LocaleSource + ?Sized),
) -> Result<T, SharedString> {
    let value = text
        .trim()
        .parse::<T>()
        .map_err(|_| SharedString::from(t(source, key::settings::INVALID_NUMBER_ERROR)))?;
    if !(value >= min && value <= max) {
        return Err(fmt::settings::number_range_error(source, min, max).into());
    }
    Ok(value)
}

type NumberParser<T> = Box<dyn Fn(&str, &App) -> Result<T, SharedString>>;

struct NumberAdjustment<T> {
    value: String,
    input: String,
    parse: NumberParser<T>,
    adjust: Box<dyn Fn(T, i8) -> T>,
    can_decrease: bool,
    can_increase: bool,
    write: fn(&mut UserSettingsContent, T),
}

impl NumberAdjustment<f32> {
    fn stepped(
        current: f32,
        value: String,
        step: f32,
        range: RangeInclusive<f32>,
        write: fn(&mut UserSettingsContent, f32),
    ) -> Self {
        let (min, max) = range.into_inner();
        Self {
            value,
            input: current.to_string(),
            parse: Box::new(move |text, cx| parse_number(text, min, max, cx)),
            adjust: Box::new(move |value, direction| {
                stepped(value, f32::from(direction) * step, min, max)
            }),
            can_decrease: current > min,
            can_increase: current < max,
            write,
        }
    }
}

fn render_number_row<T: Copy + 'static>(
    key: &'static str,
    title_key: TextKey,
    desc_key: TextKey,
    adjustment: NumberAdjustment<T>,
    ui_size: Pixels,
    cx: &Context<SettingsWindow>,
) -> Div {
    let NumberAdjustment {
        value,
        input,
        parse,
        adjust,
        can_decrease,
        can_increase,
        write,
    } = adjustment;
    let target = cx.entity().downgrade();
    let change = Rc::new(move |text: &str, direction: i8, cx: &mut App| {
        let value = parse(text, cx)?;
        let value = if direction == 0 {
            value
        } else {
            adjust(value, direction)
        };
        target
            .update(cx, |settings, cx| {
                settings.update_setting(cx, title_key, |content| write(content, value));
            })
            .map_err(|_| SharedString::from(t(cx, key::settings::WINDOW_CLOSED_ERROR)))?;
        Ok(())
    });
    let submit = change.clone();
    let decrement = change.clone();
    let control = Stepper::new(key, t(cx, title_key), value)
        .on_submit(input, move |text, _, cx| submit(text, 0, cx))
        .when(can_decrease, |stepper| {
            stepper.on_decrease(move |text, _, cx| decrement(text, -1, cx))
        })
        .when(can_increase, |stepper| {
            stepper.on_increase(move |text, _, cx| change(text, 1, cx))
        })
        .into_any_element();
    render_setting_row(key, title_key, desc_key, control, ui_size, cx)
}

fn render_switch_row(
    key: &'static str,
    title_key: TextKey,
    desc_key: TextKey,
    checked: bool,
    write: fn(&mut UserSettingsContent, bool),
    ui_size: Pixels,
    cx: &Context<SettingsWindow>,
) -> Div {
    let window = cx.entity().downgrade();
    let control = Switch::new(key, checked, move |enabled, _, cx| {
        window
            .update(cx, |settings, cx| {
                settings.update_setting(cx, title_key, |content| write(content, enabled));
            })
            .ok();
    })
    .into_any_element();
    render_setting_row(key, title_key, desc_key, control, ui_size, cx)
}

fn autosave_delay_stepper(milliseconds: NonZeroU64) -> NumberAdjustment<NonZeroU64> {
    let delay = milliseconds.get();
    NumberAdjustment {
        value: format!("{delay} ms"),
        input: delay.to_string(),
        parse: Box::new(|text, cx| parse_number(text, NonZeroU64::MIN, NonZeroU64::MAX, cx)),
        adjust: Box::new(|value, direction| {
            if direction < 0 {
                NonZeroU64::new(value.get().saturating_sub(250).max(1)).expect("下限为 1")
            } else if direction > 0 {
                value.saturating_add(250)
            } else {
                value
            }
        }),
        can_decrease: delay > 1,
        can_increase: delay < u64::MAX,
        write: |content, delay| {
            if let Some(AutosaveSetting::AfterDelay { milliseconds }) = &mut content.autosave {
                *milliseconds = delay;
            }
        },
    }
}

fn preferred_line_length_stepper(length: usize, cx: &App) -> NumberAdjustment<usize> {
    NumberAdjustment {
        value: format_columns(cx, length),
        input: length.to_string(),
        parse: Box::new(|text, cx| parse_number(text, 20usize, 300, cx)),
        adjust: Box::new(|value, direction| {
            value
                .saturating_add_signed(isize::from(direction) * 10)
                .clamp(20, 300)
        }),
        can_decrease: length > 20,
        can_increase: length < 300,
        write: |content, value| content.preferred_line_length = Some(value),
    }
}

/// 设置窗口「主题」主下拉框的视图选项：跟随系统，或直接选择具体深/浅色主题。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeOption {
    System,
    Light(LightThemeId),
    Dark(DarkThemeId),
}

fn update_theme(
    content: &mut UserSettingsContent,
    mode: Option<ThemeMode>,
    light: Option<LightThemeId>,
    dark: Option<DarkThemeId>,
) {
    let theme = content.theme.get_or_insert_default();
    if let Some(mode) = mode {
        theme.mode = Some(mode);
    }
    if let Some(light) = light {
        theme.light = Some(light);
    }
    if let Some(dark) = dark {
        theme.dark = Some(dark);
    }
}

macro_rules! override_count {
    ($content:expr, [$($field:ident)*]) => {
        [$($content.$field.is_some()),*].into_iter().filter(|present| *present).count()
    };
}

fn explicit_override_count(content: &UserSettingsContent) -> usize {
    override_count!(
        content,
        [
            locale theme content_font_size ui_font_size content_line_height tab_size insert_spaces
            indent_guides soft_wrap minimum_contrast_for_highlights cursor_shape cursor_blink
            cursor_animation preferred_line_length file_scan_exclusions use_autoclose
            use_auto_surround auto_indent autosave extend_comment_on_newline extend_list_on_newline
            remove_trailing_whitespace_on_save ensure_final_newline_on_save terminal_font_size
            terminal_line_height terminal_max_scroll_history_lines terminal_cursor_shape
            terminal_alternate_scroll terminal_option_as_meta terminal_shell languages
        ]
    )
}

fn stepped(value: f32, step: f32, min: f32, max: f32) -> f32 {
    let next = (value + step).clamp(min, max);
    (next * 10.0).round() / 10.0
}

fn update_indent_guides(
    content: &mut UserSettingsContent,
    enabled: Option<bool>,
    line_width: Option<u32>,
) {
    let current = content.indent_guides.unwrap_or_default();
    content.indent_guides = Some(IndentGuideSettingsContent {
        enabled: enabled.or(current.enabled),
        line_width: line_width
            .and_then(std::num::NonZeroU32::new)
            .or(current.line_width),
    });
}

#[cfg(test)]
#[path = "tests/window_tests.rs"]
mod tests;

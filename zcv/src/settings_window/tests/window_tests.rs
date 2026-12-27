use super::*;

#[test]
fn stepped_values_stay_on_the_advertised_precision() {
    assert_eq!(stepped(1.5, 0.1, 1.0, 3.0), 1.6);
    assert_eq!(stepped(1.0, -0.1, 1.0, 3.0), 1.0);
    assert_eq!(stepped(32.0, 1.0, 10.0, 32.0), 32.0);
}

#[test]
fn indent_guide_updates_preserve_other_explicit_fields() {
    let mut content = UserSettingsContent {
        indent_guides: Some(IndentGuideSettingsContent {
            enabled: Some(true),
            line_width: std::num::NonZeroU32::new(3),
        }),
        ..UserSettingsContent::default()
    };

    update_indent_guides(&mut content, None, Some(5));
    assert_eq!(
        content.indent_guides,
        Some(IndentGuideSettingsContent {
            enabled: Some(true),
            line_width: std::num::NonZeroU32::new(5),
        })
    );

    update_indent_guides(&mut content, Some(false), None);
    assert_eq!(
        content.indent_guides,
        Some(IndentGuideSettingsContent {
            enabled: Some(false),
            line_width: std::num::NonZeroU32::new(5),
        })
    );
}

#[test]
fn override_count_counts_top_level_explicit_fields() {
    let content = UserSettingsContent {
        theme: Some(zcv_settings::ThemeSettingsContent {
            mode: Some(ThemeMode::Dark),
            ..Default::default()
        }),
        content_font_size: Some(18.0),
        indent_guides: Some(IndentGuideSettingsContent::default()),
        ..UserSettingsContent::default()
    };
    assert_eq!(explicit_override_count(&content), 3);
    assert_eq!(explicit_override_count(&UserSettingsContent::default()), 0);
}

#[test]
fn every_registered_theme_has_a_stable_window_label() {
    let light_ids: Vec<_> = LightThemeId::available().collect();
    let dark_ids: Vec<_> = DarkThemeId::available().collect();
    assert!(!light_ids.is_empty());
    assert!(!dark_ids.is_empty());
    for id in light_ids {
        assert!(!id.label().is_empty(), "浅色主题 {} 应有展示名", id.id());
    }
    for id in dark_ids {
        assert!(!id.label().is_empty(), "深色主题 {} 应有展示名", id.id());
    }
}

fn open_settings_page(
    cx: &mut gpui::TestAppContext,
    ui_font_size: f32,
    page: SettingsPage,
) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(zcv_settings::UserSettings::default()));
        typography::set_base_typography(cx, None, Some(ui_font_size), None);
    });
    let (_, visual) = cx.add_window_view(move |window, cx| {
        let mut settings = SettingsWindow::new(window, cx);
        settings.set_active_page(page, cx);
        window.focus(&settings.focus_handle(cx), cx);
        settings
    });
    let window = *visual.windows().last().expect("设置窗口应已创建");
    visual.simulate_window_resize(window, gpui::size(px(680.0), px(520.0)));
    visual
}

#[gpui::test]
fn sidebar_width_follows_ui_font_and_preserves_content_space(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 14.0, SettingsPage::Appearance);
    let sidebar_width = |visual: &mut gpui::VisualTestContext| {
        visual.debug_bounds("settings-sidebar").unwrap().size.width
    };
    assert_eq!(sidebar_width(visual), px(160.0));

    visual.update(|_, cx| typography::set_base_typography(cx, None, Some(17.0), None));
    assert!((px(160.0)..px(200.0)).contains(&sidebar_width(visual)));

    visual.update(|_, cx| typography::set_base_typography(cx, None, Some(24.0), None));
    assert_eq!(sidebar_width(visual), px(200.0));
}

#[gpui::test]
fn sidebar_highlights_hover_and_selects_a_page_on_click(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 14.0, SettingsPage::Appearance);
    let selected = visual.debug_bounds("settings-nav-appearance").unwrap();
    let hovered = visual.debug_bounds("settings-nav-terminal").unwrap();
    let paints_bg =
        |visual: &mut gpui::VisualTestContext, row: gpui::Bounds<_>, expected: gpui::Rgba| {
            visual.update(|window, _| {
                let row = row.scale(window.scale_factor());
                let expected = expected.into();
                window.painted_quads().iter().any(|quad| {
                    quad.bounds == row
                        && quad.background == expected
                        && quad.content_mask.bounds.contains(&row.center())
                })
            })
        };
    let (hover_bg, selected_bg) = visual.update(|_, cx| {
        let colors = color::current(cx);
        (colors.element_hover, colors.element_selected)
    });
    assert!(paints_bg(visual, selected, selected_bg));
    assert!(!paints_bg(visual, hovered, hover_bg));

    visual.simulate_mouse_move(hovered.center(), None, Modifiers::default());
    assert!(paints_bg(visual, hovered, hover_bg));
    assert!(paints_bg(visual, selected, selected_bg));
    assert!(visual.debug_bounds("settings-row-theme").is_some());

    visual.simulate_mouse_move(
        gpui::point(px(500.0), px(100.0)),
        None,
        Modifiers::default(),
    );
    assert!(!paints_bg(visual, hovered, hover_bg));

    visual.simulate_click(hovered.center(), Modifiers::default());
    visual.simulate_mouse_move(
        gpui::point(px(500.0), px(100.0)),
        None,
        Modifiers::default(),
    );
    assert!(paints_bg(visual, hovered, selected_bg));
    assert!(!paints_bg(visual, selected, selected_bg));
    assert!(
        visual
            .debug_bounds("settings-row-terminal-cursor-shape")
            .is_some()
    );
}

#[gpui::test]
fn dependent_rows_follow_the_applied_setting_modes(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 14.0, SettingsPage::Editor);
    let delay_row = "settings-row-autosave-delay";
    let line_width_row = "settings-row-preferred-line-length";
    let indent_guide_width_row = "settings-row-indent-guide-width";
    assert!(visual.debug_bounds(delay_row).is_none());
    assert!(visual.debug_bounds(line_width_row).is_none());
    assert!(visual.debug_bounds(indent_guide_width_row).is_some());

    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(
                    r#"{"autosave":{"after_delay":{"milliseconds":1250}},"soft_wrap":"bounded","preferred_line_length":100,"indent_guides":{"enabled":true}}"#,
                )
                .expect("应接受有效的设置值");
        });
    });
    assert!(visual.debug_bounds(delay_row).is_some());
    assert!(visual.debug_bounds(line_width_row).is_some());
    assert!(visual.debug_bounds(indent_guide_width_row).is_some());
    for (parent, child) in [
        ("settings-label-autosave", "settings-label-autosave-delay"),
        (
            "settings-label-soft-wrap",
            "settings-label-preferred-line-length",
        ),
        (
            "settings-label-indent-guides",
            "settings-label-indent-guide-width",
        ),
    ] {
        assert!(
            visual.debug_bounds(child).unwrap().left()
                > visual.debug_bounds(parent).unwrap().left()
        );
    }

    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(
                    r#"{"autosave":"on_window_change","soft_wrap":"none","preferred_line_length":100,"indent_guides":{"enabled":false}}"#,
                )
                .expect("应接受切换后的设置值");
        });
    });
    assert!(visual.debug_bounds(delay_row).is_none());
    assert!(visual.debug_bounds(line_width_row).is_none());
    assert!(visual.debug_bounds(indent_guide_width_row).is_none());
    assert_eq!(
        visual.update(|_, cx| SettingsStore::get(cx).preferred_line_length),
        100
    );
}

#[gpui::test]
fn editor_form_keeps_controls_visible_at_minimum_width_and_large_font(
    cx: &mut gpui::TestAppContext,
) {
    let visual = open_settings_page(cx, 24.0, SettingsPage::Editor);
    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(
                    r#"{"autosave":{"after_delay":{"milliseconds":1250}},"soft_wrap":"bounded"}"#,
                )
                .expect("应接受有效的设置值");
        });
    });

    assert_right_aligned_controls(
        visual,
        &[
            ("settings-label-autosave", "settings-control-autosave"),
            (
                "settings-label-autosave-delay",
                "settings-control-autosave-delay",
            ),
            ("settings-label-soft-wrap", "settings-control-soft-wrap"),
            (
                "settings-label-preferred-line-length",
                "settings-control-preferred-line-length",
            ),
            ("settings-label-tab-size", "settings-control-tab-size"),
            (
                "settings-label-insert-spaces",
                "settings-control-insert-spaces",
            ),
            (
                "settings-label-indent-guides",
                "settings-control-indent-guides",
            ),
            (
                "settings-label-indent-guide-width",
                "settings-control-indent-guide-width",
            ),
            (
                "settings-label-cursor-shape",
                "settings-control-cursor-shape",
            ),
            (
                "settings-label-cursor-blink",
                "settings-control-cursor-blink",
            ),
        ],
    );

    visual.simulate_event(gpui::ScrollEvent {
        position: gpui::point(px(420.0), px(320.0)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-160.0))),
        ..Default::default()
    });
    let control = visual
        .debug_bounds("settings-control-soft-wrap")
        .expect("滚动后应能访问软换行控件");
    visual.simulate_click(control.center(), gpui::Modifiers::default());
    let menu = visual
        .debug_bounds("overlay-panel")
        .expect("应能展开换行菜单");
    assert!(menu.right() <= px(680.0));
    assert!(menu.bottom() <= control.top() || menu.top() >= control.bottom());
}

#[gpui::test]
fn appearance_controls_stay_right_aligned_and_theme_opens_a_dropdown(
    cx: &mut gpui::TestAppContext,
) {
    let visual = open_settings_page(cx, 24.0, SettingsPage::Appearance);
    assert_right_aligned_controls(
        visual,
        &[
            ("settings-label-theme", "settings-control-theme"),
            ("settings-label-theme-light", "settings-control-theme-light"),
            ("settings-label-theme-dark", "settings-control-theme-dark"),
            (
                "settings-label-ui-font-size",
                "settings-control-ui-font-size",
            ),
            (
                "settings-label-content-font-size",
                "settings-control-content-font-size",
            ),
            (
                "settings-label-content-line-height",
                "settings-control-content-line-height",
            ),
        ],
    );

    let initial_focus = visual.update(|window, cx| window.focused(cx));
    visual.simulate_keystrokes("tab");
    let first_control = visual.update(|window, cx| window.focused(cx));
    assert_ne!(first_control, initial_focus, "Tab 应聚焦第一个控件");

    visual.simulate_keystrokes("tab");
    assert_ne!(
        visual.update(|window, cx| window.focused(cx)),
        first_control,
        "再次按 Tab 应聚焦下一个控件",
    );
    visual.simulate_keystrokes("shift-tab");
    assert_eq!(
        visual.update(|window, cx| window.focused(cx)),
        first_control,
        "Shift+Tab 应返回上一个控件",
    );

    visual.simulate_keystrokes("enter");
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter 应能解析"),
    });
    assert!(
        visual.debug_bounds("overlay-panel").is_some(),
        "按 Enter 应展开聚焦的主题菜单"
    );
    assert!(
        visual.debug_bounds("context-menu-item-2").is_some(),
        "主题菜单应包含三种以上选项"
    );

    // 固定选择具体主题时隐藏跟随系统的浅/深色扩展选项。
    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(r#"{"theme":{"mode":"dark","dark":"warm-dark"}}"#)
                .expect("应接受固定主题设置");
        });
    });
    assert!(visual.debug_bounds("settings-row-theme-light").is_none());
    assert!(visual.debug_bounds("settings-row-theme-dark").is_none());
}

#[gpui::test]
fn terminal_controls_stay_compact_and_right_aligned(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 24.0, SettingsPage::Terminal);
    assert_right_aligned_controls(
        visual,
        &[
            (
                "settings-label-terminal-font-size",
                "settings-control-terminal-font-size",
            ),
            (
                "settings-label-terminal-line-height",
                "settings-control-terminal-line-height",
            ),
            (
                "settings-label-terminal-cursor-shape",
                "settings-control-terminal-cursor-shape",
            ),
        ],
    );
}

fn assert_right_aligned_controls(
    visual: &mut gpui::VisualTestContext,
    selectors: &[(&'static str, &'static str)],
) {
    let mut right_edge = None;
    for &(label_selector, control_selector) in selectors {
        let label = visual.debug_bounds(label_selector).expect("设置标签应显示");
        let control = visual
            .debug_bounds(control_selector)
            .expect("设置控件应显示");
        assert!(
            label.right() < control.left(),
            "{control_selector} 的标签与控件应保持分栏：标签 {label:?}，控件 {control:?}",
        );
        assert!(
            control.top() < label.bottom() && label.top() < control.bottom(),
            "{control_selector} 的标签和控件应在同一行",
        );
        assert!(
            control.right() < px(680.0),
            "{control_selector} 的控件应保持在窗口内"
        );
        let edge = right_edge.get_or_insert(control.right());
        assert_eq!(control.right(), *edge, "控件应沿右侧对齐");
    }
}

#[gpui::test]
fn close_window_action_closes_settings_window(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 14.0, SettingsPage::Appearance);
    assert_eq!(visual.windows().len(), 1);
    visual.update(|window, cx| {
        window.dispatch_action(Box::new(CloseWindow), cx);
    });
    assert!(
        cx.windows().is_empty(),
        "SettingsWindow 收到 CloseWindow 后应关闭当前窗口"
    );
}

#[test]
fn stepper_input_validates_integer_float_and_nonzero_ranges() {
    assert_eq!(parse_number(" 6 ", 1usize, 8).unwrap(), 6);
    for text in ["", "0", "9", "2.5", "x", "-1"] {
        assert!(parse_number(text, 1usize, 8).is_err(), "应拒绝：{text}");
    }
    assert_eq!(parse_number("1.7", 1.0f32, 3.0).unwrap(), 1.7);
    for text in ["NaN", "inf", "0.9", "3.1"] {
        assert!(parse_number(text, 1.0f32, 3.0).is_err());
    }
    assert!(parse_number("0", NonZeroU64::MIN, NonZeroU64::MAX).is_err());
    assert_eq!(
        parse_number(&u64::MAX.to_string(), NonZeroU64::MIN, NonZeroU64::MAX)
            .unwrap()
            .get(),
        u64::MAX
    );
}

#[gpui::test]
fn settings_scrollbar_hover_and_drag_leave_controls_clear(cx: &mut gpui::TestAppContext) {
    use gpui::{MouseButton, point};

    let visual = open_settings_page(cx, 24.0, SettingsPage::Editor);
    let sidebar = visual.debug_bounds("settings-sidebar").unwrap();
    let scroll = visual.debug_bounds("settings-scroll").unwrap();
    let control = visual.debug_bounds("settings-control-soft-wrap").unwrap();
    let groove = visual.update(|window, _| scale::to_pixels(OUTER_INSET, window));
    assert!(
        control.right() <= scroll.right() - groove,
        "右侧控件应避开滑块命中区"
    );

    let thumb = point(scroll.right() - groove / 2., scroll.top() + px(12.));
    visual.simulate_mouse_move(thumb, None, Modifiers::default());
    visual.update(|window, cx| {
        let hover = color::current(cx).scrollbar_thumb_hover_background.into();
        let position = thumb.scale(window.scale_factor());
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == hover && quad.bounds.contains(&position)),
            "滑块应显示悬停色"
        );
    });
    let end = point(thumb.x, thumb.y + px(40.));
    visual.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    let moved = visual.debug_bounds("settings-control-soft-wrap").unwrap();
    assert!(moved.top() < control.top());
    assert_eq!(visual.debug_bounds("settings-sidebar").unwrap(), sidebar);
    visual.simulate_click(
        point(moved.right() - px(2.), moved.center().y),
        Modifiers::default(),
    );
    assert!(visual.debug_bounds("overlay-panel").is_some());
}

use super::*;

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

fn assert_right_aligned_controls(
    visual: &mut gpui::VisualTestContext,
    selectors: &[(&'static str, &'static str)],
) {
    let mut right_edge = None;
    for &(label_sel, control_sel) in selectors {
        let label = visual.debug_bounds(label_sel).expect("设置标签应显示");
        let control = visual.debug_bounds(control_sel).expect("设置控件应显示");
        assert!(
            label.right() < control.left(),
            "{control_sel} 标签与控件应分栏"
        );
        assert!(
            control.top() < label.bottom() && label.top() < control.bottom(),
            "{control_sel} 应同行"
        );
        assert!(control.right() < px(680.0), "{control_sel} 应在窗口内");
        let edge = right_edge.get_or_insert(control.right());
        assert_eq!(control.right(), *edge, "控件应沿右侧对齐");
    }
}

#[test]
fn settings_window_pure_helpers_precision_overrides_themes_and_number_parsing() {
    assert_eq!(stepped(1.5, 0.1, 1.0, 3.0), 1.6);
    assert_eq!(stepped(1.0, -0.1, 1.0, 3.0), 1.0);
    assert_eq!(stepped(32.0, 1.0, 10.0, 32.0), 32.0);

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
            line_width: std::num::NonZeroU32::new(5)
        })
    );
    update_indent_guides(&mut content, Some(false), None);
    assert_eq!(
        content.indent_guides,
        Some(IndentGuideSettingsContent {
            enabled: Some(false),
            line_width: std::num::NonZeroU32::new(5)
        })
    );

    let overrides = UserSettingsContent {
        locale: Some(LocaleSetting::EnUs),
        theme: Some(zcv_settings::ThemeSettingsContent {
            mode: Some(ThemeMode::Dark),
            ..Default::default()
        }),
        content_font_size: Some(18.0),
        indent_guides: Some(IndentGuideSettingsContent::default()),
        ..UserSettingsContent::default()
    };
    assert_eq!(explicit_override_count(&overrides), 4);
    assert_eq!(explicit_override_count(&UserSettingsContent::default()), 0);

    let light_ids: Vec<_> = LightThemeId::available().collect();
    let dark_ids: Vec<_> = DarkThemeId::available().collect();
    assert!(!light_ids.is_empty() && !dark_ids.is_empty());
    assert!(light_ids.iter().all(|id| !id.label().is_empty()));
    assert!(dark_ids.iter().all(|id| !id.label().is_empty()));

    assert_eq!(parse_number(" 6 ", 1usize, 8, &Locale::ZhCn).unwrap(), 6);
    for text in ["", "0", "9", "2.5", "x", "-1"] {
        assert!(
            parse_number(text, 1usize, 8, &Locale::ZhCn).is_err(),
            "应拒绝：{text}"
        );
    }
    assert_eq!(
        parse_number("1.7", 1.0f32, 3.0, &Locale::EnUs).unwrap(),
        1.7
    );
    for text in ["NaN", "inf", "0.9", "3.1"] {
        assert!(parse_number(text, 1.0f32, 3.0, &Locale::EnUs).is_err());
    }
    assert!(parse_number("0", NonZeroU64::MIN, NonZeroU64::MAX, &Locale::ZhCn).is_err());
    assert_eq!(
        parse_number(
            &u64::MAX.to_string(),
            NonZeroU64::MIN,
            NonZeroU64::MAX,
            &Locale::EnUs,
        )
        .unwrap()
        .get(),
        u64::MAX
    );
    assert_eq!(format_columns(&Locale::EnUs, 1), "1 col");
    assert_eq!(format_columns(&Locale::EnUs, 4), "4 cols");
    assert_eq!(
        format_override_count(&Locale::EnUs, 1),
        "1 customized setting"
    );
    assert_eq!(
        format_override_count(&Locale::EnUs, 3),
        "3 customized settings"
    );
}

#[gpui::test]
fn sidebar_width_hover_selection_and_close_window(cx: &mut gpui::TestAppContext) {
    let visual = open_settings_page(cx, 14.0, SettingsPage::Appearance);
    let sidebar_w =
        |v: &mut gpui::VisualTestContext| v.debug_bounds("settings-sidebar").unwrap().size.width;
    assert_eq!(sidebar_w(visual), px(160.0));
    visual.update(|_, cx| typography::set_base_typography(cx, None, Some(17.0), None));
    assert!((px(160.0)..px(200.0)).contains(&sidebar_w(visual)));
    visual.update(|_, cx| typography::set_base_typography(cx, None, Some(24.0), None));
    assert_eq!(sidebar_w(visual), px(200.0));
    visual.update(|_, cx| typography::set_base_typography(cx, None, Some(14.0), None));

    let selected = visual.debug_bounds("settings-nav-appearance").unwrap();
    let hovered = visual.debug_bounds("settings-nav-terminal").unwrap();
    let paints_bg =
        |v: &mut gpui::VisualTestContext, row: gpui::Bounds<_>, expected: gpui::Rgba| {
            v.update(|window, _| {
                let row = row.scale(window.scale_factor());
                let expected = expected.into();
                window.painted_quads().iter().any(|q| {
                    q.bounds == row
                        && q.background == expected
                        && q.content_mask.bounds.contains(&row.center())
                })
            })
        };
    let (hover_bg, selected_bg) = visual.update(|_, cx| {
        let c = color::current(cx);
        (c.element_hover, c.element_selected)
    });
    assert!(paints_bg(visual, selected, selected_bg) && !paints_bg(visual, hovered, hover_bg));

    visual.simulate_mouse_move(hovered.center(), None, Modifiers::default());
    assert!(paints_bg(visual, hovered, hover_bg) && paints_bg(visual, selected, selected_bg));
    assert!(visual.debug_bounds("settings-row-locale").is_some());
    assert!(visual.debug_bounds("settings-row-theme").is_some());

    let outside = gpui::point(px(500.0), px(100.0));
    visual.simulate_mouse_move(outside, None, Modifiers::default());
    assert!(!paints_bg(visual, hovered, hover_bg));

    visual.simulate_click(hovered.center(), Modifiers::default());
    visual.simulate_mouse_move(outside, None, Modifiers::default());
    assert!(paints_bg(visual, hovered, selected_bg) && !paints_bg(visual, selected, selected_bg));
    assert!(
        visual
            .debug_bounds("settings-row-terminal-cursor-shape")
            .is_some()
    );

    assert_eq!(visual.windows().len(), 1);
    visual.update(|window, cx| window.dispatch_action(Box::new(CloseWindow), cx));
    assert!(cx.windows().is_empty());
}

#[gpui::test]
fn dependent_rows_and_control_alignment_across_pages(cx: &mut gpui::TestAppContext) {
    // 1. Editor 依赖行显隐
    let visual = open_settings_page(cx, 14.0, SettingsPage::Editor);
    let (delay, line_len, guide_w) = (
        "settings-row-autosave-delay",
        "settings-row-preferred-line-length",
        "settings-row-indent-guide-width",
    );
    assert!(
        visual.debug_bounds(delay).is_none()
            && visual.debug_bounds(line_len).is_none()
            && visual.debug_bounds(guide_w).is_some()
    );

    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| {
            s.set_user_settings(r#"{"autosave":{"after_delay":{"milliseconds":1250}},"soft_wrap":"bounded","preferred_line_length":100,"indent_guides":{"enabled":true}}"#).unwrap();
        });
    });
    assert!(
        visual.debug_bounds(delay).is_some()
            && visual.debug_bounds(line_len).is_some()
            && visual.debug_bounds(guide_w).is_some()
    );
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
        cx.update_global::<SettingsStore, _>(|s, _| {
            s.set_user_settings(r#"{"autosave":"on_window_change","soft_wrap":"none","preferred_line_length":100,"indent_guides":{"enabled":false}}"#).unwrap();
        });
    });
    assert!(
        visual.debug_bounds(delay).is_none()
            && visual.debug_bounds(line_len).is_none()
            && visual.debug_bounds(guide_w).is_none()
    );
    assert_eq!(
        visual.update(|_, cx| SettingsStore::get(cx).preferred_line_length),
        100
    );

    // 2. 大字号下 Editor / Appearance / Terminal 右对齐、键盘焦点与滚动条交互
    let visual = open_settings_page(cx, 24.0, SettingsPage::Editor);
    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| {
            s.set_user_settings(
                r#"{"autosave":{"after_delay":{"milliseconds":1250}},"soft_wrap":"bounded"}"#,
            )
            .unwrap();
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

    // 滚动条悬停与拖拽不遮挡右侧控件
    let sidebar = visual.debug_bounds("settings-sidebar").unwrap();
    let scroll = visual.debug_bounds("settings-scroll").unwrap();
    let control = visual.debug_bounds("settings-control-soft-wrap").unwrap();
    let groove = visual.update(|w, _| scale::to_pixels(OUTER_INSET, w));
    assert!(control.right() <= scroll.right() - groove);
    let thumb = gpui::point(scroll.right() - groove / 2., scroll.top() + px(12.));
    visual.simulate_mouse_move(thumb, None, Modifiers::default());
    visual.update(|window, cx| {
        let hover = color::current(cx).scrollbar_thumb_hover_background.into();
        let pos = thumb.scale(window.scale_factor());
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|q| q.background == hover && q.bounds.contains(&pos))
        );
    });
    let end = gpui::point(thumb.x, thumb.y + px(40.));
    visual.simulate_mouse_down(thumb, gpui::MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Modifiers::default());
    visual.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::default());
    let moved = visual.debug_bounds("settings-control-soft-wrap").unwrap();
    assert!(moved.top() < control.top());
    assert_eq!(visual.debug_bounds("settings-sidebar").unwrap(), sidebar);
    visual.simulate_click(
        gpui::point(moved.right() - px(2.), moved.center().y),
        Modifiers::default(),
    );
    let menu = visual.debug_bounds("overlay-panel").unwrap();
    assert!(menu.right() <= px(680.0));
    assert!(menu.bottom() <= moved.top() || menu.top() >= moved.bottom());

    // Appearance 右对齐、Tab/Shift-Tab/Enter 菜单与固定主题隐藏扩展行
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
    let initial_focus = visual.update(|w, cx| w.focused(cx));
    visual.simulate_keystrokes("tab");
    let first_control = visual.update(|w, cx| w.focused(cx));
    assert_ne!(first_control, initial_focus);
    visual.simulate_keystrokes("tab");
    assert_ne!(visual.update(|w, cx| w.focused(cx)), first_control);
    visual.simulate_keystrokes("shift-tab");
    assert_eq!(visual.update(|w, cx| w.focused(cx)), first_control);
    visual.simulate_keystrokes("enter");
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    assert!(
        visual.debug_bounds("overlay-panel").is_some()
            && visual.debug_bounds("context-menu-item-2").is_some()
    );
    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|s, _| {
            s.set_user_settings(r#"{"theme":{"mode":"dark","dark":"warm-dark"}}"#)
                .unwrap();
        });
    });
    assert!(
        visual.debug_bounds("settings-row-theme-light").is_none()
            && visual.debug_bounds("settings-row-theme-dark").is_none()
    );

    // Terminal 右对齐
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

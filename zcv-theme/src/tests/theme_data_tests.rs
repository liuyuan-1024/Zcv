use gpui::rgba;

use super::*;

#[test]
fn theme_registry_has_expected_entries() {
    let themes = themes();
    let registered = zcv_assets::builtin_themes();
    assert_eq!(themes.len(), registered.len());
    for (loaded, meta) in themes.iter().zip(registered) {
        assert_eq!(loaded.id, meta.id);
        let expected_appearance = match meta.appearance {
            zcv_assets::ThemeAppearance::Dark => WindowAppearance::Dark,
            zcv_assets::ThemeAppearance::Light => WindowAppearance::Light,
        };
        assert_eq!(loaded.appearance, expected_appearance);
    }
    assert!(theme_by_id("unknown").is_none());
}

/// 语义色由主题文件直接定义：抽样断言深/浅内置主题的关键表面色、Diff 透明度与 ANSI 色。
#[test]
fn default_theme_palettes_match_expected_colors() {
    let dark = theme_by_id("dark").expect("内置深色主题应存在").colors;
    let light = theme_by_id("light").expect("内置浅色主题应存在").colors;

    for (colors, expected, diff_alphas) in [
        (
            dark,
            [
                (dark.shell, 0x121316ff),
                (dark.canvas, 0x202227ff),
                (dark.canvas_secondary, 0x1a1c20ff),
                (dark.elevated, 0x292b31ff),
                (dark.element_background, 0x2c2f36ff),
                (dark.backdrop_background, 0x00000073),
                (dark.element_hover, 0xccced112),
                (dark.element_active, 0xccced120),
                (dark.element_selected, 0x66aeb230),
                (dark.editor_indent_guide, 0x595d6359),
                (dark.editor_indent_guide_active, 0x92969b91),
                (dark.text, 0xccced1ff),
                (dark.accent, 0x66aeb2ff),
                (dark.accent_hover, 0x7bc0c4ff),
                (dark.text_on_accent, 0x102022ff),
                (dark.editor_selection_background, 0x66aeb226),
                (dark.editor_invisible, 0x565b61ff),
                (
                    dark.editor_document_highlight_bracket_background,
                    0x66aeb21c,
                ),
                (dark.scrollbar_thumb_hover_background, 0xc4c9d25c),
                (dark.scrollbar_thumb_active_background, 0xc4c9d285),
                (dark.status_info, 0x74bbc0ff),
                (dark.version_control_added, 0x72b88aff),
                (dark.version_control_modified, 0xe0bc55ff),
                (dark.version_control_deleted, 0xe88088ff),
                (dark.status_conflict, 0xe86da0ff),
            ],
            (0.12_f32, 0.06_f32, 0.36_f32),
        ),
        (
            light,
            [
                (light.shell, 0xe9ecf0ff),
                (light.canvas, 0xffffffff),
                (light.canvas_secondary, 0xf4f6f8ff),
                (light.elevated, 0xffffffff),
                (light.element_background, 0xffffffff),
                (light.backdrop_background, 0x00000038),
                (light.element_hover, 0x1f23280a),
                (light.element_active, 0x1f232816),
                (light.element_selected, 0x1d6f721a),
                (light.editor_indent_guide, 0xc4c9d166),
                (light.editor_indent_guide_active, 0x7a828e99),
                (light.text, 0x1f2328ff),
                (light.accent, 0x1d6f72ff),
                (light.accent_hover, 0x155b5eff),
                (light.text_on_accent, 0xffffffff),
                (light.editor_selection_background, 0x1d6f7224),
                (light.editor_invisible, 0xb8bec7ff),
                (
                    light.editor_document_highlight_bracket_background,
                    0x1d6f721a,
                ),
                (light.scrollbar_thumb_hover_background, 0x3b404861),
                (light.scrollbar_thumb_active_background, 0x3b40488a),
                (light.status_info, 0x1d6f72ff),
                (light.version_control_added, 0x1f7a3fff),
                (light.version_control_modified, 0xcc9e16ff),
                (light.version_control_deleted, 0xc42d37ff),
                (light.status_conflict, 0xbe2663ff),
            ],
            (0.16_f32, 0.08_f32, 0.48_f32),
        ),
    ] {
        for (actual, hex) in expected {
            assert_eq!(actual, rgba(hex));
        }
        assert_ne!(
            colors.editor_document_highlight_bracket_background,
            colors.editor_selection_background
        );
        assert_ne!(
            colors.search_match_background,
            colors.editor_selection_background
        );
        let (fill, hollow, border) = diff_alphas;
        assert_eq!(
            colors.editor_diff_added_background,
            colors.version_control_added.opacity(fill)
        );
        assert_eq!(
            colors.editor_diff_added_hollow_background,
            colors.version_control_added.opacity(hollow)
        );
        assert_eq!(
            colors.editor_diff_added_hollow_border,
            colors.version_control_added.opacity(border)
        );
        assert_eq!(
            colors.editor_diff_deleted_background,
            colors.version_control_deleted.opacity(fill)
        );
        assert_eq!(
            colors.editor_diff_deleted_hollow_background,
            colors.version_control_deleted.opacity(hollow)
        );
        assert_eq!(
            colors.editor_diff_deleted_hollow_border,
            colors.version_control_deleted.opacity(border)
        );
    }

    assert_eq!(dark.terminal_ansi_red, rgba(0xe0858bff));
    assert_eq!(dark.terminal_ansi_yellow, rgba(0xdfc184ff));
    assert_eq!(dark.terminal_ansi_dim_blue, rgba(0x5e89b8ff));
    assert_eq!(light.terminal_ansi_yellow, rgba(0x8a590aff));
    assert_eq!(light.terminal_ansi_blue, rgba(0x1d58b8ff));
}

#[test]
fn ui_status_and_git_diff_colors_satisfy_invariants() {
    for theme in themes() {
        let colors = theme.colors;
        assert_eq!(colors.status_success, colors.version_control_added);
        assert_eq!(colors.status_error, colors.version_control_deleted);
        assert_eq!(colors.status_warning, colors.version_control_modified);
        // 冲突条目必须与普通修改和删除具备独立色相。
        assert_ne!(colors.status_conflict, colors.version_control_modified);
        assert_ne!(colors.status_conflict, colors.version_control_deleted);
        // 浮层表面不应低于编辑区明度（深色严格抬升）。
        assert!(
            colors.elevated.r >= colors.canvas.r,
            "主题 {} 的浮层背景不应暗于画布背景",
            theme.id
        );
        if theme.appearance == WindowAppearance::Dark {
            assert_ne!(
                colors.elevated, colors.canvas,
                "深色主题 {} 的浮层背景应严格亮于画布背景",
                theme.id
            );
        }
        for (base, word, line) in [
            (
                colors.version_control_added,
                colors.version_control_word_added,
                colors.editor_diff_added_background,
            ),
            (
                colors.version_control_deleted,
                colors.version_control_word_deleted,
                colors.editor_diff_deleted_background,
            ),
        ] {
            assert_eq!(word, base.opacity(word.a));
            assert!(word.a > line.a && word.a < base.a);
        }
    }

    for (id, added, deleted) in [
        ("dark", 0x91b59cff, 0xe89da4ff),
        ("light", 0x1f703aff, 0xb52630ff),
    ] {
        let table = &theme_by_id(id).expect("内置主题应存在").syntax_table;
        assert_eq!(
            table.get("diff.plus").and_then(|s| s.color),
            Some(rgba(added).into())
        );
        assert_eq!(
            table.get("diff.minus").and_then(|s| s.color),
            Some(rgba(deleted).into())
        );
        assert!(!table.contains_key("diff.delta"));
    }
}

/// 最小合法主题：元数据 + 语法规则 + 语义色，供解析失败族测试破坏单点。
fn minimal_theme() -> String {
    let mut src = String::from(
        r##"
        appearance = "dark"
        "keyword" = "red"
        [palette]
        red = "#ff0000"
        [colors]
        "shell.background" = "#000000ff"
        "canvas.background" = "#333333ff"
        "canvas.secondary_background" = "#222222ff"
        "elevated.background" = "#222222ff"
        "element.background" = "#2a2a2aff"
        "backdrop.background" = "#00000073"
        "element.hover" = "#33333312"
        "element.active" = "#33333320"
        "element.selected" = "#3333331c"
        border = "#444444ff"
        "border.variant" = "#444444ff"
        "border.focused" = "#555555ff"
        text = "#666666ff"
        "text.muted" = "#777777ff"
        "text.disabled" = "#888888ff"
        "text.placeholder" = "#999999ff"
        icon = "#777777ff"
        "icon.muted" = "#888888ff"
        accent = "#3366ccff"
        "accent.hover" = "#4477ddff"
        "text.on_accent" = "#ffffffff"
        "icon.accent" = "#555555ff"
        "status.info" = "#0088ffff"
        "status.green" = "#00ff00ff"
        "status.yellow" = "#ffff00ff"
        "status.red" = "#ff0000ff"
        "status.conflict" = "#ff0088ff"
        "editor.active_line.background" = "#33333380"
        "editor.indent_guide" = "#55555580"
        "editor.indent_guide.active" = "#777777aa"
        "editor.line_number" = "#888888ff"
        "editor.active_line_number" = "#666666ff"
        "editor.selection.background" = "#5555553d"
        "editor.invisible" = "#888888ff"
        "editor.document_highlight.bracket_background" = "#00ff004d"
        "search.match_background" = "#5555558c"
        "search.active_match_background" = "#ffff0066"
        "editor.cursor" = "#555555ff"
        "scrollbar.track.background" = "#00000000"
        "scrollbar.thumb.background" = "#88888873"
        "scrollbar.thumb.hover_background" = "#8888888c"
        "scrollbar.thumb.active_background" = "#888888a6"
"##,
    );
    for prefix in ["", "bright_", "dim_"] {
        for (name, hex) in [
            ("black", "#000000ff"),
            ("red", "#ff0000ff"),
            ("green", "#00ff00ff"),
            ("yellow", "#ffff00ff"),
            ("blue", "#0000ffff"),
            ("magenta", "#ff00ffff"),
            ("cyan", "#00ffffff"),
            ("white", "#ffffffff"),
        ] {
            src.push_str(&format!("\"terminal.ansi.{prefix}{name}\" = \"{hex}\"\n"));
        }
    }
    src
}

/// 最小主题必须可解析，单点破坏（缺键、非法 hex、未知 appearance、未加引号点分 key）必须失败。
#[test]
fn parse_theme_validates_minimal_and_rejects_broken_variants() {
    let base = minimal_theme();
    assert!(parse_theme("test", &base).is_some());

    for (from, to) in [
        ("\"status.yellow\" = \"#ffff00ff\"\n", ""),
        ("#000000ff", "#12zz34ff"),
        ("appearance = \"dark\"", "appearance = \"blue\""),
        (
            "\"shell.background\" = \"#000000ff\"",
            "shell.background = \"#000000ff\"",
        ),
    ] {
        assert!(
            parse_theme("test", &base.replace(from, to)).is_none(),
            "替换 {from:?} -> {to:?} 应解析失败"
        );
    }
}

#[test]
fn syntax_table_parsing_rules() {
    let parse =
        |src: &str| parse_syntax_table(&toml::from_str(src).expect("应能解析")).expect("应能解析");

    // 元数据段（appearance / colors）不进入语法规则表。
    let meta = parse(&minimal_theme());
    assert_eq!(meta.len(), 1);
    assert!(meta.contains_key("keyword"));

    // 解析 palette 引用与直接 hex
    let resolved = parse(
        r##"
        "keyword" = { fg = "red" }
        "string" = "green"
        "comment" = "#abcdef"
        [palette]
        red = "#ff0000"
        green = "#00ff00"
    "##,
    );
    for (key, hex) in [
        ("keyword", 0xff0000),
        ("string", 0x00ff00),
        ("comment", 0xabcdef),
    ] {
        assert_eq!(resolved.get(key).unwrap().color, Some(Hsla::from(rgb(hex))));
    }

    // 跳过无 fg 条目和无法解析的颜色 token
    let filtered = parse(
        r##"
        "ui.background" = { bg = "black" }
        "diagnostic.unnecessary" = { modifiers = ["dim"] }
        "missing" = "missing-color"
        "keyword" = { fg = "red" }
        [palette]
        red = "#ff0000"
        black = "#000000"
    "##,
    );
    for absent in ["ui.background", "diagnostic.unnecessary", "missing"] {
        assert!(!filtered.contains_key(absent));
    }
    assert!(filtered.contains_key("keyword"));
}

fn luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn contrast(background: Rgba, color: Rgba) -> f32 {
    let bg = luminance(background);
    let fg = luminance(background.blend(color));
    (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
}

fn check_text_contrast(theme: &ThemeData, background: Rgba, minimum: f32) {
    let check = |name: &str, color: Rgba| {
        let ratio = contrast(background, color);
        assert!(
            ratio >= minimum,
            "{} 的 {name} 在 {background:?} 上对比度仅为 {ratio:.2}",
            theme.id
        );
    };
    check("正文", theme.colors.text);
    for (name, style) in theme.syntax_table.iter() {
        if let Some(color) = style.color {
            check(name, color.into());
        }
    }
}

#[test]
fn default_themes_keep_editor_and_diff_code_readable() {
    for id in ["light", "dark"] {
        let theme = theme_by_id(id).expect("内置主题应已注册");
        let c = theme.colors;
        let page = c.canvas;
        if id == "dark" {
            assert!((9.0..=10.5).contains(&contrast(page, c.text)));
            check_text_contrast(theme, page, 5.5);
        } else {
            assert!(contrast(page, c.text) >= 12.0);
            check_text_contrast(theme, page, 5.0);
        }
        assert!(contrast(page, c.editor_line_number) >= 3.0);

        for base in [page, page.blend(c.editor_active_line_background)] {
            check_text_contrast(theme, base, 4.5);
            for overlay in [
                c.editor_selection_background,
                c.search_match_background,
                c.search_active_match_background,
                c.editor_document_highlight_bracket_background,
            ] {
                check_text_contrast(theme, base.blend(overlay), 4.5);
            }
        }
        for diff in [
            c.editor_diff_added_background,
            c.editor_diff_deleted_background,
        ] {
            check_text_contrast(theme, page.blend(diff), 4.5);
        }

        assert_eq!(
            theme.syntax_table["variable"].color,
            Some(c.text.into()),
            "{id} 的普通变量应使用正文色"
        );
        for name in [
            "property",
            "variable.other.member",
            "variable.parameter",
            "operator",
            "namespace",
        ] {
            assert_ne!(
                theme.syntax_table[name].color,
                Some(c.text.into()),
                "{id} 的 {name} 应与正文色区分"
            );
        }
    }
}

#[test]
fn default_themes_keep_ui_controls_tabs_and_terminal_readable() {
    for id in ["light", "dark"] {
        let c = theme_by_id(id).unwrap().colors;
        for (active, inactive) in [
            (c.canvas.blend(c.element_hover), c.canvas),
            (c.shell.blend(c.element_selected), c.shell),
        ] {
            let secondary = contrast(inactive, c.text_muted);
            assert!(secondary >= 4.5, "{id} 的非活动文字应保持清晰");
            assert!(contrast(active, c.text) > secondary, "{id} 应突出活动项");
        }
        assert!(contrast(c.canvas, c.border) < 1.4);
        assert!(contrast(c.canvas_secondary, c.border_variant) < 1.4);

        for base in [
            c.shell,
            c.canvas,
            c.canvas_secondary,
            c.element_background,
            c.elevated,
        ] {
            for color in [
                c.text,
                c.text_muted,
                c.text_placeholder,
                c.status_success,
                c.status_error,
            ] {
                assert!(
                    contrast(base, color) >= 4.5,
                    "{id} 的 {color:?} 在 {base:?} 上对比度不足"
                );
            }
            // 浅色主题的警告采用清澈金黄色，不压暗发棕。
            let warning_minimum = if id == "light" { 2.0 } else { 4.5 };
            assert!(contrast(base, c.status_warning) >= warning_minimum);
        }
        assert!(contrast(c.element_background, c.border_focused) >= 3.0);
        assert!(contrast(c.canvas, c.editor_cursor) >= 3.0);
        assert!(contrast(c.shell.blend(c.element_selected), c.text) >= 4.5);
        for accent in [c.accent, c.accent_hover] {
            assert!(contrast(accent, c.text_on_accent) >= 4.5);
        }
        for color in [
            c.terminal_ansi_red,
            c.terminal_ansi_green,
            c.terminal_ansi_yellow,
            c.terminal_ansi_blue,
            c.terminal_ansi_magenta,
            c.terminal_ansi_cyan,
            c.terminal_ansi_bright_red,
            c.terminal_ansi_bright_green,
            c.terminal_ansi_bright_yellow,
            c.terminal_ansi_bright_blue,
            c.terminal_ansi_bright_magenta,
            c.terminal_ansi_bright_cyan,
        ] {
            assert!(
                contrast(c.canvas_secondary, color) >= 4.5,
                "{id} 的终端颜色 {color:?} 对比度不足"
            );
        }
    }
}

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

/// 语义色由主题文件直接定义：抽样断言关键表面色与明度阶梯。
#[test]
fn dark_theme_colors_match_migrated_values() {
    let theme = theme_by_id("dark").expect("内置深色主题应存在");
    let colors = theme.colors;
    assert_eq!(colors.background, rgba(0x111317ff));
    assert_eq!(colors.element_background, rgba(0x303744ff));
    assert_eq!(colors.backdrop_background, rgba(0x00000073));
    assert_eq!(colors.element_hover, rgba(0xdce0e512));
    assert_eq!(colors.element_active, rgba(0xdce0e524));
    assert_eq!(colors.element_selected, rgba(0x5b9cf626));
    assert_eq!(colors.title_bar_background, rgba(0x111317ff));
    assert_eq!(colors.status_bar_background, rgba(0x111317ff));
    assert_eq!(colors.tab_bar_background, rgba(0x171a20ff));
    assert_eq!(colors.panel_background, rgba(0x1d2128ff));
    assert_eq!(colors.editor_background, rgba(0x232831ff));
    assert_eq!(colors.editor_subheader_background, rgba(0x1d2128ff));
    assert_eq!(colors.editor_indent_guide, rgba(0x4e5a5f80));
    assert_eq!(colors.editor_indent_guide_active, rgba(0xa9afbcaa));
    assert_eq!(colors.text, rgba(0xe4e8eeff));
    assert_eq!(colors.accent, rgba(0x2f6ad4ff));
    assert_eq!(colors.accent_hover, rgba(0x275cc0ff));
    assert_eq!(colors.text_on_accent, rgba(0xffffffff));
    assert_eq!(colors.editor_selection_background, rgba(0x74ade83d));
    assert_eq!(colors.editor_invisible, rgba(0x4e5a5fff));
    assert_eq!(
        colors.editor_document_highlight_bracket_background,
        rgba(0x74ade81a)
    );
    assert_ne!(
        colors.editor_document_highlight_bracket_background,
        colors.editor_selection_background
    );
    assert_eq!(colors.elevated_surface_background, rgba(0x2b313cff));
    assert_eq!(colors.scrollbar_thumb_hover_background, rgba(0xc8ccd473));
    assert_eq!(colors.scrollbar_thumb_active_background, rgba(0xc8ccd499));
    assert_eq!(colors.status_info, rgba(0x5da0f8ff));
    assert_eq!(colors.version_control_added, rgba(0x3fb968ff));
    assert_eq!(colors.version_control_modified, rgba(0xe5be3aff));
    assert_eq!(colors.version_control_deleted, rgba(0xeb6772ff));
    assert_eq!(colors.status_conflict, rgba(0xf25c96ff));
    assert_eq!(
        colors.editor_diff_added_background,
        rgba(0x3fb968ff).opacity(0.12)
    );
    assert_eq!(
        colors.editor_diff_added_hollow_background,
        rgba(0x3fb968ff).opacity(0.06)
    );
    assert_eq!(
        colors.editor_diff_added_hollow_border,
        rgba(0x3fb968ff).opacity(0.36)
    );
    assert_eq!(
        colors.editor_diff_deleted_background,
        rgba(0xeb6772ff).opacity(0.12)
    );
    assert_eq!(
        colors.editor_diff_deleted_hollow_background,
        rgba(0xeb6772ff).opacity(0.06)
    );
    assert_eq!(
        colors.editor_diff_deleted_hollow_border,
        rgba(0xeb6772ff).opacity(0.36)
    );
    assert_eq!(colors.terminal_ansi_red, rgba(0xe06c75ff));
    assert_eq!(colors.terminal_ansi_yellow, rgba(0xe5c07bff));
    assert_eq!(colors.terminal_ansi_dim_blue, rgba(0x457cadff));
}

#[test]
fn light_theme_colors_match_migrated_values() {
    let theme = theme_by_id("light").expect("内置浅色主题应存在");
    let colors = theme.colors;
    assert_eq!(colors.background, rgba(0xdfe3eaff));
    assert_eq!(colors.element_background, rgba(0xffffffff));
    assert_eq!(colors.backdrop_background, rgba(0x00000038));
    assert_eq!(colors.title_bar_background, rgba(0xdfe3eaff));
    assert_eq!(colors.status_bar_background, rgba(0xdfe3eaff));
    assert_eq!(colors.tab_bar_background, rgba(0xe7ebf0ff));
    assert_eq!(colors.editor_background, rgba(0xffffffff));
    assert_eq!(colors.editor_subheader_background, rgba(0xf1f3f6ff));
    assert_eq!(colors.editor_indent_guide, rgba(0xb4b4bb80));
    assert_eq!(colors.editor_indent_guide_active, rgba(0x58585aaa));
    assert_eq!(colors.text, rgba(0x1f2328ff));
    assert_eq!(colors.accent, rgba(0x3267d1ff));
    assert_eq!(colors.accent_hover, rgba(0x2858baff));
    assert_eq!(colors.text_on_accent, rgba(0xffffffff));
    assert_eq!(colors.editor_selection_background, rgba(0x5c78e23d));
    assert_eq!(colors.editor_invisible, rgba(0xb4b4bbff));
    assert_eq!(
        colors.editor_document_highlight_bracket_background,
        rgba(0x5c78e225)
    );
    assert_ne!(
        colors.editor_document_highlight_bracket_background,
        colors.editor_selection_background
    );
    assert_eq!(colors.elevated_surface_background, rgba(0xffffffff));
    assert_eq!(colors.scrollbar_thumb_hover_background, rgba(0x383a4173));
    assert_eq!(colors.scrollbar_thumb_active_background, rgba(0x383a4199));
    assert_eq!(colors.element_hover, rgba(0x1f23280a));
    assert_eq!(colors.element_active, rgba(0x1f232818));
    assert_eq!(colors.element_selected, rgba(0x3267d118));
    assert_eq!(colors.status_info, rgba(0x2563c9ff));
    assert_eq!(colors.version_control_added, rgba(0x157a3dff));
    assert_eq!(colors.version_control_modified, rgba(0xc48a00ff));
    assert_eq!(colors.version_control_deleted, rgba(0xc4303cff));
    assert_eq!(colors.status_conflict, rgba(0xc42362ff));
    assert_eq!(
        colors.editor_diff_added_background,
        rgba(0x157a3dff).opacity(0.16)
    );
    assert_eq!(
        colors.editor_diff_added_hollow_background,
        rgba(0x157a3dff).opacity(0.08)
    );
    assert_eq!(
        colors.editor_diff_added_hollow_border,
        rgba(0x157a3dff).opacity(0.48)
    );
    assert_eq!(
        colors.editor_diff_deleted_background,
        rgba(0xc4303cff).opacity(0.16)
    );
    assert_eq!(
        colors.editor_diff_deleted_hollow_background,
        rgba(0xc4303cff).opacity(0.08)
    );
    assert_eq!(
        colors.editor_diff_deleted_hollow_border,
        rgba(0xc4303cff).opacity(0.48)
    );
    assert_eq!(colors.terminal_ansi_yellow, rgba(0xd2b67cff));
    assert_eq!(colors.terminal_ansi_blue, rgba(0x2f5af3ff));
}

#[test]
fn ui_status_colors_are_shared_across_features() {
    for theme in themes() {
        let colors = theme.colors;
        assert_eq!(colors.status_success, colors.version_control_added);
        assert_eq!(colors.status_error, colors.version_control_deleted);
        assert_eq!(colors.status_warning, colors.version_control_modified);
        // 冲突条目必须与普通修改和删除具备独立色相，确保文件树与版本控制面板一眼可辨。
        assert_ne!(colors.status_conflict, colors.version_control_modified);
        assert_ne!(colors.status_conflict, colors.version_control_deleted);
        // 浮层表面不应低于编辑区明度（深色严格抬升，浅色保持纸面色温一致并靠阴影/边框分离）。
        assert!(
            colors.elevated_surface_background.r >= colors.editor_background.r,
            "主题 {} 的浮层背景不应暗于编辑区背景",
            theme.id
        );
        if theme.appearance == WindowAppearance::Dark {
            assert_ne!(
                colors.elevated_surface_background, colors.editor_background,
                "深色主题 {} 的浮层背景应严格亮于编辑区背景",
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
}

#[test]
fn git_diff_syntax_colors_match_one_themes() {
    for (id, added, deleted) in [
        ("dark", 0x98c379ff, 0xe06c75ff),
        ("light", 0x2b7a3bff, 0xc7322aff),
    ] {
        let theme = theme_by_id(id).expect("内置主题应存在");
        assert_eq!(
            theme
                .syntax_table
                .get("diff.plus")
                .and_then(|style| style.color),
            Some(rgba(added).into())
        );
        assert_eq!(
            theme
                .syntax_table
                .get("diff.minus")
                .and_then(|style| style.color),
            Some(rgba(deleted).into())
        );
        assert!(!theme.syntax_table.contains_key("diff.delta"));
    }
}

/// 最小合法主题：元数据 + 语法规则 + 语义色，供解析失败族测试破坏单点。
fn minimal_theme() -> String {
    r##"
        appearance = "dark"
        "keyword" = "red"
        [palette]
        red = "#ff0000"
        [colors]
        background = "#000000ff"
        "surface.background" = "#111111ff"
        "elevated_surface.background" = "#222222ff"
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
        "title_bar.background" = "#222222ff"
        "status_bar.background" = "#111111ff"
        "tab_bar.background" = "#222222ff"
        "tab.active_background" = "#111111ff"
        "toolbar.background" = "#111111ff"
        "panel.background" = "#222222ff"
        "editor.background" = "#333333ff"
        "editor.subheader.background" = "#292929ff"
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
        "terminal.ansi.black" = "#000000ff"
        "terminal.ansi.red" = "#ff0000ff"
        "terminal.ansi.green" = "#00ff00ff"
        "terminal.ansi.yellow" = "#ffff00ff"
        "terminal.ansi.blue" = "#0000ffff"
        "terminal.ansi.magenta" = "#ff00ffff"
        "terminal.ansi.cyan" = "#00ffffff"
        "terminal.ansi.white" = "#ffffffff"
        "terminal.ansi.bright_black" = "#000000ff"
        "terminal.ansi.bright_red" = "#ff0000ff"
        "terminal.ansi.bright_green" = "#00ff00ff"
        "terminal.ansi.bright_yellow" = "#ffff00ff"
        "terminal.ansi.bright_blue" = "#0000ffff"
        "terminal.ansi.bright_magenta" = "#ff00ffff"
        "terminal.ansi.bright_cyan" = "#00ffffff"
        "terminal.ansi.bright_white" = "#ffffffff"
        "terminal.ansi.dim_black" = "#000000ff"
        "terminal.ansi.dim_red" = "#ff0000ff"
        "terminal.ansi.dim_green" = "#00ff00ff"
        "terminal.ansi.dim_yellow" = "#ffff00ff"
        "terminal.ansi.dim_blue" = "#0000ffff"
        "terminal.ansi.dim_magenta" = "#ff00ffff"
        "terminal.ansi.dim_cyan" = "#00ffffff"
        "terminal.ansi.dim_white" = "#ffffffff"
    "##
    .to_string()
}

/// 基线可解析：最小主题必须与 `parse_colors` 必填键集保持同步，否则下方“拒绝非法主题”一族测试会空转通过。
#[test]
fn minimal_theme_parses() {
    assert!(parse_theme("test", &minimal_theme()).is_some());
}

#[test]
fn parse_theme_rejects_missing_color_key() {
    // 夹具行带 8 空格缩进；这里按 key 值定位，不绑定具体缩进。
    let src = minimal_theme().replace("\"status.yellow\" = \"#ffff00ff\"\n", "");
    assert!(parse_theme("test", &src).is_none());
}

#[test]
fn parse_theme_rejects_invalid_hex() {
    let src = minimal_theme().replace("#000000ff", "#12zz34ff");
    assert!(parse_theme("test", &src).is_none());
}

#[test]
fn parse_theme_rejects_unknown_appearance() {
    let src = minimal_theme().replace("appearance = \"dark\"", "appearance = \"blue\"");
    assert!(parse_theme("test", &src).is_none());
}

#[test]
fn parse_theme_rejects_unquoted_dotted_keys() {
    // 未加引号的点分 key 会解析为嵌套表，语义色取值落空 → 解析失败。
    let src = minimal_theme().replace(
        "\"surface.background\" = \"#111111ff\"",
        "surface.background = \"#111111ff\"",
    );
    assert!(parse_theme("test", &src).is_none());
}

#[test]
fn syntax_table_ignores_theme_meta_sections() {
    let table =
        parse_syntax_table(&toml::from_str(&minimal_theme()).expect("应可解析")).expect("应可解析");
    // 元数据段（appearance / colors）不进入语法规则表。
    assert_eq!(table.len(), 1);
    assert!(table.contains_key("keyword"));
}

#[test]
fn syntax_table_resolves_palette_references() {
    let src = r##"
        "keyword" = { fg = "red" }
        "string" = "green"
        "comment" = "#abcdef"
        [palette]
        red = "#ff0000"
        green = "#00ff00"
    "##;
    let table = parse_syntax_table(&toml::from_str(src).expect("应能解析")).expect("应能解析");
    assert_eq!(
        table.get("keyword").unwrap().color,
        Some(Hsla::from(rgb(0xff0000)))
    );
    assert_eq!(
        table.get("string").unwrap().color,
        Some(Hsla::from(rgb(0x00ff00)))
    );
    assert_eq!(
        table.get("comment").unwrap().color,
        Some(Hsla::from(rgb(0xabcdef)))
    );
}

#[test]
fn syntax_table_skips_entries_without_fg() {
    let src = r##"
        "ui.background" = { bg = "black" }
        "diagnostic.unnecessary" = { modifiers = ["dim"] }
        "keyword" = { fg = "red" }
        [palette]
        red = "#ff0000"
        black = "#000000"
    "##;
    let table = parse_syntax_table(&toml::from_str(src).expect("应能解析")).expect("应能解析");
    assert!(!table.contains_key("ui.background"));
    assert!(!table.contains_key("diagnostic.unnecessary"));
    assert!(table.contains_key("keyword"));
}

#[test]
fn syntax_table_skips_unresolved_color_tokens() {
    let src = r##"
        "keyword" = "missing-color"
        "string" = "red"
        [palette]
        red = "#ff0000"
    "##;
    let table = parse_syntax_table(&toml::from_str(src).expect("应能解析")).expect("应能解析");
    assert!(!table.contains_key("keyword"));
    assert!(table.contains_key("string"));
}

use super::*;

fn style_for_theme(theme_id: &str, name: &str) -> HighlightStyle {
    let theme = theme_by_id(theme_id).expect("内置主题应存在");
    style_for_table(theme.syntax_table.as_ref(), name)
}

/// 语法样式从 App 级 global 读取：切换主题后同一 capture 样式随之变化，不使用进程静态。
#[gpui::test]
fn style_table_reads_app_global_theme(cx: &mut gpui::TestAppContext) {
    let names: Vec<Arc<str>> = vec!["keyword".into()];
    cx.update(|cx| {
        set_theme(theme_by_id("dark").expect("内置深色主题应存在"), cx);
        let dark_color = style_table(&names, cx)[0].color;
        set_theme(theme_by_id("light").expect("内置浅色主题应存在"), cx);
        let light_color = style_table(&names, cx)[0].color;
        assert!(dark_color.is_some() && light_color.is_some());
        assert_ne!(dark_color, light_color, "语法样式应随 App 级主题切换");
    });
}

#[test]
fn dark_theme_capture_resolution_fallbacks_and_modifiers() {
    for unknown in ["totally.unknown", "nope"] {
        assert_eq!(style_for_theme("dark", unknown), HighlightStyle::default());
    }
    for name in [
        "keyword",
        "string",
        "comment",
        "function",
        "type",
        "variable.parameter",
        "variable.other.member",
        "function.macro",
        "text.title",
    ] {
        assert!(
            style_for_theme("dark", name).color.is_some(),
            "dark 必须给 `{name}` 上色"
        );
    }
    for (child, parent) in [
        ("function.method", "function"),
        ("type.builtin", "type"),
        ("comment.documentation", "comment"),
    ] {
        assert_eq!(
            style_for_theme("dark", child).color,
            style_for_theme("dark", parent).color
        );
    }
    assert_eq!(
        style_for_theme("dark", "text.strong").font_weight,
        Some(gpui::FontWeight::BOLD)
    );
    assert_eq!(
        style_for_theme("dark", "text.emphasis").font_style,
        Some(gpui::FontStyle::Italic)
    );
}

#[test]
fn builtin_themes_resolve_project_and_powershell_captures() {
    for theme_id in zcv_assets::BUILTIN_THEME_IDS.iter().copied() {
        for name in [
            "number",
            "boolean",
            "property.json_key",
            "function.definition",
            "function.special.definition",
            "keyword.declaration",
            "keyword.import",
            "tag.component.jsx",
            "attribute.jsx",
            "selector.class",
            "lifetime",
            "text.jsx",
            "embedded",
            "array",
            "assignvalue",
            "delimiter",
        ] {
            assert!(
                style_for_theme(theme_id, name).color.is_some(),
                "{theme_id} 主题必须为项目查询 capture `{name}` 提供颜色"
            );
        }

        let text_color = style_for_theme(theme_id, "text").color;
        assert_eq!(style_for_theme(theme_id, "array").color, text_color);
        assert_eq!(style_for_theme(theme_id, "assignvalue").color, text_color);
        assert_eq!(
            style_for_theme(theme_id, "delimiter").color,
            style_for_theme(theme_id, "punctuation.delimiter").color
        );
    }
}

//! 主题数据：单一解析器与主题注册表。
//!
//! 每个内置主题统一解析为语义色与语法高亮表，color / syntax 各模块只消费解析结果。
//!
//! 新增内置主题只需提供主题描述符并登记到 `THEMES`，其余模块无需改动。

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use gpui::{
    FontStyle, FontWeight, HighlightStyle, Hsla, Rgba, StrikethroughStyle, UnderlineStyle,
    WindowAppearance, px, rgb, rgba,
};

use crate::color::ThemeColors;

/// 单个已解析主题：元数据 + 语义色 + 语法高亮表。
pub(crate) struct ThemeData {
    pub(crate) id: &'static str,
    /// 主题明暗（`System` 选择时按窗口外观匹配）。
    pub(crate) appearance: WindowAppearance,
    pub(crate) colors: ThemeColors,
    pub(crate) syntax_table: Arc<BTreeMap<&'static str, HighlightStyle>>,
}

/// 主题注册表（编译期内嵌）：新增主题在此登记一行。
static THEMES: OnceLock<Vec<ThemeData>> = OnceLock::new();

pub(crate) fn themes() -> &'static [ThemeData] {
    THEMES.get_or_init(|| {
        zcv_assets::builtin_themes()
            .iter()
            .map(|entry| {
                let source = zcv_assets::text(&entry.path).expect("内嵌主题文件应存在");
                let appearance = match entry.appearance {
                    zcv_assets::ThemeAppearance::Dark => WindowAppearance::Dark,
                    zcv_assets::ThemeAppearance::Light => WindowAppearance::Light,
                };
                let root: toml::Table = toml::from_str(&source).expect("内嵌主题文件应为合法 TOML");
                parse_theme_table(entry.id, &root, appearance).expect("内嵌主题文件应可解析")
            })
            .collect()
    })
}

/// 按 id 查询主题；未知 id 返回 `None`。
pub(crate) fn theme_by_id(id: &str) -> Option<&'static ThemeData> {
    themes().iter().find(|theme| theme.id == id)
}

/// 单一解析器：一次 TOML 解析产出主题的全部数据。
#[cfg(test)]
fn parse_theme(id: &'static str, source: &str) -> Option<ThemeData> {
    let root: toml::Table = toml::from_str(source).ok()?;
    let appearance = parse_appearance(&root)?;
    parse_theme_table(id, &root, appearance)
}

fn parse_theme_table(
    id: &'static str,
    root: &toml::Table,
    appearance: WindowAppearance,
) -> Option<ThemeData> {
    Some(ThemeData {
        id,
        appearance,
        colors: parse_colors(root.get("colors")?.as_table()?, appearance)?,
        syntax_table: Arc::new(parse_syntax_table(root)?),
    })
}

/// 解析主题明暗声明（appearance 字段）。
#[cfg(test)]
fn parse_appearance(root: &toml::Table) -> Option<WindowAppearance> {
    match root.get("appearance")?.as_str()? {
        "dark" => Some(WindowAppearance::Dark),
        "light" => Some(WindowAppearance::Light),
        _ => None,
    }
}

/// 解析 `[colors]` 语义色。
/// 全量必填：任一 key 缺失或色值非法即解析失败。
fn parse_colors(colors: &toml::Table, appearance: WindowAppearance) -> Option<ThemeColors> {
    let parse = |key: &str| -> Option<Rgba> {
        let hex = colors.get(key)?.as_str()?;
        parse_hex(hex)
    };
    let status_info = parse("status.info")?;
    let status_green = parse("status.green")?;
    let status_yellow = parse("status.yellow")?;
    let status_red = parse("status.red")?;
    let status_conflict = parse("status.conflict")?;
    // 差异块的背景和边框复用状态基色，透明度随主题明暗变化。
    let (filled_opacity, hollow_opacity, border_opacity, word_diff_opacity) =
        if appearance == WindowAppearance::Light {
            (0.16, 0.08, 0.48, 0.32)
        } else {
            (0.12, 0.06, 0.36, 0.24)
        };
    Some(ThemeColors {
        background: parse("background")?,
        surface_background: parse("surface.background")?,
        elevated_surface_background: parse("elevated_surface.background")?,
        element_background: parse("element.background")?,
        backdrop_background: parse("backdrop.background")?,
        element_hover: parse("element.hover")?,
        element_active: parse("element.active")?,
        element_selected: parse("element.selected")?,
        border: parse("border")?,
        border_variant: parse("border.variant")?,
        border_focused: parse("border.focused")?,
        text: parse("text")?,
        text_muted: parse("text.muted")?,
        text_disabled: parse("text.disabled")?,
        text_placeholder: parse("text.placeholder")?,
        icon: parse("icon")?,
        icon_muted: parse("icon.muted")?,
        accent: parse("accent")?,
        accent_hover: parse("accent.hover")?,
        text_on_accent: parse("text.on_accent")?,
        icon_accent: parse("icon.accent")?,
        status_info,
        status_success: status_green,
        status_warning: status_yellow,
        status_error: status_red,
        version_control_added: status_green,
        version_control_modified: status_yellow,
        version_control_deleted: status_red,
        version_control_word_added: status_green.opacity(word_diff_opacity),
        version_control_word_deleted: status_red.opacity(word_diff_opacity),
        status_conflict,
        title_bar_background: parse("title_bar.background")?,
        status_bar_background: parse("status_bar.background")?,
        tab_bar_background: parse("tab_bar.background")?,
        tab_active_background: parse("tab.active_background")?,
        toolbar_background: parse("toolbar.background")?,
        panel_background: parse("panel.background")?,
        editor_background: parse("editor.background")?,
        editor_subheader_background: parse("editor.subheader.background")?,
        editor_active_line_background: parse("editor.active_line.background")?,
        editor_indent_guide: parse("editor.indent_guide")?,
        editor_indent_guide_active: parse("editor.indent_guide.active")?,
        editor_line_number: parse("editor.line_number")?,
        editor_active_line_number: parse("editor.active_line_number")?,
        editor_selection_background: parse("editor.selection.background")?,
        editor_invisible: parse("editor.invisible")?,
        editor_document_highlight_bracket_background: parse(
            "editor.document_highlight.bracket_background",
        )?,
        search_match_background: parse("search.match_background")?,
        search_active_match_background: parse("search.active_match_background")?,
        editor_cursor: parse("editor.cursor")?,
        editor_diff_added_background: status_green.opacity(filled_opacity),
        editor_diff_added_hollow_background: status_green.opacity(hollow_opacity),
        editor_diff_deleted_background: status_red.opacity(filled_opacity),
        editor_diff_deleted_hollow_background: status_red.opacity(hollow_opacity),
        editor_diff_added_hollow_border: status_green.opacity(border_opacity),
        editor_diff_deleted_hollow_border: status_red.opacity(border_opacity),
        scrollbar_track_background: parse("scrollbar.track.background")?,
        scrollbar_thumb_background: parse("scrollbar.thumb.background")?,
        scrollbar_thumb_hover_background: parse("scrollbar.thumb.hover_background")?,
        scrollbar_thumb_active_background: parse("scrollbar.thumb.active_background")?,
        // 主色 8 个。
        terminal_ansi_black: parse("terminal.ansi.black")?,
        terminal_ansi_red: parse("terminal.ansi.red")?,
        terminal_ansi_green: parse("terminal.ansi.green")?,
        terminal_ansi_yellow: parse("terminal.ansi.yellow")?,
        terminal_ansi_blue: parse("terminal.ansi.blue")?,
        terminal_ansi_magenta: parse("terminal.ansi.magenta")?,
        terminal_ansi_cyan: parse("terminal.ansi.cyan")?,
        terminal_ansi_white: parse("terminal.ansi.white")?,
        // 亮色变体 8 个。
        terminal_ansi_bright_black: parse("terminal.ansi.bright_black")?,
        terminal_ansi_bright_red: parse("terminal.ansi.bright_red")?,
        terminal_ansi_bright_green: parse("terminal.ansi.bright_green")?,
        terminal_ansi_bright_yellow: parse("terminal.ansi.bright_yellow")?,
        terminal_ansi_bright_blue: parse("terminal.ansi.bright_blue")?,
        terminal_ansi_bright_magenta: parse("terminal.ansi.bright_magenta")?,
        terminal_ansi_bright_cyan: parse("terminal.ansi.bright_cyan")?,
        terminal_ansi_bright_white: parse("terminal.ansi.bright_white")?,
        // 暗化变体 8 个。
        terminal_ansi_dim_black: parse("terminal.ansi.dim_black")?,
        terminal_ansi_dim_red: parse("terminal.ansi.dim_red")?,
        terminal_ansi_dim_green: parse("terminal.ansi.dim_green")?,
        terminal_ansi_dim_yellow: parse("terminal.ansi.dim_yellow")?,
        terminal_ansi_dim_blue: parse("terminal.ansi.dim_blue")?,
        terminal_ansi_dim_magenta: parse("terminal.ansi.dim_magenta")?,
        terminal_ansi_dim_cyan: parse("terminal.ansi.dim_cyan")?,
        terminal_ansi_dim_white: parse("terminal.ansi.dim_white")?,
    })
}

/// 解析 `[palette]` 颜色名引用与各高亮规则段（Helix 风格主题）。
///
/// 支持 `"name" = "color"` 和 `"name" = { fg = "color", modifiers = [...] }` 两种格式；
/// 不含 `fg` 的条目跳过，颜色名引用解析自 `[palette]` 段。
fn parse_syntax_table(root: &toml::Table) -> Option<BTreeMap<&'static str, HighlightStyle>> {
    let palette: BTreeMap<String, Rgba> = root
        .get("palette")
        .and_then(|v| v.as_table())
        .map(|tbl| {
            tbl.iter()
                .filter_map(|(k, v)| {
                    let hex = v.as_str()?;
                    let color = parse_hex(hex)?;
                    Some((k.clone(), color))
                })
                .collect()
        })
        .unwrap_or_default();

    let resolve = |color: &str| -> Option<Rgba> {
        if color.starts_with('#') {
            parse_hex(color)
        } else {
            palette.get(color).copied()
        }
    };

    let mut out: BTreeMap<&'static str, HighlightStyle> = BTreeMap::new();
    for (key, value) in root {
        // 主题元数据段不参与语法规则解析（防未来 [palette] 出现同名颜色名时误入语法表）。
        if matches!(key.as_str(), "name" | "palette" | "colors" | "appearance") {
            continue;
        }
        let (color_token, modifiers): (Option<&str>, &[toml::Value]) = match value {
            toml::Value::String(s) => (Some(s.as_str()), &[]),
            toml::Value::Table(t) => (
                t.get("fg").and_then(|v| v.as_str()),
                t.get("modifiers")
                    .and_then(|v| v.as_array())
                    .map_or(&[], Vec::as_slice),
            ),
            _ => (None, &[]),
        };
        let color = color_token.and_then(resolve).map(Hsla::from);
        if color_token.is_some() && color.is_none() {
            continue;
        }
        let has_modifier = |name: &str| modifiers.iter().any(|value| value.as_str() == Some(name));
        let style = HighlightStyle {
            color,
            font_weight: has_modifier("bold").then_some(FontWeight::BOLD),
            font_style: has_modifier("italic").then_some(FontStyle::Italic),
            underline: has_modifier("underlined").then_some(UnderlineStyle {
                thickness: px(1.),
                color,
                wavy: false,
            }),
            strikethrough: has_modifier("crossed_out").then_some(StrikethroughStyle {
                thickness: px(1.),
                color,
            }),
            ..HighlightStyle::default()
        };
        if style == HighlightStyle::default() {
            continue;
        }
        let static_key: &'static str = Box::leak(key.clone().into_boxed_str());
        out.insert(static_key, style);
    }
    Some(out)
}

fn parse_hex(s: &str) -> Option<Rgba> {
    let body = s.strip_prefix('#')?;
    let value = u32::from_str_radix(body, 16).ok()?;
    Some(match body.len() {
        6 => rgb(value),
        8 => rgba(value),
        _ => return None,
    })
}

#[cfg(test)]
#[path = "tests/theme_data_tests.rs"]
mod tests;

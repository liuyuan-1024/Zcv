//! 主题数据：解析入口与主题注册表。
//!
//! 每个内置主题统一解析为语法高亮表；语义色结构与 `[colors]` 解析在 color 模块内完成。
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
        colors: ThemeColors::parse_colors(root.get("colors")?.as_table()?, appearance)?,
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

/// 解析 `[palette]` 颜色名引用与各高亮规则段（Helix 风格主题）。
///
/// 支持 `"name" = "color"` 和 `"name" = { fg = "color", modifiers = [...] }` 两种格式；
/// 不含 `fg` 的条目跳过，颜色名引用解析自 `[palette]` 段。
pub(crate) fn parse_hex(s: &str) -> Option<Rgba> {
    let body = s.strip_prefix('#')?;
    let value = u32::from_str_radix(body, 16).ok()?;
    Some(match body.len() {
        6 => rgb(value),
        8 => rgba(value),
        _ => return None,
    })
}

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

#[cfg(test)]
#[path = "tests/theme_data_tests.rs"]
mod tests;

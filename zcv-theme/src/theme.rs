//! 视觉 token：色彩、间距、圆角、阴影、排版、语法高亮。
//! 此文件是 `zcv-theme` crate 的公共入口。
//!
//! 主题数据（语义色 + 语法高亮）由 `theme_data` 注册表统一持有，内置主题清单由 `zcv_assets::BUILTIN_THEMES` 单一维护。

pub mod color;
mod file_icons;
pub mod fixed;
pub mod radius;
pub mod scale;
pub mod shadow;
pub mod syntax;
mod theme_data;
pub mod typography;

use gpui::{App, WindowAppearance};

use theme_data::{ThemeData, theme_by_id, themes};

pub use file_icons::FileIcons;

/// 解析为具体主题：`None` 跟随系统外观，`Some(id)` 显式指定内置主题 id。
pub(crate) fn effective_theme(
    theme_id: Option<&str>,
    appearance: WindowAppearance,
) -> &'static ThemeData {
    match theme_id {
        Some(id) => theme_by_id(id).expect("具名主题必须来自内置主题注册表"),
        None => themes()
            .iter()
            .find(|theme| theme.appearance == appearance)
            .unwrap_or_else(first_theme),
    }
}

/// 应用主题到当前 App：`None` 跟随系统外观，`Some(id)` 使用具名内置主题。
pub fn apply_theme(theme_id: Option<&str>, cx: &mut App, appearance: WindowAppearance) {
    let theme = effective_theme(theme_id, appearance);
    color::set_theme(theme, cx);
    shadow::set_theme(theme, cx);
    syntax::set_theme(theme, cx);
}

/// 无窗口且注册表为空时的兜底（内置深色主题）。
pub(crate) fn first_theme() -> &'static ThemeData {
    themes()
        .first()
        .expect("主题注册表不应为空（至少包含内置主题）")
}

#[cfg(test)]
#[path = "tests/theme_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/radius_tests.rs"]
mod radius_tests;

//! 视觉 token：色彩、间距、圆角、阴影、排版、语法高亮。
//! 此文件是 `zcv-theme` crate 的公共入口。
//!
//! 主题数据（语义色 + 语法高亮）由 `theme_data` 注册表统一持有，内置主题清单与自描述元数据由 `zcv_assets::builtin_themes` 单一维护。

pub mod color;
mod file_icons;
pub mod fixed;
pub mod radius;
pub mod scale;
pub mod shadow;
pub mod syntax;
mod theme_data;
pub mod typography;

use gpui::App;

use theme_data::{ThemeData, theme_by_id, themes};

pub use file_icons::FileIcons;

/// 应用具名内置主题到当前 App。
///
/// 具体主题 id 由配置层结合 `ThemeSettings` 与当前系统外观解析得到，本模块只负责加载并切换对应主题的语义色、阴影与语法高亮表。
pub fn apply_theme(theme_id: &str, cx: &mut App) {
    let theme = theme_by_id(theme_id).expect("具名主题必须来自内置主题注册表");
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

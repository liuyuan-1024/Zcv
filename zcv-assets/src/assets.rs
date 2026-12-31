//! 内置资源的编译期嵌入与统一读取入口。
//! 此文件是 `zcv-assets` crate 的公共入口。

use std::{borrow::Cow, str, sync::OnceLock};

use anyhow::{Context as _, Result as AnyhowResult};
use gpui::{App, AssetSource, Result, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../assets"]
#[include = "fonts/**/*.ttf"]
#[include = "icons/**/*.svg"]
#[include = "icons/file_icons/file_icons.json"]
#[include = "keymaps/**/*.json"]
#[include = "locales/**/*.toml"]
#[include = "settings/**/*.jsonc"]
#[include = "themes/**/*.toml"]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Self::get(path)
            .map(|file| Some(file.data))
            .with_context(|| format!("无法加载内置资源 {path:?}"))
    }

    fn list(&self, prefix: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|path| path.starts_with(prefix))
            .map(SharedString::from)
            .collect())
    }
}

impl Assets {
    /// 注册全部内置字体。
    pub fn load_fonts(&self, cx: &App) -> AnyhowResult<()> {
        let fonts = AssetSource::list(self, "fonts/")?
            .into_iter()
            .filter(|path| path.ends_with(".ttf"))
            .map(|path| {
                AssetSource::load(self, &path)?.with_context(|| format!("内置字体 {path:?} 不存在"))
            })
            .collect::<AnyhowResult<Vec<_>>>()?;

        cx.text_system().add_fonts(fonts)
    }
}

/// 内置主题的明暗外观类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeAppearance {
    Dark,
    Light,
}

/// 内置主题元数据：展示名与明暗外观直接从对应 TOML 文件解析（单一数据源）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltinTheme {
    pub id: &'static str,
    pub name: String,
    pub appearance: ThemeAppearance,
    pub path: String,
}

/// 内置主题有序 id 清单：决定设置界面的展示顺序。
/// 新增内置主题只需添加 `assets/themes/<id>.toml`（自描述 `name` 与 `appearance`）并在此登记 id。
pub const BUILTIN_THEME_IDS: &[&str] = &["dark", "light", "warm-dark", "warm-light"];

/// 返回全部内置主题的已解析元数据（首次访问时从内嵌 TOML 解析一次）。
pub fn builtin_themes() -> &'static [BuiltinTheme] {
    static THEMES: OnceLock<Vec<BuiltinTheme>> = OnceLock::new();
    THEMES.get_or_init(|| {
        BUILTIN_THEME_IDS
            .iter()
            .map(|&id| {
                let path = format!("themes/{id}.toml");
                let source = text(&path).expect("已登记的内置主题文件应存在");
                parse_theme_meta(id, path, &source)
                    .expect("内置主题文件必须包含合法的 name 与 appearance")
            })
            .collect()
    })
}

fn parse_theme_meta(id: &'static str, path: String, source: &str) -> Option<BuiltinTheme> {
    let root: toml::Table = toml::from_str(source).ok()?;
    let name = root.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let appearance = match root.get("appearance")?.as_str()? {
        "dark" => ThemeAppearance::Dark,
        "light" => ThemeAppearance::Light,
        _ => return None,
    };
    Some(BuiltinTheme {
        id,
        name: name.to_owned(),
        appearance,
        path,
    })
}

/// 读取内置文本资源。
pub fn text(path: &str) -> AnyhowResult<Cow<'static, str>> {
    let data = Assets::get(path)
        .with_context(|| format!("内置资源 {path:?} 不存在"))?
        .data;
    match data {
        Cow::Borrowed(bytes) => str::from_utf8(bytes)
            .map(Cow::Borrowed)
            .with_context(|| format!("内置资源 {path:?} 不是 UTF-8 文本")),
        Cow::Owned(bytes) => String::from_utf8(bytes)
            .map(Cow::Owned)
            .with_context(|| format!("内置资源 {path:?} 不是 UTF-8 文本")),
    }
}

#[cfg(test)]
#[path = "tests/assets_tests.rs"]
mod tests;

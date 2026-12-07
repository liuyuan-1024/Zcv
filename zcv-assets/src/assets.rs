//! 内置资源的编译期嵌入与统一读取入口。
//! 此文件是 `zcv-assets` crate 的公共入口。

use std::{borrow::Cow, str};

use anyhow::{Context as _, Result as AnyhowResult};
use gpui::{App, AssetSource, Result, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../assets"]
#[include = "fonts/**/*.ttf"]
#[include = "icons/**/*.svg"]
#[include = "icons/file_icons/file_icons.json"]
#[include = "keymaps/**/*.json"]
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

/// 内置主题登记表：`(主题 id, 内嵌 TOML 资源路径)`。
/// 新增或重命名内置主题只动这里与 `assets/themes/` 下的对应文件。
pub const BUILTIN_THEMES: &[(&str, &str)] =
    &[("dark", "themes/dark.toml"), ("light", "themes/light.toml")];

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

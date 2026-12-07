use std::{collections::BTreeMap, path::Path, sync::LazyLock};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct FileIconMap {
    #[serde(default)]
    file_stems: BTreeMap<String, String>,
    #[serde(default)]
    file_suffixes: BTreeMap<String, String>,
    #[serde(default)]
    file_icons: BTreeMap<String, IconDefinition>,
    directory_icons: DirectoryIcons,
    #[serde(default)]
    named_directory_icons: BTreeMap<String, DirectoryIcons>,
}

#[derive(Debug, Deserialize)]
struct IconDefinition {
    path: String,
}

#[derive(Debug, Default, Deserialize)]
struct DirectoryIcons {
    collapsed: Option<String>,
    expanded: Option<String>,
}

impl FileIconMap {
    pub(crate) fn file_type_for(&self, key: &str) -> Option<&str> {
        self.file_stems
            .get(key)
            .or_else(|| self.file_suffixes.get(key))
            .map(String::as_str)
    }

    pub(crate) fn icon_for_type(&self, typ: &str) -> Option<&str> {
        self.file_icons.get(typ).map(|icon| icon.path.as_str())
    }

    pub(crate) fn folder_icon(&self, expanded: bool) -> Option<&str> {
        directory_icon(&self.directory_icons, expanded)
    }

    pub(crate) fn named_folder_icon(&self, name: &str, expanded: bool) -> Option<&str> {
        self.named_directory_icons
            .get(name)
            .and_then(|icons| directory_icon(icons, expanded))
    }
}

/// 根据路径从内置文件图标映射解析文件与目录图标。
pub struct FileIcons;

impl FileIcons {
    /// 按完整文件名和逐级后缀匹配图标，未知类型回退到默认文件图标。
    pub fn get_icon(path: &Path) -> String {
        let icons = file_icon_map();
        let lookup = |key: &str| icon_for_key(icons, key);

        if let Some(mut name) = path.file_name().and_then(|name| name.to_str()) {
            if let Some(icon) = lookup(name) {
                return icon;
            }

            while let Some((_, suffix)) = name.split_once('.') {
                if let Some(icon) = lookup(suffix) {
                    return icon;
                }
                name = suffix;
            }
        }

        if let Some(extension) = path.extension().and_then(|extension| extension.to_str())
            && let Some(icon) = lookup(extension)
        {
            return icon;
        }

        icons
            .icon_for_type("default")
            .unwrap_or("icons/file_icons/file.svg")
            .to_string()
    }

    pub fn get_folder_icon(expanded: bool, path: &Path) -> String {
        path.file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| file_icon_map().named_folder_icon(name, expanded))
            .or_else(|| file_icon_map().folder_icon(expanded))
            .unwrap_or(if expanded {
                "icons/file_icons/folder_open.svg"
            } else {
                "icons/file_icons/folder.svg"
            })
            .to_string()
    }
}

fn icon_for_key(icons: &FileIconMap, key: &str) -> Option<String> {
    let typ = icons
        .file_type_for(key)
        .or_else(|| icons.file_type_for(&key.to_ascii_lowercase()))?;
    icons.icon_for_type(typ).map(str::to_string)
}

fn directory_icon(icons: &DirectoryIcons, expanded: bool) -> Option<&str> {
    if expanded {
        icons.expanded.as_deref()
    } else {
        icons.collapsed.as_deref()
    }
}

static FILE_ICON_MAP: LazyLock<FileIconMap> = LazyLock::new(|| {
    let source =
        zcv_assets::text("icons/file_icons/file_icons.json").expect("内置文件图标映射应存在");
    serde_json_lenient::from_str(&source).expect("内置文件图标映射应是合法 JSONC")
});

/// 内置文件图标映射；模块内直接取用，不对外暴露。
fn file_icon_map() -> &'static FileIconMap {
    &FILE_ICON_MAP
}

#[cfg(test)]
#[path = "tests/file_icons_tests.rs"]
mod tests;

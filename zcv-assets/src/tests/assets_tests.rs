use super::*;

#[test]
fn embeds_each_resource_category() {
    for path in [
        "fonts/JetBrainsMono-Regular.ttf",
        "fonts/JetBrainsMono-SemiBold.ttf",
        "fonts/JetBrainsMono-Bold.ttf",
        "fonts/JetBrainsMono-Italic.ttf",
        "fonts/SarasaMonoSC-Regular.ttf",
        "fonts/SarasaMonoSC-Bold.ttf",
        "icons/settings.svg",
        "icons/zcv_mark.svg",
        "icons/file_icons/file_icons.json",
        "keymaps/default-macos.json",
        "keymaps/default-windows.json",
        "settings/initial_user_settings.jsonc",
        "themes/dark.toml",
    ] {
        assert!(Assets::get(path).is_some(), "缺少内置资源 {path}");
    }
}

#[test]
fn reads_text_resources() {
    assert!(text("themes/dark.toml").unwrap().contains("\"keyword\""));
}

#[test]
fn every_embedded_theme_is_registered_with_valid_metadata() {
    let registered = builtin_themes();
    let embedded: Vec<_> = Assets::iter()
        .filter(|path| path.starts_with("themes/") && path.ends_with(".toml"))
        .collect();
    assert_eq!(
        registered.len(),
        embedded.len(),
        "assets/themes/*.toml 与 BUILTIN_THEME_IDS 必须一一对应"
    );
    for theme in registered {
        assert!(!theme.name.is_empty(), "主题 {} 必须声明展示名", theme.id);
        assert!(
            embedded.iter().any(|path| path.as_ref() == theme.path),
            "主题 {} 对应文件 {} 必须被内嵌",
            theme.id,
            theme.path
        );
    }
}

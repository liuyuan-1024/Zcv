use crate::{DarkThemeId, LightThemeId, ThemeMode, ThemeSettingsContent};
use gpui::{BorrowAppContext as _, TestAppContext};
use std::{cell::Cell, fs, num::NonZeroU32, rc::Rc};

use super::*;
use crate::{
    file::ensure_settings_file,
    schema::{TerminalShellSetting, parse_builtin_settings},
    store::update_user_settings_at,
};

fn parse_user_settings(text: &str) -> anyhow::Result<UserSettingsContent> {
    let (content, warning) =
        document::SettingsDocument::parse(text)?.resolve(&UserSettingsContent::default())?;
    if let Some(message) = warning {
        anyhow::bail!(message);
    }
    Ok(content)
}

#[test]
fn missing_user_settings_file_contains_only_overrides() {
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");

    let template = "// 设置可在 Zcv 设置窗口中修改；此文件只保存显式覆盖值。\n{}\n";
    ensure_settings_file(&path, template).expect("应创建用户设置文件");

    assert_eq!(
        fs::read_to_string(path).expect("应读取新建的用户设置文件"),
        template
    );
}

#[test]
fn existing_user_settings_file_is_not_overwritten() {
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    fs::write(&path, r#"{"theme":"dark"}"#).expect("应创建用户设置文件");

    ensure_settings_file(&path, "{}\n").expect("已有设置文件应可重复初始化");

    assert_eq!(
        fs::read_to_string(path).expect("应读取用户设置文件"),
        r#"{"theme":"dark"}"#
    );
}

#[test]
fn missing_fields_use_defaults() {
    let content =
        parse_user_settings(r#"{"theme":{"mode":"light","light":"warm-light"}}"#).unwrap();
    let settings = UserSettings::merge(content);
    let mut expected = UserSettings::default();
    assert_eq!(expected.theme.mode, ThemeMode::System);
    expected.theme.mode = ThemeMode::Light;
    expected.theme.light = LightThemeId::from_config("warm-light").unwrap();
    assert_eq!(settings, expected);
}

#[test]
fn theme_settings_resolve_respects_mode_and_system_appearance() {
    let content = parse_user_settings(
        r#"{"theme":{"mode":"system","light":"warm-light","dark":"warm-dark"}}"#,
    )
    .unwrap();
    let theme = UserSettings::merge(content).theme;
    assert_eq!(theme.resolve(false), "warm-light");
    assert_eq!(theme.resolve(true), "warm-dark");

    let light_only = UserSettings::merge(
        parse_user_settings(
            r#"{"theme":{"mode":"light","light":"warm-light","dark":"warm-dark"}}"#,
        )
        .unwrap(),
    )
    .theme;
    assert_eq!(light_only.resolve(true), "warm-light");
    assert_eq!(light_only.resolve(false), "warm-light");

    let dark_only = UserSettings::merge(
        parse_user_settings(r#"{"theme":{"mode":"dark","light":"warm-light","dark":"warm-dark"}}"#)
            .unwrap(),
    )
    .theme;
    assert_eq!(dark_only.resolve(false), "warm-dark");
    assert_eq!(dark_only.resolve(true), "warm-dark");
}

#[test]
fn newline_settings_have_explicit_defaults_and_overrides() {
    let defaults = UserSettings::default();
    assert_eq!(defaults.auto_indent, AutoIndentMode::SyntaxAware);
    assert!(defaults.extend_comment_on_newline);
    assert!(defaults.extend_list_on_newline);

    let settings = UserSettings::merge(
        parse_user_settings(
            r#"{
                "auto_indent": "none",
                "extend_comment_on_newline": false,
                "extend_list_on_newline": false
            }"#,
        )
        .unwrap(),
    );
    assert_eq!(settings.auto_indent, AutoIndentMode::None);
    assert!(!settings.extend_comment_on_newline);
    assert!(!settings.extend_list_on_newline);
}

#[test]
fn save_whitespace_settings_have_independent_global_and_language_overrides() {
    let defaults = UserSettings::default();
    assert!(defaults.remove_trailing_whitespace_on_save);
    assert!(defaults.ensure_final_newline_on_save);

    let settings = UserSettings::merge(
        parse_user_settings(
            r#"{
                "remove_trailing_whitespace_on_save": false,
                "languages": {
                    "Rust": {
                        "remove_trailing_whitespace_on_save": true,
                        "ensure_final_newline_on_save": false
                    }
                }
            }"#,
        )
        .unwrap(),
    );
    assert!(!settings.remove_trailing_whitespace_on_save_for_language(None));
    assert!(settings.ensure_final_newline_on_save_for_language(None));
    assert!(settings.remove_trailing_whitespace_on_save_for_language(Some("Rust")));
    assert!(!settings.ensure_final_newline_on_save_for_language(Some("Rust")));
    assert!(!settings.remove_trailing_whitespace_on_save_for_language(Some("Go")));
}

#[test]
fn cursor_shape_setting_supports_all_zed_shapes() {
    for (name, shape) in [
        ("bar", CursorShape::Bar),
        ("block", CursorShape::Block),
        ("underline", CursorShape::Underline),
        ("hollow", CursorShape::Hollow),
    ] {
        let content = parse_user_settings(&format!(r#"{{"cursor_shape":"{name}"}}"#)).unwrap();
        assert_eq!(UserSettings::merge(content).cursor_shape, shape);
    }
}

#[test]
fn highlight_contrast_setting_has_zed_default_and_can_be_disabled() {
    assert_eq!(
        UserSettings::default().minimum_contrast_for_highlights,
        45.0
    );
    let disabled = UserSettings::merge(
        parse_user_settings(r#"{"minimum_contrast_for_highlights":0}"#).unwrap(),
    );
    assert_eq!(disabled.minimum_contrast_for_highlights, 0.0);
    assert!(parse_user_settings(r#"{"minimum_contrast_for_highlights":107}"#).is_err());
    assert!(parse_user_settings(r#"{"minimum_contrast_for_highlights":"45"}"#).is_err());
}

#[test]
fn cursor_blink_and_animation_settings_are_independent() {
    let defaults = UserSettings::default();
    let blink_disabled =
        UserSettings::merge(parse_user_settings(r#"{"cursor_blink":false}"#).unwrap());
    assert!(!blink_disabled.cursor_blink);
    assert_eq!(
        blink_disabled.cursor_animation_enabled,
        defaults.cursor_animation_enabled
    );

    let animation_disabled = UserSettings::merge(
        parse_user_settings(r#"{"cursor_animation":{"enabled":false}}"#).unwrap(),
    );
    assert_eq!(animation_disabled.cursor_blink, defaults.cursor_blink);
    assert!(!animation_disabled.cursor_animation_enabled);

    let nested_field_missing =
        UserSettings::merge(parse_user_settings(r#"{"cursor_animation":{}}"#).unwrap());
    assert_eq!(
        nested_field_missing.cursor_animation_enabled,
        defaults.cursor_animation_enabled
    );
}

#[test]
fn content_and_ui_typography_are_independently_configurable() {
    let content = parse_user_settings(
        r#"{
            "content_font_size": 18,
            "content_line_height": 1.4,
            "ui_font_size": 15
        }"#,
    )
    .unwrap();
    let settings = UserSettings::merge(content);

    assert_eq!(settings.content_font_size, 18.);
    assert_eq!(settings.content_line_height, 1.4);
    assert_eq!(settings.ui_font_size, 15.);
}

#[test]
fn file_scan_exclusions_override_the_default_list() {
    let content =
        parse_user_settings(r#"{"file_scan_exclusions":["**/target","**/.cache"]}"#).unwrap();
    let settings = UserSettings::merge(content);
    assert_eq!(
        settings.file_scan_exclusions,
        vec!["**/target".to_string(), "**/.cache".to_string()]
    );
}

#[test]
fn explicit_empty_exclusions_do_not_fall_back_to_defaults() {
    // 显式写空名单表示用户想清空排除，不应回退到内置默认名单。
    let content = parse_user_settings(r#"{"file_scan_exclusions":[]}"#).unwrap();
    let settings = UserSettings::merge(content);
    assert!(
        settings.file_scan_exclusions.is_empty(),
        "显式空名单应保持为空"
    );
}

#[test]
fn comments_and_trailing_commas_are_supported() {
    let content = parse_user_settings(
        r#"{
            // settings.jsonc 使用 JSONC 语义。
            "theme": { "mode": "dark" },
            "soft_wrap": "editor-width",
        }"#,
    )
    .unwrap();
    assert_eq!(
        UserSettings::merge(content).soft_wrap,
        SoftWrapMode::EditorWidth
    );
}

#[test]
fn invalid_user_field_fails_instead_of_using_default() {
    for content in [
        r#"{"soft_wrap":true}"#,
        r#"{"theme":"unknown"}"#,
        r#"{"theme":{"mode":"unknown"}}"#,
        r#"{"theme":{"light":"dark"}}"#,
        r#"{"theme":{"dark":"light"}}"#,
        r#"{"file_scan_exclusions":"not-a-list"}"#,
        r#"{"file_scan_exclusions":["["]}"#,
        r#"{"languages":{"Rust":{"insert_spaces":"yes"}}}"#,
        r#"{"cursor_animation":{"enabled":"yes"}}"#,
        r#"{"terminal_cursor_shape":"unknown"}"#,
        r#"{"tab_size":0}"#,
        r#"{"languages":{"Rust":{"tab_size":0}}}"#,
        r#"{"indent_guides":{"line_width":0}}"#,
        r#"{"indent_guides":{"line_width":11}}"#,
        r#"{"languages":{"Rust":{"indent_guides":{"line_width":11}}}}"#,
        r#"{"preferred_line_length":0}"#,
        r#"{"content_font_size":0}"#,
        r#"{"terminal_line_height":-1}"#,
        r#"{"terminal_shell":""}"#,
        r#"{"terminal_shell":true}"#,
        r#"{"soft_warp":"bounded"}"#,
        r#"{"languages":{"Rust":{"tab_szie":4}}}"#,
        r#"{"indent_guides":{"line_wdith":2}}"#,
        r#"{"cursor_animation":{"enabeld":true}}"#,
        r#"{"theme":null}"#,
        r#"{"tab_size":null}"#,
        r#"{"indent_guides":null}"#,
        r#"{"indent_guides":{"line_width":null}}"#,
        r#"{"languages":{"Rust":{"tab_size":null}}}"#,
        r#"{"cursor_animation":{"enabled":null}}"#,
    ] {
        assert!(parse_user_settings(content).is_err(), "应拒绝 {content}");
    }
}

#[gpui::test]
fn invalid_field_keeps_only_its_last_valid_value(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut store = SettingsStore::new(UserSettings::default());
        store
            .set_user_settings(r#"{"soft_wrap":"bounded","ui_font_size":19}"#)
            .unwrap();
        let change = store
            .set_user_settings(r#"{"soft_wrap":true,"theme":{"mode":"light"}}"#)
            .unwrap();
        assert!(change.changed);
        assert!(change.warning.unwrap().contains("soft_wrap"));
        cx.set_global(store);
        let current = SettingsStore::get(cx);
        assert_eq!(current.soft_wrap, SoftWrapMode::Bounded);
        assert_eq!(current.theme.mode, ThemeMode::Light);
        assert_eq!(current.ui_font_size, UserSettings::default().ui_font_size);
    });
}

#[test]
fn soft_wrap_modes_and_preferred_line_length_parse() {
    let content = parse_user_settings(
        r#"{
            "soft_wrap": "bounded",
            "preferred_line_length": 100,
        }"#,
    )
    .unwrap();
    let settings = UserSettings::merge(content);
    assert_eq!(settings.soft_wrap, SoftWrapMode::Bounded);
    assert_eq!(settings.preferred_line_length, 100);

    let content = parse_user_settings(r#"{"soft_wrap": "editor-width"}"#).unwrap();
    let settings = UserSettings::merge(content);
    assert_eq!(settings.soft_wrap, SoftWrapMode::EditorWidth);
    assert_eq!(settings.preferred_line_length, 80);

    let content = parse_user_settings(r#"{"soft_wrap": "none"}"#).unwrap();
    assert_eq!(UserSettings::merge(content).soft_wrap, SoftWrapMode::None);
}

#[test]
fn per_language_overrides_replace_global_tab_fields() {
    let settings = UserSettings::merge(
        parse_user_settings(
            r#"{
                "tab_size": 4,
                "insert_spaces": true,
                "languages": {
                    "Rust": { "tab_size": 2 },
                    "Go": { "insert_spaces": false }
                }
            }"#,
        )
        .unwrap(),
    );

    assert_eq!(settings.tab_for_language(Some("Rust")).tab_size(), 2);
    assert!(settings.tab_for_language(Some("Rust")).insert_spaces);
    assert!(!settings.tab_for_language(Some("Go")).insert_spaces);
    assert_eq!(settings.tab_for_language(Some("Unknown")).tab_size(), 4);
    assert_eq!(settings.tab_for_language(None).tab_size(), 4);
}

#[test]
fn builtin_language_indent_defaults_apply_and_user_overrides_win() {
    // 内置配置文件提供各语言默认缩进。
    let defaults = UserSettings::default();
    assert_eq!(defaults.tab_for_language(Some("JavaScript")).tab_size(), 2);
    assert!(!defaults.tab_for_language(Some("Go")).insert_spaces);
    assert_eq!(defaults.tab_for_language(None).tab_size(), 4);

    // 用户按语言配置覆盖内置默认；未覆盖的字段仍沿用内置值。
    let settings = UserSettings::merge(
        parse_user_settings(r#"{"languages": {"JavaScript": {"tab_size": 8}}}"#).unwrap(),
    );
    assert_eq!(settings.tab_for_language(Some("JavaScript")).tab_size(), 8);
    assert!(!settings.tab_for_language(Some("Go")).insert_spaces);
}

#[test]
fn indent_guide_settings_merge_per_language() {
    let settings = UserSettings::merge(
        parse_user_settings(
            r#"{
                "indent_guides": { "line_width": 2 },
                "languages": {
                    "Rust": { "tab_size": 2, "indent_guides": { "line_width": 3 } }
                }
            }"#,
        )
        .unwrap(),
    );
    let rust = settings.indent_guides_for_language(Some("Rust"));
    assert_eq!(settings.tab_for_language(Some("Rust")).tab_size(), 2);
    assert_eq!(rust.line_width, 3);
    assert_eq!(
        settings.indent_guides_for_language(Some("Go")).line_width,
        2
    );
}

#[test]
fn bundled_initial_settings_are_valid() {
    let content = parse_builtin_settings(&INITIAL_USER_SETTINGS).unwrap();
    let defaults = UserSettings::default();
    assert_eq!(content.tab_size.get(), 4);
    assert!(defaults.cursor_animation_enabled);
    assert_eq!(defaults.tab, TabConfig::default());
    assert_eq!(defaults.indent_guides, IndentGuideSettings::default());
}

#[test]
fn builtin_settings_require_every_field_including_nested_and_nullable_fields() {
    let original: serde_json_lenient::Value =
        serde_json_lenient::from_str(&INITIAL_USER_SETTINGS).unwrap();
    for path in original.as_object().unwrap().keys() {
        let mut value = original.clone();
        value.as_object_mut().unwrap().remove(path);
        let content = serde_json_lenient::to_string(&value).unwrap();
        assert!(
            parse_builtin_settings(&content).is_err(),
            "缺少 {path} 应报错"
        );
    }
    for parent in ["indent_guides", "cursor_animation"] {
        for field in original[parent].as_object().unwrap().keys() {
            let mut value = original.clone();
            value[parent].as_object_mut().unwrap().remove(field);
            let content = serde_json_lenient::to_string(&value).unwrap();
            assert!(
                parse_builtin_settings(&content).is_err(),
                "缺少 {parent}.{field} 应报错"
            );
        }
    }
}

#[test]
fn invalid_builtin_values_fail_instead_of_falling_back() {
    let mut value: serde_json_lenient::Value =
        serde_json_lenient::from_str(&INITIAL_USER_SETTINGS).unwrap();
    for (field, invalid) in [
        ("tab_size", serde_json_lenient::json!(0)),
        ("content_font_size", serde_json_lenient::json!(0)),
        ("terminal_line_height", serde_json_lenient::json!(-1)),
        ("preferred_line_length", serde_json_lenient::json!(0)),
        ("terminal_shell", serde_json_lenient::json!("")),
        ("file_scan_exclusions", serde_json_lenient::json!(["["])),
    ] {
        value[field] = invalid;
        assert!(
            parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err(),
            "应拒绝 {field}"
        );
        value = serde_json_lenient::from_str(&INITIAL_USER_SETTINGS).unwrap();
    }
    value["indent_guides"]["line_width"] = 11.into();
    assert!(parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err());
}

#[test]
fn user_shell_absence_and_explicit_null_are_distinct() {
    assert_eq!(parse_user_settings("{}").unwrap().terminal_shell, None);
    assert_eq!(
        parse_user_settings(r#"{"terminal_shell":null}"#)
            .unwrap()
            .terminal_shell,
        Some(TerminalShellSetting::System)
    );
    assert_eq!(
        parse_user_settings(r#"{"terminal_shell":"/bin/zsh"}"#)
            .unwrap()
            .terminal_shell,
        Some(TerminalShellSetting::Program("/bin/zsh".to_owned()))
    );
}

#[test]
fn invalid_json_reports_location() {
    let error = parse_user_settings(r#"{"theme":}"#).unwrap_err();
    let detailed = format!("{error:#}");
    assert!(detailed.contains("line 1 column"));
}

#[test]
fn explicit_null_reports_location() {
    let error = parse_user_settings("{\n  \"theme\": null\n}").unwrap_err();
    let detailed = format!("{error:#}");
    assert!(detailed.contains("配置项不能为 null"), "{detailed}");
    assert!(detailed.contains("第 2 行"), "{detailed}");
}

#[test]
fn serialized_overrides_round_trip_including_explicit_null_shell() {
    let content = UserSettingsContent {
        theme: Some(ThemeSettingsContent {
            mode: Some(ThemeMode::Light),
            light: Some(LightThemeId::from_config("warm-light").unwrap()),
            dark: None,
        }),
        content_font_size: Some(18.0),
        indent_guides: Some(IndentGuideSettingsContent {
            enabled: Some(false),
            line_width: NonZeroU32::new(2),
        }),
        terminal_shell: Some(TerminalShellSetting::System),
        ..UserSettingsContent::default()
    };

    let (text, _) = crate::document::SettingsDocument::parse("{}")
        .unwrap()
        .edit(|next| *next = content.clone())
        .unwrap();
    assert!(text.contains("\"terminal_shell\": null"));
    assert_eq!(parse_user_settings(&text).unwrap(), content);
}

#[gpui::test]
fn settings_window_updates_nested_fields_without_reformatting_jsonc(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    let original = concat!(
        "// 我的设置\r\n",
        "{\r\n",
        "  \"theme\" : { \"mode\": \"dark\" }, // 外观\r\n",
        "  \"indent_guides\": { /* 参考线 */ \"enabled\": true, },\r\n",
        "  \"terminal_shell\": null,\r\n",
        "}\r\n",
    );
    fs::write(&path, original).unwrap();

    cx.update(|cx| {
        update_user_settings_at(&path, cx, |content| {
            content.indent_guides.as_mut().unwrap().enabled = Some(false);
        })
        .expect("应更新参考线设置");
        assert!(!SettingsStore::get(cx).indent_guides.enabled);
    });
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original.replace("true", "false")
    );

    cx.update(|cx| {
        update_user_settings_at(&path, cx, |content| {
            content.terminal_shell = None;
            content.indent_guides.as_mut().unwrap().line_width = NonZeroU32::new(2);
        })
        .expect("应删除显式覆盖并添加嵌套字段");
    });
    let modified = fs::read_to_string(&path).unwrap();
    assert!(modified.contains("\"theme\" : { \"mode\": \"dark\" }, // 外观\r\n"));
    assert!(modified.contains("/* 参考线 */"));
    assert!(!modified.contains("terminal_shell"));
    let parsed = parse_user_settings(&modified).unwrap();
    assert_eq!(parsed.indent_guides.unwrap().line_width, NonZeroU32::new(2));
    assert_eq!(parsed.terminal_shell, None);
}

#[gpui::test]
fn settings_window_update_writes_file_and_manual_edit_reuses_the_same_store_path(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    fs::write(&path, r#"{"theme":{"mode":"dark"}}"#).expect("应写入初始设置");

    cx.update(|cx| {
        let changed = update_user_settings_at(&path, cx, |content| {
            content.content_font_size = Some(18.0);
            content.indent_guides = Some(IndentGuideSettingsContent {
                enabled: Some(false),
                line_width: NonZeroU32::new(2),
            });
        })
        .expect("面板写入应成功");
        assert!(changed.changed);

        let settings = SettingsStore::get(cx);
        assert_eq!(settings.theme.mode, ThemeMode::Dark);
        assert_eq!(
            settings.theme.dark,
            DarkThemeId::from_config("dark").unwrap()
        );
        assert_eq!(settings.content_font_size, 18.0);
        assert!(!settings.indent_guides.enabled);
        assert_eq!(settings.indent_guides.line_width, 2);
    });

    let written = fs::read_to_string(&path).expect("应读取面板写入结果");
    let parsed = parse_user_settings(&written).expect("写入结果必须能重新解析");
    assert_eq!(
        parsed.theme,
        Some(ThemeSettingsContent {
            mode: Some(ThemeMode::Dark),
            light: None,
            dark: None,
        })
    );
    assert_eq!(parsed.content_font_size, Some(18.0));
    assert_eq!(
        parsed.indent_guides,
        Some(IndentGuideSettingsContent {
            enabled: Some(false),
            line_width: NonZeroU32::new(2),
        })
    );

    // 手工编辑 settings.jsonc 后，文件监听读取同一文本并走同一个 store 入口。
    let manually_edited =
        r#"{"theme":{"mode":"light","light":"warm-light"},"content_font_size":20}"#;
    fs::write(&path, manually_edited).expect("应模拟手工编辑");
    cx.update(|cx| {
        let changed = cx
            .update_global::<SettingsStore, _>(|store, _| store.set_user_settings(manually_edited))
            .expect("手工编辑应成功加载");
        assert!(changed.changed);

        let settings = SettingsStore::get(cx);
        assert_eq!(settings.theme.mode, ThemeMode::Light);
        assert_eq!(
            settings.theme.light,
            LightThemeId::from_config("warm-light").unwrap()
        );
        assert_eq!(settings.content_font_size, 20.0);
        assert_eq!(settings.indent_guides, IndentGuideSettings::default());
        let overrides = SettingsStore::user_settings_content(cx);
        assert_eq!(
            overrides.theme,
            Some(ThemeSettingsContent {
                mode: Some(ThemeMode::Light),
                light: Some(LightThemeId::from_config("warm-light").unwrap()),
                dark: None,
            })
        );
        assert_eq!(overrides.content_font_size, Some(20.0));
        assert_eq!(overrides.indent_guides, None);
    });
}

#[gpui::test]
fn settings_store_notifies_observers_for_settings_window_and_manual_updates(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let notifications = Rc::new(Cell::new(0));
    let counter = notifications.clone();
    let subscription =
        cx.update(|cx| cx.observe_global::<SettingsStore>(move |_| counter.set(counter.get() + 1)));
    cx.run_until_parked();

    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    fs::write(&path, r#"{"theme":{"mode":"dark"}}"#).expect("应写入初始设置");

    cx.update(|cx| {
        update_user_settings_at(&path, cx, |content| {
            content.content_font_size = Some(18.0);
        })
        .expect("面板写入应成功");
    });
    assert_eq!(notifications.get(), 1, "面板写入应通知设置观察者");
    let echo = fs::read_to_string(&path).unwrap();
    cx.update(|cx| {
        assert!(!SettingsStore::reload(&echo, cx).unwrap().changed);
        assert!(SettingsStore::reload("{", cx).is_err());
    });
    assert_eq!(notifications.get(), 1, "回声和语法错误不应发布新快照");

    let manually_edited = r#"{"theme":{"mode":"light"}}"#;
    cx.update(|cx| {
        SettingsStore::reload(manually_edited, cx).expect("手工编辑应成功加载");
    });
    assert_eq!(notifications.get(), 2, "手工编辑应通知设置观察者");
    drop(subscription);
}

#[gpui::test]
fn rejected_settings_window_update_keeps_file_and_runtime_snapshot(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    let original = r#"{"theme":{"mode":"dark"}}"#;
    fs::write(&path, original).expect("应写入初始设置");

    let before = cx.read(SettingsStore::get);
    cx.update(|cx| {
        let result = update_user_settings_at(&path, cx, |content| {
            content.terminal_shell = Some(TerminalShellSetting::Program(String::new()));
        });
        assert!(result.is_err(), "空 shell 必须被设置层拒绝");
        assert_eq!(SettingsStore::get(cx), before);
    });

    assert_eq!(
        fs::read_to_string(&path).expect("应读取设置文件"),
        original,
        "校验失败不得改写设置文件"
    );
}

#[test]
fn autosave_modes_are_validated_and_default_to_off() {
    assert_eq!(UserSettings::default().autosave, AutosaveSetting::Off);
    for (json, expected) in [
        (r#""off""#, AutosaveSetting::Off),
        (r#""on_focus_change""#, AutosaveSetting::OnFocusChange),
        (r#""on_window_change""#, AutosaveSetting::OnWindowChange),
        (
            r#"{"after_delay":{"milliseconds":1000}}"#,
            AutosaveSetting::AfterDelay {
                milliseconds: 1000.try_into().unwrap(),
            },
        ),
    ] {
        let settings = parse_user_settings(&format!(r#"{{"autosave":{json}}}"#)).unwrap();
        assert_eq!(UserSettings::merge(settings).autosave, expected);
    }
    for json in [
        "null",
        r#""always""#,
        r#"{"after_delay":{"milliseconds":0}}"#,
        r#"{"after_delay":{}}"#,
        r#"{"after_delay":{"milliseconds":1,"extra":true}}"#,
    ] {
        assert!(
            parse_user_settings(&format!(r#"{{"autosave":{json}}}"#)).is_err(),
            "{json}"
        );
    }
}

#[test]
fn logging_overrides_merge_each_field_from_builtin_policy() {
    let parsed =
        parse_user_settings(r#"{"logging":{"level":"DEBUG","modules":{"zcv_project":"TRACE"}}}"#)
            .unwrap();
    let settings = UserSettings::merge(parsed);
    assert_eq!(settings.logging.level, log::LevelFilter::Debug);
    assert_eq!(
        settings.logging.modules["zcv_project"],
        log::LevelFilter::Trace
    );
    assert_eq!(settings.logging.file_bytes, 10 * 1024 * 1024);
    assert_eq!(settings.logging.repeat_interval_ms, 1000);
}
#[test]
fn logging_rejects_invalid_limits_levels_and_null_fields() {
    for content in [
        r#"{"logging":{"event_bytes":0}}"#,
        r#"{"logging":{"log_days":0}}"#,
        r#"{"logging":{"level":"unknown"}}"#,
        r#"{"logging":{"modules":null}}"#,
        r#"{"logging":{"repeat_interval_ms":0}}"#,
    ] {
        assert!(parse_user_settings(content).is_err(), "应拒绝：{content}");
    }
}
#[test]
fn logging_builtin_nested_fields_are_required() {
    let original: serde_json::Value = serde_json_lenient::from_str(&INITIAL_USER_SETTINGS).unwrap();
    for field in original["logging"].as_object().unwrap().keys() {
        let mut value = original.clone();
        value["logging"].as_object_mut().unwrap().remove(field);
        assert!(
            parse_builtin_settings(&serde_json::to_string(&value).unwrap()).is_err(),
            "日志内置配置缺项应失败：{field}"
        );
    }
}

#[test]
fn startup_logging_policy_ignores_invalid_non_logging_settings() {
    let content = r#"{
        "theme": "legacy_string",
        "removed_old_setting": true,
        "tab_size": "invalid_type",
        "logging": { "level": "DEBUG", "log_days": 7 }
    }"#;
    let policy = logging::parse_startup_logging_policy(content)
        .expect("非日志设置的旧键或非法值不应阻断启动日志策略解析");
    assert_eq!(policy.level, log::LevelFilter::Debug);
    assert_eq!(policy.log_days, 7);

    assert_eq!(
        logging::parse_startup_logging_policy("  ").expect("空文本应返回默认日志策略"),
        UserSettings::default().logging
    );
}

#[test]
fn startup_logging_policy_still_rejects_invalid_logging_section() {
    for content in [
        r#"{"logging": null}"#,
        r#"{"logging": {"unknown_key": 1}}"#,
        r#"{"logging": {"level": "INVALID"}}"#,
        r#"{"logging": {"log_days": 0}}"#,
    ] {
        assert!(
            logging::parse_startup_logging_policy(content).is_err(),
            "日志配置本身非法应拒绝：{content}"
        );
    }
}

#[gpui::test]
fn panel_repairs_unknown_theme_without_rewriting_unrelated_errors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.jsonc");
    let original = "// 外观\r\n{ \"theme\": { \"light\": \"missing\", \"dark\": \"warm-dark\" }, \"tab_size\": 0, \"future\": true, \"ui_font_size\": 18 }";
    fs::write(&path, original).unwrap();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        update_user_settings_at(&path, cx, |content| {
            content.theme.get_or_insert_default().light =
                Some(LightThemeId::from_config("light").unwrap());
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            original.replace("missing", "light")
        );
        assert_eq!(SettingsStore::get(cx).theme.dark.id(), "warm-dark");
        assert_eq!(SettingsStore::get(cx).ui_font_size, 18.0);
    });
}

#[gpui::test]
fn panel_changes_theme_and_migrates_other_slot_in_one_write(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.jsonc");
    let original = r#"{
        // 跟随外观
        "theme": {"mode":"system","light":"paper-light","dark":"paper-dark",},
        "terminal_shell":null,
    }"#;
    fs::write(&path, original).unwrap();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        let result = update_user_settings_at(&path, cx, |content| {
            content.theme.as_mut().unwrap().light =
                Some(LightThemeId::from_config("light").unwrap());
        })
        .unwrap();
        assert!(result.warning.is_none());
        let written = fs::read_to_string(&path).unwrap();
        assert_eq!(
            written,
            original
                .replace("paper-light", "light")
                .replace("paper-dark", "warm-dark")
        );
        assert_eq!(SettingsStore::get(cx).theme.resolve(true), "warm-dark");
        let echoed = SettingsStore::reload(&written, cx).unwrap();
        assert!(!echoed.changed);
        assert!(echoed.warning.is_none());
    });
}

#[gpui::test]
fn invalid_reference_is_diagnosed_and_repairable_with_the_effective_value(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.jsonc");
    let original = "{\n  \"theme\": {\"light\":\"gone\",\"dark\":\"warm-dark\"},\n  \"content_font_size\":16\n}";
    fs::write(&path, original).unwrap();
    cx.update(|cx| {
        let mut store = SettingsStore::new(UserSettings::default());
        store
            .set_user_settings(r#"{"theme":{"light":"warm-light"}}"#)
            .unwrap();
        let warning = store.set_user_settings(original).unwrap().warning.unwrap();
        assert!(
            warning.contains("theme.light")
                && warning.contains("未知浅色主题")
                && warning.contains("第 2 行"),
            "{warning}"
        );
        assert!(!warning.contains("语法错误"));
        cx.set_global(store);
        let light = SettingsStore::get(cx).theme.light;
        assert_eq!(light.id(), "warm-light");
        let change =
            update_user_settings_at(&path, cx, |content| content.content_font_size = Some(18.0))
                .unwrap();
        assert!(change.warning.unwrap().contains("theme.light"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            original.replace("16", "18.0")
        );
        let change = update_user_settings_at(&path, cx, |content| {
            content.theme.get_or_insert_default().light = Some(light)
        })
        .unwrap();
        assert!(change.warning.is_none());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            original.replace("16", "18.0").replace("gone", "warm-light")
        );
    });
}

#[gpui::test]
fn unsafe_documents_never_replace_file_or_snapshot(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.jsonc");
    cx.update(|cx| {
        let mut store = SettingsStore::new(UserSettings::default());
        store.set_user_settings(r#"{"ui_font_size":19}"#).unwrap();
        cx.set_global(store);
        let before = SettingsStore::get(cx);
        for (source, reason) in [
            (r#"{"theme": }"#, "语法错误"),
            ("[]", "根节点"),
            (
                r#"{"theme":{"light":"paper-light","l\u0069ght":"light"}}"#,
                "重复",
            ),
        ] {
            fs::write(&path, source).unwrap();
            let error =
                update_user_settings_at(&path, cx, |content| content.ui_font_size = Some(20.0))
                    .unwrap_err();
            assert!(format!("{error:#}").contains(reason), "{error:#}");
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
            assert_eq!(SettingsStore::get(cx), before);
        }
    });
}

#[gpui::test]
fn malformed_language_overrides_and_value_ranges_are_isolated(cx: &mut TestAppContext) {
    let mut store = SettingsStore::new(UserSettings::default());
    let result = store
        .set_user_settings(
            r#"{
        "languages":{"Rust":{"tab_size":3,"indent_guides":{"enabled":false,"line_width":100}}},
        "soft_wrap":true, "content_font_size": -1, "terminal_shell":null,
        "theme":{"dark":"paper-dark","mode":"dark"}
    }"#,
        )
        .unwrap();
    let warning = result.warning.unwrap();
    for key in [
        "languages.Rust.indent_guides.line_width",
        "soft_wrap",
        "content_font_size",
    ] {
        assert!(warning.contains(key), "{warning}");
    }
    cx.update(|cx| cx.set_global(store));
    let settings = cx.read(SettingsStore::get);
    assert_eq!(settings.tab_for_language(Some("Rust")).tab_size(), 3);
    assert!(!settings.indent_guides_for_language(Some("Rust")).enabled);
    assert_eq!(settings.theme.resolve(false), "warm-dark");
    assert!(settings.terminal_shell.is_none());
}

#[cfg(unix)]
#[test]
fn settings_file_replacement_preserves_link_and_target_permissions() {
    use crate::file::replace_user_settings_file;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("actual.json");
    let link = dir.path().join("settings.json");
    symlink(&target, &link).unwrap();
    assert!(replace_user_settings_file(&link, "{}").is_err());
    assert!(link.is_symlink());
    fs::write(&target, "{}").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    replace_user_settings_file(&link, "{ }").unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "{ }");
    assert_eq!(
        fs::metadata(target).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

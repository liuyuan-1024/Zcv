use std::{cell::Cell, fs, num::NonZeroU32, path::PathBuf, rc::Rc};

use gpui::{BorrowAppContext as _, TestAppContext};

use super::*;
use crate::{
    LightThemeId, ThemeMode, ThemeSettingsContent,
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

fn merge_settings(text: &str) -> UserSettings {
    UserSettings::merge(parse_user_settings(text).unwrap())
}

fn temp_settings(initial: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("应创建临时设置目录");
    let path = dir.path().join("settings.jsonc");
    if let Some(content) = initial {
        fs::write(&path, content).expect("应写入初始设置");
    }
    (dir, path)
}

#[test]
fn settings_file_creation_and_preservation() {
    let (_dir, path) = temp_settings(None);
    let template = "// 设置可在 Zcv 设置窗口中修改；此文件只保存显式覆盖值。\n{}\n";
    ensure_settings_file(&path, template).expect("应创建用户设置文件");
    assert_eq!(fs::read_to_string(&path).unwrap(), template);

    let (_dir2, existing) = temp_settings(Some(r#"{"theme":"dark"}"#));
    ensure_settings_file(&existing, "{}\n").expect("已有设置文件应可重复初始化");
    assert_eq!(
        fs::read_to_string(&existing).unwrap(),
        r#"{"theme":"dark"}"#
    );
}

#[test]
fn user_overrides_theme_typography_cursor_newline_wrap_exclusions_autosave_and_shell() {
    // 缺省字段使用默认值 + 主题解析遵循 mode 与系统外观
    let settings = merge_settings(r#"{"theme":{"mode":"light","light":"warm-light"}}"#);
    let mut expected = UserSettings::default();
    assert_eq!(expected.theme.mode, ThemeMode::System);
    expected.theme.mode = ThemeMode::Light;
    expected.theme.light = LightThemeId::from_config("warm-light").unwrap();
    assert_eq!(settings, expected);

    for (mode, light_expected, dark_expected) in [
        ("system", "warm-light", "warm-dark"),
        ("light", "warm-light", "warm-light"),
        ("dark", "warm-dark", "warm-dark"),
    ] {
        let theme = merge_settings(&format!(
            r#"{{"theme":{{"mode":"{mode}","light":"warm-light","dark":"warm-dark"}}}}"#
        ))
        .theme;
        assert_eq!(
            (theme.resolve(false), theme.resolve(true)),
            (light_expected, dark_expected)
        );
    }

    // 换行与缩进策略
    let defaults = UserSettings::default();
    assert_eq!(defaults.auto_indent, AutoIndentMode::SyntaxAware);
    assert!(defaults.extend_comment_on_newline && defaults.extend_list_on_newline);
    let nl = merge_settings(
        r#"{"auto_indent":"none","extend_comment_on_newline":false,"extend_list_on_newline":false}"#,
    );
    assert_eq!(nl.auto_indent, AutoIndentMode::None);
    assert!(!nl.extend_comment_on_newline && !nl.extend_list_on_newline);

    // 光标形状、闪烁/动画独立性、高亮对比度
    for (name, shape) in [
        ("bar", CursorShape::Bar),
        ("block", CursorShape::Block),
        ("underline", CursorShape::Underline),
        ("hollow", CursorShape::Hollow),
    ] {
        assert_eq!(
            merge_settings(&format!(r#"{{"cursor_shape":"{name}"}}"#)).cursor_shape,
            shape
        );
    }
    assert_eq!(defaults.minimum_contrast_for_highlights, 45.0);
    assert_eq!(
        merge_settings(r#"{"minimum_contrast_for_highlights":0}"#).minimum_contrast_for_highlights,
        0.0
    );
    assert!(parse_user_settings(r#"{"minimum_contrast_for_highlights":107}"#).is_err());
    assert!(parse_user_settings(r#"{"minimum_contrast_for_highlights":"45"}"#).is_err());

    let blink_off = merge_settings(r#"{"cursor_blink":false}"#);
    assert!(
        !blink_off.cursor_blink
            && blink_off.cursor_animation_enabled == defaults.cursor_animation_enabled
    );
    let anim_off = merge_settings(r#"{"cursor_animation":{"enabled":false}}"#);
    assert!(anim_off.cursor_blink == defaults.cursor_blink && !anim_off.cursor_animation_enabled);
    assert_eq!(
        merge_settings(r#"{"cursor_animation":{}}"#).cursor_animation_enabled,
        defaults.cursor_animation_enabled
    );

    // 排版、软换行、JSONC 注释/尾逗号、文件扫描排除（含显式空名单）
    let typo =
        merge_settings(r#"{"content_font_size":18,"content_line_height":1.4,"ui_font_size":15}"#);
    assert_eq!(
        (
            typo.content_font_size,
            typo.content_line_height,
            typo.ui_font_size
        ),
        (18.0, 1.4, 15.0)
    );

    let bounded = merge_settings(r#"{"soft_wrap":"bounded","preferred_line_length":100,}"#);
    assert_eq!(
        (bounded.soft_wrap, bounded.preferred_line_length),
        (SoftWrapMode::Bounded, 100)
    );
    let ed_width =
        merge_settings("// JSONC\n{\"theme\":{\"mode\":\"dark\"},\"soft_wrap\":\"editor-width\",}");
    assert_eq!(
        (ed_width.soft_wrap, ed_width.preferred_line_length),
        (SoftWrapMode::EditorWidth, 80)
    );
    assert_eq!(
        merge_settings(r#"{"soft_wrap":"none"}"#).soft_wrap,
        SoftWrapMode::None
    );

    assert_eq!(
        merge_settings(r#"{"file_scan_exclusions":["**/target","**/.cache"]}"#)
            .file_scan_exclusions,
        vec!["**/target".to_string(), "**/.cache".to_string()]
    );
    assert!(
        merge_settings(r#"{"file_scan_exclusions":[]}"#)
            .file_scan_exclusions
            .is_empty()
    );

    // 自动保存模式与终端 shell（缺省 vs 显式 null vs 路径）
    assert_eq!(defaults.autosave, AutosaveSetting::Off);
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
        assert_eq!(
            merge_settings(&format!(r#"{{"autosave":{json}}}"#)).autosave,
            expected
        );
    }
    for bad in [
        "null",
        r#""always""#,
        r#"{"after_delay":{"milliseconds":0}}"#,
        r#"{"after_delay":{}}"#,
        r#"{"after_delay":{"milliseconds":1,"extra":true}}"#,
    ] {
        assert!(
            parse_user_settings(&format!(r#"{{"autosave":{bad}}}"#)).is_err(),
            "{bad}"
        );
    }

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
fn per_language_overrides_for_whitespace_tabs_and_indent_guides() {
    let defaults = UserSettings::default();
    assert!(defaults.remove_trailing_whitespace_on_save && defaults.ensure_final_newline_on_save);
    assert_eq!(defaults.tab_for_language(Some("JavaScript")).tab_size(), 2);
    assert!(!defaults.tab_for_language(Some("Go")).insert_spaces);
    assert_eq!(defaults.tab_for_language(None).tab_size(), 4);

    let ws = merge_settings(
        r#"{
            "remove_trailing_whitespace_on_save": false,
            "languages": {
                "Rust": { "remove_trailing_whitespace_on_save": true, "ensure_final_newline_on_save": false }
            }
        }"#,
    );
    assert!(!ws.remove_trailing_whitespace_on_save_for_language(None));
    assert!(ws.ensure_final_newline_on_save_for_language(None));
    assert!(ws.remove_trailing_whitespace_on_save_for_language(Some("Rust")));
    assert!(!ws.ensure_final_newline_on_save_for_language(Some("Rust")));
    assert!(!ws.remove_trailing_whitespace_on_save_for_language(Some("Go")));

    let tabs = merge_settings(
        r#"{
            "tab_size": 4,
            "insert_spaces": true,
            "languages": {
                "Rust": { "tab_size": 2 },
                "Go": { "insert_spaces": false },
                "JavaScript": { "tab_size": 8 }
            }
        }"#,
    );
    assert_eq!(tabs.tab_for_language(Some("Rust")).tab_size(), 2);
    assert!(tabs.tab_for_language(Some("Rust")).insert_spaces);
    assert!(!tabs.tab_for_language(Some("Go")).insert_spaces);
    assert_eq!(tabs.tab_for_language(Some("JavaScript")).tab_size(), 8);
    assert_eq!(tabs.tab_for_language(Some("Unknown")).tab_size(), 4);
    assert_eq!(tabs.tab_for_language(None).tab_size(), 4);

    let guides = merge_settings(
        r#"{
            "indent_guides": { "line_width": 2 },
            "languages": { "Rust": { "tab_size": 2, "indent_guides": { "line_width": 3 } } }
        }"#,
    );
    assert_eq!(guides.tab_for_language(Some("Rust")).tab_size(), 2);
    assert_eq!(
        guides.indent_guides_for_language(Some("Rust")).line_width,
        3
    );
    assert_eq!(guides.indent_guides_for_language(Some("Go")).line_width, 2);
}

#[test]
fn invalid_user_fields_locations_and_serialization_round_trip() {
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

    let syntax_err = format!("{:#}", parse_user_settings(r#"{"theme":}"#).unwrap_err());
    assert!(syntax_err.contains("line 1 column"), "{syntax_err}");
    let null_err = format!(
        "{:#}",
        parse_user_settings("{\n  \"theme\": null\n}").unwrap_err()
    );
    assert!(
        null_err.contains("配置项不能为 null") && null_err.contains("第 2 行"),
        "{null_err}"
    );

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
    let (text, _) = document::SettingsDocument::parse("{}")
        .unwrap()
        .edit(|next| *next = content.clone())
        .unwrap();
    assert!(text.contains("\"terminal_shell\": null"));
    assert_eq!(parse_user_settings(&text).unwrap(), content);
}

#[test]
fn builtin_settings_schema_required_fields_and_invalid_values() {
    let content = parse_builtin_settings(&INITIAL_USER_SETTINGS).unwrap();
    let defaults = UserSettings::default();
    assert_eq!(content.tab_size.get(), 4);
    assert!(defaults.cursor_animation_enabled);
    assert_eq!(defaults.tab, TabConfig::default());
    assert_eq!(defaults.indent_guides, IndentGuideSettings::default());

    let original: serde_json_lenient::Value =
        serde_json_lenient::from_str(&INITIAL_USER_SETTINGS).unwrap();
    for path in original.as_object().unwrap().keys() {
        let mut value = original.clone();
        value.as_object_mut().unwrap().remove(path);
        assert!(
            parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err(),
            "缺少 {path} 应报错"
        );
    }
    for parent in ["indent_guides", "cursor_animation", "logging"] {
        for field in original[parent].as_object().unwrap().keys() {
            let mut value = original.clone();
            value[parent].as_object_mut().unwrap().remove(field);
            assert!(
                parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err(),
                "缺少 {parent}.{field} 应报错"
            );
        }
    }
    for (field, invalid) in [
        ("tab_size", serde_json_lenient::json!(0)),
        ("content_font_size", serde_json_lenient::json!(0)),
        ("terminal_line_height", serde_json_lenient::json!(-1)),
        ("preferred_line_length", serde_json_lenient::json!(0)),
        ("terminal_shell", serde_json_lenient::json!("")),
        ("file_scan_exclusions", serde_json_lenient::json!(["["])),
    ] {
        let mut value = original.clone();
        value[field] = invalid;
        assert!(
            parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err(),
            "应拒绝 {field}"
        );
    }
    let mut value = original;
    value["indent_guides"]["line_width"] = 11.into();
    assert!(parse_builtin_settings(&serde_json_lenient::to_string(&value).unwrap()).is_err());
}

#[test]
fn logging_overrides_and_startup_policy() {
    let settings =
        merge_settings(r#"{"logging":{"level":"DEBUG","modules":{"zcv_project":"TRACE"}}}"#);
    assert_eq!(settings.logging.level, log::LevelFilter::Debug);
    assert_eq!(
        settings.logging.modules["zcv_project"],
        log::LevelFilter::Trace
    );
    assert_eq!(
        (
            settings.logging.file_bytes,
            settings.logging.repeat_interval_ms
        ),
        (10 * 1024 * 1024, 1000)
    );

    for content in [
        r#"{"logging":{"event_bytes":0}}"#,
        r#"{"logging":{"log_days":0}}"#,
        r#"{"logging":{"level":"unknown"}}"#,
        r#"{"logging":{"modules":null}}"#,
        r#"{"logging":{"repeat_interval_ms":0}}"#,
    ] {
        assert!(parse_user_settings(content).is_err(), "应拒绝：{content}");
    }

    let policy = logging::parse_startup_logging_policy(
        r#"{"theme":"legacy_string","removed_old_setting":true,"tab_size":"invalid_type","logging":{"level":"DEBUG","log_days":7}}"#,
    )
    .expect("非日志设置的旧键或非法值不应阻断启动日志策略解析");
    assert_eq!(
        (policy.level, policy.log_days),
        (log::LevelFilter::Debug, 7)
    );
    assert_eq!(
        logging::parse_startup_logging_policy("  ").unwrap(),
        UserSettings::default().logging
    );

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
fn store_isolates_invalid_fields_and_language_overrides(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut store = SettingsStore::new(UserSettings::default());
        store.set_user_settings(r#"{"soft_wrap":"bounded","ui_font_size":19}"#).unwrap();
        let change = store.set_user_settings(r#"{"soft_wrap":true,"theme":{"mode":"light"}}"#).unwrap();
        assert!(change.changed && change.warning.unwrap().contains("soft_wrap"));
        cx.set_global(store);
        let current = SettingsStore::get(cx);
        assert_eq!(current.soft_wrap, SoftWrapMode::Bounded);
        assert_eq!(current.theme.mode, ThemeMode::Light);
        assert_eq!(current.ui_font_size, UserSettings::default().ui_font_size);

        let mut store2 = SettingsStore::new(UserSettings::default());
        let result = store2
            .set_user_settings(
                r#"{
                    "languages":{"Rust":{"tab_size":3,"indent_guides":{"enabled":false,"line_width":100}}},
                    "soft_wrap":true,"content_font_size":-1,"terminal_shell":null,
                    "theme":{"dark":"paper-dark","mode":"dark"}
                }"#,
            )
            .unwrap();
        let warning = result.warning.unwrap();
        for key in ["languages.Rust.indent_guides.line_width", "soft_wrap", "content_font_size"] {
            assert!(warning.contains(key), "{warning}");
        }
        cx.set_global(store2);
        let s = SettingsStore::get(cx);
        assert_eq!(s.tab_for_language(Some("Rust")).tab_size(), 3);
        assert!(!s.indent_guides_for_language(Some("Rust")).enabled);
        assert_eq!(s.theme.resolve(false), "warm-dark");
        assert!(s.terminal_shell.is_none());
    });
}

#[gpui::test]
fn settings_window_jsonc_preservation_sync_notifications_and_rejection(cx: &mut TestAppContext) {
    // 保留 JSONC 格式/注释/CRLF
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let original = concat!(
        "// 我的设置\r\n{\r\n",
        "  \"theme\" : { \"mode\": \"dark\" }, // 外观\r\n",
        "  \"indent_guides\": { /* 参考线 */ \"enabled\": true, },\r\n",
        "  \"terminal_shell\": null,\r\n}\r\n",
    );
    let (_dir, path) = temp_settings(Some(original));
    cx.update(|cx| {
        update_user_settings_at(&path, cx, |c| {
            c.indent_guides.as_mut().unwrap().enabled = Some(false)
        })
        .unwrap();
        assert!(!SettingsStore::get(cx).indent_guides.enabled);
    });
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original.replace("true", "false")
    );
    cx.update(|cx| {
        update_user_settings_at(&path, cx, |c| {
            c.terminal_shell = None;
            c.indent_guides.as_mut().unwrap().line_width = NonZeroU32::new(2);
        })
        .unwrap();
    });
    let modified = fs::read_to_string(&path).unwrap();
    assert!(modified.contains("\"theme\" : { \"mode\": \"dark\" }, // 外观\r\n"));
    assert!(modified.contains("/* 参考线 */") && !modified.contains("terminal_shell"));
    let parsed = parse_user_settings(&modified).unwrap();
    assert_eq!(parsed.indent_guides.unwrap().line_width, NonZeroU32::new(2));
    assert_eq!(parsed.terminal_shell, None);

    // 面板写入 + 手工编辑走同一 store 路径 + 观察者通知与回声/错误抑制
    cx.update(|cx| cx.set_global(SettingsStore::new(UserSettings::default())));
    let notifications = Rc::new(Cell::new(0));
    let counter = notifications.clone();
    let sub =
        cx.update(|cx| cx.observe_global::<SettingsStore>(move |_| counter.set(counter.get() + 1)));
    cx.run_until_parked();
    let (_dir2, path2) = temp_settings(Some(r#"{"theme":{"mode":"dark"}}"#));
    cx.update(|cx| {
        let changed = update_user_settings_at(&path2, cx, |c| {
            c.content_font_size = Some(18.0);
            c.indent_guides = Some(IndentGuideSettingsContent {
                enabled: Some(false),
                line_width: NonZeroU32::new(2),
            });
        })
        .unwrap();
        assert!(changed.changed);
        let s = SettingsStore::get(cx);
        assert_eq!(
            (s.theme.mode, s.theme.dark.id(), s.content_font_size),
            (ThemeMode::Dark, "dark", 18.0)
        );
        assert!(!s.indent_guides.enabled && s.indent_guides.line_width == 2);
    });
    assert_eq!(notifications.get(), 1);
    let written = fs::read_to_string(&path2).unwrap();
    let parsed = parse_user_settings(&written).unwrap();
    assert_eq!(parsed.content_font_size, Some(18.0));
    assert_eq!(
        parsed.theme,
        Some(ThemeSettingsContent {
            mode: Some(ThemeMode::Dark),
            light: None,
            dark: None
        })
    );
    assert_eq!(
        parsed.indent_guides,
        Some(IndentGuideSettingsContent {
            enabled: Some(false),
            line_width: NonZeroU32::new(2)
        })
    );

    // 校验失败不改写文件与运行时快照；回声/语法错误不触发通知
    let before = cx.read(SettingsStore::get);
    cx.update(|cx| {
        assert!(!SettingsStore::reload(&written, cx).unwrap().changed);
        assert!(SettingsStore::reload("{", cx).is_err());
        assert!(
            update_user_settings_at(&path2, cx, |c| c.terminal_shell =
                Some(TerminalShellSetting::Program(String::new())))
            .is_err()
        );
        assert_eq!(SettingsStore::get(cx), before);
    });
    assert_eq!(notifications.get(), 1);
    assert_eq!(fs::read_to_string(&path2).unwrap(), written);

    let manual = r#"{"theme":{"mode":"light","light":"warm-light"},"content_font_size":20}"#;
    fs::write(&path2, manual).unwrap();
    cx.update(|cx| {
        assert!(SettingsStore::reload(manual, cx).unwrap().changed);
        let s = SettingsStore::get(cx);
        assert_eq!(
            (s.theme.mode, s.theme.light.id(), s.content_font_size),
            (ThemeMode::Light, "warm-light", 20.0)
        );
        assert_eq!(s.indent_guides, IndentGuideSettings::default());
        let ov = SettingsStore::user_settings_content(cx);
        assert_eq!(ov.content_font_size, Some(20.0));
        assert_eq!(ov.indent_guides, None);
        assert_eq!(
            ov.theme,
            Some(ThemeSettingsContent {
                mode: Some(ThemeMode::Light),
                light: Some(LightThemeId::from_config("warm-light").unwrap()),
                dark: None,
            })
        );
    });
    assert_eq!(notifications.get(), 2);
    drop(sub);
}

#[gpui::test]
fn settings_window_repair_migration_and_unsafe_documents(cx: &mut TestAppContext) {
    // 修复未知主题不改动无关错误字段
    let orig1 = "// 外观\r\n{ \"theme\": { \"light\": \"missing\", \"dark\": \"warm-dark\" }, \"tab_size\": 0, \"future\": true, \"ui_font_size\": 18 }";
    let (_d1, p1) = temp_settings(Some(orig1));
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        update_user_settings_at(&p1, cx, |c| {
            c.theme.get_or_insert_default().light =
                Some(LightThemeId::from_config("light").unwrap());
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(&p1).unwrap(),
            orig1.replace("missing", "light")
        );
        assert_eq!(
            (
                SettingsStore::get(cx).theme.dark.id(),
                SettingsStore::get(cx).ui_font_size
            ),
            ("warm-dark", 18.0)
        );
    });

    // 修改主题并在单次写入中迁移另一槽位
    let orig2 = "{\n  // 跟随外观\n  \"theme\": {\"mode\":\"system\",\"light\":\"paper-light\",\"dark\":\"paper-dark\",},\n  \"terminal_shell\":null,\n}";
    let (_d2, p2) = temp_settings(Some(orig2));
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        let res = update_user_settings_at(&p2, cx, |c| {
            c.theme.as_mut().unwrap().light = Some(LightThemeId::from_config("light").unwrap());
        })
        .unwrap();
        assert!(res.warning.is_none());
        let written = fs::read_to_string(&p2).unwrap();
        assert_eq!(
            written,
            orig2
                .replace("paper-light", "light")
                .replace("paper-dark", "warm-dark")
        );
        assert_eq!(SettingsStore::get(cx).theme.resolve(true), "warm-dark");
        let echoed = SettingsStore::reload(&written, cx).unwrap();
        assert!(!echoed.changed && echoed.warning.is_none());
    });

    // 无效引用被诊断并可用生效值修复
    let orig3 = "{\n  \"theme\": {\"light\":\"gone\",\"dark\":\"warm-dark\"},\n  \"content_font_size\":16\n}";
    let (_d3, p3) = temp_settings(Some(orig3));
    cx.update(|cx| {
        let mut store = SettingsStore::new(UserSettings::default());
        store
            .set_user_settings(r#"{"theme":{"light":"warm-light"}}"#)
            .unwrap();
        let warn = store.set_user_settings(orig3).unwrap().warning.unwrap();
        assert!(
            warn.contains("theme.light")
                && warn.contains("未知浅色主题")
                && warn.contains("第 2 行")
                && !warn.contains("语法错误"),
            "{warn}"
        );
        cx.set_global(store);
        let light = SettingsStore::get(cx).theme.light;
        assert_eq!(light.id(), "warm-light");
        let c1 = update_user_settings_at(&p3, cx, |c| c.content_font_size = Some(18.0)).unwrap();
        assert!(c1.warning.unwrap().contains("theme.light"));
        assert_eq!(
            fs::read_to_string(&p3).unwrap(),
            orig3.replace("16", "18.0")
        );
        let c2 = update_user_settings_at(&p3, cx, |c| {
            c.theme.get_or_insert_default().light = Some(light)
        })
        .unwrap();
        assert!(c2.warning.is_none());
        assert_eq!(
            fs::read_to_string(&p3).unwrap(),
            orig3.replace("16", "18.0").replace("gone", "warm-light")
        );
    });

    // 不安全文档绝不覆盖文件与快照
    let (_d4, p4) = temp_settings(None);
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
            fs::write(&p4, source).unwrap();
            let err =
                update_user_settings_at(&p4, cx, |c| c.ui_font_size = Some(20.0)).unwrap_err();
            assert!(format!("{err:#}").contains(reason), "{err:#}");
            assert_eq!(fs::read_to_string(&p4).unwrap(), source);
            assert_eq!(SettingsStore::get(cx), before);
        }
    });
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

#[gpui::test]
fn locale_setting_defaults_to_system_and_isolates_invalid_values(cx: &mut TestAppContext) {
    assert_eq!(UserSettings::default().locale, LocaleSetting::System);

    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));

        let change = cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"locale": "en-US"}"#).unwrap()
        });
        assert!(change.changed);
        assert!(change.warning.is_none());
        assert_eq!(SettingsStore::get(cx).locale, LocaleSetting::EnUs);

        // 非法语言值不破坏已有有效覆盖，同时保留警告。
        let invalid = cx.update_global::<SettingsStore, _>(|store, _| {
            store
                .set_user_settings(r#"{"locale": "fr-FR", "ui_font_size": 15}"#)
                .unwrap()
        });
        assert!(invalid.changed);
        assert!(invalid.warning.is_some());
        assert_eq!(SettingsStore::get(cx).locale, LocaleSetting::EnUs);
        assert_eq!(SettingsStore::get(cx).ui_font_size, 15.0);

        // 切换为简体中文与删除字段回退默认。
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"locale": "zh-CN"}"#).unwrap();
        });
        assert_eq!(SettingsStore::get(cx).locale, LocaleSetting::ZhCn);

        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings("{}").unwrap();
        });
        assert_eq!(SettingsStore::get(cx).locale, LocaleSetting::System);
    });
}

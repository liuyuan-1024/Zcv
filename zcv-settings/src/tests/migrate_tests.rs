use std::fs;

use serde_json::{Map, Value, json};

use super::*;
use crate::{ThemeMode, UserSettings};

fn rename_key(object: &mut Map<String, Value>, from: &str, to: &str) {
    if let Some(value) = object.remove(from) {
        object.entry(to.to_owned()).or_insert(value);
    }
}

fn migrate_legacy_theme_string(object: &mut Map<String, Value>) {
    let Some(Value::String(theme)) = object.get("theme") else {
        return;
    };
    let replacement = match theme.as_str() {
        "dark" => json!({ "mode": "dark", "dark": "dark" }),
        "light" => json!({ "mode": "light", "light": "light" }),
        "system" => json!({ "mode": "system" }),
        _ => return,
    };
    object.insert("theme".to_owned(), replacement);
}

#[test]
fn migration_rewrites_legacy_fields_while_preserving_comments_and_is_idempotent() {
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    let original = concat!(
        "// 顶部注释应保留\n",
        "{\n",
        "  // 主题注释应保留\n",
        "  \"theme\": \"dark\",\n",
        "  \"font_size\": 18,\n",
        "  // 保持不变的字段\n",
        "  \"tab_size\": 2\n",
        "}\n",
    );
    fs::write(&path, original).expect("应写入旧版设置文件");

    let migrations: &[Migration] = &[migrate_legacy_theme_string, |object| {
        rename_key(object, "font_size", "content_font_size")
    }];
    let migrated = load_and_migrate_at(&path, migrations).expect("迁移应成功");

    assert_eq!(
        fs::read_to_string(&path).expect("应读取迁移后的设置文件"),
        migrated
    );
    assert!(migrated.contains("// 顶部注释应保留"));
    assert!(migrated.contains("// 主题注释应保留"));
    assert!(migrated.contains("// 保持不变的字段"));
    assert!(!migrated.contains("\"font_size\""));

    let parsed = parse_user_settings(&migrated).expect("迁移结果应通过当前 schema 校验");
    let settings = UserSettings::merge(parsed);
    assert_eq!(settings.theme.mode, ThemeMode::Dark);
    assert_eq!(settings.theme.dark.id(), "dark");
    assert_eq!(settings.content_font_size, 18.0);
    assert_eq!(settings.tab.tab_size(), 2);

    // 幂等性：再次执行迁移不应产生新改动。
    assert_eq!(
        migrate_text(&migrated, migrations).expect("二次迁移不应报错"),
        None
    );
    assert_eq!(
        load_and_migrate_at(&path, migrations).expect("二次加载不应报错"),
        migrated
    );
}

#[test]
fn migrations_run_in_sequence_for_multi_step_upgrades() {
    let migrations: &[Migration] = &[
        |object| rename_key(object, "blink_cursor", "editor_cursor_blink"),
        |object| rename_key(object, "editor_cursor_blink", "cursor_blink"),
    ];
    let migrated = migrate_text(r#"{ "blink_cursor": false }"#, migrations)
        .expect("链式迁移应成功")
        .expect("应产生迁移结果");

    let parsed = parse_user_settings(&migrated).expect("链式迁移结果应合法");
    assert_eq!(parsed.cursor_blink, Some(false));
}

#[test]
fn migration_preserves_new_key_when_old_and_new_coexist() {
    let migrations: &[Migration] = &[|object| rename_key(object, "font_size", "content_font_size")];
    let migrated = migrate_text(
        r#"{ "font_size": 12, "content_font_size": 20 }"#,
        migrations,
    )
    .expect("迁移应成功")
    .expect("应删除旧键");

    let parsed = parse_user_settings(&migrated).expect("结果应合法");
    assert_eq!(parsed.content_font_size, Some(20.0));
}

#[test]
fn migration_does_not_overwrite_file_when_result_remains_invalid() {
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let path = directory.path().join("settings.jsonc");
    let original = r#"{ "font_size": 18, "unknown_typo_key": true }"#;
    fs::write(&path, original).expect("应写入含未知字段的设置文件");

    let migrations: &[Migration] = &[|object| rename_key(object, "font_size", "content_font_size")];
    let loaded = load_and_migrate_at(&path, migrations).expect("迁移阶段不应报错中断");

    // 迁移结果仍因 unknown_typo_key 无法通过 schema 校验，原文件必须保持不变。
    assert_eq!(loaded, original);
    assert_eq!(
        fs::read_to_string(&path).expect("应读取原始设置文件"),
        original
    );
}

#[test]
fn migration_skips_syntax_error_and_missing_files_safely() {
    let directory = tempfile::tempdir().expect("应创建临时设置目录");
    let missing_path = directory.path().join("missing.jsonc");
    let migrations: &[Migration] = &[|object| rename_key(object, "font_size", "content_font_size")];

    assert_eq!(
        load_and_migrate_at(&missing_path, migrations).expect("缺失文件应安全跳过"),
        ""
    );
    assert!(!missing_path.exists());

    let broken_path = directory.path().join("broken.jsonc");
    let broken = "{ \"font_size\": ";
    fs::write(&broken_path, broken).expect("应写入损坏的设置文件");
    assert_eq!(
        load_and_migrate_at(&broken_path, migrations).expect("语法错误文件应安全跳过"),
        broken
    );
    assert_eq!(
        fs::read_to_string(&broken_path).expect("应保留原损坏文件"),
        broken
    );
}

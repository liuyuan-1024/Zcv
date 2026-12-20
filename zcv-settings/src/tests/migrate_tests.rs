use std::fs;

use serde_json::{Map, Value, json};

use super::*;
use crate::{ThemeMode, UserSettings};

fn rename_key(object: &mut Map<String, Value>, from: &str, to: &str) {
    if let Some(value) = object.remove(from) {
        object.entry(to.to_owned()).or_insert(value);
    }
}

#[test]
fn migration_preserves_comments_and_only_replaces_retired_theme_slots_once() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.jsonc");
    let original = concat!(
        "// 外观\r\n",
        r#"{ "theme": { "mode": "system", "light": "paper-light", /* 夜 */ "dark": "paper-dark", }, "terminal_shell": "paper-light" }"#,
    );
    fs::write(&path, original).unwrap();
    let expected = original
        .replacen("paper-light", "warm-light", 1)
        .replace("paper-dark", "warm-dark");
    assert_eq!(load_and_migrate_at(&path).unwrap(), expected);
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(load_and_migrate_at(&path).unwrap(), expected);
    let settings = UserSettings::merge(decode(&Jsonc::parse(&expected).unwrap().value).unwrap());
    assert_eq!(settings.theme.mode, ThemeMode::System);
    assert_eq!(settings.theme.resolve(false), "warm-light");
    assert_eq!(settings.theme.resolve(true), "warm-dark");

    let mismatched = json!({"theme":{"light":"paper-dark", "dark":"custom"}});
    assert_eq!(apply(&mismatched, MIGRATIONS), mismatched);
}

#[test]
fn migration_order_preserves_explicit_new_values() {
    let migrations: &[Migration] = &[
        |object| rename_key(object, "blink_cursor", "editor_cursor_blink"),
        |object| rename_key(object, "editor_cursor_blink", "cursor_blink"),
    ];
    assert_eq!(
        apply(&json!({"blink_cursor":false}), migrations),
        json!({"cursor_blink":false})
    );
    assert_eq!(
        apply(
            &json!({"blink_cursor":false, "cursor_blink":true}),
            migrations
        ),
        json!({"cursor_blink":true})
    );
}

#[test]
fn automatic_migration_leaves_missing_ambiguous_and_invalid_files_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.jsonc");
    assert_eq!(load_and_migrate_at(&path).unwrap(), "");
    assert!(!path.exists());
    for original in [
        r#"{"theme":{"light":"paper-light"},"unknown_typo_key":true}"#,
        r#"{"theme":{"light":"light","light":"paper-light"}}"#,
        r#"{"theme":{"light":"paper-light"},"tab_size":"#,
    ] {
        fs::write(&path, original).unwrap();
        assert_eq!(load_and_migrate_at(&path).unwrap(), original);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}

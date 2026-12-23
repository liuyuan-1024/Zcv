use std::borrow::Cow;

use anyhow::{Context as _, Result};
use gpui::{KeybindingKeystroke, Modifiers};

pub(super) fn display_keystrokes(keystrokes: &[KeybindingKeystroke]) -> String {
    keystrokes
        .iter()
        .map(|keystroke| display_keystroke(keystroke.modifiers(), keystroke.key()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(target_os = "macos")]
fn display_keystroke(modifiers: &Modifiers, key: &str) -> String {
    fn key_symbol(key: &str) -> Option<&'static str> {
        match key {
            "backspace" => Some("⌫"),
            "delete" => Some("⌦"),
            "enter" | "return" => Some("↩"),
            "escape" => Some("⎋"),
            "tab" => Some("⇥"),
            "capslock" => Some("⇪"),
            "up" => Some("↑"),
            "down" => Some("↓"),
            "left" => Some("←"),
            "right" => Some("→"),
            "home" => Some("↖"),
            "end" => Some("↘"),
            "pageup" => Some("⇞"),
            "pagedown" => Some("⇟"),
            "space" => Some("␣"),
            _ => None,
        }
    }

    let mut out = String::new();
    if modifiers.control {
        out.push('⌃');
    }
    if modifiers.alt {
        out.push('⌥');
    }
    if modifiers.platform {
        out.push('⌘');
    }
    if modifiers.shift {
        out.push('⇧');
    }
    if let Some(symbol) = key_symbol(key) {
        out.push_str(symbol);
    } else if key.len() == 1 {
        out.push_str(&key.to_uppercase());
    } else {
        out.push_str(key);
    }
    out
}

#[cfg(target_os = "windows")]
fn display_keystroke(modifiers: &Modifiers, key: &str) -> String {
    let mut parts: Vec<Cow<'_, str>> = Vec::new();
    if modifiers.control {
        parts.push(Cow::Borrowed("Ctrl"));
    }
    if modifiers.alt {
        parts.push(Cow::Borrowed("Alt"));
    }
    if modifiers.platform {
        parts.push(Cow::Borrowed("Win"));
    }
    if modifiers.shift {
        parts.push(Cow::Borrowed("Shift"));
    }
    if key.len() == 1 {
        parts.push(Cow::Owned(key.to_uppercase()));
    } else {
        parts.push(Cow::Borrowed(key));
    }
    parts.join("+")
}

pub(super) fn keymap() -> Result<(&'static str, Cow<'static, str>)> {
    #[cfg(target_os = "macos")]
    let source = "default-macos.json";
    #[cfg(target_os = "windows")]
    let source = "default-windows.json";

    let json = zcv_assets::text(&format!("keymaps/{source}"))
        .with_context(|| format!("缺少内置快捷键 {source}"))?;
    Ok((source, json))
}

use gpui::{Keystroke, Modifiers};

use super::*;

fn keystroke(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> Keystroke {
    Keystroke {
        key: key.into(),
        modifiers,
        key_char: key_char.map(Into::into),
    }
}

type EscapeCase = (
    &'static str,
    Modifiers,
    Option<&'static str>,
    Modes,
    bool,
    Option<&'static str>,
);

#[test]
fn escape_sequences_for_keys_and_modifiers() {
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::none()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::none()
    };
    let platform = Modifiers {
        platform: true,
        ..Modifiers::none()
    };

    let cases: &[EscapeCase] = &[
        // 可打印字符与空格走 IME 通道，返回 None 避免双写。
        ("a", Modifiers::none(), Some("a"), Modes::NONE, false, None),
        ("space", Modifiers::none(), None, Modes::NONE, false, None),
        // 控制码与特殊键。
        ("space", ctrl, None, Modes::NONE, false, Some("\x00")),
        (
            "enter",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\r"),
        ),
        (
            "tab",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\t"),
        ),
        ("tab", shift, None, Modes::NONE, false, Some("\x1b[Z")),
        (
            "escape",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b"),
        ),
        (
            "backspace",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x7f"),
        ),
        (
            "delete",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[3~"),
        ),
        // 方向键（常规与应用光标模式）。
        (
            "up",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[A"),
        ),
        (
            "down",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[B"),
        ),
        (
            "left",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[D"),
        ),
        (
            "up",
            Modifiers::none(),
            None,
            Modes::APP_CURSOR,
            false,
            Some("\x1bOA"),
        ),
        // Ctrl+字母（含无 key_char 时回退物理键）。
        ("a", ctrl, Some("a"), Modes::NONE, false, Some("\x01")),
        ("z", ctrl, Some("z"), Modes::NONE, false, Some("\x1a")),
        ("c", ctrl, Some("c"), Modes::NONE, false, Some("\x03")),
        ("c", ctrl, None, Modes::NONE, false, Some("\x03")),
        // 平台修饰键不转换。
        ("c", platform, None, Modes::NONE, false, None),
        // 功能键。
        (
            "f1",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1bOP"),
        ),
        (
            "f5",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[15~"),
        ),
        (
            "f12",
            Modifiers::none(),
            None,
            Modes::NONE,
            false,
            Some("\x1b[24~"),
        ),
    ];

    for &(key, modifiers, key_char, mode, option_as_meta, expected) in cases {
        let ks = keystroke(key, modifiers, key_char);
        assert_eq!(
            to_esc_str(&ks, &mode, option_as_meta).as_deref(),
            expected,
            "key={key} modifiers={modifiers:?} mode={mode:?}"
        );
    }
}

#[test]
fn alt_as_meta() {
    let ks = keystroke(
        "x",
        Modifiers {
            alt: true,
            ..Modifiers::none()
        },
        Some("x"),
    );
    assert_eq!(
        to_esc_str(&ks, &Modes::NONE, true).as_deref(),
        Some("\x1bx")
    );
    assert_eq!(to_esc_str(&ks, &Modes::NONE, false), None);
}

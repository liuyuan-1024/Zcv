//! 双击选词范围（surrounding_word）与词内判定（is_inside_word）的集成测试。

use zcv_text::WordBoundaryPolicy;

#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/char_offset.rs"]
mod char_offset;

use buffer::buffer;
use char_offset::c;

fn word_policy() -> WordBoundaryPolicy {
    WordBoundaryPolicy {
        word_characters: "$",
    }
}

#[test]
fn surrounding_word_selects_identifiers_cjk_punctuation_spaces_and_respects_newlines() {
    let policy = word_policy();
    for (text, offset, expected) in [
        // 标识符（含下划线、自定义 $ 词字符与起止贴边）
        ("foo_bar", 0, (0, 7)),
        ("foo_bar", 3, (0, 7)),
        ("foo_bar", 6, (0, 7)),
        ("foo_bar!", 7, (0, 7)),
        ("!foo_bar", 1, (1, 8)),
        ("$value", 0, (0, 6)),
        ("a$b", 1, (0, 3)),
        // CJK 与零宽组合音标
        ("世界你好", 1, (0, 4)),
        ("foo世界bar", 5, (0, 8)),
        ("foo-世界", 5, (4, 6)),
        ("e\u{301}!", 0, (0, 2)),
        ("e\u{301}x", 0, (0, 3)),
        // 标点串与词/标点边界
        ("foo!!!bar", 5, (3, 6)),
        ("foo!!!bar", 3, (0, 3)),
        ("a.b", 1, (0, 1)),
        ("a - b", 2, (2, 3)),
        ("foo!!!bar", 6, (6, 9)),
        // 空白串
        ("a   b", 2, (1, 4)),
        ("a\t\tb", 2, (1, 3)),
        // 不跨换行与空行间隙
        ("foo\nbar", 3, (0, 3)),
        ("foo\nbar", 4, (4, 7)),
        ("a \n b", 2, (1, 2)),
        ("abc\n\n  next", 4, (4, 4)),
    ] {
        assert_eq!(
            buffer(text).surrounding_word(policy, c(offset)).unwrap(),
            (c(expected.0), c(expected.1)),
            "文本 {text:?} 在 {offset} 处双击选词结果不符"
        );
    }
}

#[test]
fn surrounding_word_rejects_non_grapheme_and_is_inside_word_checks_interior() {
    let policy = word_policy();
    // 组合音标中间不是合法 grapheme 边界，surrounding_word 拒绝；is_inside_word 判为词内。
    let combining = buffer("e\u{301}x");
    assert!(combining.surrounding_word(policy, c(1)).is_err());
    assert!(combining.is_inside_word(policy, c(1)).unwrap());

    let words = buffer("foo bar");
    for (offset, expected) in [
        (0, false),
        (1, true),
        (2, true),
        (3, false),
        (4, false),
        (7, false),
    ] {
        assert_eq!(words.is_inside_word(policy, c(offset)).unwrap(), expected);
    }
    assert!(buffer("foo_bar").is_inside_word(policy, c(4)).unwrap());
}

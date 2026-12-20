//! token 级差异：按空白 / 单词 / 标点切分 token，再用 imara-diff 做差异。
//!
//! 只服务两个真实消费方：`Buffer::replace_text` 的净变化编辑，以及 buffer diff 的行内词级范围。
//! 两者共享字符分类和字节范围换算。显示差异独立切分换行与标点，编辑事务保留连续标点。

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput, Token};

/// 按源顺序返回词级变化的旧、新字节范围。纯插入或删除时一侧为空。
pub fn for_each_word_change(
    old_text: &str,
    new_text: &str,
    mut visit: impl FnMut(Range<usize>, Range<usize>),
) {
    let mut input = InternedInput::default();
    input.update_before(display_tokens(old_text));
    input.update_after(display_tokens(new_text));
    for_each_token_change(&input, &mut |old, new, _, _| visit(old, new));
}

/// 对已 token 化的输入做 imara-diff，并按变化段回调。
///
/// 回调参数为 `(旧字节范围, 新字节范围, 旧 token 范围, 新 token 范围)`；
/// 行级与词级 diff 共用本函数，保证坐标换算只有一处实现。
pub(crate) fn for_each_token_change(
    input: &InternedInput<&str>,
    on_change: &mut dyn FnMut(Range<usize>, Range<usize>, Range<u32>, Range<u32>),
) {
    let mut old_offset = 0;
    let mut new_offset = 0;
    let mut old_token_ix = 0;
    let mut new_token_ix = 0;
    for hunk in Diff::compute(Algorithm::Histogram, input).hunks() {
        old_offset += token_len(
            input,
            &input.before[old_token_ix as usize..hunk.before.start as usize],
        );
        new_offset += token_len(
            input,
            &input.after[new_token_ix as usize..hunk.after.start as usize],
        );
        let old_len = token_len(
            input,
            &input.before[hunk.before.start as usize..hunk.before.end as usize],
        );
        let new_len = token_len(
            input,
            &input.after[hunk.after.start as usize..hunk.after.end as usize],
        );
        let old_byte_range = old_offset..old_offset + old_len;
        let new_byte_range = new_offset..new_offset + new_len;
        old_token_ix = hunk.before.end;
        new_token_ix = hunk.after.end;
        old_offset = old_byte_range.end;
        new_offset = new_byte_range.end;
        on_change(old_byte_range, new_byte_range, hunk.before, hunk.after);
    }
}

fn token_len(input: &InternedInput<&str>, tokens: &[Token]) -> usize {
    tokens
        .iter()
        .map(|token| input.interner[*token].len())
        .sum()
}

/// 换行与每个标点独立切分，拆行不会改变相邻括号的身份。
fn display_tokens(text: &str) -> impl Iterator<Item = &str> {
    split_tokens(text, |a, b| {
        let kind = char_kind(a);
        kind == char_kind(b) && kind != CharKind::Punctuation && a != '\n' && b != '\n'
    })
}

pub(crate) fn tokenize(text: &str) -> impl Iterator<Item = &str> {
    split_tokens(text, |a, b| {
        let kind = char_kind(a);
        kind == char_kind(b) && (kind != CharKind::Punctuation || a == b)
    })
}

fn split_tokens(
    mut text: &str,
    same_token: impl Fn(char, char) -> bool,
) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let mut chars = text.char_indices();
        let (_, first) = chars.next()?;
        let end = chars
            .find(|&(_, c)| !same_token(first, c))
            .map_or(text.len(), |(i, _)| i);
        let (token, rest) = text.split_at(end);
        text = rest;
        Some(token)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharKind {
    Whitespace,
    Punctuation,
    Word,
}

fn char_kind(c: char) -> CharKind {
    if c.is_whitespace() {
        CharKind::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        CharKind::Word
    } else {
        CharKind::Punctuation
    }
}

#[cfg(test)]
#[path = "tests/word_diff_tests.rs"]
mod tests;

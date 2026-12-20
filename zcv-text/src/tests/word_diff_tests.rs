use super::for_each_word_change;

#[test]
fn word_changes_preserve_byte_ranges_on_both_sides() {
    let mut changes = Vec::new();
    for_each_word_change("let x = 1;\n", "let x = 2;\n", |a, b| changes.push((a, b)));
    assert_eq!(changes, [(8..9, 8..9)]);

    changes.clear();
    for_each_word_change("名称()", "名称(x)", |a, b| changes.push((a, b)));
    assert_eq!(changes, [(7..7, 7..8)]);

    for_each_word_change("same\n", "same\n", |_, _| {
        panic!("相同文本不应产生词级范围")
    });
}

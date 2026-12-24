use std::path::PathBuf;

use gpui::{AppContext, TestAppContext, px};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, TextRange, TextRead};

use crate::{
    display_map::{DisplayRow, FILE_HEADER_HEIGHT, test_support::project_display_snapshot},
    element::sticky_scope::{compute_sticky_scope_lines, sticky_scope_origin_y},
    test_support::test_registry,
    view::Editor,
};

const RUST_SAMPLE: &str = "\
mod outer {
    struct Foo;
    fn one_line() {}
    impl Foo {
        fn bar(&self) {
            let a = 1;
            let b = 2;
            let c = 3;
            let d = 4;
            let _ = a + b + c + d;
        }
        fn after_bar() {
            let x = 1;
            let y = 2;
            let z = 3;
            let _ = x + y + z;
        }
    }
}
";

fn rust_display_snapshot(
    cx: &mut TestAppContext,
    text: &str,
) -> crate::display_map::DisplaySnapshot {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("src/lib.rs"),
                FileDiskState::Historic,
            )),
            test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let multi = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = cx.update_entity(&multi, |multi, cx| multi.snapshot(cx));
    project_display_snapshot(cx, snapshot)
}

#[gpui::test]
fn sticky_scope_hidden_at_top_and_tracks_nested_rust_scopes(cx: &mut TestAppContext) {
    let snapshot = rust_display_snapshot(cx, RUST_SAMPLE);

    // 文件顶部且无垂直滚动偏移时不显示任何吸顶作用域。
    assert!(compute_sticky_scope_lines(&snapshot, DisplayRow::ZERO, px(0.), 4).is_empty());

    // 滚动到 `fn bar` 体内部（第 8 行，0-based = 7）：应按外层到内层吸顶 mod / impl / fn。
    let lines = compute_sticky_scope_lines(&snapshot, DisplayRow::new(7), px(0.), 4);
    let names: Vec<&str> = lines.iter().map(|line| line.item.name.as_str()).collect();
    assert_eq!(names, vec!["outer", "Foo", "bar"]);
    let line_numbers: Vec<usize> = lines.iter().map(|line| line.source_line_number).collect();
    assert_eq!(line_numbers, vec![1, 4, 5]);

    // 滚动到 `fn bar` 结束后的 `fn after_bar` 内部（第 13 行，0-based = 12）：bar 已离开，after_bar 出现。
    let after_lines = compute_sticky_scope_lines(&snapshot, DisplayRow::new(12), px(0.), 4);
    let after_names: Vec<&str> = after_lines
        .iter()
        .map(|line| line.item.name.as_str())
        .collect();
    assert_eq!(after_names, vec!["outer", "Foo", "after_bar"]);

    // 滚动到 `impl Foo` 与 `fn one_line` 之间（第 3 行，0-based = 2）：单行声明不吸顶。
    let shallow_lines = compute_sticky_scope_lines(&snapshot, DisplayRow::new(2), px(0.), 4);
    let shallow_names: Vec<&str> = shallow_lines
        .iter()
        .map(|line| line.item.name.as_str())
        .collect();
    assert_eq!(shallow_names, vec!["outer"]);

    // max_lines 严格截断外层优先的前 N 项。
    let capped = compute_sticky_scope_lines(&snapshot, DisplayRow::new(7), px(0.), 2);
    let capped_names: Vec<&str> = capped.iter().map(|line| line.item.name.as_str()).collect();
    assert_eq!(capped_names, vec!["outer", "Foo"]);
}

#[gpui::test]
fn sticky_scope_ignores_header_block_row_and_pushes_out_cleanly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer =
        Buffer::from_text(RUST_SAMPLE.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("src/lib.rs"),
                FileDiskState::Historic,
            )),
            test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let multi = cx.new(MultiBuffer::empty);
    cx.update_entity(&multi, |multi, cx| {
        multi.set_excerpts_for_path(
            vec![
                ExcerptRange::new(
                    source,
                    MultiBufferRange::new(
                        MultiBufferOffset::ZERO,
                        MultiBufferOffset::new(RUST_SAMPLE.len()),
                    )
                    .expect("片段范围有效")
                    .into(),
                    Vec::new(),
                )
                .with_display_path(PathBuf::from("src/lib.rs")),
            ],
            cx,
        );
    });
    let snapshot = cx.update_entity(&multi, |multi, cx| multi.snapshot(cx));
    let display = project_display_snapshot(cx, snapshot);

    // 落在文件头虚拟块行上时返回空。
    assert!(compute_sticky_scope_lines(&display, DisplayRow::ZERO, px(10.), 4).is_empty());

    // 跳过文件头后的正文内部正常计算。
    let body_row = DisplayRow::new(FILE_HEADER_HEIGHT + 7);
    let body_lines = compute_sticky_scope_lines(&display, body_row, px(0.), 4);
    let names: Vec<&str> = body_lines
        .iter()
        .map(|line| line.item.name.as_str())
        .collect();
    assert_eq!(names, vec!["outer", "Foo", "bar"]);

    // 下一个文件头靠近时平滑上移顶出，未靠近时固定在 base_top。
    assert_eq!(sticky_scope_origin_y(px(40.), px(60.), None), px(40.));
    assert_eq!(
        sticky_scope_origin_y(px(40.), px(60.), Some(px(120.))),
        px(40.)
    );
    assert_eq!(
        sticky_scope_origin_y(px(40.), px(60.), Some(px(80.))),
        px(20.)
    );
}

#[gpui::test]
fn clicking_sticky_scope_navigates_to_definition_name(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer =
        Buffer::from_text(RUST_SAMPLE.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("src/lib.rs"),
                FileDiskState::Historic,
            )),
            test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let multi = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));

    let navigated = cx.update_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let lines = compute_sticky_scope_lines(&snapshot, DisplayRow::new(7), px(0.), 4);
        let bar = lines
            .iter()
            .find(|line| line.item.name == "bar")
            .expect("应包含 fn bar")
            .clone();
        editor.navigate_to_outline_item(&bar.item, cx)
    });
    assert!(navigated);

    let selected = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let buffer = snapshot.buffer_snapshot();
        let selection = *editor.selections(cx).primary();
        let start = selection.start().get();
        let end = selection.end().get();
        buffer
            .slice_text(
                TextRange::new(ByteOffset::new(start), ByteOffset::new(end))
                    .expect("选区范围应有效"),
            )
            .expect("选区应有效")
            .into_owned()
    });
    assert_eq!(selected, "bar");
}

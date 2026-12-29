use std::path::PathBuf;

use gpui::{AppContext, Entity, TestAppContext, px};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, TextRange, TextRead};

use super::support::lang_buffer;
use crate::{
    display_map::{
        DisplayRow, DisplaySnapshot, FILE_HEADER_HEIGHT, test_support::project_display_snapshot,
    },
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

fn rust_source(cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = lang_buffer(
        Some(PathBuf::from("src/lib.rs")),
        RUST_SAMPLE,
        test_registry(),
        cx,
    );
    cx.run_until_parked();
    source
}

fn scope_names(snapshot: &DisplaySnapshot, row: usize, scroll_y: f32, max: usize) -> Vec<String> {
    compute_sticky_scope_lines(snapshot, DisplayRow::new(row), px(scroll_y), max)
        .into_iter()
        .map(|line| line.item.name)
        .collect()
}

#[gpui::test]
fn sticky_scope_tracks_nested_scopes_headers_and_navigation(cx: &mut TestAppContext) {
    // 1. 单文件：顶部隐藏、嵌套作用域切换、单行跳过、max_lines 截断。
    let source = rust_source(cx);
    let multi = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let multi_snap = multi.update(cx, |m, cx| m.snapshot(cx));
    let snapshot = project_display_snapshot(cx, multi_snap);
    assert!(scope_names(&snapshot, 0, 0., 4).is_empty());

    let bar_lines = compute_sticky_scope_lines(&snapshot, DisplayRow::new(7), px(0.), 4);
    assert_eq!(
        bar_lines
            .iter()
            .map(|l| (l.item.name.as_str(), l.source_line_number))
            .collect::<Vec<_>>(),
        vec![("outer", 1), ("Foo", 4), ("bar", 5)]
    );
    assert_eq!(
        scope_names(&snapshot, 12, 0., 4),
        vec!["outer", "Foo", "after_bar"]
    );
    assert_eq!(scope_names(&snapshot, 2, 0., 4), vec!["outer"]);
    assert_eq!(scope_names(&snapshot, 7, 0., 2), vec!["outer", "Foo"]);

    // 2. 组合文档：忽略文件头虚拟块行，跳过文件头后正常计算，顶出平滑。
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |multi, cx| {
        multi.set_excerpts_for_path(
            vec![
                ExcerptRange::new(
                    source,
                    MultiBufferRange::new(
                        MultiBufferOffset::ZERO,
                        MultiBufferOffset::new(RUST_SAMPLE.len()),
                    )
                    .unwrap()
                    .into(),
                    Vec::new(),
                )
                .with_display_path(PathBuf::from("src/lib.rs")),
            ],
            cx,
        );
    });
    let combined_snap = combined.update(cx, |m, cx| m.snapshot(cx));
    let display = project_display_snapshot(cx, combined_snap);
    assert!(scope_names(&display, 0, 10., 4).is_empty());
    assert_eq!(
        scope_names(&display, FILE_HEADER_HEIGHT + 7, 0., 4),
        vec!["outer", "Foo", "bar"]
    );
    assert_eq!(sticky_scope_origin_y(px(40.), px(60.), None), px(40.));
    assert_eq!(
        sticky_scope_origin_y(px(40.), px(60.), Some(px(120.))),
        px(40.)
    );
    assert_eq!(
        sticky_scope_origin_y(px(40.), px(60.), Some(px(80.))),
        px(20.)
    );

    // 3. 点击吸顶作用域导航并选中定义名。
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let navigated = editor.update(cx, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let bar = compute_sticky_scope_lines(&snapshot, DisplayRow::new(7), px(0.), 4)
            .into_iter()
            .find(|line| line.item.name == "bar")
            .expect("应包含 fn bar");
        editor.navigate_to_outline_item(&bar.item, cx)
    });
    assert!(navigated);
    let selected = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let sel = *editor.selections(cx).primary();
        snapshot
            .buffer_snapshot()
            .slice_text(
                TextRange::new(
                    ByteOffset::new(sel.start().get()),
                    ByteOffset::new(sel.end().get()),
                )
                .unwrap(),
            )
            .unwrap()
            .into_owned()
    });
    assert_eq!(selected, "bar");
}

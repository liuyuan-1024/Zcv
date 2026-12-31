use super::*;
use gpui::{HighlightStyle, TestAppContext, UnderlineStyle, px};
use std::sync::Arc;
use zcv_language::OutlineItem;
use zcv_multi_buffer::MultiBufferAnchor;

fn entry(path: &str, text: &str, depth: usize) -> Arc<OutlineEntry> {
    Arc::new(OutlineEntry {
        display_path: std::path::PathBuf::from(path),
        item: OutlineItem {
            range: MultiBufferAnchor::Min..MultiBufferAnchor::Max,
            name_range: MultiBufferAnchor::Min..MultiBufferAnchor::Max,
            source_range_for_text: MultiBufferAnchor::Min..MultiBufferAnchor::Max,
            name: text.to_string(),
            text: text.to_string(),
            highlight_ranges: Vec::new(),
            name_ranges: Vec::new(),
            kind: "function".to_string(),
            depth,
            language: "Rust",
            language_depth: 0,
            body_range: None,
            annotation_range: None,
        },
    })
}

struct TestOutlineRow {
    entry: Arc<OutlineEntry>,
    mode: outline_item::OutlineRowMode,
}

impl Render for TestOutlineRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let highlighted = HighlightStyle {
            underline: Some(UnderlineStyle {
                color: None,
                thickness: px(1.0),
                wavy: false,
            }),
            ..Default::default()
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "outline-row".into())
                    .child(outline_item::render(
                        OutlineRow {
                            depth: 0,
                            has_children: false,
                            kind: OutlineRowKind::Symbol(self.entry.clone()),
                        },
                        self.mode,
                        vec![(0..self.entry.item.text.len(), highlighted)],
                        window,
                        cx,
                        |_, _| {},
                        |_, _, _, _| {},
                    )),
            )
    }
}

fn first_underline_bounds(view: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::ScaledPixels> {
    view.update(|window, _| {
        window
            .painted_underlines()
            .into_iter()
            .next()
            .expect("应绘制符号文本下划线")
            .bounds
    })
}

fn labels<'a>(rows: impl IntoIterator<Item = &'a OutlineRow>) -> Vec<String> {
    rows.into_iter()
        .map(|row| match &row.kind {
            OutlineRowKind::Directory { name, .. } => format!("dir:{name}"),
            OutlineRowKind::File { name, .. } => format!("file:{name}"),
            OutlineRowKind::Symbol(entry) => format!("sym:{}", entry.item.text),
        })
        .collect()
}

#[gpui::test]
fn outline_row_rendering_and_lifecycle_messages(cx: &mut TestAppContext) {
    // 窗口缩放时，符号文本宽度与大纲行高同步变化。
    let (_, visual) = cx.add_window_view(|_, _| TestOutlineRow {
        entry: entry("src/a.rs", "fn example()", 0),
        mode: outline_item::OutlineRowMode::Flat,
    });
    let [base, larger, smaller] = [14.0, 22.0, 10.0].map(|size| {
        visual.update(|window, _| {
            window.set_rem_size(px(size));
            window.refresh();
        });
        let row = visual
            .debug_bounds("outline-row")
            .expect("应显示大纲符号行");
        visual.update(|window, cx| assert_eq!(row.size.height, zcv_ui::row_height(window, cx)));
        (first_underline_bounds(visual).size.width, row.size.height)
    });
    assert!(
        smaller.0 < base.0 && base.0 < larger.0,
        "符号文本应随窗口缩放"
    );
    assert!(
        smaller.1 < base.1 && base.1 < larger.1,
        "大纲行盒应随窗口缩放"
    );

    // 平铺行不预留树形折叠槽位，文本左缘更靠左。
    let [flat_left, tree_left] = [
        outline_item::OutlineRowMode::Flat,
        outline_item::OutlineRowMode::Tree { collapsed: false },
    ]
    .map(|mode| {
        let (_, view) = cx.add_window_view(|_, _| TestOutlineRow {
            entry: entry("src/a.md", "## 标题", 0),
            mode,
        });
        first_underline_bounds(view).left()
    });
    assert!(
        flat_left < tree_left,
        "平铺大纲行文本左缘 ({flat_left:?}) 应比树形行 ({tree_left:?}) 更靠左"
    );

    // 不同生命周期状态返回对应的空态提示。
    let version = cx.update(|cx| {
        cx.set_global(zcv_settings::SettingsStore::new(
            zcv_settings::UserSettings::default(),
        ));
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        editor.read(cx).outline_version(cx)
    });
    for (data, expected) in [
        (OutlineData::NoEditor, "没有打开的文件"),
        (OutlineData::Loading, "正在解析大纲…"),
        (
            OutlineData::Ready {
                version,
                entries: vec![entry("src/a.rs", "fn main()", 0)],
            },
            "没有匹配的大纲项",
        ),
        (
            OutlineData::Ready {
                version,
                entries: Vec::new(),
            },
            "当前文件没有可用的大纲",
        ),
    ] {
        assert_eq!(data.empty_message(&zcv_i18n::Locale::ZhCn), expected);
    }
}

#[test]
fn single_file_outline_rows_filter_collapse_and_predicates() {
    // 折叠父项隐藏后代但保留同层兄弟，has_children 由下一项深度决定。
    let entries = vec![
        entry("src/a.rs", "mod", 0),
        entry("src/a.rs", "fn", 1),
        entry("src/a.rs", "fn2", 1),
        entry("src/a.rs", "other", 0),
    ];
    let rows = outline_rows(&entries, false, "", &HashSet::new());
    let all_visible = outline_tree::visible_rows(&rows, &HashSet::new());
    assert_eq!(
        all_visible
            .iter()
            .map(|(row, collapsed)| (row.has_children, *collapsed))
            .collect::<Vec<_>>(),
        vec![
            (true, false),
            (false, false),
            (false, false),
            (false, false)
        ]
    );

    let collapsed: HashSet<_> = [rows[0].key()].into_iter().collect();
    let visible = outline_tree::visible_rows(&rows, &collapsed);
    assert_eq!(
        labels(visible.iter().map(|(row, _)| row)),
        vec!["sym:mod", "sym:other"]
    );
    assert!(visible[0].0.has_children && visible[0].1);

    // 大小写不敏感、模糊过滤及空查询。
    let filter_entries = vec![
        entry("src/a.rs", "fn build() {}", 0),
        entry("src/a.rs", "struct 数据", 0),
    ];
    for (query, expected) in [
        ("build", vec!["sym:fn build() {}"]),
        ("bld", vec!["sym:fn build() {}"]),
        ("", vec!["sym:fn build() {}", "sym:struct 数据"]),
    ] {
        let filtered = outline_rows(&filter_entries, false, query, &HashSet::new());
        assert_eq!(labels(&filtered), expected);
    }

    // 刷新条件与多文件判定。
    assert!(!outline_refresh_needed(false, true), "不可见面板不得重算");
    assert!(!outline_refresh_needed(true, false), "版本未变不得重算");
    assert!(outline_refresh_needed(true, true), "版本变化且可见才重算");
    assert!(!has_multiple_files(&entries), "同一文件不构成文件树");
    assert!(
        has_multiple_files(&[entry("src/a.rs", "a", 0), entry("src/b.rs", "b", 0)]),
        "不同文件构成文件树"
    );
}

#[test]
fn multi_file_tree_and_auto_fold_directory_chains() {
    let entries = vec![
        entry("src/a.rs", "fn a", 0),
        entry("src/nested/b.rs", "fn b", 0),
    ];
    let rows = outline_rows(&entries, true, "", &HashSet::new());
    assert_eq!(
        labels(&rows),
        vec![
            "dir:src",
            "dir:nested",
            "file:b.rs",
            "sym:fn b",
            "file:a.rs",
            "sym:fn a",
        ]
    );

    // 折叠文件节点隐藏其符号，但保留同层其他节点。
    let file_key = rows
        .iter()
        .find(|row| matches!(row.kind, OutlineRowKind::File { .. }))
        .expect("文件节点应存在")
        .key();
    let collapsed: HashSet<_> = [file_key].into_iter().collect();
    let visible = outline_tree::visible_rows(&rows, &collapsed);
    assert_eq!(
        labels(visible.iter().map(|(row, _)| row)),
        vec![
            "dir:src",
            "dir:nested",
            "file:b.rs",
            "file:a.rs",
            "sym:fn a"
        ]
    );

    // 单子目录链 a -> b -> c 折叠为一行 a/b/c；折叠后仍以最深目录为身份并隐藏子项。
    let chain = vec![entry("a/b/c/file.rs", "fn x", 0)];
    let chain_rows = outline_rows(&chain, true, "", &HashSet::new());
    assert_eq!(
        labels(&chain_rows),
        vec!["dir:a/b/c", "file:file.rs", "sym:fn x"]
    );
    let dir_collapsed: HashSet<_> = [chain_rows[0].key()].into_iter().collect();
    let rebuilt = outline_rows(&chain, true, "", &dir_collapsed);
    assert_eq!(rebuilt.len(), 1, "折叠的目录链不展开子项");
    let visible = outline_tree::visible_rows(&rebuilt, &dir_collapsed);
    assert_eq!(visible.len(), 1);
    assert!(visible[0].1, "折叠链应标记为折叠");
}

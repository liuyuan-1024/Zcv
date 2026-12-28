use super::*;
use gpui::{HighlightStyle, TestAppContext, UnderlineStyle, px};
use std::sync::Arc;
use zcv_language::OutlineItem;
use zcv_multi_buffer::MultiBufferAnchor;

fn item(text: &str, depth: usize) -> OutlineItem<MultiBufferAnchor> {
    OutlineItem {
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
    }
}

fn entry(path: &str, text: &str, depth: usize) -> Arc<OutlineEntry> {
    Arc::new(OutlineEntry {
        display_path: std::path::PathBuf::from(path),
        item: item(text, depth),
    })
}

struct ZoomedOutlineRow {
    entry: Arc<OutlineEntry>,
    mode: outline_item::OutlineRowMode,
}

impl Render for ZoomedOutlineRow {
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
            .child(div().debug_selector(|| "zoomed-outline-row".into()).child(
                outline_item::render(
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
                ),
            ))
    }
}

#[gpui::test]
fn outline_symbol_text_and_row_follow_window_zoom(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| ZoomedOutlineRow {
        entry: entry("src/a.rs", "fn example()", 0),
        mode: outline_item::OutlineRowMode::Flat,
    });
    let [base, larger, smaller] = [14.0, 22.0, 10.0].map(|size| {
        visual.update(|window, _| {
            window.set_rem_size(px(size));
            window.refresh();
        });
        let row = visual
            .debug_bounds("zoomed-outline-row")
            .expect("应显示大纲符号行");
        let width = visual.update(|window, cx| {
            assert_eq!(row.size.height, zcv_ui::row_height(window, cx));
            window
                .painted_underlines()
                .into_iter()
                .next()
                .expect("应绘制符号文本下划线")
                .bounds
                .size
                .width
        });
        (width, row.size.height)
    });
    assert!(
        smaller.0 < base.0 && base.0 < larger.0,
        "符号文本应随窗口缩放"
    );
    assert!(
        smaller.1 < base.1 && base.1 < larger.1,
        "大纲行盒应随窗口缩放"
    );
}

#[gpui::test]
fn flat_outline_row_omits_tree_disclosure_gutter(cx: &mut TestAppContext) {
    let flat_left = {
        let (_, flat) = cx.add_window_view(|_, _| ZoomedOutlineRow {
            entry: entry("src/a.md", "## 标题", 0),
            mode: outline_item::OutlineRowMode::Flat,
        });
        flat.update(|window, _| {
            window
                .painted_underlines()
                .into_iter()
                .next()
                .expect("平铺行应绘制文本下划线")
                .bounds
                .left()
        })
    };
    let tree_left = {
        let (_, tree) = cx.add_window_view(|_, _| ZoomedOutlineRow {
            entry: entry("src/a.md", "## 标题", 0),
            mode: outline_item::OutlineRowMode::Tree { collapsed: false },
        });
        tree.update(|window, _| {
            window
                .painted_underlines()
                .into_iter()
                .next()
                .expect("树形行应绘制文本下划线")
                .bounds
                .left()
        })
    };
    assert!(
        flat_left < tree_left,
        "平铺大纲行文本左缘 ({flat_left:?}) 应比预留折叠槽位的树形行 ({tree_left:?}) 更靠左"
    );
}

#[gpui::test]
fn outline_data_empty_message_distinguishes_lifecycle_states(cx: &mut TestAppContext) {
    let version = cx.update(|cx| {
        cx.set_global(zcv_settings::SettingsStore::new(
            zcv_settings::UserSettings::default(),
        ));
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        editor.read(cx).outline_version(cx)
    });
    assert_eq!(OutlineData::NoEditor.empty_message(), "没有打开的文件");
    assert_eq!(OutlineData::Loading.empty_message(), "正在解析大纲…");
    assert_eq!(
        OutlineData::Ready {
            version,
            entries: vec![entry("src/a.rs", "fn main()", 0)],
        }
        .empty_message(),
        "没有匹配的大纲项"
    );
    assert_eq!(
        OutlineData::Ready {
            version,
            entries: Vec::new(),
        }
        .empty_message(),
        "当前文件没有可用的大纲"
    );
}

fn texts(rows: &[OutlineRow]) -> Vec<&str> {
    rows.iter()
        .filter_map(|row| match &row.kind {
            OutlineRowKind::Symbol(entry) => Some(entry.item.text.as_str()),
            _ => None,
        })
        .collect()
}

fn visible_texts(visible: &[(OutlineRow, bool)]) -> Vec<&str> {
    visible
        .iter()
        .filter_map(|(row, _)| match &row.kind {
            OutlineRowKind::Symbol(entry) => Some(entry.item.text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn collapsed_parent_hides_descendants_but_not_siblings() {
    let entries = vec![
        entry("src/a.rs", "mod", 0),
        entry("src/a.rs", "fn", 1),
        entry("src/a.rs", "fn2", 1),
        entry("src/a.rs", "other", 0),
    ];
    let rows = outline_rows(&entries, false, "", &HashSet::new());
    let collapsed: HashSet<_> = [rows[0].key()].into_iter().collect();
    let visible = outline_tree::visible_rows(&rows, &collapsed);
    assert_eq!(visible_texts(&visible), vec!["mod", "other"]);
    assert!(visible[0].0.has_children, "折叠父项应有子项");
    assert!(visible[0].1, "父项应标记为折叠");
}

#[test]
fn outline_refresh_requires_visible_panel_and_changed_version() {
    assert!(!outline_refresh_needed(false, true), "不可见面板不得重算");
    assert!(
        !outline_refresh_needed(true, false),
        "版本未变（滚动、重绘、选择变化）不得重算"
    );
    assert!(outline_refresh_needed(true, true), "版本变化且可见才重算");
}

#[test]
fn outline_filter_matches_text_case_insensitively() {
    let entries = vec![
        entry("src/a.rs", "fn build() {}", 0),
        entry("src/a.rs", "struct 数据", 0),
    ];
    let filtered = outline_rows(&entries, false, "build", &HashSet::new());
    assert_eq!(texts(&filtered), vec!["fn build() {}"]);
    let fuzzy = outline_rows(&entries, false, "bld", &HashSet::new());
    assert_eq!(texts(&fuzzy), vec!["fn build() {}"]);
    assert_eq!(
        outline_rows(&entries, false, "", &HashSet::new()).len(),
        2,
        "空查询返回全部项"
    );
}

#[test]
fn has_children_follows_next_item_depth() {
    let entries = vec![
        entry("src/a.rs", "a", 0),
        entry("src/a.rs", "b", 1),
        entry("src/a.rs", "c", 0),
    ];
    let rows = outline_rows(&entries, false, "", &HashSet::new());
    let visible = outline_tree::visible_rows(&rows, &HashSet::new());
    assert_eq!(visible.len(), 3);
    assert!(visible[0].0.has_children);
    assert!(!visible[1].0.has_children);
    assert!(!visible[2].0.has_children);
    assert!(visible.iter().all(|(_, collapsed)| !collapsed));
}

#[test]
fn multiple_files_build_directory_file_symbol_tree() {
    let entries = vec![
        entry("src/a.rs", "fn a", 0),
        entry("src/nested/b.rs", "fn b", 0),
    ];
    let rows = outline_rows(&entries, true, "", &HashSet::new());
    let structure: Vec<_> = rows
        .iter()
        .map(|row| match &row.kind {
            OutlineRowKind::Directory { name, .. } => format!("dir:{name}"),
            OutlineRowKind::File { name, .. } => format!("file:{name}"),
            OutlineRowKind::Symbol(entry) => format!("sym:{}", entry.item.text),
        })
        .collect();
    assert_eq!(
        structure,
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
    let visible_structure: Vec<_> = visible
        .iter()
        .map(|(row, _)| match &row.kind {
            OutlineRowKind::Directory { name, .. } => format!("dir:{name}"),
            OutlineRowKind::File { name, .. } => format!("file:{name}"),
            OutlineRowKind::Symbol(entry) => format!("sym:{}", entry.item.text),
        })
        .collect();
    assert_eq!(
        visible_structure,
        vec![
            "dir:src",
            "dir:nested",
            "file:b.rs",
            "file:a.rs",
            "sym:fn a"
        ]
    );
}

#[test]
fn auto_fold_compresses_single_child_directory_chains() {
    let entries = vec![entry("a/b/c/file.rs", "fn x", 0)];
    let rows = outline_rows(&entries, true, "", &HashSet::new());
    let structure: Vec<_> = rows
        .iter()
        .map(|row| match &row.kind {
            OutlineRowKind::Directory { name, .. } => format!("dir:{name}"),
            OutlineRowKind::File { name, .. } => format!("file:{name}"),
            OutlineRowKind::Symbol(entry) => format!("sym:{}", entry.item.text),
        })
        .collect();
    // a → b → c 是单子目录链，折叠成一行 a/b/c；c 含文件，是链条边界。
    assert_eq!(structure, vec!["dir:a/b/c", "file:file.rs", "sym:fn x"]);

    // 折叠这条链：行仍以最深目录为身份，子项隐藏。
    let directory_key = rows[0].key();
    let collapsed: HashSet<_> = [directory_key].into_iter().collect();
    let rebuilt = outline_rows(&entries, true, "", &collapsed);
    assert_eq!(rebuilt.len(), 1, "折叠的目录链不展开子项");
    let visible = outline_tree::visible_rows(&rebuilt, &collapsed);
    assert_eq!(visible.len(), 1);
    assert!(visible[0].1, "折叠链应标记为折叠");
}

#[test]
fn has_multiple_files_distinguishes_single_file_documents() {
    let single = vec![entry("src/a.rs", "a", 0), entry("src/a.rs", "b", 1)];
    assert!(!has_multiple_files(&single), "同一文件不构成文件树");
    let multiple = vec![entry("src/a.rs", "a", 0), entry("src/b.rs", "b", 0)];
    assert!(has_multiple_files(&multiple), "不同文件构成文件树");
}

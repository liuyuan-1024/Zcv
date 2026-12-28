//! 大纲面板的树行视图：目录、文件与符号行。

use std::{
    hash::{Hash, Hasher},
    ops::Range,
    path::Path,
    sync::Arc,
};

use gpui::{AnyElement, App, HighlightStyle, IntoElement, StyledText, Window};
use zcv_editor::OutlineEntry;
use zcv_language::OutlineItem;
use zcv_multi_buffer::MultiBufferAnchor;
use zcv_theme::FileIcons;
use zcv_ui::{MouseInteraction, SvgIcon, TreeDisclosure, TreeRowFrame, tree_row_label};

use crate::outline_tree::{OutlineRow, OutlineRowKey, OutlineRowKind};

/// 大纲项在当前编辑器中的稳定身份。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct OutlineItemKey {
    start: MultiBufferAnchor,
    end: MultiBufferAnchor,
    name: String,
    language: &'static str,
    language_depth: u32,
}

impl OutlineItemKey {
    pub(crate) fn from_item(item: &OutlineItem<MultiBufferAnchor>) -> Self {
        Self {
            start: item.range.start,
            end: item.range.end,
            name: item.name.clone(),
            language: item.language,
            language_depth: item.language_depth,
        }
    }

    pub(crate) fn element_id(&self, role: &str) -> String {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        format!("outline-{role}-{}", hasher.finish())
    }
}

/// 大纲行的呈现模式：平铺列表省略左侧折叠箭头槽位，树形结构保留层级缩进与折叠控件。
#[derive(Clone, Copy)]
pub(crate) enum OutlineRowMode {
    Flat,
    Tree { collapsed: bool },
}

/// 行绘制上下文：单行渲染期间不变的窗口、应用与树几何信息。
#[derive(Clone, Copy)]
struct RowContext<'a> {
    window: &'a Window,
    cx: &'a App,
    depth: usize,
    has_children: bool,
    mode: OutlineRowMode,
}

/// 渲染一个大纲树行。
///
/// 符号行：折叠箭头独立切换，其余区域导航；
/// 目录/文件行：整行切换展开状态，避免与箭头重复响应。
pub(crate) fn render(
    row: OutlineRow,
    mode: OutlineRowMode,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    window: &Window,
    cx: &App,
    on_toggle: impl Fn(OutlineRowKey, &mut App) + 'static,
    on_navigate: impl Fn(Arc<OutlineEntry>, usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let context = RowContext {
        window,
        cx,
        depth: row.depth,
        has_children: row.has_children,
        mode,
    };
    match row.kind {
        OutlineRowKind::Symbol(entry) => {
            render_symbol(entry, highlights, context, on_toggle, on_navigate)
        }
        OutlineRowKind::Directory { path, name } => {
            render_node(&path, &name, true, context, on_toggle)
        }
        OutlineRowKind::File { path, name } => render_node(&path, &name, false, context, on_toggle),
    }
}

fn render_symbol(
    entry: Arc<OutlineEntry>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    context: RowContext<'_>,
    on_toggle: impl Fn(OutlineRowKey, &mut App) + 'static,
    on_navigate: impl Fn(Arc<OutlineEntry>, usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let key = OutlineRowKey::Symbol(OutlineItemKey::from_item(&entry.item));
    let label = StyledText::new(entry.item.text.clone()).with_highlights(highlights);
    let mut row = TreeRowFrame::default().content(tree_row_label(label));
    if let OutlineRowMode::Tree { collapsed } = context.mode {
        row = row.tree_depth(context.depth);
        if context.has_children {
            let arrow_key = key.clone();
            row = row.leading_control(TreeDisclosure::new(
                row_element_id(&key, "toggle"),
                !collapsed,
                move |cx| on_toggle(arrow_key.clone(), cx),
            ));
        }
    }
    row.interactive(row_element_id(&key, "row"), context.window, context.cx)
        .on_primary_press(move |event, window, cx| {
            on_navigate(entry.clone(), event.click_count, window, cx);
        })
        .into_any_element()
}

fn render_node(
    path: &Path,
    name: &str,
    is_dir: bool,
    context: RowContext<'_>,
    on_toggle: impl Fn(OutlineRowKey, &mut App) + 'static,
) -> AnyElement {
    let key = if is_dir {
        OutlineRowKey::Directory(path.to_path_buf())
    } else {
        OutlineRowKey::File(path.to_path_buf())
    };
    let collapsed = matches!(context.mode, OutlineRowMode::Tree { collapsed: true });
    let icon = if is_dir {
        FileIcons::get_folder_icon(!collapsed, path)
    } else {
        FileIcons::get_icon(path)
    };
    // 目录/文件行不画折叠箭头：文件夹图标本身表达开合，整行负责切换。
    let row = TreeRowFrame::default()
        .tree_depth(context.depth)
        .leading_icon(SvgIcon::new(icon))
        .content(tree_row_label(StyledText::new(name.to_owned())));
    let click_key = key.clone();
    row.interactive(row_element_id(&key, "row"), context.window, context.cx)
        .on_primary_press(move |_event, _window, cx| {
            on_toggle(click_key.clone(), cx);
        })
        .into_any_element()
}

fn row_element_id(key: &OutlineRowKey, role: &str) -> String {
    match key {
        OutlineRowKey::Directory(path) => format!("outline-{role}-dir-{}", path.display()),
        OutlineRowKey::File(path) => format!("outline-{role}-file-{}", path.display()),
        OutlineRowKey::Symbol(item) => item.element_id(role),
    }
}

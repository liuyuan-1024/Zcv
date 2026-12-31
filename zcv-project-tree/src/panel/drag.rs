//! 树内拖拽移动：拖拽载荷、跟随预览、落点目标解析与合法性过滤。
//!
//! 拖拽会话持有临时导航状态；落点解析为渲染、高亮和执行提供同一结果。
//! 文件移动与剪切粘贴共用传输管线，文件状态不由拖拽会话持有。

use std::{collections::HashSet, path::Path, rc::Rc, time::Duration};

use gpui::{App, Context, Div, DragMoveEvent, FontWeight, Task, Window, div, prelude::*, px};
use zcv_path::AbsolutePathBuf;
use zcv_theme::{FileIcons, color, radius, scale, typography};
use zcv_ui::{Surface, SvgIcon, TextSize, row_height};

use super::{
    ProjectTreePanel,
    transfer::{filter_movable_sources, paste_target_dir, sanitize_selection},
};

/// 拖拽悬停自动展开延迟：拖拽中悬停折叠目录行约 500ms 后展开。
pub(super) const HOVER_EXPAND_DELAY: Duration = Duration::from_millis(500);

/// 树内拖拽载荷：被拖行与渲染期冻结的多选标记快照，跟随预览显示的名称。
///
/// 载荷在渲染期随元素构造冻结，拖拽发起与放下都信任这份快照（gpui 的 on_drag 取的是最后一次渲染写入元素状态的值），因此拖拽内容恒等于用户发起拖拽时所见选区，不受拖拽期间任何状态变化影响。
pub(crate) struct TreeDrag {
    /// 被拖行路径。
    pub(crate) active_selection: AbsolutePathBuf,
    /// 渲染期快照的多选标记集（可见行序）。
    pub(crate) marked_selections: Rc<[AbsolutePathBuf]>,
    /// 跟随预览显示的条目名（被拖行的名称）。
    pub(crate) preview_name: String,
}

impl TreeDrag {
    /// 参与本次拖拽的源路径：被拖行在多选标记集内 → 整个标记集；否则仅被拖行。
    pub(crate) fn items(&self) -> &[AbsolutePathBuf] {
        if self.marked_selections.contains(&self.active_selection) {
            &self.marked_selections
        } else {
            std::slice::from_ref(&self.active_selection)
        }
    }
}

/// 一次树内拖拽拥有的导航状态；临时展开不写入用户的目录展开意图。
#[derive(Default)]
pub(crate) struct DragSession {
    pub(crate) hovered_directory: Option<AbsolutePathBuf>,
    pub(crate) hover_expand_task: Option<Task<()>>,
    pub(crate) temporary_expanded: HashSet<AbsolutePathBuf>,
}

impl DragSession {
    fn clear_hover(&mut self) {
        self.hovered_directory = None;
        self.hover_expand_task = None;
    }
}

impl ProjectTreePanel {
    pub(super) fn visible_expanded(&self) -> HashSet<AbsolutePathBuf> {
        let mut expanded = self.state.borrow().expanded().clone();
        if let Some(session) = &self.drag_session {
            expanded.extend(session.temporary_expanded.iter().cloned());
        }
        expanded
    }

    pub(super) fn finish_drag_session(&mut self, cx: &mut Context<Self>) {
        self.stop_drag_scroll();
        let had_temporary_expansion = self
            .drag_session
            .take()
            .is_some_and(|session| !session.temporary_expanded.is_empty());
        if had_temporary_expansion {
            self.rebuild_rows(cx);
        }
    }

    pub(super) fn handle_drag_hover(
        &mut self,
        event: &DragMoveEvent<TreeDrag>,
        path: AbsolutePathBuf,
        is_dir: bool,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.drag_session.as_mut() else {
            return;
        };
        if is_dir
            && !expanded
            && resolve_internal_drop(event.drag(cx), &path, is_dir, &self.roots).is_some()
        {
            if session.hovered_directory.as_ref() == Some(&path) {
                return;
            }
            session.clear_hover();
            session.hovered_directory = Some(path.clone());
            let timer = cx.background_executor().timer(HOVER_EXPAND_DELAY);
            session.hover_expand_task = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |tree, cx| {
                    if let Some(session) = tree.drag_session.as_mut()
                        && session.hovered_directory.as_ref() == Some(&path)
                    {
                        session.clear_hover();
                        session.temporary_expanded.insert(path.clone());
                        tree.rebuild_rows(cx);
                    }
                });
            }));
        } else {
            self.reset_drag_hover();
        }
    }

    pub(super) fn reset_drag_hover(&mut self) {
        if let Some(session) = self.drag_session.as_mut() {
            session.clear_hover();
        }
    }
}

/// 拖拽跟随预览视图（拖拽幽灵）：单项为单行（图标 + 名称）；
/// 多选为堆叠卡片——顶层被拖行附醒目数量徽标，其后是数量受限的后景卡片（真实选中项，逐层右下偏移），使选区拖影与单项拖影一眼可辨。
///
/// 由行元素 `on_drag` 构造为 Entity 注册，拖拽进行时由 gpui 拖拽系统跟随光标渲染。
pub(crate) struct DraggedEntryView {
    icon: String,
    name: String,
    count: usize,
    back_layers: Vec<(String, String)>,
}

/// 顶层之外的后景卡片上限，精确数量由徽标传达。
const STACK_BACK_LAYERS: usize = 6;
/// 后景卡片逐层向右下偏移的步长（px）：步长要足够露出堆叠轮廓，与单项拖影一眼可辨。
const LAYER_OFFSET_X: f32 = 6.;
const LAYER_OFFSET_Y: f32 = 8.;

impl DraggedEntryView {
    pub(crate) fn new(drag: &TreeDrag) -> Self {
        let items = drag.items();
        Self {
            icon: entry_icon(&drag.active_selection),
            name: drag.preview_name.clone(),
            count: items.len(),
            back_layers: items
                .iter()
                .filter(|path| *path != &drag.active_selection)
                .take(STACK_BACK_LAYERS)
                .map(|path| (entry_icon(path), entry_name(path)))
                .collect(),
        }
    }
}

impl Render for DraggedEntryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.count;
        if count == 1 {
            // 单项拖影：单行图标 + 名称，无徽标，保持简洁。
            return entry_card(true, window, cx)
                .child(SvgIcon::new(self.icon.clone()))
                .child(self.name.clone());
        }
        let theme = *color::current(cx);
        // 多选堆叠卡片：后景层绝对定位逐层右下偏移、先挂载（越远越先），顶层卡片常流最后挂载；
        // gpui 子元素按序绘制，保证顶层在最上且撑起容器尺寸；
        // 后景层越界溢出容器是预期效果（拖拽幽灵不裁剪）。
        let mut stack = div().relative();
        let layer_total = self.back_layers.len();
        for (i, (icon, name)) in self.back_layers.iter().rev().enumerate() {
            let depth = (layer_total - i) as f32;
            stack = stack.child(
                entry_card(false, window, cx)
                    .absolute()
                    .top(px(LAYER_OFFSET_Y * depth))
                    .left(px(LAYER_OFFSET_X * depth))
                    .child(SvgIcon::new(icon.clone()))
                    .child(name.clone()),
            );
        }
        let (badge_size, badge_line) = TextSize::Xs.resolve(window.rem_size(), cx);
        stack.child(
            entry_card(true, window, cx)
                .child(SvgIcon::new(self.icon.clone()))
                .child(self.name.clone())
                // 数量徽标：反色实心圆角胶囊（正文色底 + 底色字），任何主题下都高对比醒目。
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(scale::S16)
                        .min_w(scale::S16)
                        .px(scale::S4)
                        .rounded(radius::FULL)
                        .bg(theme.accent)
                        .text_color(theme.text_on_accent)
                        .text_size(badge_size)
                        .line_height(badge_line)
                        .font_weight(FontWeight::BOLD)
                        .child(zcv_i18n::fmt::project_tree::drag_item_count(cx, count)),
                ),
        )
    }
}

/// 幽灵卡片基调：经 `Surface` 绘制统一浮层外壳（与树行等高，顶层带强调色微边框与浮层阴影）。
fn entry_card(elevated: bool, window: &Window, cx: &App) -> Div {
    let ui_size = window.rem_size();
    let line_height = typography::ui_line_at(ui_size, cx);
    let colors = *color::current(cx);
    let surface = if elevated {
        Surface::floating(cx).border_color(colors.accent.opacity(0.6))
    } else {
        Surface::inline(cx).bg(colors.elevated)
    };
    let text_color = if elevated {
        colors.text
    } else {
        colors.text_muted
    };
    surface
        .control_shell()
        .flex()
        .flex_row()
        .items_center()
        .gap(scale::S6)
        .px(scale::S6)
        .text_size(ui_size)
        .line_height(line_height)
        .text_color(text_color)
        .h(row_height(window, cx))
}

/// 选中条目的图标：目录/文件按本地 metadata 实时判断（后景层每帧至多 2 次，开销可忽略）。
fn entry_icon(path: &Path) -> String {
    if path.is_dir() {
        FileIcons::get_folder_icon(false, path)
    } else {
        FileIcons::get_icon(path)
    }
}

/// 后景卡片显示的条目名：取路径文件名。
fn entry_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 落点目标目录解析（纯函数）：目录行（含根行）→自身路径；文件行→其父目录。
///
/// 根行即项目根目录行（`is_dir` 为真且路径等于根），命中「目录行→自身」规则；
/// 与粘贴目标推断复用同一实现，避免两处语义漂移。
pub(crate) fn drop_target_dir(
    row_path: &AbsolutePathBuf,
    row_is_dir: bool,
) -> Option<AbsolutePathBuf> {
    paste_target_dir(Some(row_path), row_is_dir)
}

/// 树内拖拽落点：放回本次拖拽载荷中的任一行视为取消整次拖拽。
pub(crate) struct DropCandidate {
    pub(crate) target_dir: AbsolutePathBuf,
    pub(crate) sources: Vec<AbsolutePathBuf>,
}

pub(crate) fn resolve_internal_drop(
    dragged: &TreeDrag,
    row_path: &AbsolutePathBuf,
    row_is_dir: bool,
    roots: &[AbsolutePathBuf],
) -> Option<DropCandidate> {
    let items = dragged.items();
    if items.contains(row_path) {
        return None;
    }
    let target_dir = drop_target_dir(row_path, row_is_dir)?;
    let sources = filter_movable_sources(
        &sanitize_selection(items.iter().cloned(), roots),
        &target_dir,
    );
    (!sources.is_empty()).then_some(DropCandidate {
        target_dir,
        sources,
    })
}

#[cfg(test)]
#[path = "tests/drag_tests.rs"]
mod tests;

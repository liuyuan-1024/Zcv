//! 行模型渲染：可见行列表、行元素（背景/拖拽/点击交互）与渲染上下文。

use zcv_workspace::OpenOptions;

use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, Div, ElementId, Entity, ExternalPaths, Fill, FocusHandle, ListSizingBehavior, MouseButton,
    StyleRefinement, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, uniform_list,
};
use zcv_editor::Editor;
use zcv_git::{FileStatus, FileStatusTone};
use zcv_path::AbsolutePathBuf;
use zcv_theme::color;
use zcv_ui::{
    RowClickAction, Scrollbar, TreeNodeRow, TreeState, row_click_action, selection_border,
    tree_row_label, tree_vertical_inset,
};

use super::{
    ProjectTreePanel, ProjectTreeRow,
    drag::{DragSession, DraggedEntryView, TreeDrag, drop_target_dir, resolve_internal_drop},
    editing::{EditOperation, EditState},
    transfer::TransferOrigin,
};

fn git_status_color(status: FileStatus, cx: &App) -> Option<gpui::Rgba> {
    let colors = color::current(cx);
    status.display_tone().map(|tone| match tone {
        FileStatusTone::Conflict => colors.status_conflict,
        FileStatusTone::Deleted => colors.version_control_deleted,
        FileStatusTone::Modified => colors.version_control_modified,
        FileStatusTone::Added => colors.version_control_added,
        FileStatusTone::Ignored => colors.text_placeholder,
    })
}

impl ProjectTreePanel {
    pub(super) fn drag_marked_snapshot(&mut self) -> Rc<[AbsolutePathBuf]> {
        let state = self.state.borrow();
        let generation = state.selection_generation();
        if self.drag_marked_generation != Some(generation) {
            self.drag_marked = state
                .rows()
                .iter()
                .filter(|row| state.is_in_selection_set(&row.path))
                .map(|row| row.path.clone())
                .collect::<Vec<_>>()
                .into();
            self.drag_marked_generation = Some(generation);
        }
        Rc::clone(&self.drag_marked)
    }

    pub(super) fn display_rows(&self, cx: &App) -> Rc<[ProjectTreeRow]> {
        let snapshot = self.state.borrow().row_snapshot();
        let Some(EditState {
            operation: EditOperation::Create { parent },
            ..
        }) = &self.edit_state
        else {
            return snapshot;
        };
        let Some((index, depth)) = snapshot
            .iter()
            .enumerate()
            .find(|(_, row)| !row.is_new && &row.path == parent)
            .map(|(index, row)| (index, row.depth + 1))
        else {
            return snapshot;
        };
        let mut rows = snapshot.to_vec();
        rows.insert(
            index + 1,
            ProjectTreeRow {
                path: parent.clone(),
                name: String::new(),
                depth,
                is_dir: self.entry_name_editor.read(cx).text(cx).ends_with('/'),
                expanded: false,
                is_new: true,
                is_ignored: false,
                git_status: None,
            },
        );
        rows.into()
    }
}

pub(super) fn render_empty_state(cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_color(color::current(cx).text_placeholder)
        .child("没有打开的项目")
}
pub(super) fn render_list(
    scroll_handle: &UniformListScrollHandle,
    scrollbar: &Scrollbar<UniformListScrollHandle>,
    len: usize,
    is_focused: bool,
    render_context: ProjectTreeRenderContext,
    window: &Window,
    cx: &App,
) -> gpui::UniformList {
    let handle = scroll_handle.clone();

    uniform_list("project-tree-list", len, move |range, window, cx| {
        let render_context = render_context.clone();
        let state = render_context.state.borrow();
        let rows = &render_context.rows;
        range
            .filter_map(|i| rows.get(i))
            .map(|row| {
                let sel = row.is_new || state.selected() == Some(&row.path);
                let marked = !row.is_new && render_context.active_path.as_ref() == Some(&row.path);
                let in_set = !row.is_new && state.is_in_selection_set(&row.path);
                render_row(
                    row,
                    RowVisualState {
                        selected: sel,
                        marked,
                        in_set,
                        focused: is_focused,
                    },
                    render_context.clone(),
                    window,
                    cx,
                )
                .into_any_element()
            })
            .collect()
    })
    // Infer：列表高度随内容自适应（不超过可用空间），行数不足时由空白区域占据剩余空间。
    // py 设在 uniform_list 自身上：静止时首末行保持光学留白，滚动时内容直抵顶/底边线再平滑裁剪。
    .w_full()
    .py(tree_vertical_inset(window, cx))
    .with_sizing_behavior(ListSizingBehavior::Infer)
    .track_scroll(&handle)
    .with_decoration(scrollbar.clone())
}

/// 渲染列表下方的空白区域：交互语义统一为「视为主根（首个根）目录」。
///
/// 点击清空选中、右键以主根为目标部署菜单、拖放以主根为落点。
/// 清空后选中可停留为空：键盘导航从空选中恢复（首/末行），新建与粘贴回退到主根。
///
/// 滚轮不做转发：内容超出视口时列表占满容器、本区域高度为零，滚轮永远命不中此处；
/// 内容不足时此区域可见但列表无可滚动偏移，转发无效果。
pub(super) fn render_blank_area(
    root: AbsolutePathBuf,
    roots: Rc<[AbsolutePathBuf]>,
    weak: WeakEntity<ProjectTreePanel>,
    focus: FocusHandle,
) -> gpui::Stateful<Div> {
    div()
        .id("project-tree-blank-area")
        .flex_1()
        // 左键清空选中（游标、多选集合与锚点）并聚焦面板。
        .on_mouse_down(MouseButton::Left, {
            let weak = weak.clone();
            let focus = focus.clone();
            move |_event, window, cx| {
                window.focus(&focus, cx);
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| tree.clear_selection(cx));
                }
                cx.stop_propagation();
            }
        })
        // 右键以根为目标部署菜单：与右键根行共用同一入口与选中收拢语义。
        .on_mouse_down(MouseButton::Right, {
            let weak = weak.clone();
            let focus = focus.clone();
            let root = root.clone();
            move |event, window, cx| {
                window.focus(&focus, cx);
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| {
                        tree.deploy_context_menu(&root, event.position, window, cx);
                    });
                }
                cx.stop_propagation();
            }
        })
        // 落点高亮（主题悬停色）：仅对存在可移动项时提示，与行落点一致。
        .drag_over::<TreeDrag>({
            let root = root.clone();
            let roots = Rc::clone(&roots);
            move |mut style: StyleRefinement, dragged: &TreeDrag, _, cx| {
                let droppable = resolve_internal_drop(dragged, &root, true, &roots).is_some();
                if droppable {
                    style.background = Some(Fill::from(color::current(cx).element_hover));
                }
                style
            }
        })
        .drag_over::<ExternalPaths>(
            move |mut style: StyleRefinement, dragged: &ExternalPaths, _, cx| {
                if !dragged.paths().is_empty() {
                    style.background = Some(Fill::from(color::current(cx).element_hover));
                }
                style
            },
        )
        // 拖拽悬停经过空白：空白视为已展开的根，清掉行上遗留的悬停展开计时。
        // 捕获阶段全派发：仅光标位于本区域内才处理，命中后阻断（与行级处理器同一模式）。
        .on_drag_move::<TreeDrag>({
            let weak = weak.clone();
            move |drag_event, _window, cx| {
                if !drag_event.bounds.contains(&drag_event.event.position) {
                    return;
                }
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, _| tree.reset_drag_hover());
                }
                cx.stop_propagation();
            }
        })
        // 内部拖放：目标为根目录，复用行落点管线（净化、冲突确认、非法项过滤）。
        .on_drop({
            let weak = weak.clone();
            let root = root.clone();
            move |dragged: &TreeDrag, _window, cx| {
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| {
                        tree.handle_row_drop(dragged, &root, true, cx)
                    });
                }
            }
        })
        // 外部文件拖放：导入到根目录。
        .on_drop({
            let weak = weak.clone();
            let root = root.clone();
            move |paths: &ExternalPaths, _window, cx| {
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| {
                        tree.stop_drag_scroll();
                        tree.reset_drag_hover();
                        tree.import_external_paths(
                            paths,
                            root.clone(),
                            TransferOrigin::ExternalDrop,
                            cx,
                        );
                    });
                }
                cx.stop_propagation();
            }
        })
}
/// 单行的交互视觉状态。
#[derive(Clone, Copy, Default)]
pub(super) struct RowVisualState {
    pub(super) selected: bool,
    pub(super) marked: bool,
    pub(super) in_set: bool,
    pub(super) focused: bool,
}

pub(super) fn render_row(
    row: &ProjectTreeRow,
    visual: RowVisualState,
    render_context: ProjectTreeRenderContext,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let path = row.path.clone();
    let is_dir = row.is_dir;
    let depth = row.depth;
    let name = row.name.clone();
    let expanded = row.expanded;
    let is_editing = render_context
        .edit_state
        .as_ref()
        .is_some_and(|edit_state| edit_state.matches_row(row));
    let has_error = is_editing
        && render_context
            .edit_state
            .as_ref()
            .is_some_and(|edit_state| edit_state.validation_error.is_some());
    let content = if is_editing {
        div()
            .key_context("ProjectTreeEdit")
            .flex_1()
            .overflow_hidden()
            .when(has_error, |element| {
                element
                    .border_1()
                    .border_color(color::current(cx).status_error)
            })
            .child(render_context.entry_name_editor.clone())
    } else {
        // 颜色优先级：编辑态（外层分支）> cut 淡显 > 忽略淡显 > git 状态色。
        // 剪切项与被忽略项整体淡显，git 状态色不再叠加。
        let is_cut = !row.is_new
            && render_context
                .clipboard_cut
                .iter()
                .any(|cut| row.path.starts_with(cut));
        let status_color = if is_cut || row.is_ignored {
            None
        } else {
            row.git_status
                .and_then(|status| git_status_color(status, cx))
        };
        tree_row_label(name)
            // 被忽略项整体淡显，优先级低于剪切；忽略色与 Git 状态色互斥。
            .when(row.is_ignored, |element| {
                element.text_color(color::current(cx).text_placeholder)
            })
            .when(is_cut, |element| {
                element.text_color(color::current(cx).text_muted)
            })
            .when_some(status_color, |element, status_color| {
                element.text_color(status_color)
            })
    };

    // 拖拽载荷 = 被拖行 + 渲染期冻结的多选标记快照。
    // gpui 的 on_drag 载荷在渲染期随元素构造冻结、发起时直接取用；
    // 快照与视觉同帧——任何修改选区的交互都会触发重绘，故载荷恒等于用户所见选区，发起与放下都信任它。
    // 编辑态、冲突浮层活跃或临时新建行时不允许发起拖拽。
    let drag_payload = if is_editing || render_context.drag_blocked || row.is_new {
        None
    } else {
        Some(TreeDrag {
            active_selection: path.clone(),
            marked_selections: render_context.drag_marked.clone(),
            preview_name: row.name.clone(),
        })
    };
    // 行唯一元素 id：新建占位行的 path 是父目录路径，与父目录行 id 冲突，追加后缀区分。
    let row_id = ElementId::Name(
        format!(
            "project-tree-row-{}{}",
            path.display(),
            if row.is_new { "-new" } else { "" }
        )
        .into(),
    );

    let colors = *color::current(cx);
    let is_selected = visual.selected || visual.in_set;
    TreeNodeRow::new(depth, &row.path, is_dir, row.expanded, content)
        .frame(window, cx)
        .selected(is_selected)
        .interactive(row_id, window, cx)
        // 当前打开的文件未被树选中时使用更淡的标记，以区分编辑器活动文件与树中的操作选区。
        .when(visual.marked && !is_selected, |el| {
            el.bg(colors.element_hover)
        })
        .when(visual.selected && visual.focused, |el| {
            el.child(selection_border(window, cx))
        })
        .when_some(drag_payload, |element, drag| {
            let weak = render_context.weak.clone();
            element.on_drag(drag, move |drag, _, _, cx| {
                // 拖拽正式开始：由会话持有载荷与临时导航状态。
                // 载荷即渲染期冻结的选区快照（见 drag_payload 处源码结论），与用户按下时所见选区一致；
                // 堆叠预览与数量徽标都以载荷 items 为准。
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, _| {
                        tree.drag_session = Some(DragSession::new(drag.clone()));
                    });
                }
                cx.new(|_| DraggedEntryView::new(drag.clone()))
            })
        })
        // 落点候选行高亮（主题悬停色）：仅对存在可移动项的落点提示，移入自身子树、落回原目录等非法落点不亮。
        .drag_over::<TreeDrag>({
            let path = path.clone();
            let roots = Rc::clone(&render_context.roots);
            move |mut style: StyleRefinement, dragged: &TreeDrag, _, cx| {
                let droppable = resolve_internal_drop(dragged, &path, is_dir, &roots).is_some();
                if droppable {
                    style.background = Some(Fill::from(color::current(cx).element_hover));
                }
                style
            }
        })
        .drag_over::<ExternalPaths>({
            let path = path.clone();
            move |mut style: StyleRefinement, dragged: &ExternalPaths, _, cx| {
                if !dragged.paths().is_empty() && drop_target_dir(&path, is_dir).is_some() {
                    style.background = Some(Fill::from(color::current(cx).element_hover));
                }
                style
            }
        })
        // 拖拽悬停自动展开：悬停有效的折叠目录约 500ms 后加入会话的临时展开投影。
        // on_drag_move 在捕获阶段对全部注册行派发且不做命中检测：仅光标真正位于本行范围内才处理，命中后阻断其余行的后续派发。
        .on_drag_move::<TreeDrag>({
            let weak = render_context.weak.clone();
            let path = path.clone();
            move |drag_event, _window, cx| {
                if !drag_event.bounds.contains(&drag_event.event.position) {
                    return;
                }
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| {
                        tree.handle_drag_hover(path.clone(), is_dir, expanded, cx);
                    });
                }
                // 行互不重叠：命中行处理后阻断，避免其余行的清理逻辑覆盖刚调度的计时。
                cx.stop_propagation();
            }
        })
        // 放下：解析目标目录并复用 M3 的 Move + 冲突确认管线（含守卫与非法项过滤）。
        .on_drop({
            let weak = render_context.weak.clone();
            let path = path.clone();
            move |dragged: &TreeDrag, _window, cx| {
                if let Some(tree) = weak.upgrade() {
                    tree.update(cx, |tree, cx| {
                        tree.handle_row_drop(dragged, &path, is_dir, cx)
                    });
                }
            }
        })
        .on_drop({
            let weak = render_context.weak.clone();
            let path = path.clone();
            move |paths: &ExternalPaths, _window, cx| {
                if let Some(target_dir) = drop_target_dir(&path, is_dir)
                    && let Some(tree) = weak.upgrade()
                {
                    tree.update(cx, |tree, cx| {
                        tree.stop_drag_scroll();
                        tree.reset_drag_hover();
                        tree.import_external_paths(
                            paths,
                            target_dir,
                            TransferOrigin::ExternalDrop,
                            cx,
                        );
                    });
                    cx.stop_propagation();
                }
            }
        })
        .when(!is_editing, |row| {
            // 预先克隆路径：下方两个 mouse_down 与 on_click 各自消费一份。
            let click_path = path.clone();
            // 右键部署上下文菜单：右键行不在选中集时收拢为单选，集合操作语义见 deploy_context_menu。
            row.on_mouse_down(MouseButton::Right, {
                let focus = render_context.focus.clone();
                let weak = render_context.weak.clone();
                let menu_path = path.clone();
                move |event, window, cx| {
                    window.focus(&focus, cx);
                    if let Some(tree) = weak.upgrade() {
                        tree.update(cx, |tree, cx| {
                            tree.deploy_context_menu(&menu_path, event.position, window, cx);
                        });
                    }
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Left, {
                // 焦点句柄与 weak 引用先取出，避免 move 整个 render_context。
                let focus = render_context.focus.clone();
                let weak = render_context.weak.clone();
                move |event, window, cx| {
                    window.focus(&focus, cx);
                    // 修饰键多选：shift 从锚点扩展区间、secondary 切换单项标记，都只改选中态不触发展开/打开。
                    if event.modifiers.shift {
                        if let Some(tree) = weak.upgrade() {
                            tree.update(cx, |tree, cx| {
                                // 修饰键点击只改选中态、不打开/展开：清掉上次残留的意图。
                                tree.pending_click_intent = None;
                                tree.state.borrow_mut().extend_to(&path);
                                cx.notify();
                            });
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if event.modifiers.secondary(cx) {
                        if let Some(tree) = weak.upgrade() {
                            tree.update(cx, |tree, cx| {
                                // 修饰键点击只改选中态、不打开/展开：清掉上次残留的意图。
                                tree.pending_click_intent = None;
                                tree.state.borrow_mut().toggle_selection(&path);
                                cx.notify();
                            });
                        }
                        cx.stop_propagation();
                        return;
                    }
                    // 收拢/保持判定依据按下时刻的实时集合（渲染期 in_set 只是行背景快照）：
                    // 行已不在多选集合内时收拢为单选；在集合内则保持（多选整体拖拽移动的前提）。
                    let in_set_now = weak.upgrade().is_some_and(|tree| {
                        tree.read(cx).state.borrow().is_in_selection_set(&path)
                    });
                    if let Some(tree) = weak.upgrade() {
                        tree.update(cx, |tree, cx| {
                            // 行已不在多选集合内时收拢为单选；在集合内保持选中集。
                            // 收拢清空集合后必须立即重绘：行背景与拖拽载荷都在渲染期求值，不通知时旧帧高亮残留，用户感知「选区还在」而拖拽已退化为单项。
                            if !in_set_now {
                                tree.state.borrow_mut().select(path.clone());
                                cx.notify();
                            }
                            // 打开/展开动作延迟到 click（mouse_up 未拖拽）派发时执行：
                            // 按下即执行会在拖动时误打开文件预览——打开文件经 reveal_active_path 的 select() 清空多选集合，选区拖拽随之中途退化为单项；
                            // 拖动目录行也会误展开/折叠。
                            // 拖拽消费了 click 时意图残留，下次按下清掉。
                            tree.pending_click_intent =
                                Some((path.clone(), row_click_action(is_dir, event.click_count)));
                        });
                    }
                    cx.stop_propagation();
                }
            })
            .on_click({
                let weak = render_context.weak.clone();
                let path = click_path;
                move |event: &gpui::ClickEvent, window, cx| {
                    // click 派发 = 按下与抬起在同一行且未拖拽（拖拽发起会取走按压记录，mouse_up 不再派发 click）；
                    // 右击走上下文菜单，不消费按下意图。
                    if event.is_right_click() {
                        return;
                    }
                    if let Some(tree) = weak.upgrade() {
                        tree.update(cx, |tree, cx| {
                            // 消费按下时记录的意图执行打开/展开；
                            // 拖拽路径上意图残留，由下次按下（各分支开头）清掉，不会造成延后误触发。
                            if let Some((intent_path, action)) = tree.pending_click_intent.take()
                                && intent_path == path
                            {
                                tree.state.borrow_mut().select(path.clone());
                                cx.notify();
                                match action {
                                    RowClickAction::Toggle | RowClickAction::Activate => tree
                                        .activate_entry(
                                            &path,
                                            OpenOptions {
                                                focus: true,
                                                transient: false,
                                            },
                                            window,
                                            cx,
                                        ),
                                    RowClickAction::Preview => tree.activate_entry(
                                        &path,
                                        OpenOptions {
                                            focus: false,
                                            transient: true,
                                        },
                                        window,
                                        cx,
                                    ),
                                }
                            }
                        });
                    }
                }
            })
        })
}

/// 行渲染上下文：渲染期冻结的面板状态快照，行闭包借引用读取。
#[derive(Clone)]
pub(super) struct ProjectTreeRenderContext {
    pub(super) state: Rc<RefCell<TreeState<AbsolutePathBuf, ProjectTreeRow>>>,
    pub(super) rows: Rc<[ProjectTreeRow]>,
    pub(super) roots: Rc<[AbsolutePathBuf]>,
    pub(super) focus: FocusHandle,
    /// 条目点击直接调用 Entity 方法，
    /// 不依赖 dispatch_action 的焦点链分发。
    pub(super) weak: WeakEntity<ProjectTreePanel>,
    pub(super) edit_state: Option<EditState>,
    pub(super) entry_name_editor: Entity<Editor>,
    /// 活动文件标记（渲染时快照，与选中行独立）。
    pub(super) active_path: Option<AbsolutePathBuf>,
    /// 剪切剪贴板路径快照：命中行淡显（Copy 无淡显）。
    pub(super) clipboard_cut: Rc<[AbsolutePathBuf]>,
    /// 拖拽载荷的多选标记快照（渲染期按可见行序展开一次，所有行共享）。
    pub(super) drag_marked: Rc<[AbsolutePathBuf]>,
    /// 禁止发起拖拽（编辑态或冲突浮层活跃时为真）。
    pub(super) drag_blocked: bool,
}

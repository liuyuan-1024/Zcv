//! BranchPicker —— git 分支选择器。
//!
//! 自含按钮 + 浮层，浮层内嵌 `Picker<BranchPickerDelegate>`。
//! 分支列表直接读取 GitStore 快照（打开即渲染，无加载态）；
//! 切换/创建分支通过回调转发到 git_store 后台执行，完成后 GitStore 自动重扫。
//!
//! 查询与现有分支名不完全相同时，列表尾部追加“创建分支”行：以当前 HEAD 为基创建并切换。

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, DismissEvent, Empty, Entity, Render, Subscription, Window, prelude::*,
};
use zcv_actions::SelectGitBranch;
use zcv_fuzzy::Matcher;
use zcv_git::Branch;
use zcv_i18n::{key, t};
use zcv_project::{GitStore, GitStoreEvent};
use zcv_ui::{
    Button, ButtonSize, ListItem, PICKER_WIDTH, Picker, PickerDelegate, PickerPopover,
    PopoverLayer, SvgIcon, active_check_icon,
};

// ═══ 回调 ════════════════════════════════════════════════════════

/// 分支操作请求：切换分支 / 以当前 HEAD 为基创建分支。
#[derive(Clone)]
pub(crate) enum GitBranchAction {
    Checkout(String),
    Create(String),
    Delete(String),
}

/// 分支操作回调 —— 参数为操作请求。
type OnBranchSelected = Rc<dyn Fn(GitBranchAction, &mut Window, &mut App)>;

// ═══ 数据源 ═══════════════════════════════════════════════════════

/// 分支选择器数据源。
struct BranchPickerDelegate {
    query: String,
    branches: Vec<Branch>,
    filtered: Vec<usize>,
    selected_index: usize,
    on_select: OnBranchSelected,
}

impl BranchPickerDelegate {
    fn new(branches: Vec<Branch>, on_select: OnBranchSelected) -> Self {
        let filtered: Vec<usize> = (0..branches.len()).collect();
        let selected_index = branches
            .iter()
            .position(|branch| branch.is_head)
            .unwrap_or(0);
        Self {
            query: String::new(),
            branches,
            filtered,
            selected_index,
            on_select,
        }
    }

    /// 替换分支列表并重过滤（toggle 打开时调用；空 query 自动回到当前分支）。
    fn reload(&mut self, branches: Vec<Branch>) {
        self.branches = branches;
        self.do_filter();
    }

    /// 查询不是已有分支的完整名称时，保留显式创建入口。
    fn create_row_visible(&self) -> bool {
        !self.query.trim().is_empty()
            && !self.branches.iter().any(|branch| branch.name == self.query)
    }

    fn do_filter(&mut self) {
        self.filtered = Matcher::rank_indices(&self.query, &self.branches, |matcher, branch| {
            matcher.score(&branch.name)
        });
        if !self.query.trim().is_empty() {
            // 无匹配时选中“创建分支”行；有匹配时钳制到已有分支行。
            self.selected_index = self
                .selected_index
                .min(self.filtered.len().saturating_sub(1));
        } else {
            self.selected_index = self.branches.iter().position(|b| b.is_head).unwrap_or(0);
        }
    }
}

impl PickerDelegate for BranchPickerDelegate {
    fn match_count(&self) -> usize {
        self.filtered.len() + usize::from(self.create_row_visible())
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected_index = ix;
    }

    fn update_matches(&mut self, query: String, _cx: &mut Context<Picker<Self>>) {
        self.query = query;
        self.do_filter();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if self.create_row_visible() && self.selected_index == self.filtered.len() {
            (self.on_select)(GitBranchAction::Create(self.query.clone()), window, cx);
        } else if let Some(&branch_ix) = self.filtered.get(self.selected_index) {
            let branch = &self.branches[branch_ix];
            (self.on_select)(GitBranchAction::Checkout(branch.name.clone()), window, cx);
        } else {
            return;
        }
        cx.emit(DismissEvent);
    }

    fn render_match(
        &self,
        index: usize,
        is_selected: bool,
        _window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        if index == self.filtered.len() {
            return ListItem::new(("create-branch", index))
                .toggle_state(is_selected)
                .start_slot(SvgIcon::new("icons/plus.svg"))
                .child(zcv_i18n::fmt::version_control::create_branch(
                    cx,
                    &self.query,
                ))
                .subtitle(t(cx, key::version_control::CREATE_BRANCH_SUBTITLE))
                .into_any_element();
        }
        let branch = &self.branches[self.filtered[index]];
        let row = ListItem::new(index)
            .toggle_state(is_selected)
            .start_slot(
                SvgIcon::new("icons/git_branch.svg")
                    .id(("branch", index))
                    .label(t(cx, key::version_control::BRANCH)),
            )
            .child(branch.name.clone());
        // 当前分支在右侧槽位显示对勾，其余分支显示删除按钮，与仓库/最近项目选择器保持一致。
        let row = if branch.is_head {
            row.end_slot(active_check_icon(
                ("head", index),
                t(cx, key::version_control::CURRENT_BRANCH),
                cx,
            ))
        } else {
            let branch_name = branch.name.clone();
            let on_delete = self.on_select.clone();
            row.end_slot(
                Button::icon(
                    ("delete-branch", index),
                    "icons/trash.svg",
                    ButtonSize::Compact,
                )
                .label(t(cx, key::version_control::DELETE_BRANCH))
                .on_click(move |_, window, cx| {
                    on_delete(GitBranchAction::Delete(branch_name.clone()), window, cx);
                }),
            )
        };
        row.into_any_element()
    }

    fn placeholder_text(&self, cx: &App) -> gpui::SharedString {
        t(cx, key::picker::SEARCH_OR_CREATE_BRANCH).into()
    }
}

// ═══ Entity ═════════════════════════════════════════════════════

/// 分支选择器 —— 自含按钮 + 浮层。
///
/// 按钮显示当前分支名；空仓库没有分支或 HEAD，由宿主不渲染该按钮。
/// detached HEAD 显示 8 位短 SHA。
pub(crate) struct BranchPicker {
    popover: PickerPopover<BranchPickerDelegate>,
    git_store: Entity<GitStore>,
    _git_subscription: Subscription,
}

/// 按钮显示名：分支名 → 8 位短 SHA（detached HEAD）。
fn branch_display_name(current_branch: Option<&str>, head_commit: Option<&str>) -> Option<String> {
    current_branch
        .map(str::to_owned)
        .or_else(|| head_commit.map(|oid| oid.chars().take(8).collect()))
}

impl BranchPicker {
    pub(crate) fn new(
        git_store: Entity<GitStore>,
        on_select: OnBranchSelected,
        picker_layer: PopoverLayer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = BranchPickerDelegate::new(Vec::new(), on_select);

        let picker = cx.new(|cx| Picker::new(delegate, PICKER_WIDTH, window, cx));
        let popover = PickerPopover::new(picker, picker_layer, window, cx);

        let git_subscription =
            cx.subscribe(&git_store, |picker, store, _event: &GitStoreEvent, cx| {
                if picker.popover.is_open() {
                    let branches = store
                        .read(cx)
                        .active_branch_list()
                        .map(<[Branch]>::to_vec)
                        .unwrap_or_default();
                    picker.popover.picker().update(cx, |picker, cx| {
                        picker.delegate_mut().reload(branches);
                        picker.matches_updated(cx);
                    });
                }
                cx.notify();
            });

        Self {
            popover,
            git_store,
            _git_subscription: git_subscription,
        }
    }

    /// 按钮显示名：分支名 → 8 位短 SHA（detached HEAD）。
    fn display_name(&self, cx: &App) -> Option<String> {
        let store = self.git_store.read(cx);
        branch_display_name(store.current_branch(), store.current_head_commit())
    }

    /// 外部切换（快捷键/点击等）。
    pub(crate) fn toggle(&mut self, window: &mut Window, cx: &mut App) {
        if !self.popover.is_open() {
            // 打开时用 GitStore 最新快照重建列表，清空搜索框。
            let branches = self
                .git_store
                .read(cx)
                .active_branch_list()
                .map(<[Branch]>::to_vec)
                .unwrap_or_default();
            self.popover.picker().update(cx, |picker, cx| {
                picker.delegate_mut().reload(branches);
                picker.set_query("", cx);
            });
        }
        self.popover.toggle(window, cx);
    }
}

impl Render for BranchPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(display_name) = self.display_name(cx) else {
            return Empty.into_any_element();
        };

        // 空仓库没有当前分支或 HEAD，直接不渲染选择器。
        let button = Button::icon_text(
            "version-control.branch",
            "icons/git_branch.svg",
            display_name,
            ButtonSize::Compact,
        )
        .label(t(cx, key::version_control::BRANCH))
        .selected(self.popover.is_open())
        .wrap_text()
        .on_action_click(
            SelectGitBranch,
            cx.listener(|picker, _, window, cx| picker.toggle(window, cx)),
        );

        self.popover
            .render_focused_trigger(button, window, cx)
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "tests/branch_picker_tests.rs"]
mod tests;

//! 搜索能力域：具体查找视图与产品级装配。
//!
//! `zcv-workspace` 只提供 `SearchableItem` 与 Item 工具区接口；
//! 本 crate 持有搜索状态、交互与项目内查找视图，避免工作区框架依赖具体功能。

mod document_find;
mod find_bar;
mod find_bar_binding;
mod find_toolbar;
mod project_find;
mod replace_input;
mod search_input;

#[cfg(test)]
mod tests;

pub use find_bar::{FindBar, FindBarConfig, FindBarPresentation};
use find_bar_binding::FindBarBinding;
pub use find_toolbar::{FindToolbar, FindToolbarHost};
pub use search_input::{MatchOption, MatchOptions};

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{App, AppContext, Context, Entity, EntityId, Window};
use zcv_actions::{Cancel, DeployDocumentFind, DeployDocumentReplace, DeployProjectFind};
use zcv_workspace::{Workspace, WorkspaceEvent};

use document_find::DocumentFindButton;
use project_find::{
    ProjectFindButton, ProjectFindSerializedItemProvider, ProjectFindView,
    deploy as deploy_project_find_view,
};

/// 部署项目内查找时从活动 Item 取查询建议；
/// 必须在打开查找视图前调用（deploy 会切换活动 Item）。
fn query_suggestion(workspace: &Workspace, cx: &App) -> Option<String> {
    workspace
        .active_pane()
        .read(cx)
        .active_item()
        .and_then(|item| item.as_searchable(cx))
        .and_then(|item| item.query_suggestion(cx))
}

pub(crate) fn deploy_project_find(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let seed = query_suggestion(workspace, cx);
    deploy_project_find_view(workspace, seed, window, cx);
}

/// 注册搜索能力域的进程级 provider；在 `main` 初始化阶段调用一次。
pub fn init(cx: &mut App) {
    zcv_workspace::register_serialized_item_provider(ProjectFindSerializedItemProvider, cx);
}

/// 把 Pane 文档内查找栏、项目内查找工具项及其 action 路由注入 Workspace。
pub fn install(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let language_registry = workspace.project().read(cx).language_registry();
    let document_finders: Rc<RefCell<HashMap<EntityId, Entity<DocumentFindButton>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let document_finders_for_init = document_finders.clone();
    workspace.on_pane_added(
        move |pane, window, cx| {
            let registry = language_registry.clone();
            let document_find_button = cx.new(|cx| DocumentFindButton::new(registry, cx));
            let document_find_row =
                document_find_button.update(cx, |button, cx| button.find_row(cx));
            let project_find_controls = cx.new(FindToolbar::<ProjectFindView>::new);
            pane.update(cx, |pane, cx| {
                pane.toolbar().update(cx, |pane_toolbar, cx| {
                    pane_toolbar.add_item(document_find_button.clone(), window, cx);
                    pane_toolbar.add_item(document_find_row, window, cx);
                    pane_toolbar.add_item(project_find_controls, window, cx);
                });
            });
            document_finders_for_init
                .borrow_mut()
                .insert(pane.entity_id(), document_find_button);
        },
        window,
        cx,
    );
    let document_finders_for_cleanup = document_finders.clone();
    let workspace_entity = cx.entity();
    let cleanup = cx.subscribe(&workspace_entity, move |_, _, event, _| {
        if let WorkspaceEvent::PaneRemoved(pane_id) = event {
            document_finders_for_cleanup.borrow_mut().remove(pane_id);
        }
    });
    workspace.add_subscription(cleanup);

    let workspace_handle = cx.weak_entity();
    let status_bar = workspace.status_bar().clone();
    status_bar.update(cx, |status_bar, cx| {
        status_bar.add_left_item(cx.new(|_| ProjectFindButton::new(workspace_handle)), cx);
    });

    // Item 自持的查找栏在自身焦点链上接收查找快捷键；根节点把动作路由到当前活跃 Pane。
    let document_finders_for_find = document_finders.clone();
    workspace.register_action(move |workspace, _: &DeployDocumentFind, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = document_finders_for_find.borrow().get(&pane_id).cloned() {
            button.update(cx, |button, cx| {
                button.deploy(None, window, cx);
            });
        }
    });

    let document_finders_for_replace = document_finders.clone();
    workspace.register_action(move |workspace, _: &DeployDocumentReplace, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = document_finders_for_replace.borrow().get(&pane_id).cloned() {
            button.update(cx, |button, cx| {
                button.deploy_replace(window, cx);
            });
        }
    });

    let document_finders_for_cancel = document_finders;
    workspace.register_action(move |workspace, _: &Cancel, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = document_finders_for_cancel.borrow().get(&pane_id).cloned() {
            button.update(cx, |button, cx| {
                button.dismiss_if_visible(window, cx);
            });
        }
    });

    workspace.register_action(move |workspace, _: &DeployProjectFind, window, cx| {
        deploy_project_find(workspace, window, cx);
    });
}

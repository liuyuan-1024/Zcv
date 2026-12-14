//! 搜索能力域：具体搜索视图与产品级装配。
//!
//! `zcv-workspace` 只提供 `SearchableItem` 与 Item 工具区接口；
//! 本 crate 持有搜索状态、交互与项目搜索视图，避免工作区框架依赖具体功能。

mod document_search;
mod project_search;
mod search_bar;
mod search_bar_binding;

#[cfg(test)]
mod tests;

pub use search_bar::{SearchBar, SearchBarConfig, SearchBarPresentation};
pub use search_bar_binding::SearchBarBinding;

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{App, AppContext, Context, Entity, EntityId, Window};
use zcv_actions::{Cancel, DeployFind, DeployProjectSearch, DeployReplace};
use zcv_workspace::{Workspace, WorkspaceEvent};

use document_search::DocumentSearchButton;
use project_search::{
    ProjectSearchButton, ProjectSearchSerializedItemProvider, ProjectSearchToolbar,
    deploy as deploy_project_search_view,
};

/// 部署项目搜索时从活动 Item 取查询建议；
/// 必须在打开搜索视图前调用（deploy 会切换活动 Item）。
fn query_suggestion(workspace: &Workspace, cx: &App) -> Option<String> {
    workspace
        .active_pane()
        .read(cx)
        .active_item()
        .and_then(|item| item.as_searchable(cx))
        .and_then(|item| item.query_suggestion(cx))
}

pub(crate) fn deploy_project_search(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let seed = query_suggestion(workspace, cx);
    deploy_project_search_view(workspace, seed, window, cx);
}

/// 注册搜索能力域的进程级 provider；在 `main` 初始化阶段调用一次。
pub fn init(cx: &mut App) {
    zcv_workspace::register_serialized_item_provider(ProjectSearchSerializedItemProvider, cx);
}

/// 把 Pane 文档搜索栏、项目搜索工具项及其 action 路由注入 Workspace。
pub fn install(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let language_registry = workspace.project().read(cx).language_registry();
    let searches: Rc<RefCell<HashMap<EntityId, Entity<DocumentSearchButton>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let searches_for_init = searches.clone();
    workspace.on_pane_added(
        move |pane, window, cx| {
            let registry = language_registry.clone();
            let document_search_button = cx.new(|cx| DocumentSearchButton::new(registry, cx));
            let document_search_row =
                document_search_button.update(cx, |toolbar, cx| toolbar.search_row(cx));
            let project_search_toolbar = cx.new(ProjectSearchToolbar::new);
            pane.update(cx, |pane, cx| {
                pane.toolbar().update(cx, |toolbar, cx| {
                    toolbar.add_item(document_search_button.clone(), window, cx);
                    toolbar.add_item(document_search_row, window, cx);
                    toolbar.add_item(project_search_toolbar, window, cx);
                });
            });
            searches_for_init
                .borrow_mut()
                .insert(pane.entity_id(), document_search_button);
        },
        window,
        cx,
    );
    let searches_for_cleanup = searches.clone();
    let workspace_entity = cx.entity();
    let cleanup = cx.subscribe(&workspace_entity, move |_, _, event, _| {
        if let WorkspaceEvent::PaneRemoved(pane_id) = event {
            searches_for_cleanup.borrow_mut().remove(pane_id);
        }
    });
    workspace.add_subscription(cleanup);

    let workspace_handle = cx.weak_entity();
    let status_bar = workspace.status_bar().clone();
    status_bar.update(cx, |status_bar, cx| {
        status_bar.add_left_item(cx.new(|_| ProjectSearchButton::new(workspace_handle)), cx);
    });

    // Item 自持的搜索栏在自身焦点链上接收搜索快捷键；根节点把动作路由到当前活跃 Pane。
    let searches_for_find = searches.clone();
    workspace.register_action(move |workspace, _: &DeployFind, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = searches_for_find.borrow().get(&pane_id).cloned() {
            button.update(cx, |toolbar, cx| {
                toolbar.deploy(None, window, cx);
            });
        }
    });

    let searches_for_replace = searches.clone();
    workspace.register_action(move |workspace, _: &DeployReplace, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = searches_for_replace.borrow().get(&pane_id).cloned() {
            button.update(cx, |toolbar, cx| {
                toolbar.deploy_replace(window, cx);
            });
        }
    });

    let searches_for_cancel = searches;
    workspace.register_action(move |workspace, _: &Cancel, window, cx| {
        let pane_id = workspace.active_pane().entity_id();
        if let Some(button) = searches_for_cancel.borrow().get(&pane_id).cloned() {
            button.update(cx, |toolbar, cx| {
                toolbar.dismiss_if_visible(window, cx);
            });
        }
    });

    workspace.register_action(move |workspace, _: &DeployProjectSearch, window, cx| {
        deploy_project_search(workspace, window, cx);
    });
}

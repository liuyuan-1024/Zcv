//! 应用界面装配：按产品顺序组合顶栏、面板、工具栏、状态栏和应用订阅。

use std::{sync::Arc, time::Duration};

use gpui::{ClipboardItem, Context, Window, prelude::*};
use zcv_actions::{
    About, FocusCommands, FocusLineColumn, FocusQuickAccess, ToggleHarnessMode,
    ToggleRecentProjects,
};
use zcv_activity::ActivitySource;
use zcv_language::LanguageRegistry;
use zcv_outline::OutlinePanel;
use zcv_project::GitStore;
use zcv_settings::GlobalSettingsErrorReporter;
use zcv_ui::{ToastAction, ToastKind};
use zcv_workspace::{
    ActivityIndicator, Breadcrumbs, DockPosition, PanelButtons, PreviewControls, TopBar, Workspace,
};

use super::{FileWatcherFactory, opening::project_opener};
use crate::{auto_update::UpdateButton, harness::HarnessButton};

pub(super) fn assemble_workspace(
    workspace: &mut Workspace,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    // ═══ 顶栏注入 ═══════════════════════════════════════════════════

    let workspace_handle = cx.weak_entity();
    let open_project = project_opener(languages, watcher_factory);
    workspace.set_project_opener(open_project.clone());
    let top_bar = cx.new(|cx| {
        TopBar::new(
            open_project,
            workspace_handle.clone(),
            workspace.project().clone(),
            workspace.active_pane().clone(),
            window,
            cx,
        )
    });
    let update_button = cx.new(|cx| UpdateButton::new(workspace_handle, cx));
    top_bar.update(cx, |bar, cx| {
        bar.set_update_control(update_button.into(), cx);
    });
    workspace.set_top_bar(top_bar.clone().into(), cx);
    // TopBar 组件不在主焦点链上：把搜索框与选择器的命令 handler 注册到 Workspace 根节点。
    let quick_access_bar = top_bar.clone();
    workspace.register_action(move |_workspace, _: &FocusQuickAccess, window, cx| {
        quick_access_bar.update(cx, |bar, cx| bar.focus_quick_access(window, cx));
    });
    let commands_bar = top_bar.clone();
    workspace.register_action(move |_workspace, _: &FocusCommands, window, cx| {
        commands_bar.update(cx, |bar, cx| bar.focus_commands(window, cx));
    });
    let line_column_bar = top_bar.clone();
    workspace.register_action(move |_workspace, _: &FocusLineColumn, window, cx| {
        line_column_bar.update(cx, |bar, cx| bar.focus_line_column(window, cx));
    });
    let recent_projects = top_bar.read(cx).recent_projects.clone();
    workspace.register_action(move |_workspace, _: &ToggleRecentProjects, window, cx| {
        recent_projects.update(cx, |recent_projects, cx| recent_projects.toggle(window, cx));
    });

    // 面板的创建顺序同时决定 Dock 中的排列顺序。
    zcv_project_tree::install(workspace, DockPosition::Left, window, cx);
    workspace.register_action(|workspace, _: &About, _window, cx| {
        let version = env!("CARGO_PKG_VERSION");
        workspace.show_toast(
            ToastKind::Info,
            format!("Zcv v{version}"),
            vec![ToastAction::new(
                zcv_i18n::t(cx, zcv_i18n::key::common::COPY_VERSION),
                move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(version.to_owned()));
                },
            )],
            Some(Duration::from_secs(6)),
            cx,
        );
    });
    crate::auto_update::install_workspace(workspace);

    let workspace_entity = cx.entity();
    let initial_pane = workspace.active_pane().clone();
    let language_registry = workspace.project().read(cx).language_registry();
    let outline =
        cx.new(|cx| OutlinePanel::new(workspace_entity, initial_pane, language_registry, cx));
    workspace.register_panel(outline, DockPosition::Left, window, cx);

    let status_bar = workspace.status_bar().clone();
    let left_dock = workspace.dock(DockPosition::Left).clone();
    let bottom_dock = workspace.dock(DockPosition::Bottom).clone();
    let workspace_entity = cx.weak_entity();
    zcv_editor::install_status_items(workspace, cx);
    status_bar.update(cx, |bar, cx| {
        bar.add_left_item(
            cx.new(|cx| PanelButtons::new(left_dock.clone(), workspace_entity.clone(), cx)),
            cx,
        );
        bar.add_right_item(
            cx.new(|cx| PanelButtons::new(bottom_dock.clone(), workspace_entity.clone(), cx)),
            cx,
        );
        let harness_button = cx.new(|_| HarnessButton::new());
        bar.add_right_item(harness_button.clone(), cx);
        workspace.register_action(move |_workspace, _: &ToggleHarnessMode, _window, cx| {
            harness_button.update(cx, |button, cx| button.toggle(cx));
        });
    });

    let project_for_breadcrumbs = workspace.project().clone();
    workspace.on_pane_added(
        move |pane, window, cx| {
            let pane_toolbar = pane.read(cx).toolbar().clone();
            let breadcrumbs = cx.new(|cx| Breadcrumbs::new(project_for_breadcrumbs.clone(), cx));
            pane_toolbar.update(cx, |pane_toolbar, cx| {
                pane_toolbar.add_item(breadcrumbs, window, cx);
            });
        },
        window,
        cx,
    );
    // 右侧工具栏按“动态标注导航 → 预览 → 查找”排列，让常驻图标按钮聚拢并锚定在最右侧。
    zcv_editor::install_toolbar_items(workspace, window, cx);
    workspace.on_pane_added(
        move |pane, window, cx| {
            let pane_toolbar = pane.read(cx).toolbar().clone();
            let preview_controls = cx.new(|_| PreviewControls::new(workspace_entity.clone()));
            pane_toolbar.update(cx, |pane_toolbar, cx| {
                pane_toolbar.add_item(preview_controls, window, cx);
            });
        },
        window,
        cx,
    );
    zcv_find::install(workspace, window, cx);
    let project = workspace.project().clone();
    let version_control = zcv_version_control::install(workspace, window, cx);
    workspace.register_panel(version_control.clone(), DockPosition::Left, window, cx);
    zcv_terminal::install(
        workspace,
        move |window, cx| {
            version_control.update(cx, |panel, cx| panel.commit_section_height(window, cx))
        },
        window,
        cx,
    );

    // ═══ 状态栏注册 ═══════════════════════════════════════════════

    let git_store = project.read(cx).git_store();
    let mut sources: Vec<Box<dyn ActivitySource>> =
        vec![Box::new(GitStore::activity_source(git_store))];
    sources.extend(zcv_preview::latex_activity_source(
        cx.entity().entity_id(),
        cx,
    ));
    status_bar.update(cx, |bar, cx| {
        bar.add_left_item(cx.new(|cx| ActivityIndicator::new(sources, cx)), cx);
    });

    let error_reporter = cx.global::<GlobalSettingsErrorReporter>().0.clone();
    let error_subscription = cx.subscribe(&error_reporter, |workspace, _, event, cx| {
        workspace.show_toast(
            ToastKind::Error,
            event.0.clone(),
            vec![],
            Some(Duration::from_secs(8)),
            cx,
        );
    });
    if let Some(error) = error_reporter.update(cx, |reporter, _| reporter.take_pending()) {
        workspace.show_toast(
            ToastKind::Error,
            error,
            vec![],
            Some(Duration::from_secs(8)),
            cx,
        );
    }

    workspace.add_subscription(error_subscription);
}

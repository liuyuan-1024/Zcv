//! 工作区：Item 协议、Pane/Dock/StatusBar 与 Workspace 装配。
//! 此文件是 `zcv-workspace` crate 的公共入口。
//!
//! 负责 标签页 Item 的集成能力、文件打开/预览的注册机制，以及编辑区布局（Pane/Dock）与状态栏。
//! 具体 Editor 和预览格式通过 ItemProvider/PreviewProvider 注册接入。

use gpui::{App, Window};
use zcv_theme::typography::Typography;

mod activity_indicator;
mod breadcrumbs;
mod default_page;
mod dock;
mod file_actions;
mod git_status;
mod item;
mod item_provider;
mod layout_state;
mod pane;
mod pane_group;
mod pane_toolbar;
mod panel;
mod panel_buttons;
mod persistence;
mod preview;
mod preview_controls;
mod provider_registry;
mod quick_access;
mod recent_projects;
mod searchable;
mod status_bar;
mod top_bar;
mod window_bounds;
mod window_zoom;
mod workspace_state;

#[cfg(test)]
pub use workspace_state::test_support;

pub use activity_indicator::ActivityIndicator;
pub use breadcrumbs::Breadcrumbs;
pub use default_page::DefaultPage;
pub use dock::{Dock, DockPosition};
pub use file_actions::{
    ResolvedFilePath, append_path_menu_entries, append_selection_path_menu_entries,
    copy_path_to_clipboard, copy_text_to_clipboard, open_in_file_manager,
    reveal_existing_in_file_manager,
};
pub use git_status::git_status_color;
pub use item::{BreadcrumbSymbol, Item, ItemEvent, ItemHandle};
pub use item_provider::{
    ItemProvider, LoadedFile, SerializedItemProvider, register_item_provider,
    register_serialized_item_provider,
};
pub use layout_state::SerializedPaneItem;
pub use pane::{Pane, PaneEvent, PaneSplitState};
pub use pane_group::{PaneAxis, PaneGroup, PaneGroupNode, PaneSurface, SplitDirection};
pub use pane_toolbar::{
    PaneToolbar, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
};
pub use panel::{Panel, PanelEvent, PanelHandle, PanelMaximization};
pub use panel_buttons::PanelButtons;
pub use persistence::WorkspaceStorage;
pub use preview::{
    ExternalPreviewProvider, OpenPathCallback, PreviewDocument, PreviewItem, PreviewItemHandle,
    PreviewProvider, register, register_external_preview, subscribe_to_preview_source,
};
pub use preview_controls::PreviewControls;
pub use recent_projects::{
    RecentProjects, add_to_recent, most_recent_valid_project, remove_from_recent,
};
pub use searchable::{
    Direction, SearchEvent, SearchableItem, SearchableItemHandle, WeakSearchableItemHandle,
};
pub use status_bar::StatusItemView;
pub use top_bar::{AppMenuItem, AppSubmenuItem, ApplicationMenuSpec, TopBar, set_application_menu};
pub use window_bounds::load_window_bounds;
pub use window_zoom::{WindowZoom, ZoomChange, ZoomTarget};
pub use workspace_state::{
    OpenOptions, ProjectOpener, Workspace, WorkspaceEvent, lifecycle::CloseIntent,
};

/// 读取窗口根工作区的排版快照。
///
/// 工作区内的视图通过窗口根实体取得会话级状态；
/// 独立挂载的组件（例如单元测试中的Editor）没有工作区时使用 zcv-theme 的基础快照。
pub fn typography_for_window(window: &Window, cx: &App) -> Typography {
    window
        .root::<Workspace>()
        .flatten()
        .map(|workspace| workspace.read(cx).typography())
        .unwrap_or_else(|| zcv_theme::typography::current(cx))
}

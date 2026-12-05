//! 版本控制 UI crate —— 变更树面板、项目差异视图与提交历史图。

mod branch_picker;
mod git_graph;
mod graph;
mod project_diff;
mod repository_picker;
mod version_control;
mod workspace_integration;

#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;

use gpui::App;
use zcv_workspace::register_serialized_item_provider;

use git_graph::GitGraphSerializedItemProvider;
use project_diff::ProjectDiffSerializedItemProvider;
pub use version_control::VersionControlPanel;
pub use workspace_integration::install;

/// 注册版本控制能力域的进程级 provider；在 `main` 初始化阶段调用一次。
pub fn init(cx: &mut App) {
    register_serialized_item_provider(ProjectDiffSerializedItemProvider, cx);
    register_serialized_item_provider(GitGraphSerializedItemProvider, cx);
}

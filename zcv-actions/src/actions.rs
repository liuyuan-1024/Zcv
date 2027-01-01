//! 全局 action 集中声明。
//! 此文件是 `zcv-actions` crate 的公共入口。
//!
//! 全部跨模块共享或需在 keymap 中绑定的 action 在此集中声明、零实现依赖；
//! 各命名空间与 keymap JSON 保持一致，action 定义位置迁移不产生 keymap 改动。

use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;
use zcv_i18n::{TextKey, key::commands as cmd_key};

/// 可在统一入口执行的命令及其本地化词条键。
pub struct CommandMetadata {
    pub action_name: &'static str,
    pub title_key: TextKey,
    pub description_key: TextKey,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! described_actions {
    ($namespace:ident, $catalog:ident, [$($action:ident $(=> ($title_key:expr, $desc_key:expr))?),* $(,)?]) => {
        actions!($namespace, [$($action),*]);
        const $catalog: &[CommandMetadata] = &[
            $(
                $(CommandMetadata {
                    action_name: concat!(stringify!($namespace), "::", stringify!($action)),
                    title_key: $title_key,
                    description_key: $desc_key,
                    action: || Box::new($action),
                },)?
            )*
        ];
    };
}

macro_rules! actions_module {
    ($(#[$meta:meta])* $name:ident, [$($(#[$am:meta])* $action:ident),* $(,)?]) => {
        $(#[$meta])*
        pub mod $name {
            gpui::actions!($name, [$($(#[$am])* $action),*]);
        }
    };
}

// ═══════════════════════════════════════════════════════════════════════
// 一、核心工作区、编辑器与审查命令
// ═══════════════════════════════════════════════════════════════════════

/// 执行 Panel 的键盘三态命令，`panel` 是 Panel 的稳定 ID。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema, Action)]
#[action(namespace = dock)]
#[serde(deny_unknown_fields)]
pub struct FocusOrHidePanel {
    pub panel: String,
}

impl FocusOrHidePanel {
    pub fn new(panel: impl Into<String>) -> Self {
        Self {
            panel: panel.into(),
        }
    }
}

described_actions!(
    editor,
    EDITOR_COMMANDS,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveToPreviousWord,
        MoveToNextWord,
        MoveToBeginningOfLine,
        MoveToEndOfLine,
        MoveToBeginning,
        MoveToEnd,
        MovePageUp,
        MovePageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectToPreviousWord,
        SelectToNextWord,
        SelectToBeginningOfLine,
        SelectToEndOfLine,
        SelectToBeginning,
        SelectToEnd,
        SelectPageUp,
        SelectPageDown,
        SelectAll,
        Backspace,
        Delete,
        DeleteToPreviousWordStart,
        DeleteToNextWordEnd,
        DeleteToBeginningOfLine,
        DeleteToEndOfLine,
        Newline,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        Indent,
        Outdent,
        AddAnnotation => (cmd_key::ADD_ANNOTATION_TITLE, cmd_key::ADD_ANNOTATION_DESC),
        SubmitAnnotation,
        ToggleAnnotationAtCursor => (cmd_key::TOGGLE_ANNOTATION_AT_CURSOR_TITLE, cmd_key::TOGGLE_ANNOTATION_AT_CURSOR_DESC),
        ToggleAllAnnotations => (cmd_key::TOGGLE_ALL_ANNOTATIONS_TITLE, cmd_key::TOGGLE_ALL_ANNOTATIONS_DESC),
        NextAnnotation => (cmd_key::NEXT_ANNOTATION_TITLE, cmd_key::NEXT_ANNOTATION_DESC),
        PrevAnnotation => (cmd_key::PREV_ANNOTATION_TITLE, cmd_key::PREV_ANNOTATION_DESC),
        ToggleComments => (cmd_key::TOGGLE_COMMENTS_TITLE, cmd_key::TOGGLE_COMMENTS_DESC),
        UnfoldAll => (cmd_key::UNFOLD_ALL_TITLE, cmd_key::UNFOLD_ALL_DESC),
        OpenExcerpts,
    ]
);

described_actions!(
    workspace,
    WORKSPACE_COMMANDS,
    [
        Save => (cmd_key::SAVE_TITLE, cmd_key::SAVE_DESC),
        CopyPath => (cmd_key::COPY_PATH_TITLE, cmd_key::COPY_PATH_DESC),
        CopyRelativePath => (cmd_key::COPY_RELATIVE_PATH_TITLE, cmd_key::COPY_RELATIVE_PATH_DESC),
        OpenSettings => (cmd_key::OPEN_SETTINGS_TITLE, cmd_key::OPEN_SETTINGS_DESC),
        OpenLogsDirectory,
        OpenSettingsFile,
        OpenLocalFile => (cmd_key::OPEN_LOCAL_FILE_TITLE, cmd_key::OPEN_LOCAL_FILE_DESC),
        OpenLocalDirectory => (cmd_key::OPEN_LOCAL_DIRECTORY_TITLE, cmd_key::OPEN_LOCAL_DIRECTORY_DESC),
        AddDirectoryToProject => (cmd_key::ADD_DIRECTORY_TO_PROJECT_TITLE, cmd_key::ADD_DIRECTORY_TO_PROJECT_DESC),
        FocusQuickAccess,
        FocusCommands,
        Cancel,
        FocusLineColumn,
        IncreaseContentZoom => (cmd_key::INCREASE_CONTENT_ZOOM_TITLE, cmd_key::INCREASE_CONTENT_ZOOM_DESC),
        DecreaseContentZoom => (cmd_key::DECREASE_CONTENT_ZOOM_TITLE, cmd_key::DECREASE_CONTENT_ZOOM_DESC),
        ResetContentZoom => (cmd_key::RESET_CONTENT_ZOOM_TITLE, cmd_key::RESET_CONTENT_ZOOM_DESC),
        IncreaseUiZoom => (cmd_key::INCREASE_UI_ZOOM_TITLE, cmd_key::INCREASE_UI_ZOOM_DESC),
        DecreaseUiZoom => (cmd_key::DECREASE_UI_ZOOM_TITLE, cmd_key::DECREASE_UI_ZOOM_DESC),
        ResetUiZoom => (cmd_key::RESET_UI_ZOOM_TITLE, cmd_key::RESET_UI_ZOOM_DESC),
    ]
);

actions!(app, [About, CheckForUpdates, Quit]);

described_actions!(
    terminal,
    TERMINAL_COMMANDS,
    [
        NewTerminal => (cmd_key::NEW_TERMINAL_TITLE, cmd_key::NEW_TERMINAL_DESC),
        Clear,
        Interrupt,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize
    ]
);

actions!(dock, [ToggleLeftDock, ToggleBottomDock]);

described_actions!(
    pane,
    PANE_COMMANDS,
    [
        CloseTab => (cmd_key::CLOSE_TAB_TITLE, cmd_key::CLOSE_TAB_DESC),
        ReopenClosedTab => (cmd_key::REOPEN_CLOSED_TAB_TITLE, cmd_key::REOPEN_CLOSED_TAB_DESC),
        NextTab => (cmd_key::NEXT_TAB_TITLE, cmd_key::NEXT_TAB_DESC),
        PrevTab => (cmd_key::PREV_TAB_TITLE, cmd_key::PREV_TAB_DESC),
        SplitRight => (cmd_key::SPLIT_RIGHT_TITLE, cmd_key::SPLIT_RIGHT_DESC),
        SplitDown => (cmd_key::SPLIT_DOWN_TITLE, cmd_key::SPLIT_DOWN_DESC),
        TogglePreview => (cmd_key::TOGGLE_PREVIEW_TITLE, cmd_key::TOGGLE_PREVIEW_DESC)
    ]
);

// ── 文档与项目查找（共享查找栏的全部键盘动作；handler 由 FindBar 统一持有）──

described_actions!(
    find,
    FIND_COMMANDS,
    [
        DeployDocumentFind => (cmd_key::DEPLOY_DOCUMENT_FIND_TITLE, cmd_key::DEPLOY_DOCUMENT_FIND_DESC),
        DeployDocumentReplace => (cmd_key::DEPLOY_DOCUMENT_REPLACE_TITLE, cmd_key::DEPLOY_DOCUMENT_REPLACE_DESC),
        FindNext,
        FindPrevious,
        ReplaceNext,
        ReplaceAll,
        ClearFind,
        Tab,
        Backtab
    ]
);

actions!(
    window_controls,
    [CloseWindow, MinimizeWindow, ToggleMaximizeWindow]
);

actions!(harness, [ToggleHarnessMode]);

described_actions!(
    project_find,
    PROJECT_FIND_COMMANDS,
    [DeployProjectFind => (cmd_key::DEPLOY_PROJECT_FIND_TITLE, cmd_key::DEPLOY_PROJECT_FIND_DESC)]
);

described_actions!(
    recent_projects,
    RECENT_PROJECTS_COMMANDS,
    [
        ToggleRecentProjects => (cmd_key::TOGGLE_RECENT_PROJECTS_TITLE, cmd_key::TOGGLE_RECENT_PROJECTS_DESC),
        DeleteRecentProject
    ]
);

described_actions!(
    version_control,
    VERSION_CONTROL_COMMANDS,
    [
        SelectPrev,
        SelectNext,
        Collapse,
        Expand,
        Activate,
        ToggleStaged,
        DiscardChanges,
        Commit,
        SelectGitBranch => (cmd_key::SELECT_GIT_BRANCH_TITLE, cmd_key::SELECT_GIT_BRANCH_DESC)
    ]
);

described_actions!(
    diff_review,
    DIFF_REVIEW_COMMANDS,
    [
        NextHunk => (cmd_key::NEXT_HUNK_TITLE, cmd_key::NEXT_HUNK_DESC),
        PrevHunk => (cmd_key::PREV_HUNK_TITLE, cmd_key::PREV_HUNK_DESC),
        ToggleDiffViewStyle => (cmd_key::TOGGLE_DIFF_VIEW_STYLE_TITLE, cmd_key::TOGGLE_DIFF_VIEW_STYLE_DESC),
    ]
);

// ═══════════════════════════════════════════════════════════════════════
// 二、组件内部键盘导航（按独立子模块隔离，避免与工作区命令命名冲突）
// ═══════════════════════════════════════════════════════════════════════

actions_module!(
    /// 菜单面板的键盘导航语义；keymap 绑定在 "menu" 上下文。
    ///
    /// 独立模块避免与 version_control 等命名空间的同名类型冲突；
    /// action 名称仍为 `menu::Confirm` 等，与 keymap JSON 保持一致。
    menu,
    [
        /// 确认当前选中的菜单项。
        Confirm,
        /// 展开当前分类。
        OpenSubmenu,
        /// 返回上一级菜单。
        CloseSubmenu,
        /// 关闭菜单。
        Cancel,
        /// 选中下一项。
        SelectNext,
        /// 选中上一项。
        SelectPrevious,
        /// 选中第一项。
        SelectFirst,
        /// 选中最后一项。
        SelectLast
    ]
);

actions_module!(
    /// 选择器（Picker）的键盘导航语义；keymap 绑定在 "Picker > Editor" 上下文。
    picker,
    [
        SelectNext,
        SelectPrev,
        Confirm,
        SecondaryConfirm,
        CycleSection,
        Cancel
    ]
);

actions_module!(
    /// 项目树的键盘导航与操作语义；keymap 绑定在 "ProjectTree" 相关上下文。
    project_tree,
    [
        SelectPrev,
        SelectNext,
        SelectPrevExtend,
        SelectNextExtend,
        Collapse,
        Expand,
        Activate,
        Rename,
        NewEntry,
        Trash,
        ConfirmEdit,
        CancelEdit,
        Copy,
        Cut,
        Paste,
        CancelConflict
    ]
);

/// 返回声明为用户可执行命令的 action 元数据。
pub fn commands() -> impl Iterator<Item = &'static CommandMetadata> {
    [
        EDITOR_COMMANDS,
        WORKSPACE_COMMANDS,
        TERMINAL_COMMANDS,
        PANE_COMMANDS,
        FIND_COMMANDS,
        PROJECT_FIND_COMMANDS,
        RECENT_PROJECTS_COMMANDS,
        VERSION_CONTROL_COMMANDS,
        DIFF_REVIEW_COMMANDS,
    ]
    .into_iter()
    .flatten()
}

/// 按 action 名称查找统一入口声明的本地化标题 key。
pub fn command_title_key(action: &dyn Action) -> Option<TextKey> {
    let name = action.name();
    commands()
        .find(|meta| meta.action_name == name)
        .map(|meta| meta.title_key)
}

#[cfg(test)]
#[path = "tests/actions_tests.rs"]
mod tests;

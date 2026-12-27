//! 全局 action 集中声明。
//! 此文件是 `zcv-actions` crate 的公共入口。
//!
//! 全部跨模块共享或需在 keymap 中绑定的 action 在此集中声明、零实现依赖；
//! 各命名空间与 keymap JSON 保持一致，action 定义位置迁移不产生 keymap 改动。

use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;

/// 可在统一入口执行的命令及其用户可见说明。
pub struct CommandMetadata {
    pub action_name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! described_actions {
    ($namespace:ident, $catalog:ident, [$($action:ident $(=> ($title:literal, $description:literal))?),* $(,)?]) => {
        actions!($namespace, [$($action),*]);
        const $catalog: &[CommandMetadata] = &[
            $(
                $(CommandMetadata {
                    action_name: concat!(stringify!($namespace), "::", stringify!($action)),
                    title: $title,
                    description: $description,
                    action: || Box::new($action),
                },)?
            )*
        ];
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
        AddAnnotation => ("添加标注", "标注选区或当前行"),
        SubmitAnnotation,
        ToggleAnnotationAtCursor => ("切换当前行标注", "展开或收起光标所在行的标注"),
        ToggleAllAnnotations => ("切换全部标注", "展开或收起当前编辑器中的全部标注"),
        NextAnnotation => ("下一条标注", "跳转并展开下一条标注"),
        PrevAnnotation => ("上一条标注", "跳转并展开上一条标注"),
        ToggleComments => ("切换行注释", "注释或取消注释当前行或选区"),
        UnfoldAll => ("展开全部折叠", "展开当前文档中折叠的内容"),
        OpenExcerpts,
    ]
);

described_actions!(
    workspace,
    WORKSPACE_COMMANDS,
    [
        Save => ("保存", "保存当前文档"),
        CopyPath => ("复制绝对路径", "复制当前文件的绝对路径"),
        CopyRelativePath => ("复制相对路径", "复制当前文件的相对路径"),
        OpenSettings => ("打开设置", "打开独立设置窗口"),
        OpenLogsDirectory,
        OpenSettingsFile,
        OpenLocalFile => ("打开本地文件", "选择文件并在当前工作区打开"),
        OpenLocalDirectory => ("打开本地目录", "从本地目录选择并切换项目"),
        AddDirectoryToProject => ("添加目录到项目", "选择目录并加入当前项目"),
        FocusQuickAccess,
        FocusCommands,
        Cancel,
        FocusLineColumn,
        IncreaseContentZoom => ("放大内容", "增大当前窗口的内容缩放比例"),
        DecreaseContentZoom => ("缩小内容", "减小当前窗口的内容缩放比例"),
        ResetContentZoom => ("重置内容缩放", "恢复当前窗口的内容缩放至 100%"),
        IncreaseUiZoom => ("放大界面", "增大当前窗口的界面缩放比例"),
        DecreaseUiZoom => ("缩小界面", "减小当前窗口的界面缩放比例"),
        ResetUiZoom => ("重置界面缩放", "恢复当前窗口的界面缩放至 100%"),
    ]
);

actions!(app, [About, CheckForUpdates, Quit]);

described_actions!(
    terminal,
    TERMINAL_COMMANDS,
    [
        NewTerminal => ("新建终端", "打开一个新的终端会话"),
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
        CloseTab => ("关闭标签页", "关闭当前标签页"),
        ReopenClosedTab => ("重新打开已关闭的标签页", "恢复当前分屏最近关闭的标签页"),
        NextTab => ("切换到下一个标签页", "激活右侧的标签页"),
        PrevTab => ("切换到上一个标签页", "激活左侧的标签页"),
        SplitRight => ("向右分屏", "在右侧分屏并打开当前标签页"),
        SplitDown => ("向下分屏", "在下方分屏并打开当前标签页"),
        TogglePreview => ("切换预览", "显示或隐藏当前文档的预览")
    ]
);

// ── 文档与项目查找（共享查找栏的全部键盘动作；handler 由 FindBar 统一持有）──

described_actions!(
    find,
    FIND_COMMANDS,
    [
        DeployDocumentFind => ("在文档中查找", "在当前文档中查找文本"),
        DeployDocumentReplace => ("在文档中替换", "在当前文档中查找文本并替换"),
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
    [DeployProjectFind => ("在项目中查找", "在当前项目的文件内容中查找文本")]
);

described_actions!(
    recent_projects,
    RECENT_PROJECTS_COMMANDS,
    [
        ToggleRecentProjects => ("切换最近项目", "显示或隐藏最近项目列表"),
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
        SelectGitBranch => ("切换 Git 分支", "打开当前项目的分支选择器")
    ]
);

described_actions!(
    diff_review,
    DIFF_REVIEW_COMMANDS,
    [
        NextHunk => ("下一个变更块", "跳转到当前差异视图中的下一个变更块"),
        PrevHunk => ("上一个变更块", "跳转到当前差异视图中的上一个变更块"),
    ]
);

// ═══════════════════════════════════════════════════════════════════════
// 二、组件内部键盘导航（按独立子模块隔离，避免与工作区命令命名冲突）
// ═══════════════════════════════════════════════════════════════════════

/// 菜单面板的键盘导航语义；keymap 绑定在 "menu" 上下文。
///
/// 独立模块避免与 version_control 等命名空间的同名类型冲突；
/// action 名称仍为 `menu::Confirm` 等，与 keymap JSON 保持一致。
pub mod menu {
    use gpui::actions;

    actions!(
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
}

/// 选择器（Picker）的键盘导航语义；keymap 绑定在 "Picker > Editor" 上下文。
pub mod picker {
    use gpui::actions;

    actions!(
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
}

/// 项目树的键盘导航与操作语义；keymap 绑定在 "ProjectTree" 相关上下文。
pub mod project_tree {
    use gpui::actions;

    actions!(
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
}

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

/// 按 action 名称查找统一入口声明的用户可见标题。
pub fn command_title(action: &dyn Action) -> Option<&'static str> {
    let name = action.name();
    commands()
        .find(|meta| meta.action_name == name)
        .map(|meta| meta.title)
}

#[cfg(test)]
#[path = "tests/actions_tests.rs"]
mod tests;

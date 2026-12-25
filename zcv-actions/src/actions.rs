//! 全局 action 集中声明。
//! 此文件是 `zcv-actions` crate 的公共入口。
//!
//! 全部 action 在此集中声明、零实现依赖，供各 crate 与 keymap 共用；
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
        SelectAll => ("全选", "选中当前文档的全部内容"),
        SelectLargerSyntaxNode,
        SelectSmallerSyntaxNode,
        Backspace,
        Delete,
        DeleteToPreviousWordStart,
        DeleteToNextWordEnd,
        DeleteToBeginningOfLine,
        DeleteToEndOfLine,
        Newline,
        MoveLineUp,
        MoveLineDown,
        Undo => ("撤销", "撤销最近一次编辑"),
        Redo => ("重做", "重新执行已撤销的编辑"),
        Cut => ("剪切", "剪切选中的内容"),
        Copy => ("复制", "复制选中的内容"),
        Paste => ("粘贴", "在光标处粘贴剪贴板内容"),
        Indent => ("增加缩进", "增加选中行的缩进"),
        Outdent => ("减少缩进", "减少选中行的缩进"),
        AddAnnotation => ("添加标注", "标注选区或当前行"),
        ToggleAnnotationAtCursor => ("切换当前行标注", "展开或收起光标所在行的标注"),
        ToggleAllAnnotations => ("切换全部标注", "展开或收起当前编辑器中的全部标注"),
        NextAnnotation => ("下一条标注", "跳转并展开下一条标注"),
        PrevAnnotation => ("上一条标注", "跳转并展开上一条标注"),
        ToggleComments => ("切换行注释", "注释或取消注释当前行或选区"),
        ToggleIndentGuides => ("切换缩进参考线", "显示或隐藏编辑器中的缩进参考线"),
        UnfoldAll => ("展开全部折叠", "展开当前文档中折叠的内容"),
        OpenExcerpts,
    ]
);

actions!(
    picker,
    [
        PickerSelectNext,
        PickerSelectPrev,
        PickerConfirm,
        PickerSecondaryConfirm,
        PickerCycleSection,
        PickerCancel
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
        OpenLogsDirectory => ("打开日志文件夹", "打开本机日志与事故材料目录"),
        OpenSettingsFile => ("打开设置文件", "在工作区编辑 settings.jsonc"),
        OpenLocalFile => ("打开本地文件", "选择文件并在当前工作区打开"),
        OpenLocalDirectory => ("打开本地目录", "从本地目录选择并切换项目"),
        AddDirectoryToProject => ("添加目录到项目", "选择目录并加入当前项目"),
        FocusQuickAccess,
        FocusCommands,
        Cancel,
        FocusLineColumn => ("跳转到行列", "跳转到当前文档的指定行和列"),
        FocusSymbols => ("跳转到符号", "搜索并跳转到当前文档的语法符号"),
        ActivatePaneLeft => ("聚焦左侧分屏", "将焦点移动到左侧相邻的分屏"),
        ActivatePaneRight => ("聚焦右侧分屏", "将焦点移动到右侧相邻的分屏"),
        ActivatePaneUp => ("聚焦上方分屏", "将焦点移动到上方相邻的分屏"),
        ActivatePaneDown => ("聚焦下方分屏", "将焦点移动到下方相邻的分屏"),
        ActivateNextPane => ("聚焦下一个分屏", "按顺序切换到下一个分屏"),
        ActivatePrevPane => ("聚焦上一个分屏", "按顺序切换到上一个分屏"),
        ResetPaneSizes => ("重置分屏比例", "将所有分屏恢复为均等比例"),
        GitFetch => ("获取远程更新", "从远程仓库获取最新提交"),
        GitPull => ("拉取远程更新", "将远程更新合入当前分支"),
        GitPush => ("推送当前分支", "将本地提交推送到远程仓库"),
        IncreaseContentZoom => ("放大内容", "增大当前窗口的内容缩放比例"),
        DecreaseContentZoom => ("缩小内容", "减小当前窗口的内容缩放比例"),
        ResetContentZoom => ("重置内容缩放", "恢复当前窗口的内容缩放至 100%"),
        IncreaseUiZoom => ("放大界面", "增大当前窗口的界面缩放比例"),
        DecreaseUiZoom => ("缩小界面", "减小当前窗口的界面缩放比例"),
        ResetUiZoom => ("重置界面缩放", "恢复当前窗口的界面缩放至 100%"),
        RestartToUpdate
    ]
);

described_actions!(
    app,
    APP_COMMANDS,
    [
        About => ("关于 Zcv", "查看当前应用版本"),
        CheckForUpdates => ("检查更新", "检查是否有新的 Zcv 版本"),
        Quit => ("退出 Zcv", "退出整个应用")
    ]
);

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

described_actions!(
    dock,
    DOCK_COMMANDS,
    [
        ToggleLeftDock => ("切换左侧面板", "显示或隐藏左侧面板"),
        ToggleBottomDock => ("切换底部面板", "显示或隐藏底部面板")
    ]
);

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
        SplitLeft => ("向左分屏", "在左侧分屏并打开当前标签页"),
        SplitUp => ("向上分屏", "在上方分屏并打开当前标签页"),
        TogglePreview => ("切换预览", "显示或隐藏当前文档的预览")
    ]
);

// ── 文档与项目查找（共享查找栏的全部动作；handler 由 FindBar 统一持有）──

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
        ToggleCaseSensitive,
        ToggleWholeWord,
        ToggleRegex,
        Tab,
        Backtab
    ]
);

described_actions!(
    window_controls,
    WINDOW_COMMANDS,
    [
        CloseWindow => ("关闭窗口", "关闭当前应用窗口"),
        MinimizeWindow => ("最小化窗口", "将当前窗口缩到任务栏或 Dock"),
        ToggleMaximizeWindow => ("切换窗口最大化", "最大化或恢复当前窗口")
    ]
);

actions!(harness, [ToggleHarnessMode]);

described_actions!(
    branch_picker,
    BRANCH_PICKER_COMMANDS,
    [
        SelectGitBranch => ("切换 Git 分支", "打开当前项目的分支选择器"),
        DeleteGitBranch
    ]
);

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

actions!(
    version_control,
    [
        SelectPrev,
        SelectNext,
        Collapse,
        Expand,
        Activate,
        InitRepository,
        ToggleStaged,
        DiscardChanges,
        Commit,
        Uncommit
    ]
);

actions!(
    project_tree,
    [
        TreeSelectPrev,
        TreeSelectNext,
        TreeSelectPrevExtend,
        TreeSelectNextExtend,
        TreeCollapse,
        TreeExpand,
        TreeActivate,
        TreeRename,
        TreeNewEntry,
        TreeTrash,
        // 把根行对应的目录从项目移除（文件保留在磁盘上）。
        TreeRemoveFromProject,
        TreeConfirmEdit,
        TreeCancelEdit,
        TreeCopy,
        TreeCut,
        TreePaste,
        TreeOpenInFileManager,
        TreeCancelConflict,
    ]
);

described_actions!(
    diff_review,
    DIFF_REVIEW_COMMANDS,
    [
        ExpandExcerpts => ("上下展开上下文", "向上和向下各展开 10 行"),
        ExpandExcerptsUp => ("向上展开上下文", "向上展开 10 行"),
        ExpandExcerptsDown => ("向下展开上下文", "向下展开 10 行"),
        NextHunk => ("下一个变更块", "跳转到当前差异视图中的下一个变更块"),
        PrevHunk => ("上一个变更块", "跳转到当前差异视图中的上一个变更块"),
        NextUnreviewedHunk => ("下一个未审变更块", "跳转到下一个未审查或待复审的变更块"),
        PrevUnreviewedHunk => ("上一个未审变更块", "跳转到上一个未审查或待复审的变更块"),
        ToggleHunkReviewed => ("切换变更块已审状态", "标记或取消标记当前变更块为已审"),
        ToggleFileReviewed => ("切换文件已审状态", "标记或取消标记当前文件的全部变更块为已审"),
    ]
);

/// 返回声明为用户可执行命令的 action 元数据。
pub fn commands() -> impl Iterator<Item = &'static CommandMetadata> {
    [
        APP_COMMANDS,
        EDITOR_COMMANDS,
        WORKSPACE_COMMANDS,
        TERMINAL_COMMANDS,
        DOCK_COMMANDS,
        PANE_COMMANDS,
        FIND_COMMANDS,
        WINDOW_COMMANDS,
        BRANCH_PICKER_COMMANDS,
        PROJECT_FIND_COMMANDS,
        RECENT_PROJECTS_COMMANDS,
        DIFF_REVIEW_COMMANDS,
    ]
    .into_iter()
    .flatten()
}

#[cfg(test)]
#[path = "tests/actions_tests.rs"]
mod tests;

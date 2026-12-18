//! 项目树右键菜单：按选中行状态构建菜单项，部署状态由面板持有。
//!
//! 菜单确认经 `ContextMenu` 的焦点上下文回到面板后派发 Action，与键盘快捷键共用面板的既有处理器；关闭路径统一汇聚在部署状态清除。

use gpui::{ClipboardEntry, Context, Entity, Pixels, Point, Window};
use zcv_actions::{
    CopyPath, CopyRelativePath, TreeCollapse, TreeCopy, TreeCut, TreeExpand, TreeNewEntry,
    TreeOpenInFileManager, TreePaste, TreeRemoveFromProject, TreeRename, TreeTrash,
};
use zcv_path::AbsolutePathBuf;
use zcv_ui::ContextMenu;
use zcv_workspace::shortcut_menu_entry;

use super::{ProjectTreePanel, transfer::copyable_path_selection};

impl ProjectTreePanel {
    /// 在行上部署右键菜单。
    ///
    /// 右键行不在选中集时收拢为单选，避免菜单操作误伤不可见的旧集合；
    /// 在集合内时保持集合（剪切/复制/删除作用于整个集合），游标移到右键行。
    pub(super) fn deploy_context_menu(
        &mut self,
        path: &AbsolutePathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 名称编辑或冲突确认进行中不部署：菜单操作会与进行中的会话竞争。
        if self.edit_state.is_some() || self.conflict.is_some() {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            if state.is_in_selection_set(path) {
                state.move_cursor(path.clone());
            } else {
                state.select(path.clone());
            }
        }
        let menu = self.build_context_menu(window, cx);
        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    /// 按选中行状态构建菜单项。
    ///
    /// 根行不可重命名、剪切、复制、删除（与键盘路径的净化规则一致，
    /// 菜单上以禁用态显式表达而不是隐藏）；目录行额外提供展开/折叠，根行额外提供「从项目移除」。
    fn build_context_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ContextMenu> {
        let (is_root, is_dir) = {
            let state = self.state.borrow();
            state
                .selected_idx()
                .map(|index| {
                    let row = &state.rows()[index];
                    (self.roots.contains(&row.path), row.is_dir)
                })
                .unwrap_or((true, true))
        };
        // 粘贴可用：面板剪贴板或系统剪贴板的外部文件路径任一存在。
        let can_paste = self.clipboard.is_some()
            || cx.read_from_clipboard().is_some_and(|item| {
                item.entries().iter().any(|entry| match entry {
                    ClipboardEntry::ExternalPaths(paths) => !paths.paths().is_empty(),
                    _ => false,
                })
            });
        let can_copy_relative = {
            let project = self.project.read(cx);
            let paths =
                copyable_path_selection(self.state.borrow().effective_selection(), &self.roots);
            paths
                .iter()
                .any(|path| project.project_relative_path(path.as_path()).is_some())
        };
        let focus = self.focus.clone();
        ContextMenu::build(window, cx, move |menu, _, cx| {
            let menu = menu
                .context(focus)
                .entry(shortcut_menu_entry("新建", TreeNewEntry, cx))
                .separator()
                .entry(shortcut_menu_entry("重命名", TreeRename, cx).disabled(is_root))
                .entry(shortcut_menu_entry("剪切", TreeCut, cx).disabled(is_root))
                .entry(shortcut_menu_entry("复制", TreeCopy, cx).disabled(is_root))
                .entry(shortcut_menu_entry("粘贴", TreePaste, cx).disabled(!can_paste))
                .separator()
                .entry(shortcut_menu_entry("复制绝对路径", CopyPath, cx))
                .entry(
                    shortcut_menu_entry("复制相对路径", CopyRelativePath, cx)
                        .disabled(!can_copy_relative),
                )
                .separator()
                .entry(shortcut_menu_entry(
                    "在系统文件管理器中打开",
                    TreeOpenInFileManager,
                    cx,
                ));
            let menu = if is_dir {
                menu.separator()
                    .entry(shortcut_menu_entry("展开", TreeExpand, cx))
                    .entry(shortcut_menu_entry("折叠", TreeCollapse, cx))
            } else {
                menu
            };
            let menu = menu
                .separator()
                .entry(shortcut_menu_entry("删除", TreeTrash, cx).disabled(is_root));
            // 移除只解除 worktree，文件保留在磁盘上；与删除（进回收站）语义不同，分隔呈现。
            if is_root {
                menu.separator()
                    .entry(shortcut_menu_entry("从项目移除", TreeRemoveFromProject, cx))
            } else {
                menu
            }
        })
    }
}

use std::{fs, path::Path, sync::Arc, time::Duration};

use gpui::{App, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px};
use tempfile::TempDir;

use zcv_git::{DiffStat, FileStatus};
use zcv_language::LanguageRegistry;
use zcv_path::RelativePathBuf;
use zcv_project::{RepositorySnapshot, StatusEntry};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::row_height;

use super::super::*;

pub(super) fn observe_diff_requests(
    cx: &mut Context<VersionControlPanel>,
    window: &mut Window,
    callback: impl Fn(ProjectDiffKind, PathBuf, bool, &mut Window, &mut App) + 'static,
) {
    cx.subscribe_in(
        &cx.entity(),
        window,
        move |_, _, event: &VersionControlEvent, window, cx| {
            if let VersionControlEvent::OpenDiff(kind, path, focus) = event {
                callback(*kind, path.clone(), *focus, window, cx);
            }
        },
    )
    .detach();
}

/// 构造快照：路径 → 状态；diff 统计取固定样例值（staged/unstaged 可区分）。
pub(super) fn snapshot(entries: &[(&str, FileStatus)]) -> RepositorySnapshot {
    RepositorySnapshot {
        branch: None,
        head: None,
        last_commit_message: None,
        has_remote: false,
        ahead: 0,
        behind: 0,
        branch_list: Vec::new(),
        statuses_by_path: entries
            .iter()
            .map(|(path, status)| {
                (
                    relative(path),
                    StatusEntry {
                        status: *status,
                        diff_stat: DiffStat {
                            added: 2,
                            deleted: 1,
                        },
                        staged_diff_stat: DiffStat {
                            added: 1,
                            deleted: 0,
                        },
                        unstaged_diff_stat: DiffStat {
                            added: 0,
                            deleted: 1,
                        },
                    },
                )
            })
            .collect(),
    }
}

pub(super) fn absolute(path: PathBuf) -> AbsolutePathBuf {
    let path = if path.is_absolute() {
        path
    } else {
        let relative = path
            .to_string_lossy()
            .trim_start_matches(&['/', '\\'][..])
            .to_owned();
        std::env::current_dir()
            .expect("测试应能取得当前目录")
            .join(relative)
    };
    AbsolutePathBuf::new(path).expect("测试树路径应为绝对路径")
}

pub(super) fn relative(path: &str) -> RelativePathBuf {
    RelativePathBuf::from_path(Path::new(path)).expect("测试路径应为有效的仓库相对路径")
}

impl VersionControlPanel {
    pub(super) fn test_workdir(&self) -> AbsolutePathBuf {
        self.commit_states
            .keys()
            .next()
            .expect("应有仓库提交框")
            .clone()
    }

    pub(super) fn test_commit_editor(&self) -> Entity<Editor> {
        self.commit_states
            .values()
            .next()
            .expect("应有仓库提交框")
            .editor
            .clone()
    }

    pub(super) fn test_last_commit_message(&self, cx: &App) -> Option<String> {
        self.project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_status()
            .and_then(GitScanState::ready)
            .and_then(|s| s.last_commit_message.clone())
    }
}

pub(super) fn entry_keys(rows: &[GitRow]) -> Vec<(ProjectDiffKind, String)> {
    rows.iter()
        .filter_map(|row| match row {
            GitRow::Entry(entry) => Some((entry.section, entry.name.clone())),
            GitRow::Header { .. } => None,
        })
        .collect()
}

/// 创建带一个修改文件的临时 git 仓库。
pub(super) fn test_repo() -> (PathBuf, TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path().to_path_buf();
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-qm", "initial"]);
    fs::write(root.join("tracked.txt"), "修改后的内容\n").unwrap();
    (root, temp_dir)
}

pub(super) fn run_in(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .expect("应执行成功");
    assert!(
        output.status.success(),
        "命令 {:?} 失败：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn init_test_context(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
}

pub(super) fn open_panel(
    root: PathBuf,
    cx: &mut TestAppContext,
) -> (Entity<VersionControlPanel>, &mut VisualTestContext) {
    let project = crate::test_support::test_project(root, cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    (panel, cx)
}

pub(super) fn flush_frame(cx: &mut VisualTestContext) {
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
}

pub(super) fn click_bounds(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::default());
}

pub(super) fn section_entries(panel: &VersionControlPanel) -> Vec<(ProjectDiffKind, String)> {
    entry_keys(panel.state.borrow().rows())
}

/// 计算变更树第 `row_index` 行的纵坐标中心（含顶部两行 `row_height`：仓库头与统计行）。
pub(super) fn list_row_center_y(cx: &mut VisualTestContext, row_index: usize) -> Pixels {
    cx.update(|window, cx| row_height(window, cx) * (row_index as f32 + 2.5))
}

/// 悬停指定行尾的复选框并断言 tooltip 气泡出现。
pub(super) fn assert_hover_tooltip(cx: &mut VisualTestContext, row_index: usize) {
    let y = list_row_center_y(cx, row_index);
    cx.simulate_mouse_move(point(px(1907.), y), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    flush_frame(cx);
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "悬停复选框应显示 tooltip 气泡"
    );
}

use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Styled,
    WeakEntity, Window, div, px,
};
use zcv_actions::{ExpandExcerpts, ExpandExcerptsDown, ExpandExcerptsUp};
use zcv_editor::{DiffHunkDelegate, Editor, EditorHunk, ExcerptGap, HunkControlTarget};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_keymap::display_shortcut;
use zcv_multi_buffer::{DiffHunkSource, ExcerptSnapshot, MultiBufferSnapshot};
use zcv_project::ProjectDiffKind;
use zcv_theme::{color, scale, typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, Surface, SvgIcon};

use super::{DiffView, review::ReviewState};

pub(super) const EXPAND_STEP: usize = 10;

pub(super) struct ProjectDiffHunkDelegate {
    pub(super) view: WeakEntity<DiffView>,
}

/// 差异块操作条与代码行共享高度，外框不再叠加纵向内边距。
fn inline_action_bar(height: Pixels, cx: &App) -> (gpui::Div, Pixels) {
    let colors = *color::current(cx);
    let bar = Surface::inline(cx)
        .bg(colors.editor_background)
        .shell(ButtonSize::Inline.corner_radius())
        .h(height)
        .debug_selector(|| "project-diff-hunk-actions".into())
        .flex()
        .items_center()
        .gap(scale::S2);
    (bar, (height - px(2.)).max(px(0.)))
}

pub(super) fn scope_expansion(
    snapshot: &MultiBufferSnapshot,
    excerpt: &ExcerptSnapshot,
    gap: ExcerptGap,
) -> (Range<usize>, bool) {
    // 优先补齐下一段的开头，再尝试上一段的结尾。
    if gap.end < gap.total
        && let Some(scope) = snapshot.scope_across_line(excerpt, gap.end)
    {
        return (scope, true);
    }
    if gap.start > 0
        && let Some(scope) = snapshot.scope_across_line(excerpt, gap.start)
    {
        return (scope, true);
    }
    let fallback = if gap.end < gap.total {
        gap.end.saturating_sub(EXPAND_STEP).max(gap.start)..gap.end
    } else {
        gap.start..(gap.start + EXPAND_STEP).min(gap.end)
    };
    (fallback, false)
}

impl DiffHunkDelegate for ProjectDiffHunkDelegate {
    fn render_excerpt_controls(
        &self,
        excerpt: &ExcerptSnapshot,
        gap: ExcerptGap,
        row: usize,
        snapshot: &MultiBufferSnapshot,
        cx: &mut App,
    ) -> Option<AnyElement> {
        if self.view.upgrade()?.read(cx).document.file_list().kind == ProjectDiffKind::Conflict {
            return None;
        }
        let n = gap.end - gap.start;
        let button = |id: &'static str, title: &str, lines: Range<usize>| {
            let view = self.view.clone();
            let excerpt = excerpt.clone();
            let upwards = gap.end < gap.total && lines.end >= gap.end;
            Button::text((id, row), title)
                .style(ButtonStyle::Ghost)
                .size(ButtonSize::Inline)
                .keyboard_focusable()
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |view, cx| {
                            view.document.expand(&excerpt, lines.clone(), upwards, cx);
                            window.focus(&view.editor.read(cx).focus_handle(), cx);
                        });
                    }
                })
        };
        let mut bar = div()
            .debug_selector(|| "excerpt-context-controls".into())
            .flex()
            .items_center()
            .gap(scale::S2);
        let compact = n <= EXPAND_STEP;
        let title = if !compact && gap.start == 0 {
            "展开至顶部"
        } else if !compact && gap.end == gap.total {
            "展开至末尾"
        } else {
            "↕ 展开全部"
        };
        let all = button("expand-all", title, gap.start..gap.end);
        let hint = format!("展开隐藏的 {n} 行");
        if compact {
            let all = match display_shortcut(&ExpandExcerpts, cx) {
                Some(key) => all
                    .label(format!(
                        "{hint}。快捷键会将光标所在片段上下各展开 {EXPAND_STEP} 行"
                    ))
                    .shortcut(Some(key)),
                None => all.label(hint),
            };
            return Some(bar.child(all).into_any_element());
        }
        if gap.start > 0 {
            let down = gap.start..gap.start + EXPAND_STEP;
            bar = bar.child(
                button("expand-down", "↓ 向下展开", down)
                    .label(format!("向下展开 {EXPAND_STEP} 行"))
                    .shortcut(display_shortcut(&ExpandExcerptsDown, cx)),
            );
        }
        if gap.end < gap.total {
            let up = gap.end - EXPAND_STEP..gap.end;
            bar = bar.child(
                button("expand-up", "↑ 向上展开", up)
                    .label(format!("向上展开 {EXPAND_STEP} 行"))
                    .shortcut(display_shortcut(&ExpandExcerptsUp, cx)),
            );
        }
        let (scope, found) = scope_expansion(snapshot, excerpt, gap);
        let scope_hint = if found {
            "补齐边界所在的最内层函数或类型".to_owned()
        } else {
            format!("没有可用的语法作用域，将展开 {EXPAND_STEP} 行")
        };
        Some(
            bar.child(button("expand-scope", "展开至作用域", scope).label(scope_hint))
                .child(all.label(hint))
                .into_any_element(),
        )
    }

    fn render_hunk_controls(
        &self,
        target: &HunkControlTarget,
        row: usize,
        line_height: Pixels,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let HunkControlTarget::Editor(hunk) = target else {
            let HunkControlTarget::Diff(diff) = target else {
                return None;
            };
            return Some(self.render_diff_hunk_controls(row, diff, line_height, cx));
        };
        self.render_conflict_controls(hunk, row, line_height, cx)
    }

    fn render_file_header_controls(
        &self,
        path: &Path,
        sticky: bool,
        row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let view = self.view.upgrade()?;
        let (kind, is_dirty, path) = {
            let view = view.read(cx);
            let is_dirty = view.document.diffs().any(|subscription| {
                let diff = subscription.diff.read(cx);
                diff.path() == path && diff.working().read(cx).is_dirty()
            });
            (view.kind, is_dirty, path.to_path_buf())
        };
        if is_dirty {
            return Some(
                SvgIcon::new("icons/circle.svg")
                    .color(color::current(cx).icon_accent)
                    .label("未保存修改")
                    .into_any_element(),
            );
        }
        if kind == ProjectDiffKind::Conflict {
            return None;
        }
        let checked = kind == ProjectDiffKind::Staged;
        let view_for_click = self.view.clone();
        Some(
            Checkbox::new(
                format!(
                    "project-diff-header-staged-{sticky}-{row}-{}",
                    path.display()
                ),
                checked,
            )
            .tooltip(if checked { "取消暂存" } else { "暂存" })
            .on_click(move |_window, cx| {
                if let Some(view) = view_for_click.upgrade() {
                    view.update(cx, |view, cx| {
                        let operation = if checked {
                            GitHunkOperation::Unstage
                        } else {
                            GitHunkOperation::Stage
                        };
                        view.toggle_file_staged(&path, operation, cx);
                    });
                }
            })
            .into_any_element(),
        )
    }

    fn render_file_header_end_controls(
        &self,
        path: &Path,
        sticky: bool,
        row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let view = self.view.upgrade()?;
        let (kind, file_summary, path) = {
            let view = view.read(cx);
            let file_summary = view.review.file_summary(path, &view.document, cx);
            (view.kind, file_summary, path.to_path_buf())
        };
        let colors = *color::current(cx);
        let reason = view
            .read(cx)
            .document
            .auto_fold_reason(&path)
            .map(|reason| {
                div()
                    .text_size(typography::ui_sm(typography::ui_size(cx)))
                    .text_color(colors.text_muted)
                    .whitespace_nowrap()
                    .child(format!("{reason} · 已自动折叠"))
            });
        if kind == ProjectDiffKind::Conflict || file_summary.total_hunks == 0 {
            return reason.map(|label| label.into_any_element());
        }
        let (icon, text, label, tint) = match file_summary.file_state() {
            ReviewState::Reviewed => (
                "icons/check_double.svg",
                "已审",
                "取消文件已审状态",
                colors.status_success,
            ),
            ReviewState::Stale => (
                "icons/warning.svg",
                "待复审",
                "文件含待复审变更块，点击标记全部已审",
                colors.status_warning,
            ),
            ReviewState::Unreviewed => (
                "icons/check.svg",
                "标为已审",
                "标记文件全部变更块为已审",
                colors.text_muted,
            ),
        };
        let view_for_review = self.view.clone();
        Some(
            div()
                .flex()
                .items_center()
                .gap(scale::S2)
                .children(reason)
                .child(
                    Button::icon_text(
                        format!(
                            "project-diff-header-reviewed-{sticky}-{row}-{}",
                            path.display()
                        ),
                        icon,
                        text,
                    )
                    .style(ButtonStyle::Ghost)
                    .size(ButtonSize::Compact)
                    .color(tint)
                    .label(label)
                    .on_click(move |_, _, cx| {
                        if let Some(view) = view_for_review.upgrade() {
                            view.update(cx, |view, cx| {
                                view.toggle_file_reviewed(&path, cx);
                            });
                        }
                    }),
                )
                .into_any_element(),
        )
    }
}

impl ProjectDiffHunkDelegate {
    fn render_conflict_controls(
        &self,
        block: &EditorHunk,
        row: usize,
        height: Pixels,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (path, conflict_index) = block.id.rsplit_once('\n')?;
        let conflict_index = conflict_index.parse::<usize>().ok()?;
        let path = PathBuf::from(path);
        let (controls, button_height) = inline_action_bar(height, cx);
        let make_button = |id: String, label: &'static str, choice: ConflictChoice| {
            let view_for_click = self.view.clone();
            let path = path.clone();
            Button::text(id, label)
                .inline_height(button_height)
                .on_click(move |_, _, cx| {
                    if let Some(view) = view_for_click.upgrade() {
                        view.update(cx, |view, cx| {
                            view.resolve_conflict_for_path(&path, conflict_index, choice, cx)
                        });
                    }
                })
                .into_any_element()
        };
        Some(
            controls
                .child(make_button(
                    format!("project-conflict-ours-{row}"),
                    "保留当前内容",
                    ConflictChoice::Ours,
                ))
                .child(make_button(
                    format!("project-conflict-theirs-{row}"),
                    "保留传入内容",
                    ConflictChoice::Theirs,
                ))
                .child(make_button(
                    format!("project-conflict-both-{row}"),
                    "保留双方内容",
                    ConflictChoice::Both,
                ))
                .into_any_element(),
        )
    }

    fn render_review_button(
        &self,
        row: usize,
        hunk_source: &DiffHunkSource,
        review_state: ReviewState,
        button_height: Pixels,
        cx: &App,
    ) -> Button {
        let colors = *color::current(cx);
        let (text, label, text_color) = match review_state {
            ReviewState::Reviewed => ("已审", "取消此变更块的已审状态", colors.status_success),
            ReviewState::Stale => (
                "待复审",
                "内容已变更，点击重新标记为已审",
                colors.status_warning,
            ),
            ReviewState::Unreviewed => ("标为已审", "标记此变更块为已审", colors.text_muted),
        };
        let review_view = self.view.clone();
        let review_hunk = hunk_source.clone();
        Button::text(("review-hunk", row), text)
            .inline_height(button_height)
            .color(text_color)
            .label(label)
            .on_click(move |_event, _window, cx| {
                let _ = review_view.update(cx, |view, cx| {
                    view.toggle_hunk_reviewed(review_hunk.clone(), cx);
                });
            })
    }

    fn render_diff_hunk_controls(
        &self,
        row: usize,
        hunk_source: &DiffHunkSource,
        height: Pixels,
        cx: &mut App,
    ) -> AnyElement {
        let Some(view) = self.view.upgrade() else {
            return gpui::Empty.into_any_element();
        };
        let (kind, is_created_file, review_state) = {
            let view = view.read(cx);
            let Some(subscription) = view.document.diff_for_buffer(hunk_source.buffer_id, cx)
            else {
                return gpui::Empty.into_any_element();
            };
            let review_state = view.review.hunk_state(hunk_source, &view.document, cx);
            (
                view.kind,
                subscription.diff.read(cx).is_created(),
                review_state,
            )
        };
        let (controls, button_height) = inline_action_bar(height, cx);
        let review_button =
            self.render_review_button(row, hunk_source, review_state, button_height, cx);
        let action_button = |id: &'static str,
                             text: &'static str,
                             label: &'static str,
                             operation: GitHunkOperation| {
            let view = self.view.clone();
            let hunk = hunk_source.clone();
            Button::text((id, row), text)
                .inline_height(button_height)
                .label(label)
                .on_click(move |_event, _window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.apply_hunk_action(hunk.clone(), operation, cx);
                    });
                })
        };

        match kind {
            ProjectDiffKind::Conflict => gpui::Empty.into_any_element(),
            ProjectDiffKind::Unstaged => controls
                .child(review_button)
                .child(action_button(
                    "stage-hunk",
                    "暂存",
                    "暂存此变更块",
                    GitHunkOperation::Stage,
                ))
                .child(
                    action_button(
                        "restore-hunk",
                        "重做",
                        if is_created_file {
                            "新建文件不能重做单个变更块"
                        } else {
                            "用暂存区内容重做此变更块"
                        },
                        GitHunkOperation::Restore,
                    )
                    .disabled(is_created_file),
                )
                .into_any_element(),
            ProjectDiffKind::Staged => controls
                .child(review_button)
                .child(action_button(
                    "unstage-hunk",
                    "取消暂存",
                    "取消暂存此变更块",
                    GitHunkOperation::Unstage,
                ))
                .into_any_element(),
        }
    }
}

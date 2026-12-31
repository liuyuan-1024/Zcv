use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    AnyElement, App, Div, Empty, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Styled, WeakEntity, Window, div, px,
};
use zcv_editor::{DiffHunkDelegate, Editor, EditorHunk, ExcerptGap, HunkControlTarget};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_multi_buffer::{DiffHunkSource, ExcerptSnapshot, MultiBufferSnapshot};
use zcv_project::ProjectDiffKind;
use zcv_theme::{color, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, Surface, SvgIcon, Text};

use super::DiffView;
use zcv_i18n::{fmt, key, t};

const EXPAND_STEP: usize = 10;

pub(super) struct ProjectDiffHunkDelegate {
    pub(super) view: WeakEntity<DiffView>,
}

/// 差异块操作条与代码行共享高度，外框不再叠加纵向内边距。
fn inline_action_bar(height: Pixels, cx: &App) -> (Div, Pixels) {
    let colors = *color::current(cx);
    let bar = Surface::inline(cx)
        .bg(colors.canvas)
        .micro_shell()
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
        let button =
            |id: &'static str, icon: Option<&'static str>, title: String, lines: Range<usize>| {
                let view = self.view.clone();
                let excerpt = excerpt.clone();
                let upwards = gap.end < gap.total && lines.end >= gap.end;
                let button = match icon {
                    Some(icon) => Button::icon_text((id, row), icon, title, ButtonSize::Inline),
                    None => Button::text((id, row), title, ButtonSize::Inline),
                };
                button
                    .style(ButtonStyle::Ghost)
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
        let title = if compact {
            fmt::version_control::expand_lines(cx, n)
        } else if gap.start == 0 {
            fmt::version_control::expand_to_top(cx, n)
        } else if gap.end == gap.total {
            fmt::version_control::expand_to_bottom(cx, n)
        } else {
            fmt::version_control::expand_all_lines(cx, n)
        };
        let all = button(
            "expand-all",
            Some("icons/expand_vertical.svg"),
            title,
            gap.start..gap.end,
        );
        let hint = fmt::version_control::expand_hidden_lines(cx, n);
        if compact {
            return Some(bar.child(all.label(hint)).into_any_element());
        }
        if gap.start > 0 {
            let down = gap.start..gap.start + EXPAND_STEP;
            bar = bar.child(
                button(
                    "expand-down",
                    Some("icons/expand_down.svg"),
                    fmt::version_control::step_lines(cx, EXPAND_STEP),
                    down,
                )
                .label(fmt::version_control::expand_down_lines(cx, EXPAND_STEP)),
            );
        }
        if gap.end < gap.total {
            let up = gap.end - EXPAND_STEP..gap.end;
            bar = bar.child(
                button(
                    "expand-up",
                    Some("icons/expand_up.svg"),
                    fmt::version_control::step_lines(cx, EXPAND_STEP),
                    up,
                )
                .label(fmt::version_control::expand_up_lines(cx, EXPAND_STEP)),
            );
        }
        let (scope, found) = scope_expansion(snapshot, excerpt, gap);
        let scope_hint = if found {
            t(cx, key::version_control::EXPAND_SCOPE_TOOLTIP).to_owned()
        } else {
            fmt::version_control::expand_scope_fallback_tooltip(cx, EXPAND_STEP)
        };
        Some(
            bar.child(
                button(
                    "expand-scope",
                    None,
                    t(cx, key::version_control::EXPAND_SCOPE).to_owned(),
                    scope,
                )
                .label(scope_hint),
            )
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
                    .label(t(cx, key::version_control::UNSAVED_CHANGES))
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
            .tooltip(if checked {
                t(cx, key::version_control::UNSTAGE)
            } else {
                t(cx, key::version_control::STAGE)
            })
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
        _sticky: bool,
        _row: usize,
        _editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let view = self.view.upgrade()?;
        let reason = view.read(cx).document.auto_fold_reason(path)?;
        Some(
            Text::sm_muted(window, cx)
                .whitespace_nowrap()
                .child(fmt::version_control::auto_folded_reason(
                    cx,
                    reason.label(cx),
                ))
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
            Button::text(id, label, ButtonSize::Inline)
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
                    t(cx, key::version_control::CONFLICT_KEEP_OURS),
                    ConflictChoice::Ours,
                ))
                .child(make_button(
                    format!("project-conflict-theirs-{row}"),
                    t(cx, key::version_control::CONFLICT_KEEP_THEIRS),
                    ConflictChoice::Theirs,
                ))
                .child(make_button(
                    format!("project-conflict-both-{row}"),
                    t(cx, key::version_control::CONFLICT_KEEP_BOTH),
                    ConflictChoice::Both,
                ))
                .into_any_element(),
        )
    }

    fn render_diff_hunk_controls(
        &self,
        row: usize,
        hunk_source: &DiffHunkSource,
        height: Pixels,
        cx: &mut App,
    ) -> AnyElement {
        let Some(view) = self.view.upgrade() else {
            return Empty.into_any_element();
        };
        let (kind, is_created_file) = {
            let view = view.read(cx);
            let Some(subscription) = view.document.diff_for_buffer(hunk_source.buffer_id, cx)
            else {
                return Empty.into_any_element();
            };
            (view.kind, subscription.diff.read(cx).is_created())
        };
        let (controls, button_height) = inline_action_bar(height, cx);
        let action_button = |id: &'static str,
                             text: &'static str,
                             label: &'static str,
                             operation: GitHunkOperation| {
            let view = self.view.clone();
            let hunk = hunk_source.clone();
            Button::text((id, row), text, ButtonSize::Inline)
                .inline_height(button_height)
                .label(label)
                .on_click(move |_event, _window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.apply_hunk_action(hunk.clone(), operation, cx);
                    });
                })
        };

        match kind {
            ProjectDiffKind::Conflict => Empty.into_any_element(),
            ProjectDiffKind::Unstaged => controls
                .child(action_button(
                    "stage-hunk",
                    t(cx, key::version_control::STAGE),
                    t(cx, key::version_control::STAGE_HUNK_TOOLTIP),
                    GitHunkOperation::Stage,
                ))
                .child(
                    action_button(
                        "restore-hunk",
                        t(cx, key::common::RESTORE),
                        if is_created_file {
                            t(cx, key::version_control::RESTORE_HUNK_NEW_FILE_TOOLTIP)
                        } else {
                            t(cx, key::version_control::RESTORE_HUNK_TOOLTIP)
                        },
                        GitHunkOperation::Restore,
                    )
                    .disabled(is_created_file),
                )
                .into_any_element(),
            ProjectDiffKind::Staged => controls
                .child(action_button(
                    "unstage-hunk",
                    t(cx, key::version_control::UNSTAGE),
                    t(cx, key::version_control::UNSTAGE_HUNK_TOOLTIP),
                    GitHunkOperation::Unstage,
                ))
                .into_any_element(),
        }
    }
}

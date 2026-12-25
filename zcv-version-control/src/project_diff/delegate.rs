use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    AnyElement, App, Div, Empty, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Styled, WeakEntity, Window, div, px,
};
use zcv_actions::{ExpandExcerpts, ExpandExcerptsDown, ExpandExcerptsUp};
use zcv_editor::{DiffHunkDelegate, Editor, EditorHunk, ExcerptGap, HunkControlTarget};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_keymap::display_shortcut;
use zcv_multi_buffer::{DiffHunkSource, ExcerptSnapshot, MultiBufferSnapshot};
use zcv_project::ProjectDiffKind;
use zcv_theme::{color, scale, typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, Surface, SvgIcon};

use super::DiffView;

pub(super) const EXPAND_STEP: usize = 10;

pub(super) struct ProjectDiffHunkDelegate {
    pub(super) view: WeakEntity<DiffView>,
}

/// 差异块操作条与代码行共享高度，外框不再叠加纵向内边距。
fn inline_action_bar(height: Pixels, cx: &App) -> (Div, Pixels) {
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
        let button =
            |id: &'static str, icon: Option<&'static str>, title: String, lines: Range<usize>| {
                let view = self.view.clone();
                let excerpt = excerpt.clone();
                let upwards = gap.end < gap.total && lines.end >= gap.end;
                let button = match icon {
                    Some(icon) => Button::icon_text((id, row), icon, title),
                    None => Button::text((id, row), title),
                };
                button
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
        let title = if compact {
            format!("展开 {n} 行")
        } else if gap.start == 0 {
            format!("展开至顶部 ({n} 行)")
        } else if gap.end == gap.total {
            format!("展开至末尾 ({n} 行)")
        } else {
            format!("展开全部 ({n} 行)")
        };
        let all = button(
            "expand-all",
            Some("icons/expand_vertical.svg"),
            title,
            gap.start..gap.end,
        );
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
                button(
                    "expand-down",
                    Some("icons/expand_down.svg"),
                    format!("向下 {EXPAND_STEP} 行"),
                    down,
                )
                .label(format!("向下展开 {EXPAND_STEP} 行"))
                .shortcut(display_shortcut(&ExpandExcerptsDown, cx)),
            );
        }
        if gap.end < gap.total {
            let up = gap.end - EXPAND_STEP..gap.end;
            bar = bar.child(
                button(
                    "expand-up",
                    Some("icons/expand_up.svg"),
                    format!("向上 {EXPAND_STEP} 行"),
                    up,
                )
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
            bar.child(
                button("expand-scope", None, "补齐作用域".to_owned(), scope).label(scope_hint),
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
        _sticky: bool,
        _row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let view = self.view.upgrade()?;
        let colors = *color::current(cx);
        let reason = view.read(cx).document.auto_fold_reason(path).map(|reason| {
            div()
                .text_size(typography::ui_sm(typography::ui_size(cx)))
                .text_color(colors.text_muted)
                .whitespace_nowrap()
                .child(format!("{reason} · 已自动折叠"))
        });
        let summary = view.read(cx).file_annotation_summary(path, cx);
        let badge = if summary.pending > 0 || summary.needs_review > 0 {
            let (text, tint) = match (summary.pending, summary.needs_review) {
                (p, r) if p > 0 && r > 0 => {
                    (format!("待处理 {p} · 待验收 {r}"), colors.status_warning)
                }
                (_, r) if r > 0 => (format!("待验收 {r}"), colors.status_warning),
                (p, _) => (format!("待处理 {p}"), colors.accent),
            };
            Some(
                div()
                    .debug_selector(|| "project-diff-header-annotations".into())
                    .text_size(typography::ui_sm(typography::ui_size(cx)))
                    .text_color(tint)
                    .whitespace_nowrap()
                    .child(text),
            )
        } else {
            None
        };
        if reason.is_none() && badge.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap(scale::S2)
                .children(reason)
                .children(badge)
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
            ProjectDiffKind::Conflict => Empty.into_any_element(),
            ProjectDiffKind::Unstaged => {
                let annotate_view = self.view.clone();
                let annotate_hunk = hunk_source.clone();
                let annotate_button = Button::text(("annotate-hunk", row), "标注")
                    .inline_height(button_height)
                    .label("为此变更块添加标注")
                    .on_click(move |_event, window, cx| {
                        let _ = annotate_view.update(cx, |view, cx| {
                            view.annotate_hunk(annotate_hunk.clone(), window, cx);
                        });
                    });
                controls
                    .child(annotate_button)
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
                    .into_any_element()
            }
            ProjectDiffKind::Staged => controls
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

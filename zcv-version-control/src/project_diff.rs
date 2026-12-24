//! 已暂存/未暂存变更的多文件编辑器。
//!
//! GitStore 的状态快照决定文件集合，Project/BufferStore 继续拥有真实文件文档，MultiBuffer 只组合这些文档。
//! 点击版本管理条目时按分组复用对应 Item 并定位文件，不为 Git 状态建立界面侧副本。

use std::{
    any::TypeId,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AnyElement, AnyEntity, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ParentElement, Pixels, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window,
    div, prelude::*, px,
};
use zcv_actions::{
    DeployDocumentFind, DeployDocumentReplace, ExpandExcerpts, ExpandExcerptsDown,
    ExpandExcerptsUp, NextHunk, NextUnreviewedHunk, PrevHunk, PrevUnreviewedHunk,
    ToggleFileReviewed, ToggleHunkReviewed,
};
use zcv_editor::{
    DiffHunkDelegate, Editor, EditorEvent, EditorHunk, ExcerptGap, FileDisplay, HunkControlTarget,
};
use zcv_find::{FindBar, FindBarBinding, FindBarConfig, FindBarPresentation};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_keymap::display_shortcut;
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{
    DiffHunkSource, ExcerptLocation, ExcerptSnapshot, MultiBuffer, MultiBufferSnapshot, PathOrder,
    ResolvedDiffHunk,
};
use zcv_path::AbsolutePathBuf;
use zcv_project::{
    DiffGrouping, FileSaveConflictPolicy, GitStoreEvent, Project, ProjectDiffKind,
    ProjectDiffSource,
};
use zcv_text::{Line, Snapshot};
use zcv_theme::{color, scale, typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, Divider, Surface, SvgIcon};
use zcv_workspace::{
    DefaultPage, Item, ItemEvent, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation,
    PaneToolbarItemView, SearchableItemHandle, SerializedItemProvider, SerializedPaneItem,
    Workspace,
};
pub(crate) mod classify;
mod document;
mod review;
use document::{DiffDocument, FileContent};
use review::{ReviewProgress, ReviewState};

const PROJECT_DIFF_SERIALIZED_KIND: &str = "project-diff";
struct ProjectDiffHunkDelegate {
    view: WeakEntity<DiffView>,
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
}

const EXPAND_STEP: usize = 10;

fn scope_expansion(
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

        match kind {
            ProjectDiffKind::Conflict => gpui::Empty.into_any_element(),
            ProjectDiffKind::Unstaged => {
                let stage_view = self.view.clone();
                let stage_hunk = hunk_source.clone();
                let restore_view = self.view.clone();
                let restore_hunk = hunk_source.clone();
                controls
                    .child(review_button)
                    .child(
                        Button::text(("stage-hunk", row), "暂存")
                            .inline_height(button_height)
                            .label("暂存此变更块")
                            .on_click(move |_event, _window, cx| {
                                let _ = stage_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        stage_hunk.clone(),
                                        GitHunkOperation::Stage,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .child(
                        Button::text(("restore-hunk", row), "重做")
                            .inline_height(button_height)
                            .label(if is_created_file {
                                "新建文件不能重做单个变更块"
                            } else {
                                "用暂存区内容重做此变更块"
                            })
                            .disabled(is_created_file)
                            .on_click(move |_event, _window, cx| {
                                let _ = restore_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        restore_hunk.clone(),
                                        GitHunkOperation::Restore,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .into_any_element()
            }
            ProjectDiffKind::Staged => {
                let unstage_view = self.view.clone();
                let unstage_hunk = hunk_source.clone();
                controls
                    .child(review_button)
                    .child(
                        Button::text(("unstage-hunk", row), "取消暂存")
                            .inline_height(button_height)
                            .label("取消暂存此变更块")
                            .on_click(move |_event, _window, cx| {
                                let _ = unstage_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        unstage_hunk.clone(),
                                        GitHunkOperation::Unstage,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

fn resolved_hunk_visual_lines(resolved: &ResolvedDiffHunk) -> Range<usize> {
    match &resolved.old_range {
        Some(old) => {
            let start = old.start.min(resolved.hunk.range.start);
            let end = old.end.max(resolved.hunk.range.end);
            start..end
        }
        None => resolved.hunk.range.clone(),
    }
}

fn diff_title(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "已暂存更改",
        ProjectDiffKind::Unstaged => "未暂存更改",
        ProjectDiffKind::Conflict => "冲突解决",
    }
}

fn diff_icon(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "icons/lock.svg",
        ProjectDiffKind::Unstaged => "icons/diff.svg",
        ProjectDiffKind::Conflict => "icons/warning.svg",
    }
}

fn serialized_diff_kind(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "staged",
        ProjectDiffKind::Unstaged => "unstaged",
        ProjectDiffKind::Conflict => "conflict",
    }
}

fn deserialize_diff_kind(name: &str) -> Option<ProjectDiffKind> {
    match name {
        "staged" => Some(ProjectDiffKind::Staged),
        "unstaged" => Some(ProjectDiffKind::Unstaged),
        "conflict" => Some(ProjectDiffKind::Conflict),
        _ => None,
    }
}

#[derive(Clone)]
enum DiffViewEvent {
    Editor(EditorEvent),
    RepositoryChanged,
    DocumentChanged,
    NavigationRequested,
}

/// 显式导航请求可早于仓库发现；确定仓库后只属于该范围。
struct PendingNavigation {
    path: PathBuf,
    repository: Option<PathBuf>,
}

struct DiffView {
    kind: ProjectDiffKind,
    project: Entity<Project>,
    empty_focus: FocusHandle,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    document: DiffDocument,
    review: ReviewProgress,
    pending_navigation: Option<PendingNavigation>,
    /// 本差异视图的搜索会话：查询、匹配选项、可见性与替换开关由它唯一持有。
    find_bar: Entity<FindBar>,
    _subscriptions: Vec<Subscription>,
}

/// 项目差异的工具栏视图。
///
/// 作为 Pane 工具项存在：活动 Item 是本差异视图时显示文件折叠和集合搜索，否则隐藏；
/// 搜索目标解析为差异视图暴露的内层编辑器。
pub(crate) struct ProjectDiffControls {
    active_view: Option<Entity<DiffView>>,
    binding: FindBarBinding,
    subscription: Option<Subscription>,
}

impl ProjectDiffControls {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|controls, cx| controls.binding.clear(cx))
            .detach();
        Self {
            active_view: None,
            binding: FindBarBinding::default(),
            subscription: None,
        }
    }
}

impl ProjectDiffControls {
    fn sync_binding(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        let active = self.active_view.as_ref().and_then(|view| {
            let target = view.read(cx).as_searchable(view, cx)?.downgrade();
            Some((view.read(cx).find_bar.clone(), target))
        });
        self.binding.set_active(active, window, cx);
        if self.active_view.is_some() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

impl EventEmitter<PaneToolbarItemEvent> for ProjectDiffControls {}

impl PaneToolbarItemView for ProjectDiffControls {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_view = item.and_then(|item| item.act_as::<DiffView>(cx));
        self.subscription = self.active_view.as_ref().map(|view| {
            cx.observe_in(view, window, |controls, _, window, cx| {
                let location = controls.sync_binding(window, cx);
                cx.emit(PaneToolbarItemEvent::ChangeLocation(location));
                cx.notify();
            })
        });
        self.sync_binding(window, cx)
    }
}

impl Render for ProjectDiffControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.active_view.clone() else {
            return gpui::Empty.into_any_element();
        };
        let (folding, find_bar, kind, summary) = {
            let view = view.read(cx);
            let folding =
                zcv_editor::file_folding_button("project-diff-expansion", &view.editor, cx);
            let summary = view.review.overall_summary(&view.document, cx);
            (folding, view.find_bar.clone(), view.kind, summary)
        };
        let review_controls =
            (kind != ProjectDiffKind::Conflict && summary.total_hunks > 0).then(|| {
                let colors = *color::current(cx);
                let progress_text = if summary.stale_hunks > 0 {
                    format!(
                        "已审 {}/{} · 待复审 {}",
                        summary.reviewed_hunks, summary.total_hunks, summary.stale_hunks
                    )
                } else {
                    format!("已审 {}/{}", summary.reviewed_hunks, summary.total_hunks)
                };
                let remaining = summary.unreviewed_or_stale();
                let prev_view = view.downgrade();
                let next_view = view.downgrade();
                let prev_shortcut = display_shortcut(&PrevUnreviewedHunk, cx);
                let next_shortcut = display_shortcut(&NextUnreviewedHunk, cx);
                let text_color = if summary.stale_hunks > 0 {
                    colors.status_warning
                } else if remaining == 0 {
                    colors.status_success
                } else {
                    colors.text_muted
                };
                div()
                    .debug_selector(|| "project-diff-review-controls".into())
                    .flex()
                    .items_center()
                    .gap(scale::S2)
                    .child(
                        div()
                            .px(scale::S2)
                            .text_size(typography::ui_sm(typography::ui_size(cx)))
                            .text_color(text_color)
                            .whitespace_nowrap()
                            .child(progress_text),
                    )
                    .child(
                        Button::icon("project-diff-prev-unreviewed", "icons/chevron_up.svg")
                            .size(ButtonSize::Compact)
                            .disabled(remaining == 0)
                            .label(if remaining == 0 {
                                "全部变更块已审完"
                            } else {
                                "上一个未审变更块"
                            })
                            .shortcut(prev_shortcut)
                            .on_click(move |_, _, cx| {
                                if let Some(view) = prev_view.upgrade() {
                                    view.update(cx, |view, cx| {
                                        view.navigate_hunk(false, true, cx);
                                    });
                                }
                            }),
                    )
                    .child(
                        Button::icon("project-diff-next-unreviewed", "icons/chevron_down.svg")
                            .size(ButtonSize::Compact)
                            .disabled(remaining == 0)
                            .label(if remaining == 0 {
                                "全部变更块已审完"
                            } else {
                                "下一个未审变更块"
                            })
                            .shortcut(next_shortcut)
                            .on_click(move |_, _, cx| {
                                if let Some(view) = next_view.upgrade() {
                                    view.update(cx, |view, cx| {
                                        view.navigate_hunk(true, true, cx);
                                    });
                                }
                            }),
                    )
            });
        let separator = |cx: &App| {
            div()
                .h(scale::S16)
                .flex()
                .items_center()
                .child(Divider::vertical_subtle(cx))
        };
        div()
            .debug_selector(|| "project-diff-file-tools".into())
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .gap(scale::S4)
            .child(folding)
            .when_some(review_controls, |container, controls| {
                container
                    .child(separator(cx))
                    .child(controls)
                    .child(separator(cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "collection-find-region".into())
                    .child(find_bar.update(cx, |bar, cx| bar.render(window, cx))),
            )
            .into_any_element()
    }
}

impl DiffView {
    fn expand_current(&mut self, up: bool, down: bool, cx: &mut Context<Self>) {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let editor = self.editor.read(cx);
        let Ok(offset) = snapshot.anchor_offset(&editor.cursor_anchor()) else {
            return;
        };
        let Some(excerpt) = snapshot
            .logical_excerpt_at_output_offset(offset)
            .or_else(|| snapshot.last_excerpt())
        else {
            return;
        };
        if editor.is_file_folded(excerpt.file_path(), cx) {
            return;
        }
        let (lines, total) = snapshot.excerpt_lines(&excerpt);
        let start = if up {
            lines.start.saturating_sub(EXPAND_STEP)
        } else {
            lines.start
        };
        let end = if down {
            (lines.end + EXPAND_STEP).min(total)
        } else {
            lines.end
        };
        if start < lines.start || end > lines.end {
            self.document
                .expand(&excerpt, start..end, start < lines.start, cx);
        }
    }

    fn resolve_conflict_for_path(
        &mut self,
        path: &Path,
        conflict_index: usize,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) {
        let result = self.project.update(cx, |project, cx| {
            project.resolve_conflict(path, conflict_index, choice, cx)
        });
        if let Err(error) = result {
            cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                "保存冲突解决结果失败：{error:#}"
            ))));
            return;
        }
        self.document.sync_conflict_projection(cx);
        cx.notify();
    }

    fn new(kind: ProjectDiffKind, project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let weak_view = cx.weak_entity();
        let empty_focus = cx.focus_handle();
        let multi_buffer = match kind {
            ProjectDiffKind::Staged => cx.new(MultiBuffer::empty_tree_ordered_read_only),
            ProjectDiffKind::Unstaged | ProjectDiffKind::Conflict => {
                cx.new(MultiBuffer::empty_tree_ordered)
            }
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer.clone(), cx);
            editor.set_diff_hunks_expanded_by_default(true, cx);
            editor.set_diff_hunk_delegate(
                Some(Arc::new(ProjectDiffHunkDelegate {
                    view: weak_view.clone(),
                })),
                cx,
            );
            editor
        });
        let git_store = project.read(cx).git_store();
        let source = cx.new(|cx| ProjectDiffSource::new(kind, project.clone(), cx));
        let grouping = git_store.read(cx).diff_grouping();
        let own = cx.entity();
        let subscriptions = vec![
            cx.observe(&grouping, |view, grouping, cx| {
                view.document.set_grouping(*grouping.read(cx), cx);
            }),
            cx.subscribe(&source, |view, _, _, cx| view.refresh_files(cx)),
            cx.subscribe(&own, |view, _, event, cx| {
                if matches!(event, DiffViewEvent::DocumentChanged) {
                    view.sync_file_display(cx);
                }
            }),
            // diff hunk 在后台完成后由 MultiBuffer 重新物化 excerpts；
            // 此时重试待定位路径，避免首次点击只能停在默认的第一个文件，第二次点击才生效。
            cx.observe(&multi_buffer, |view, _, cx| view.sync_file_display(cx)),
            cx.subscribe(&editor, |view, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferFoldChanged) {
                    view.document.sync_auto_folds(cx);
                }
                if matches!(
                    event,
                    EditorEvent::SelectionsChanged
                        | EditorEvent::DiffHunksExpandedChanged
                        | EditorEvent::BufferFoldChanged
                ) {
                    cx.notify();
                }
                cx.emit(DiffViewEvent::Editor(event.clone()));
            }),
            cx.subscribe(&git_store, |view, _, event, cx| match event {
                GitStoreEvent::Head => {
                    view.editor
                        .update(cx, |editor, cx| editor.reset_diff_hunk_expansion_state(cx));
                }
                GitStoreEvent::ActiveRepositoryChanged => {
                    cx.emit(DiffViewEvent::RepositoryChanged);
                }
                GitStoreEvent::HunkOperationFailed(message) => {
                    cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                        "变更块操作失败：{message}"
                    ))));
                }
                GitStoreEvent::Repositories
                | GitStoreEvent::RepositoryDiscoveryChanged
                | GitStoreEvent::Statuses
                | GitStoreEvent::RevisionSupportChanged
                | GitStoreEvent::StatusRefreshFinished
                | GitStoreEvent::WorktreeChanged(_)
                | GitStoreEvent::JobsUpdated
                | GitStoreEvent::Committed(_)
                | GitStoreEvent::CommitFailed(_, _)
                | GitStoreEvent::Uncommitted(_, _)
                | GitStoreEvent::UncommitFailed(_, _)
                | GitStoreEvent::PathOperationFailed(_)
                | GitStoreEvent::RevisionLoadFailed(_)
                | GitStoreEvent::StatusScanFailed(_) => {}
            }),
        ];
        let language_registry = project.read(cx).language_registry();
        let mut view = Self {
            kind,
            project: project.clone(),
            empty_focus,
            editor: editor.clone(),
            multi_buffer: multi_buffer.clone(),
            document: DiffDocument::new(
                project.clone(),
                source,
                editor.clone(),
                multi_buffer.clone(),
                cx,
            ),
            review: ReviewProgress::default(),
            pending_navigation: None,
            find_bar: cx.new(move |cx| {
                FindBar::new(
                    FindBarConfig {
                        id_prefix: "project-diff",
                        key_context: "ProjectDiffFindBar",
                        query_placeholder: "在差异视图中查找",
                        replace_placeholder: "替换为…",
                        presentation: FindBarPresentation::Persistent,
                    },
                    language_registry,
                    cx,
                )
            }),
            _subscriptions: subscriptions,
        };
        view.document.set_grouping(*grouping.read(cx), cx);
        view.refresh_files(cx);
        view
    }

    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let previous_repository = self.document.file_list().repository.clone();
        self.document.refresh_files(cx);
        if self.document.file_list().repository != previous_repository {
            self.review.clear();
        }
        self.reconcile_review_progress(cx);
        self.reconcile_pending_navigation(cx);
        self.sync_file_display(cx);
    }

    fn reconcile_review_progress(&mut self, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        self.review.reconcile(&self.document, cx);
        // diff 计算完成或变更块集合变化时通知观察者（如工具栏审查进度与按钮）刷新。
        cx.notify();
    }

    fn toggle_hunk_reviewed(&mut self, source: DiffHunkSource, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        let current = self.review.hunk_state(&source, &self.document, cx);
        let mark_reviewed = current != ReviewState::Reviewed;
        if self
            .review
            .set_hunk_reviewed(&source, mark_reviewed, &self.document, cx)
        {
            cx.notify();
        }
    }

    fn toggle_file_reviewed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        let summary = self.review.file_summary(path, &self.document, cx);
        let mark_reviewed = summary.file_state() != ReviewState::Reviewed;
        if self
            .review
            .set_file_reviewed(path, mark_reviewed, &self.document, cx)
        {
            cx.notify();
        }
    }

    fn current_cursor_line(&self, cx: &mut Context<Self>) -> Option<usize> {
        let anchor = self.editor.read(cx).cursor_anchor();
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let offset = snapshot.projected_anchor_offset(&anchor).ok()??;
        snapshot.byte_to_line(offset).ok().map(Line::get)
    }

    fn toggle_current_hunk_reviewed(&mut self, cx: &mut Context<Self>) {
        let Some(cursor_line) = self.current_cursor_line(cx) else {
            return;
        };
        let resolved = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx))
            .resolved_diff_hunks();
        let target = resolved.into_iter().find_map(|(_, item)| {
            let lines = resolved_hunk_visual_lines(&item);
            let contains = if lines.is_empty() {
                cursor_line == lines.start
            } else {
                lines.contains(&cursor_line)
            };
            contains.then_some(item.source)
        });
        if let Some(source) = target {
            self.toggle_hunk_reviewed(source, cx);
        }
    }

    fn toggle_active_file_reviewed(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.active_path(cx) {
            self.toggle_file_reviewed(&path, cx);
        }
    }

    fn navigate_hunk(
        &mut self,
        forward: bool,
        unreviewed_only: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.kind == ProjectDiffKind::Conflict {
            return false;
        }
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut targets: Vec<(Range<usize>, DiffHunkSource)> = snapshot
            .resolved_diff_hunks()
            .into_iter()
            .filter_map(|(_, item)| {
                if unreviewed_only
                    && self.review.hunk_state(&item.source, &self.document, cx)
                        == ReviewState::Reviewed
                {
                    return None;
                }
                Some((resolved_hunk_visual_lines(&item), item.source))
            })
            .collect();
        if targets.is_empty() {
            return false;
        }
        targets.sort_by_key(|(lines, _)| lines.start);
        let cursor_line = self.current_cursor_line(cx).unwrap_or(0);
        let chosen = if forward {
            targets
                .iter()
                .find(|(lines, _)| lines.start > cursor_line)
                .or_else(|| targets.first())
        } else {
            targets
                .iter()
                .rev()
                .find(|(lines, _)| lines.start < cursor_line)
                .or_else(|| targets.last())
        };
        let Some((target_lines, source)) = chosen else {
            return false;
        };
        let target_path = self
            .document
            .diff_for_buffer(source.buffer_id, cx)
            .map(|subscription| subscription.diff.read(cx).path().clone());
        if let Some(path) = target_path {
            self.editor.update(cx, |editor, cx| {
                if editor.is_file_folded(&path, cx) {
                    editor.set_file_folded(&path, false, cx);
                }
            });
        }
        let target_line = target_lines
            .start
            .min(snapshot.line_count().saturating_sub(1));
        let Ok(offset) = snapshot.line_start_byte(Line::new(target_line)) else {
            return false;
        };
        let offset = offset.get();
        self.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx)
        });
        cx.notify();
        true
    }

    fn reconcile_pending_navigation(&mut self, cx: &App) {
        let Some(request) = &mut self.pending_navigation else {
            return;
        };
        let store = self.project.read(cx).git_store();
        let store = store.read(cx);
        let scope_changed = match (&request.repository, store.active_repository_workdir()) {
            (Some(expected), active) => active != Some(expected.as_path()),
            (None, Some(active)) if request.path.starts_with(active) => {
                request.repository = Some(active.to_path_buf());
                false
            }
            (None, Some(_)) => true,
            (None, None) => store.repository_discovery().ready().is_some(),
        };
        let members_known = store
            .active_repository_status()
            .and_then(|state| state.ready())
            .is_some();
        if scope_changed || (members_known && self.document.content(&request.path).is_none()) {
            self.pending_navigation = None;
        }
    }

    /// 把打开请求中的 Deleted 片段换算为工作区文件中的合法定位行列（0-based）。
    ///
    /// Deleted 片段的内容来自 Git 修订文本，其字节坐标在打开的工作区文件中不存在；
    /// 换算由 MultiBuffer 按投影数据完成（修订行 → hunk → 工作区行 + 列钳制）。
    fn deleted_navigation_target(
        &self,
        location: &ExcerptLocation,
        working_text: &Snapshot,
        cx: &App,
    ) -> Option<(PathBuf, usize, usize)> {
        self.multi_buffer
            .read(cx)
            .deleted_navigation_target(location, working_text, cx)
            .map(|(line, column)| (location.path.clone(), line, column))
    }

    fn toggle_file_staged(
        &mut self,
        path: &Path,
        operation: GitHunkOperation,
        cx: &mut Context<Self>,
    ) {
        let git_store = self.project.read(cx).git_store();
        let path = AbsolutePathBuf::new(path.to_path_buf()).expect("Git 变更路径必须是绝对路径");
        git_store.update(cx, |store, cx| match operation {
            GitHunkOperation::Stage => store.stage_paths(vec![path.clone()], cx),
            GitHunkOperation::Unstage => store.unstage_paths(vec![path], cx),
            GitHunkOperation::Restore => unreachable!("文件复选框不执行工作区还原"),
        });
    }

    /// 执行一个变更块操作。
    ///
    /// 能力由视图在构造与渲染时决定（按钮只在支持该操作的 diff kind 上出现）；
    /// 这里不再把"能力缺失"或"锚点过期"转成要求用户刷新的错误。
    /// 锚点落后由 GitStore 在当前快照上重新解析；对当前快照已无对象的操作是静默空操作。
    fn apply_hunk_action(
        &mut self,
        info: DiffHunkSource,
        operation: GitHunkOperation,
        cx: &mut Context<Self>,
    ) {
        let Some(subscription) = self.document.diff_for_buffer(info.buffer_id, cx) else {
            return;
        };
        let diff = subscription.diff.clone();
        if let Some(range) = info.range {
            if let Some(operations) = diff.read(cx).operations() {
                match operation {
                    GitHunkOperation::Stage if operations.supports_staging() => {
                        operations.stage(diff, vec![range], cx)
                    }
                    GitHunkOperation::Unstage if operations.supports_unstaging() => {
                        operations.unstage(diff, vec![range], cx)
                    }
                    GitHunkOperation::Restore if operations.supports_restore() => {
                        operations.restore(diff, vec![range], cx)
                    }
                    GitHunkOperation::Stage
                    | GitHunkOperation::Unstage
                    | GitHunkOperation::Restore => {}
                }
            }
        } else {
            // 整文件新增块没有行级 hunk：按路径整体暂存/取消暂存。
            let git_store = self.project.read(cx).git_store();
            let path = AbsolutePathBuf::new(diff.read(cx).path().clone())
                .expect("Git 变更路径必须是绝对路径");
            git_store.update(cx, |store, cx| match operation {
                GitHunkOperation::Stage => store.stage_paths(vec![path.clone()], cx),
                GitHunkOperation::Unstage => store.unstage_paths(vec![path], cx),
                GitHunkOperation::Restore => {}
            });
        }
        // 行级操作写入 pending 后由 BufferDiffEvent::DiffChanged 驱动物化；
        // 整文件路径操作由 GitStore 状态事件刷新。
    }

    fn text_active(&self, cx: &App) -> bool {
        self.editor
            .read(cx)
            .excerpt_location(cx)
            .is_some_and(|location| {
                self.active_path(cx).as_ref() == Some(&location.path)
                    && matches!(
                        self.document.content(&location.path),
                        Some(FileContent::Text(_))
                    )
            })
    }

    fn sync_file_display(&mut self, cx: &mut Context<Self>) {
        let entries = self.document.display_entries(cx);
        self.editor.update(cx, |editor, cx| {
            editor.set_file_display(FileDisplay::multiple(entries), cx)
        });
        self.apply_pending_navigation(cx);
    }

    fn move_to_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let repository = self
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_workdir()
            .map(Path::to_path_buf);
        self.pending_navigation = Some(PendingNavigation { path, repository });
        self.sync_file_display(cx);
        cx.emit(DiffViewEvent::NavigationRequested);
        cx.notify();
    }

    fn apply_pending_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.pending_navigation.as_ref() else {
            return;
        };
        let path = &request.path;
        if matches!(
            self.document.content(path),
            None | Some(FileContent::Loading)
        ) {
            return;
        }
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut excerpts = snapshot.excerpts();
        let Some(excerpt) = excerpts.find(|excerpt| excerpt.path() == path) else {
            if matches!(self.document.content(path), Some(FileContent::Text(_)))
                && !self.document.calculated_paths(cx).contains(path)
            {
                return;
            }
            let path = path.clone();
            self.pending_navigation = None;
            self.editor
                .update(cx, |editor, cx| editor.navigate_to_file_block(&path, cx));
            return;
        };
        let offset = excerpt.output_range().start().get();
        self.pending_navigation = None;
        self.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx)
        });
    }
}
impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.document.file_list().files.is_empty() {
            self.empty_focus.clone()
        } else {
            self.editor.read(cx).focus_handle()
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.document.file_list().files.is_empty() {
            DefaultPage::message("当前分组没有变更文件").into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        div()
            .debug_selector({
                let empty = self.document.file_list().files.is_empty();
                move || {
                    if empty {
                        "empty-project-diff-view".into()
                    } else {
                        "project-diff-view".into()
                    }
                }
            })
            .track_focus(&self.empty_focus)
            .key_context("DiffView")
            .on_action({
                let find_bar = self.find_bar.downgrade();
                move |_: &DeployDocumentFind, window, cx| {
                    if let Some(find_bar) = find_bar.upgrade() {
                        find_bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
                    }
                }
            })
            .on_action({
                let find_bar = self.find_bar.downgrade();
                move |_: &DeployDocumentReplace, window, cx| {
                    if let Some(find_bar) = find_bar.upgrade() {
                        find_bar.update(cx, |bar, cx| bar.deploy_replace(window, cx));
                    }
                }
            })
            .on_action(
                cx.listener(|view, _: &ExpandExcerpts, _, cx| view.expand_current(true, true, cx)),
            )
            .on_action(
                cx.listener(|view, _: &ExpandExcerptsUp, _, cx| {
                    view.expand_current(true, false, cx)
                }),
            )
            .on_action(cx.listener(|view, _: &ExpandExcerptsDown, _, cx| {
                view.expand_current(false, true, cx)
            }))
            .on_action(cx.listener(|view, _: &NextHunk, _, cx| {
                view.navigate_hunk(true, false, cx);
            }))
            .on_action(cx.listener(|view, _: &PrevHunk, _, cx| {
                view.navigate_hunk(false, false, cx);
            }))
            .on_action(cx.listener(|view, _: &NextUnreviewedHunk, _, cx| {
                view.navigate_hunk(true, true, cx);
            }))
            .on_action(cx.listener(|view, _: &PrevUnreviewedHunk, _, cx| {
                view.navigate_hunk(false, true, cx);
            }))
            .on_action(cx.listener(|view, _: &ToggleHunkReviewed, _, cx| {
                view.toggle_current_hunk_reviewed(cx);
            }))
            .on_action(cx.listener(|view, _: &ToggleFileReviewed, _, cx| {
                view.toggle_active_file_reviewed(cx);
            }))
            .size_full()
            .bg(color::current(cx).editor_background)
            .child(content)
    }
}

impl Item for DiffView {
    type Event = DiffViewEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        let title = diff_title(self.kind);
        let project = self.project.read(cx);
        let git_store = project.git_store();
        let git_store = git_store.read(cx);
        // 单根项目且活动仓库就是项目根时，根名/仓库名不提供额外消歧信息。
        let show_repository = project.has_multiple_roots()
            || git_store.active_repository_workdir() != project.main_root();
        match git_store.active_repository_name() {
            Some(name) if show_repository => format!("{title} · {name}").into(),
            _ => title.into(),
        }
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some(diff_icon(self.kind).into())
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            DiffViewEvent::Editor(
                EditorEvent::SelectionsChanged | EditorEvent::DocumentChanged,
            ) => emit(ItemEvent::UpdateBreadcrumbs),
            DiffViewEvent::Editor(event) => <Editor as Item>::to_item_events(event, emit),
            DiffViewEvent::RepositoryChanged => emit(ItemEvent::UpdateTab),
            DiffViewEvent::NavigationRequested => emit(ItemEvent::UpdateBreadcrumbs),
            DiffViewEvent::DocumentChanged => emit(ItemEvent::UpdateBreadcrumbs),
        }
    }

    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.pending_navigation
            .as_ref()
            .map(|request| request.path.clone())
            .or_else(|| {
                let editor = self.editor.read(cx);
                editor
                    .active_file_block_path(cx)
                    .or_else(|| editor.excerpt_location(cx).map(|location| location.path))
                    .filter(|path| self.document.content(path).is_some())
            })
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: PROJECT_DIFF_SERIALIZED_KIND.into(),
            state: serde_json::json!({
                "kind": serialized_diff_kind(self.kind),
                "active_path": self.active_path(cx),
            }),
        })
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }

    fn can_save(&self, cx: &App) -> bool {
        self.file_buffers(cx).iter().any(|(source, _)| {
            let source = source.read(cx);
            source.is_dirty() && !source.is_read_only()
        })
    }

    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.document.file_buffers(cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.file_buffers(cx)
            .iter()
            .any(|(source, _)| source.read(cx).is_dirty())
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.file_buffers(cx)
            .into_iter()
            .filter_map(|(source, path)| source.read(cx).has_disk_conflict().then_some(path))
            .collect()
    }

    fn save(
        &mut self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let buffers = self
            .file_buffers(cx)
            .into_iter()
            .filter(|(source, _)| source.read(cx).is_dirty() && !source.read(cx).is_read_only())
            .collect();
        let result = project.update(cx, |project, cx| {
            project.save_file_buffers(buffers, conflict_policy, cx)
        });
        Task::ready(result.map_err(anyhow::Error::from))
    }

    fn reload_conflicted_files(
        &mut self,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let buffers = self
            .file_buffers(cx)
            .into_iter()
            .filter(|(source, _)| source.read(cx).has_disk_conflict())
            .collect();
        project.update(cx, |project, cx| {
            project.reload_conflicted_file_buffers(buffers, cx)
        })
    }

    fn as_searchable(
        &self,
        _self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self.editor.clone()) as Box<dyn SearchableItemHandle>)
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() && self.text_active(cx) {
            Some(self.editor.clone().into())
        } else {
            None
        }
    }
}

/// 从布局恢复 Git 组合文档；
/// 内容和文件集合始终由当前 GitStore 状态重新生成。
pub(super) struct ProjectDiffSerializedItemProvider;

impl SerializedItemProvider for ProjectDiffSerializedItemProvider {
    fn kind(&self) -> &'static str {
        PROJECT_DIFF_SERIALIZED_KIND
    }

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let result = project_diff_state(&state).map(|(kind, active_path)| {
            let view = cx.new(|cx| DiffView::new(kind, project, cx));
            if let Some(path) = active_path {
                view.update(cx, |view, cx| view.move_to_path(path, cx));
            }
            subscribe_to_open_excerpts(&view, window, cx);
            Box::new(view) as Box<dyn ItemHandle>
        });
        Task::ready(result)
    }
}

fn project_diff_state(
    state: &serde_json::Value,
) -> anyhow::Result<(ProjectDiffKind, Option<PathBuf>)> {
    let kind = state
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .and_then(deserialize_diff_kind)
        .ok_or_else(|| anyhow::anyhow!("项目差异标签缺少有效分组"))?;
    let active_path = state
        .get("active_path")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from);
    Ok((kind, active_path))
}

fn subscribe_to_open_excerpts(
    view: &Entity<DiffView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    cx.subscribe_in(view, window, |workspace, view, event, window, cx| {
        let DiffViewEvent::Editor(EditorEvent::OpenExcerptsRequested { locations, .. }) = event
        else {
            return;
        };
        for location in locations {
            // Deleted 片段的内容来自 Git 修订文本，换算为工作区文件的真实行列；
            // 其余片段坐标直接可用，保持字节导航。
            let navigation = workspace.project().update(cx, |project, cx| {
                let Ok(buffer) = project.open_buffer(&location.path, cx) else {
                    return None;
                };
                let text = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
                cx.read_entity(view, |view, cx| {
                    view.deleted_navigation_target(location, &text, cx)
                })
            });
            if let Some((path, line, column)) = navigation {
                workspace.open_path_at_line_column(path, line, column, window, cx);
            } else {
                workspace.open_path_at(
                    location.path.clone(),
                    location.source_range.start().get()..location.source_range.end().get(),
                    window,
                    cx,
                );
            }
        }
    })
    .detach();
}

/// 打开或复用未提交变更 Item，并定位到版本管理面板选择的文件。
pub(crate) fn deploy_at(
    workspace: &mut Workspace,
    kind: ProjectDiffKind,
    path: PathBuf,
    focus_opened_item: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = workspace.active_pane().clone();
    let existing = pane.read(cx).tabs().find_map(|item| {
        item.act_as::<DiffView>(cx)
            .filter(|view| view.read(cx).kind == kind)
    });
    if let Some(existing) = existing {
        let item_id = existing.entity_id();
        pane.update(cx, |pane, cx| pane.activate_tab(item_id, window, cx));
        existing.update(cx, |view, cx| view.move_to_path(path, cx));
        if focus_opened_item {
            window.focus(&existing.read(cx).focus_handle(cx), cx);
        }
        return;
    }

    let project = workspace.project().clone();
    let view = cx.new(|cx| DiffView::new(kind, project, cx));
    view.update(cx, |view, cx| view.move_to_path(path, cx));
    subscribe_to_open_excerpts(&view, window, cx);
    let focus = pane.update(cx, |pane, cx| {
        pane.open_item(Box::new(view), false, window, cx)
    });
    if focus_opened_item {
        window.focus(&focus, cx);
    }
}
#[cfg(test)]
#[path = "project_diff/tests/mod.rs"]
mod tests;

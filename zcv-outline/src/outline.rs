//! 语法大纲面板。
//!
//! 面板持有当前活动编辑器、筛选结果和折叠状态；
//! 语法数据由 `zcv-editor` 提供，行的通用树几何由 `zcv-ui` 提供。

use std::{collections::HashSet, sync::Arc, time::Duration};

use gpui::{
    App, Context, Entity, FocusHandle, Render, Subscription, Task, Window, div, prelude::*,
    uniform_list,
};
use zcv_editor::{Editor, EditorEvent, OutlineEntry, OutlineVersion};
use zcv_i18n::t;
use zcv_language::LanguageRegistry;
use zcv_theme::{color, scale};
use zcv_ui::{
    InputShell, OUTER_INSET, SvgIcon, UniformListScroll, centered_empty_state, content_inset,
};
use zcv_workspace::{Pane, Panel, PanelEvent, Workspace, WorkspaceEvent};

mod outline_item;
mod outline_tree;
use outline_tree::{OutlineRow, OutlineRowKey, OutlineRowKind, has_multiple_files, outline_rows};

/// 当前活动编辑器的大纲数据生命周期。
///
/// 后台增量重算只在 `Ready` 上原地替换快照，不退回 `Loading`，避免编辑期间空态文案反复闪回“正在解析大纲…”。
enum OutlineData {
    NoEditor,
    Loading,
    Ready {
        version: OutlineVersion,
        entries: Vec<Arc<OutlineEntry>>,
    },
}

impl OutlineData {
    fn installed_version(&self) -> Option<OutlineVersion> {
        match self {
            Self::Ready { version, .. } => Some(*version),
            Self::NoEditor | Self::Loading => None,
        }
    }

    fn entries(&self) -> &[Arc<OutlineEntry>] {
        match self {
            Self::Ready { entries, .. } => entries,
            Self::NoEditor | Self::Loading => &[],
        }
    }

    fn empty_message(&self, source: &(impl zcv_i18n::LocaleSource + ?Sized)) -> &'static str {
        let key = match self {
            Self::NoEditor => zcv_i18n::key::outline::NO_EDITOR,
            Self::Loading => zcv_i18n::key::outline::LOADING,
            Self::Ready { entries, .. } if !entries.is_empty() => {
                zcv_i18n::key::outline::NO_MATCHES
            }
            Self::Ready { .. } => zcv_i18n::key::outline::EMPTY,
        };
        t(source, key)
    }
}

/// 当前活动编辑器的大纲面板。
pub struct OutlinePanel {
    focus: FocusHandle,
    active_pane: Entity<Pane>,
    active_editor: Option<Entity<Editor>>,
    editor_subscription: Option<Subscription>,
    search_input: Entity<Editor>,
    _search_subscription: Subscription,
    _workspace_subscription: Subscription,
    _locale_subscription: Subscription,
    /// 当前查询筛选与折叠状态下的可见大纲行缓存（行与是否折叠）。
    visible_rows: Vec<(OutlineRow, bool)>,
    /// 当前可见大纲是否包含层级或可折叠节点；纯平铺列表时不预留左侧折叠箭头槽位。
    has_hierarchy: bool,
    /// 已安装的大纲数据状态。
    data: OutlineData,
    /// 后台重算任务；替换或清空即取消旧任务。
    refresh_task: Option<Task<()>>,
    /// 面板是否可见且被 Dock 激活；不可见时不计算。
    active: bool,
    collapsed_rows: HashSet<OutlineRowKey>,
    scroll: UniformListScroll,
}

/// 组合文档持续变化时合并重算的防抖窗口。
const OUTLINE_REFRESH_DEBOUNCE: Duration = Duration::from_millis(50);

/// 是否需要重建大纲：面板可见，且当前版本与已安装版本不同。
///
/// 滚动、绘制与选择变化只唤醒订阅，不改变版本，因此这里稳定返回 false。
fn outline_refresh_needed(active: bool, version_changed: bool) -> bool {
    active && version_changed
}

impl OutlinePanel {
    pub fn new(
        workspace: Entity<Workspace>,
        initial_pane: Entity<Pane>,
        language_registry: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(move |cx| Editor::single_line(language_registry, cx));
        search_input.update(cx, |editor, cx| {
            editor.set_placeholder_text(t(cx, zcv_i18n::key::outline::FILTER_PLACEHOLDER), cx);
        });
        let locale_subscription = zcv_i18n::observe(cx, |panel, cx| {
            let placeholder = t(cx, zcv_i18n::key::outline::FILTER_PLACEHOLDER);
            panel.search_input.update(cx, |editor, cx| {
                editor.set_placeholder_text(placeholder, cx)
            });
        });
        let search_subscription =
            cx.subscribe(&search_input, |panel, _input, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited { .. }) {
                    // 查询变化只重筛已缓存项，不重新查询语法层。
                    panel.apply_filter(cx);
                }
            });
        let workspace_subscription = cx.subscribe(
            &workspace,
            |panel, _workspace, event: &WorkspaceEvent, cx| match event {
                WorkspaceEvent::ActivePaneChanged { pane }
                | WorkspaceEvent::ActiveItemChanged { pane } => {
                    panel.active_pane = pane.clone();
                    panel.refresh_active_editor(pane, cx);
                }
                WorkspaceEvent::PaneAdded(_) | WorkspaceEvent::PaneRemoved(_) => {}
            },
        );
        let mut panel = Self {
            focus: cx.focus_handle(),
            active_editor: None,
            editor_subscription: None,
            active_pane: initial_pane.clone(),
            search_input,
            _search_subscription: search_subscription,
            _workspace_subscription: workspace_subscription,
            _locale_subscription: locale_subscription,
            visible_rows: Vec::new(),
            has_hierarchy: false,
            data: OutlineData::NoEditor,
            refresh_task: None,
            active: false,
            collapsed_rows: HashSet::new(),
            scroll: UniformListScroll::new(cx.entity_id()),
        };
        panel.refresh_active_editor(&initial_pane, cx);
        panel
    }

    fn refresh_active_editor(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let next_editor = pane
            .read(cx)
            .active_item()
            .and_then(|item| item.act_as::<Editor>(cx));
        let changed = self.active_editor.as_ref().map(Entity::entity_id)
            != next_editor.as_ref().map(Entity::entity_id);
        if changed {
            self.editor_subscription = next_editor.as_ref().map(|editor| {
                // 语义事件唤醒：只监听文档推进，滚动等纯重绘不发布这些事实。
                cx.subscribe(editor, |panel, _editor, event: &EditorEvent, cx| {
                    if matches!(event, EditorEvent::DocumentChanged) {
                        panel.invalidate_outline(cx);
                    }
                })
            });
            self.active_editor = next_editor;
            self.refresh_task = None;
            self.data = if self.active_editor.is_some() {
                OutlineData::Loading
            } else {
                OutlineData::NoEditor
            };
            self.apply_filter(cx);
        }
        self.invalidate_outline(cx);
    }

    /// 订阅唤醒入口：面板可见且失效键变化时，启动后台重算。
    ///
    /// 首次加载（`Loading`）立即计算以减少切换文件时的等待；
    /// 已有快照（`Ready`）上的后续编辑走防抖并在后台静默替换，不触发空态闪烁。
    fn invalidate_outline(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor.clone() else {
            return;
        };
        let version = editor.read(cx).outline_version(cx);
        let version_changed = self.data.installed_version() != Some(version);
        if !outline_refresh_needed(self.active, version_changed) {
            return;
        }
        let debounce = matches!(self.data, OutlineData::Ready { .. });
        let source = editor.read(cx).outline_source(cx);
        let editor_id = editor.entity_id();
        self.refresh_task = Some(cx.spawn(async move |panel, cx| {
            if debounce {
                cx.background_executor()
                    .timer(OUTLINE_REFRESH_DEBOUNCE)
                    .await;
            }
            let entries = cx
                .background_executor()
                .spawn(async move { source.entries() })
                .await;
            panel
                .update(cx, |panel, cx| {
                    panel.install_source_entries(editor_id, version, entries, cx);
                })
                .ok();
        }));
    }

    /// 安装后台重算结果；编辑器已切换或版本已过期时丢弃。
    fn install_source_entries(
        &mut self,
        editor_id: gpui::EntityId,
        version: OutlineVersion,
        entries: Vec<OutlineEntry>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_task = None;
        let same_editor = self
            .active_editor
            .as_ref()
            .is_some_and(|editor| editor.entity_id() == editor_id);
        if !same_editor
            || self
                .active_editor
                .as_ref()
                .map(|editor| editor.read(cx).outline_version(cx))
                != Some(version)
        {
            return;
        }
        self.data = OutlineData::Ready {
            version,
            entries: entries.into_iter().map(Arc::new).collect(),
        };
        self.apply_filter(cx);
    }

    /// 按当前查询在缓存条目上重建行并刷新折叠集合；不访问语法层。
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).text(cx);
        let entries = self.data.entries();
        let tree = has_multiple_files(entries);
        let rows = outline_rows(entries, tree, &query, &self.collapsed_rows);
        let current_keys: HashSet<_> = rows.iter().map(OutlineRow::key).collect();
        self.collapsed_rows.retain(|key| current_keys.contains(key));
        self.visible_rows = outline_tree::visible_rows(&rows, &self.collapsed_rows);
        self.has_hierarchy = self
            .visible_rows
            .iter()
            .any(|(row, _)| row.depth > 0 || row.has_children);
        cx.notify();
    }

    fn toggle_row(&mut self, key: OutlineRowKey, cx: &mut Context<Self>) {
        if !self.collapsed_rows.remove(&key) {
            self.collapsed_rows.insert(key);
        }
        // 展开状态参与目录链自动折叠，折叠后必须重建行而不是只重绘。
        self.apply_filter(cx);
    }
}

impl gpui::EventEmitter<PanelEvent> for OutlinePanel {}

impl Panel for OutlinePanel {
    fn icon() -> &'static str {
        "icons/list_tree.svg"
    }

    fn label(cx: &App) -> &'static str {
        t(cx, zcv_i18n::key::outline::PANEL_LABEL)
    }

    fn persistent_name() -> &'static str {
        "outline"
    }

    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.invalidate_outline(cx);
        } else {
            // 不可见时取消挂起的重算，后台不再为不可见面板占用。
            self.refresh_task = None;
        }
    }
}

impl Render for OutlinePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let search = div()
            .w_full()
            .flex_none()
            .px(OUTER_INSET)
            .pb(scale::S4)
            .child(
                InputShell::new(self.search_input.clone().into_any_element())
                    .on_shell()
                    .leading(SvgIcon::new("icons/magnifying_glass.svg").size(window.rem_size())),
            );
        let rows_len = self.visible_rows.len();
        let list = self.scroll.bind(
            uniform_list(
                "outline-items",
                rows_len,
                cx.processor(|panel, range: std::ops::Range<usize>, window, cx| {
                    let weak_panel = cx.weak_entity();
                    range
                        .map(|index| {
                            let (row, collapsed) = panel.visible_rows[index].clone();
                            let editor = panel.active_editor.clone();
                            let source_editor_id =
                                panel.active_editor.as_ref().map(Entity::entity_id);
                            let pane = panel.active_pane.clone();
                            let highlights = match &row.kind {
                                OutlineRowKind::Symbol(entry) => {
                                    Editor::outline_item_highlights(&entry.item, cx)
                                }
                                OutlineRowKind::Directory { .. } | OutlineRowKind::File { .. } => {
                                    Vec::new()
                                }
                            };
                            let mode = if panel.has_hierarchy {
                                outline_item::OutlineRowMode::Tree { collapsed }
                            } else {
                                outline_item::OutlineRowMode::Flat
                            };
                            let weak_panel_for_toggle = weak_panel.clone();
                            div().w_full().px(OUTER_INSET).child(outline_item::render(
                                row,
                                mode,
                                highlights,
                                window,
                                cx,
                                move |key, cx| {
                                    if let Some(panel) = weak_panel_for_toggle.upgrade() {
                                        panel.update(cx, |panel, cx| panel.toggle_row(key, cx));
                                    }
                                },
                                move |entry, click_count, window, cx| {
                                    if let Some(editor) = editor.clone() {
                                        editor.update(cx, |editor, cx| {
                                            editor.navigate_to_outline_item(&entry.item, cx);
                                        });
                                    }
                                    // 导航只更新源码选择；活动呈现者若为预览等非编辑器 Item，
                                    // 再把同一源码锚点交给它揭示，避免只滚动隐藏的源码编辑器。
                                    let anchor = entry.item.name_range.start;
                                    let active = pane.read(cx).active_item().map(|item| {
                                        (
                                            item.item_id(),
                                            item.boxed_clone(),
                                            item.item_focus_handle(cx),
                                        )
                                    });
                                    let Some((active_id, active_item, focus_handle)) = active
                                    else {
                                        return;
                                    };
                                    let is_source_editor = source_editor_id == Some(active_id);
                                    if !is_source_editor {
                                        active_item.reveal_source_anchor(anchor, cx);
                                    }
                                    // 单击保持焦点在大纲面板，双击才把焦点交给活动呈现者。
                                    if click_count >= 2 {
                                        window.focus(&focus_handle, cx);
                                    }
                                },
                            ))
                        })
                        .collect()
                }),
            )
            .size_full(),
        );

        let content = if rows_len == 0 {
            centered_empty_state(cx)
                .flex_1()
                .px(content_inset(window, cx))
                .child(self.data.empty_message(cx))
                .into_any_element()
        } else {
            list.into_any_element()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context("outline")
            .text_color(colors.text)
            .child(search)
            .child(content)
    }
}

#[cfg(test)]
#[path = "tests/outline_tests.rs"]
mod tests;

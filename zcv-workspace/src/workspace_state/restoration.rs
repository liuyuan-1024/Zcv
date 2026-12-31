//! 布局恢复的结果、源项复用和原记录保护；状态由 Workspace 持有。

use gpui::{App, Context, Entity, Task, Window};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use zcv_ui::{ToastAction, ToastKind};

use super::{Restoration, Workspace};
use crate::{
    ItemHandle, Pane,
    item_provider::{load_file, serialized_item_provider_for_kind},
    layout_state::{self, PanelState, SerializedPane, SerializedPaneGroup, SerializedPaneItem},
    pane_group::{PaneAxis, PaneGroup, PaneGroupNode},
    panel::PanelHandle,
    preview,
};
use zcv_i18n::{fmt, key, t};

impl Workspace {
    pub(super) fn layout_writes_allowed(&self, cx: &App) -> bool {
        match &self.restoration {
            Restoration::Assembling | Restoration::Running(_) => false,
            Restoration::Complete { protected_layout } => {
                protected_layout.as_ref() != Some(&self.layout_path(cx))
            }
        }
    }

    pub(super) fn finish_restoration(
        &mut self,
        path: PathBuf,
        errors: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if errors.is_empty() {
            self.restoration = Restoration::Complete {
                protected_layout: None,
            };
            return;
        }
        self.restoration = Restoration::Complete {
            protected_layout: Some(path),
        };
        log::warn!("event=工作区布局恢复失败 failures={}", errors.len());
        let joined = errors.join(t(cx, key::workspace::ERROR_SEPARATOR));
        self.show_toast(
            ToastKind::Error,
            fmt::workspace::layout_restore_failed(cx, joined),
            vec![Self::reset_layout_action(cx)],
            None,
            cx,
        );
    }

    fn reset_layout_action(cx: &Context<Self>) -> ToastAction {
        let workspace = cx.weak_entity();
        ToastAction::new(t(cx, key::workspace::RESET_LAYOUT), move |_, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                if let Err(error) = workspace.reset_layout(cx) {
                    log::error!("event=工作区布局重置失败");
                    workspace.show_toast(
                        ToastKind::Error,
                        fmt::workspace::reset_layout_failed(cx, format_args!("{error:#}")),
                        vec![Self::reset_layout_action(cx)],
                        None,
                        cx,
                    );
                }
            });
        })
    }

    fn reset_layout(&mut self, cx: &App) -> anyhow::Result<()> {
        self._layout_save_task.take();
        let path = self.layout_path(cx);
        layout_state::save(&path, &self.capture_layout(cx))?;
        if let Restoration::Complete { protected_layout } = &mut self.restoration
            && protected_layout.as_ref() == Some(&path)
        {
            *protected_layout = None;
        }
        Ok(())
    }

    pub(super) fn restore_center(
        &mut self,
        state: &SerializedPaneGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Vec<String>> {
        let mut initial_pane = Some(self.active_pane.clone());
        let mut pane_states = Vec::new();
        let root =
            self.build_restored_member(state, &mut initial_pane, &mut pane_states, window, cx);
        self.center = PaneGroup::with_root(root);
        self.sync_center_split_states(cx);

        let tasks: Vec<Task<Vec<String>>> = pane_states
            .into_iter()
            .map(|(pane, pane_state)| {
                self.restore_pane_items(pane, pane_state.items, pane_state.active_item, window, cx)
            })
            .collect();
        cx.spawn_in(window, async move |workspace, cx| {
            let mut errors = Vec::new();
            for task in tasks {
                errors.extend(task.await);
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                for pane in workspace.center.panes().into_iter().rev() {
                    if pane.read(cx).is_empty() {
                        workspace.remove_pane(&pane, window, cx);
                    }
                }
            });
            errors
        })
    }

    fn build_restored_member(
        &mut self,
        state: &SerializedPaneGroup,
        initial_pane: &mut Option<Entity<Pane>>,
        pane_states: &mut Vec<(Entity<Pane>, SerializedPane)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneGroupNode {
        match state {
            SerializedPaneGroup::Pane(serialized) => {
                let pane = initial_pane
                    .take()
                    .unwrap_or_else(|| self.create_pane(window, cx));
                pane_states.push((pane.clone(), serialized.clone()));
                PaneGroupNode::Pane(pane)
            }
            SerializedPaneGroup::Axis {
                axis,
                members,
                flexes,
            } => {
                let built: Vec<PaneGroupNode> = members
                    .iter()
                    .map(|child| {
                        self.build_restored_member(child, initial_pane, pane_states, window, cx)
                    })
                    .collect();
                if built.len() == 1 {
                    return built.into_iter().next().unwrap();
                }
                PaneGroupNode::Axis(PaneAxis::load(
                    (*axis).into(),
                    built,
                    (!flexes.is_empty()).then(|| flexes.clone()),
                ))
            }
        }
    }

    pub(super) fn restore_pane_items(
        &mut self,
        pane: Entity<Pane>,
        items: Vec<SerializedPaneItem>,
        active: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Vec<String>> {
        let project = self.project.clone();
        let mut files = HashMap::new();
        let mut custom = Vec::new();
        let mut errors = Vec::new();
        for (index, item) in items.iter().enumerate() {
            match item {
                SerializedPaneItem::File(path) | SerializedPaneItem::Preview(path) => {
                    files
                        .entry(path.clone())
                        .or_insert_with(|| load_file(path.clone(), project.clone(), cx));
                }
                SerializedPaneItem::Custom { kind, state } => {
                    if let Some(provider) = serialized_item_provider_for_kind(kind, cx) {
                        custom.push((
                            index,
                            kind.clone(),
                            provider.restore(state.clone(), project.clone(), window, cx),
                        ));
                    } else {
                        errors.push(format!("标签类型没有已注册的恢复工厂：{kind}"));
                    }
                }
            }
        }
        cx.spawn_in(window, async move |workspace, cx| {
            let mut loaded_files = HashMap::new();
            for (path, task) in files {
                match task.await {
                    Ok(file) => {
                        loaded_files.insert(path, file);
                    }
                    Err(error) => {
                        errors.push(format!("恢复文件 {} 失败：{error:#}", path.display()))
                    }
                }
            }
            let mut custom_items = HashMap::new();
            for (index, kind, task) in custom {
                match task.await {
                    Ok(item) => {
                        custom_items.insert(index, item);
                    }
                    Err(error) => errors.push(format!("恢复 {kind} 标签失败：{error:#}")),
                }
            }
            let mut sources: HashMap<PathBuf, Box<dyn ItemHandle>> = HashMap::new();
            let mut restored = vec![None; items.len()];
            for (index, descriptor) in items.iter().enumerate() {
                let result = workspace.update_in(cx, |workspace, window, cx| {
                    if !workspace.center.contains(&pane) {
                        return None;
                    }
                    let context = workspace.preview_context(cx);
                    pane.update(cx, |pane, cx| {
                        let item = match descriptor {
                            SerializedPaneItem::File(path) | SerializedPaneItem::Preview(path) => {
                                if !sources.contains_key(path) {
                                    let file = loaded_files.remove(path)?;
                                    sources.insert(
                                        path.clone(),
                                        preview::source_for_file(pane, file, cx),
                                    );
                                }
                                sources.get(path)?.boxed_clone()
                            }
                            SerializedPaneItem::Custom { .. } => custom_items.remove(&index)?,
                        };
                        match descriptor {
                            SerializedPaneItem::Preview(path) => {
                                if preview::open_persistent_preview(
                                    pane, item, &context, window, cx,
                                )
                                .is_none()
                                {
                                    errors.push(format!(
                                        "文件没有可恢复的标签页预览：{}",
                                        path.display()
                                    ));
                                    return None;
                                }
                            }
                            _ => {
                                pane.open_item(item, false, window, cx);
                            }
                        }
                        pane.active_item().map(ItemHandle::item_id)
                    })
                });
                match result {
                    Ok(id) => restored[index] = id,
                    Err(_) => return errors,
                }
            }
            if let Some(item) = active
                .and_then(|index| restored.get(index))
                .copied()
                .flatten()
            {
                let _ = workspace.update_in(cx, |_, window, cx| {
                    pane.update(cx, |pane, cx| pane.activate_tab(item, window, cx))
                });
            }
            errors
        })
    }

    pub(super) fn restore_panels(
        &mut self,
        states: &[PanelState],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let panels: Vec<Arc<dyn PanelHandle>> =
            [&self.left_dock, &self.right_dock, &self.bottom_dock]
                .iter()
                .flat_map(|dock| dock.read(cx).panels().iter().cloned())
                .collect();
        for state in states {
            if let Some(panel) = panels
                .iter()
                .find(|panel| panel.persistent_name() == state.name)
            {
                if let Err(error) = panel.restore_state(state.data.clone(), window, cx) {
                    errors.push(format!("恢复面板 {} 失败：{error:#}", state.name));
                }
            } else {
                errors.push(format!("面板尚未注册：{}", state.name));
            }
        }
        errors
    }
}

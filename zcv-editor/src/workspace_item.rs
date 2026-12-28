//! Editor 的 Workspace Item 能力。

use std::{
    any::TypeId,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{AnyEntity, App, AppContext, Context, Entity, SharedString, Task, Window};
use zcv_multi_buffer::{MultiBuffer, MultiBufferAnchor};
use zcv_project::{FileSaveConflictPolicy, Project};
use zcv_workspace::{BreadcrumbSymbol, Item, ItemEvent, SearchableItemHandle};

use crate::{Editor, EditorEvent, view::NAVIGATION_TOP_OFFSET};

impl Item for Editor {
    type Event = EditorEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        // 标题归文档模型所有：显式标题 → 文件路径 → 内容首行 → DEFAULT_TITLE。
        if self.is_single_default_page(cx) {
            let path = self.file_path(cx).expect("单文件默认页面必须有文件身份");
            return path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
                .into();
        }
        self.multi_buffer().read(cx).title(cx).to_string().into()
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            EditorEvent::PathChanged => {
                emit(ItemEvent::PathChanged);
                emit(ItemEvent::UpdateTab);
                emit(ItemEvent::UpdateBreadcrumbs);
            }
            EditorEvent::FileDeleted => emit(ItemEvent::Close),
            EditorEvent::DirtyChanged => emit(ItemEvent::UpdateTab),
            EditorEvent::Edited { .. } => emit(ItemEvent::Edit),
            EditorEvent::Scrolled => emit(ItemEvent::ScrollChanged),
            EditorEvent::OpenExcerptsRequested { .. } => {}
            EditorEvent::DocumentChanged | EditorEvent::SelectionsChanged => {
                emit(ItemEvent::UpdateBreadcrumbs);
            }
            EditorEvent::DiffHunksExpandedChanged | EditorEvent::BufferFoldChanged => {}
            EditorEvent::Error(message) => emit(ItemEvent::Error(message.clone())),
        }
    }

    fn can_save(&self, cx: &App) -> bool {
        self.active_file_block.is_none()
            && !self.multi_buffer().read(cx).file_buffers(cx).is_empty()
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.multi_buffer()
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .filter_map(|(buffer, path)| buffer.read(cx).has_disk_conflict().then_some(path))
            .collect()
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.is_dirty(cx)
    }

    fn item_path(&self, cx: &App) -> Option<PathBuf> {
        self.file_path(cx)
    }

    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        let path = relative_path
            .map(Path::to_path_buf)
            .or_else(|| self.file_path(cx))?;
        let segments = path
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned().into())
            .collect();
        Some((segments, None))
    }

    fn multi_buffer(&self, cx: &App) -> Option<Entity<MultiBuffer>> {
        (!self.is_single_default_page(cx)).then(|| self.multi_buffer())
    }

    fn breadcrumb_symbols(&self, cx: &App) -> Vec<BreadcrumbSymbol> {
        if self.is_single_default_page(cx) {
            return Vec::new();
        }
        let snapshot = self.display_snapshot(cx);
        let buffer = snapshot.buffer_snapshot();
        buffer
            .symbols_containing(self.cursor_anchor())
            .into_iter()
            .map(|item| BreadcrumbSymbol {
                name: item.name.into(),
                range: item.name_range,
            })
            .collect()
    }

    fn navigate_to_byte_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> bool {
        if range.end
            > self
                .multi_buffer()
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .len_bytes()
                .get()
        {
            return false;
        }
        self.select_byte_range(range, cx);
        // 导航定位：目标行固定在视口顶部下方，避免落在视口内的随机位置。
        self.request_scroll_to_top(NAVIGATION_TOP_OFFSET, cx);
        true
    }

    fn visible_source_anchor(&mut self, _cx: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        Some(self.scroll_anchor_multibuffer())
    }

    fn reveal_source_anchor(&mut self, anchor: MultiBufferAnchor, cx: &mut Context<Self>) -> bool {
        self.reveal_scroll_anchor(anchor, cx);
        true
    }

    fn navigate_to_anchor_range(
        &mut self,
        range: Range<MultiBufferAnchor>,
        cx: &mut Context<Self>,
    ) -> bool {
        Editor::navigate_to_anchor_range(self, range, cx)
    }

    fn navigate_to_line_column(
        &mut self,
        line: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        Editor::navigate_to_line_column(self, line, column, cx)
    }

    fn can_navigate_to_line_column(&self, cx: &App) -> bool {
        self.has_active_text_target(cx)
    }

    fn save(
        &mut self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let multi_buffer = self.multi_buffer();
        let multi_buffer = multi_buffer.read(cx);
        let singleton = multi_buffer.singleton_source().is_some();
        let buffers = multi_buffer
            .file_buffers(cx)
            .into_iter()
            .filter(|(buffer, _)| {
                let buffer = buffer.read(cx);
                !buffer.is_read_only() && (singleton || buffer.is_dirty())
            })
            .collect::<Vec<_>>();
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
            .multi_buffer()
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .filter(|(buffer, _)| buffer.read(cx).has_disk_conflict())
            .collect();
        project.update(cx, |project, cx| {
            project.reload_conflicted_file_buffers(buffers, cx)
        })
    }

    fn clone_on_split(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn zcv_workspace::ItemHandle>> {
        if self.is_single_default_page(cx) {
            return None;
        }
        let multi_buffer = self.multi_buffer();
        let scroll_anchor = self.scroll_anchor_multibuffer();
        let cloned = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer, cx);
            if let Some(project) = self.annotation_project() {
                editor.bind_annotations(project, cx);
            }
            editor.reveal_scroll_anchor(scroll_anchor, cx);
            editor
        });
        Some(Box::new(cloned))
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyEntity> {
        (self.has_active_text_target(cx) && type_id == TypeId::of::<Self>())
            .then(|| self_handle.clone().into())
    }

    fn as_searchable(
        &self,
        self_handle: &Entity<Self>,
        cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        self.has_active_text_target(cx)
            .then(|| Box::new(self_handle.clone()) as Box<dyn SearchableItemHandle>)
    }
}

#[cfg(test)]
#[path = "tests/workspace_item_tests.rs"]
mod tests;

/// 文件集合工具，由宿主工具栏组合，不属于搜索会话。
pub fn file_folding_button(
    id: impl Into<gpui::ElementId>,
    editor: &Entity<Editor>,
    cx: &App,
) -> gpui::AnyElement {
    use gpui::IntoElement;
    let expanded = editor.read(cx).has_expanded_buffers(cx);
    let editor = editor.downgrade();
    zcv_ui::Button::icon(
        id,
        if expanded {
            "icons/chevron_down_up.svg"
        } else {
            "icons/chevron_up_down.svg"
        },
        zcv_ui::ButtonSize::Compact,
    )
    .label(if expanded {
        "折叠全部文件"
    } else {
        "展开全部文件"
    })
    .on_click(move |_, _, cx| {
        let _ = editor.update(cx, |editor, cx| editor.toggle_all_buffers_folded(cx));
    })
    .into_any_element()
}

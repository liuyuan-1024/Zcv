use std::{
    any::TypeId,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, SharedString, Window, div,
    prelude::*,
};

use zcv_editor::Editor;
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_text::SearchQuery;
use zcv_workspace::{Direction, Item, SearchEvent, SearchableItem, SearchableItemHandle};

use crate::FindBarBinding;

/// 无事件监听器：避免真实 OS 监听线程跨线程唤醒 GPUI 测试调度器。
pub(crate) struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

pub(super) struct TestView;

impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) struct TestItem {
    pub(super) focus: FocusHandle,
    pub(super) path: Option<PathBuf>,
    pub(super) exposes_search: bool,
    pub(super) last_query: Option<String>,
}

impl EventEmitter<SearchEvent> for TestItem {}

impl Focusable for TestItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TestItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for TestItem {
    type Event = SearchEvent;

    fn tab_content_text(&self, _cx: &App) -> SharedString {
        "测试文档".into()
    }

    fn item_path(&self, _cx: &App) -> Option<PathBuf> {
        self.path.clone()
    }

    fn as_searchable(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        self.exposes_search
            .then(|| Box::new(self_handle.clone()) as Box<dyn SearchableItemHandle>)
    }
}

impl SearchableItem for TestItem {
    fn search(&mut self, query: &SearchQuery, _window: &mut Window, _cx: &mut Context<Self>) {
        self.last_query = Some(query.query.clone());
    }

    fn clear_search(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn search_count(&self, _cx: &App) -> (usize, Option<usize>) {
        (0, None)
    }

    fn activate_match_in_direction(
        &mut self,
        _direction: Direction,
        _count: usize,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }
}

/// 组合 Item：通过 `act_as_type` 暴露内层编辑器，但自身不是编辑器。
pub(super) struct CompositeItem {
    pub(super) focus: FocusHandle,
    pub(super) inner_editor: Entity<Editor>,
}

impl EventEmitter<SearchEvent> for CompositeItem {}

impl Focusable for CompositeItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CompositeItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for CompositeItem {
    type Event = SearchEvent;

    fn tab_content_text(&self, _cx: &App) -> SharedString {
        "组合文档".into()
    }

    fn as_searchable(
        &self,
        _self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self.inner_editor.clone()))
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<gpui::AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() {
            Some(self.inner_editor.clone().into())
        } else {
            None
        }
    }
}

pub(super) struct BindingHost {
    pub(super) binding: FindBarBinding,
}

impl Render for BindingHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

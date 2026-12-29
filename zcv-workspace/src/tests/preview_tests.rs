use std::sync::Arc;

use gpui::{AppContext as _, EventEmitter, Focusable, Render, SharedString, TestAppContext, div};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::MultiBufferAnchor;
use zcv_text::{Affinity, Buffer, BufferConfig};

use super::*;

struct DiagramProvider;
struct LaterDiagramProvider;

macro_rules! impl_diagram_provider {
    ($ty:ty) => {
        impl PreviewProvider for $ty {
            fn supports(&self, path: &Path, _: &App) -> bool {
                path.extension().is_some_and(|ext| ext == "diagram")
            }
            fn create(&self, _: PreviewDocument, _: &mut App) -> Box<dyn ItemHandle> {
                panic!("注册表测试不应创建视图")
            }
        }
    };
}
impl_diagram_provider!(DiagramProvider);
impl_diagram_provider!(LaterDiagramProvider);

#[gpui::test]
fn provider_registration_deduplicates_and_prefers_latest(cx: &mut TestAppContext) {
    cx.update(|cx| {
        register(DiagramProvider, cx);
        register(DiagramProvider, cx);
    });
    cx.read(|cx| {
        let provider = source_provider_for(Path::new("architecture.diagram"), cx).unwrap();
        assert!(provider.supports(Path::new("architecture.diagram"), cx));
        assert!(source_provider_for(Path::new("architecture.txt"), cx).is_none());
        assert_eq!(
            cx.global::<ProviderRegistry<RegisteredPreview>>()
                .providers
                .len(),
            1
        );
    });

    cx.update(|cx| register(LaterDiagramProvider, cx));
    cx.read(|cx| {
        let selected = source_provider_for(Path::new("architecture.diagram"), cx).unwrap();
        let registry = cx.global::<ProviderRegistry<RegisteredPreview>>();
        let RegisteredPreview::Tab(last) = registry.providers.last().unwrap().provider.as_ref()
        else {
            panic!("最后注册的应为标签页预览");
        };
        assert!(Arc::ptr_eq(&selected, last));
    });
}

struct SyncItem {
    focus: FocusHandle,
    source: Option<Box<dyn ItemHandle>>,
    visible: MultiBufferAnchor,
    revealed: Vec<MultiBufferAnchor>,
    sync_enabled: bool,
    _sub: Option<Subscription>,
}

impl EventEmitter<ItemEvent> for SyncItem {}
impl Focusable for SyncItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SyncItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
    }
}
impl Item for SyncItem {
    type Event = ItemEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        "doc.md".into()
    }
    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        emit(event.clone());
    }
    fn visible_source_anchor(&mut self, _: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        Some(self.visible)
    }
    fn reveal_source_anchor(&mut self, anchor: MultiBufferAnchor, _: &mut Context<Self>) -> bool {
        self.revealed.push(anchor);
        true
    }
    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        self.source
            .is_some()
            .then(|| Box::new(self_handle.clone()) as Box<dyn PreviewItemHandle>)
    }
}
impl PreviewItem for SyncItem {
    fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
        self.source.as_ref().unwrap().boxed_clone()
    }
    fn supports_scroll_sync(&self, _: &App) -> bool {
        true
    }
    fn is_scroll_sync_enabled(&self, _: &App) -> bool {
        self.sync_enabled
    }
    fn toggle_scroll_sync(&mut self, cx: &mut Context<Self>) {
        self.sync_enabled = !self.sync_enabled;
        cx.notify();
    }
}

#[gpui::test]
fn preview_scroll_sync_is_bidirectional_and_respects_lock_toggle(cx: &mut TestAppContext) {
    let (anchor_a, anchor_b) = cx.update(|cx| {
        cx.set_global(zcv_settings::SettingsStore::new(
            zcv_settings::UserSettings::default(),
        ));
        let buffer =
            Buffer::from_text("第一段\n\n第二段\n\n第三段".into(), BufferConfig::default())
                .unwrap();
        let lang =
            cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
        let mb = cx.new(|cx| MultiBuffer::singleton(lang, cx));
        let snap = mb.update(cx, |b, cx| b.snapshot(cx));
        (
            snap.anchor_at(0, Affinity::Before),
            snap.anchor_at(snap.len_bytes().get(), Affinity::Before),
        )
    });

    let source = cx.new(|cx| SyncItem {
        focus: cx.focus_handle(),
        source: None,
        visible: anchor_a,
        revealed: Vec::new(),
        sync_enabled: true,
        _sub: None,
    });
    let source_handle: Box<dyn ItemHandle> = Box::new(source.clone());
    let preview = cx.new(|cx| {
        let sub = subscribe_to_preview_source(source_handle.as_ref(), cx, |_, _, _| {});
        SyncItem {
            focus: cx.focus_handle(),
            source: Some(source_handle),
            visible: anchor_b,
            revealed: Vec::new(),
            sync_enabled: true,
            _sub: Some(sub),
        }
    });

    // 1. 源码滚动 → 预览同步且不回传。
    source.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(
        preview.read_with(cx, |p, _| p.revealed.clone()),
        vec![anchor_a]
    );
    assert!(source.read_with(cx, |s, _| s.revealed.is_empty()));

    // 2. 预览滚动 → 源码同步且不回传。
    preview.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(
        source.read_with(cx, |s, _| s.revealed.clone()),
        vec![anchor_b]
    );
    assert_eq!(preview.read_with(cx, |p, _| p.revealed.len()), 1);

    // 3. 解除同步锁定后双方不再联动。
    preview.update(cx, |p, cx| p.toggle_scroll_sync(cx));
    source.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    preview.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(preview.read_with(cx, |p, _| p.revealed.len()), 1);
    assert_eq!(source.read_with(cx, |s, _| s.revealed.len()), 1);
}

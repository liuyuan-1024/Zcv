use super::*;
use gpui::TestAppContext;

struct DiagramProvider;
struct LaterDiagramProvider;

impl PreviewProvider for DiagramProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "diagram")
    }

    fn create(&self, _document: PreviewDocument, _cx: &mut App) -> Box<dyn ItemHandle> {
        panic!("注册表匹配测试不应创建视图")
    }
}

impl PreviewProvider for LaterDiagramProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "diagram")
    }

    fn create(&self, _document: PreviewDocument, _cx: &mut App) -> Box<dyn ItemHandle> {
        panic!("注册表优先级测试不应创建视图")
    }
}

#[gpui::test]
fn provider_is_discovered_and_duplicate_registration_is_ignored(cx: &mut TestAppContext) {
    cx.update(|cx| {
        register(DiagramProvider, cx);
        register(DiagramProvider, cx);
    });

    cx.read(|cx| {
        let provider = source_provider_for(Path::new("architecture.diagram"), cx)
            .expect("新格式应由注册的 Provider 匹配");
        assert!(provider.supports(Path::new("architecture.diagram"), cx));
        assert!(source_provider_for(Path::new("architecture.txt"), cx).is_none());
        assert_eq!(
            cx.global::<ProviderRegistry<RegisteredPreview>>()
                .providers
                .len(),
            1
        );
    });
}

#[gpui::test]
fn last_registered_matching_provider_takes_priority(cx: &mut TestAppContext) {
    cx.update(|cx| {
        register(DiagramProvider, cx);
        register(LaterDiagramProvider, cx);
    });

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

#[gpui::test]
fn preview_scroll_sync_is_bidirectional_and_respects_lock_toggle(cx: &mut TestAppContext) {
    use gpui::{AppContext as _, EventEmitter, Focusable, Render, SharedString, div};
    use std::sync::Arc;
    use zcv_language::{LanguageBuffer, LanguageRegistry};
    use zcv_multi_buffer::MultiBufferAnchor;
    use zcv_text::{Affinity, Buffer, BufferConfig};

    struct SyncSourceItem {
        focus: FocusHandle,
        visible: MultiBufferAnchor,
        revealed: Vec<MultiBufferAnchor>,
    }

    impl EventEmitter<ItemEvent> for SyncSourceItem {}
    impl Focusable for SyncSourceItem {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }
    impl Render for SyncSourceItem {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
        }
    }
    impl Item for SyncSourceItem {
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
        fn reveal_source_anchor(
            &mut self,
            anchor: MultiBufferAnchor,
            _: &mut Context<Self>,
        ) -> bool {
            self.revealed.push(anchor);
            true
        }
    }

    struct SyncPreviewItem {
        focus: FocusHandle,
        source: Box<dyn ItemHandle>,
        visible: MultiBufferAnchor,
        revealed: Vec<MultiBufferAnchor>,
        sync_enabled: bool,
        _sub: Subscription,
    }

    impl EventEmitter<ItemEvent> for SyncPreviewItem {}
    impl Focusable for SyncPreviewItem {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }
    impl Render for SyncPreviewItem {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
        }
    }
    impl Item for SyncPreviewItem {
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
        fn reveal_source_anchor(
            &mut self,
            anchor: MultiBufferAnchor,
            _: &mut Context<Self>,
        ) -> bool {
            self.revealed.push(anchor);
            true
        }
        fn as_preview_item(
            &self,
            self_handle: &Entity<Self>,
            _: &App,
        ) -> Option<Box<dyn PreviewItemHandle>> {
            Some(Box::new(self_handle.clone()))
        }
    }
    impl PreviewItem for SyncPreviewItem {
        fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
            self.source.boxed_clone()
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

    let source = cx.new(|cx| SyncSourceItem {
        focus: cx.focus_handle(),
        visible: anchor_a,
        revealed: Vec::new(),
    });
    let source_handle: Box<dyn ItemHandle> = Box::new(source.clone());
    let preview = cx.new(|cx| {
        let sub = subscribe_to_preview_source(source_handle.as_ref(), cx, |_, _, _| {});
        SyncPreviewItem {
            focus: cx.focus_handle(),
            source: source_handle,
            visible: anchor_b,
            revealed: Vec::new(),
            sync_enabled: true,
            _sub: sub,
        }
    });

    // 1. 源码主动滚动 → 预览同步到 anchor_a，且不回传给源码。
    source.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(
        preview.read_with(cx, |p, _| p.revealed.clone()),
        vec![anchor_a]
    );
    assert!(source.read_with(cx, |s, _| s.revealed.is_empty()));

    // 2. 预览主动滚动 → 源码同步到 anchor_b，且不回传给预览。
    preview.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(
        source.read_with(cx, |s, _| s.revealed.clone()),
        vec![anchor_b]
    );
    assert_eq!(preview.read_with(cx, |p, _| p.revealed.len()), 1);

    // 3. 解除同步锁定后，双方滚动均不再联动。
    preview.update(cx, |p, cx| p.toggle_scroll_sync(cx));
    source.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    preview.update(cx, |_, cx| cx.emit(ItemEvent::ScrollChanged));
    cx.run_until_parked();
    assert_eq!(preview.read_with(cx, |p, _| p.revealed.len()), 1);
    assert_eq!(source.read_with(cx, |s, _| s.revealed.len()), 1);
}

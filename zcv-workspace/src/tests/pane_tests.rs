use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, OnceLock},
};

use gpui::{
    AppContext, Context, EventEmitter, FocusHandle, Focusable, Modifiers, MouseButton, Pixels,
    Point, Render, SharedString, TestAppContext, Window, div,
};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{MultiBuffer, MultiBufferAnchor};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::*;
use crate::{
    Item, PreviewDocument, PreviewItem, PreviewItemHandle, PreviewProvider, SerializedPaneItem,
    Workspace,
    pane_toolbar::{PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView},
    preview::{PreviewContext, open_persistent_preview, open_source},
    register,
    test_support::{empty_project, empty_workspace},
};

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;

fn init_pane(cx: &mut TestAppContext, with_previews: bool) -> Entity<Pane> {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    if with_previews {
        cx.update(|cx| register(FakePreviewProvider, cx));
    }
    cx.new(test_pane)
}

fn test_pane(cx: &mut Context<Pane>) -> Pane {
    Pane::new(empty_project(Arc::new(LanguageRegistry::new()), cx), cx)
}

struct PaneTestHost {
    pane: Entity<Pane>,
}
impl Render for PaneTestHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.pane.clone())
    }
}

struct TestView;
impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn close_tab_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    item_id: EntityId,
) -> Task<anyhow::Result<()>> {
    let (_, visual) = cx.add_window_view(|_, _| PaneTestHost { pane: pane.clone() });
    visual.update(|window, cx| {
        window.draw(cx).clear(cx);
        pane.update(cx, |pane, cx| pane.close_tab(item_id, window, cx))
    })
}

struct RecordingPaneToolbarItem {
    active_item: Option<EntityId>,
}
impl EventEmitter<PaneToolbarItemEvent> for RecordingPaneToolbarItem {}
impl Render for RecordingPaneToolbarItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl PaneToolbarItemView for RecordingPaneToolbarItem {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_item = item.map(ItemHandle::item_id);
        if item.is_some() {
            PaneToolbarItemLocation::PrimaryLeft
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

fn test_buffer(cx: &mut TestAppContext, text: impl Into<String>) -> Entity<MultiBuffer> {
    let buffer = Buffer::from_text(text.into(), BufferConfig::default()).unwrap();
    let lb = cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    cx.new(|cx| MultiBuffer::singleton(lb, cx))
}

fn open_item_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    path: impl Into<PathBuf>,
    text: impl Into<String>,
    allow_transient: bool,
) {
    let buffer = test_buffer(cx, text);
    let path = path.into();
    cx.add_window_view(|window, cx| {
        pane.update(cx, |p, cx| {
            let item = cx.new(|cx| TestSourceItem::new(buffer, path, cx));
            let context = PreviewContext {
                project: p.project.clone(),
                open_path: None,
            };
            open_source(p, Box::new(item), allow_transient, &context, window, cx);
        });
        TestView
    });
}

fn open_fixed_preview(cx: &mut TestAppContext, pane: &Entity<Pane>) {
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            let source = pane.active_item().unwrap().boxed_clone();
            let context = PreviewContext {
                project: pane.project.clone(),
                open_path: None,
            };
            open_persistent_preview(pane, source, &context, window, cx).unwrap();
        });
        TestView
    });
}

fn with_transient_file(
    cx: &mut TestAppContext,
    path: &str,
    check: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
) {
    let buffer = test_buffer(cx, "");
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        empty_workspace(Arc::new(LanguageRegistry::new()), window, cx)
    });
    workspace.update_in(visual, |workspace, window, cx| {
        let source = cx.new(|cx| TestSourceItem::new(buffer, path.into(), cx));
        let context = workspace.preview_context(cx);
        workspace.active_pane().update(cx, |pane, cx| {
            open_source(pane, Box::new(source), true, &context, window, cx);
        });
        check(workspace, window, cx);
    });
}

struct TestSourceItem {
    multi_buffer: Entity<MultiBuffer>,
    path: PathBuf,
    dirty: bool,
    focus: FocusHandle,
}

#[derive(Clone, Copy)]
enum TestEvent {
    Edited,
    Failed,
    Close,
}

impl TestSourceItem {
    fn new(multi_buffer: Entity<MultiBuffer>, path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            multi_buffer,
            path,
            dirty: false,
            focus: cx.focus_handle(),
        }
    }
    fn set_text(&mut self, _text: &str, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.emit(TestEvent::Edited);
        cx.notify();
    }
}
impl EventEmitter<TestEvent> for TestSourceItem {}
impl Focusable for TestSourceItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for TestSourceItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Item for TestSourceItem {
    type Event = TestEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into()
    }
    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            TestEvent::Edited => emit(ItemEvent::Edit),
            TestEvent::Failed => emit(ItemEvent::Error("标签订阅诊断".into())),
            TestEvent::Close => emit(ItemEvent::Close),
        }
    }
    fn is_dirty(&self, _: &App) -> bool {
        self.dirty
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn multi_buffer(&self, _: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }
    fn visible_source_anchor(&mut self, _: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        Some(MultiBufferAnchor::Max)
    }
}

struct TestCompositeItem {
    focus: FocusHandle,
}
impl EventEmitter<TestEvent> for TestCompositeItem {}
impl Focusable for TestCompositeItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for TestCompositeItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Item for TestCompositeItem {
    type Event = TestEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        "组合文档".into()
    }
    fn serialized_pane_item(&self, _: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: "test-composite".into(),
            state: serde_json::json!({ "group": "staged" }),
        })
    }
}

struct FakePreviewItem {
    source_item: Box<dyn ItemHandle>,
    focus: FocusHandle,
    _subscription: Subscription,
}
impl EventEmitter<ItemEvent> for FakePreviewItem {}
impl Focusable for FakePreviewItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for FakePreviewItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("fake preview")
    }
}
impl Item for FakePreviewItem {
    type Event = ItemEvent;
    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        emit(event.clone());
    }
    fn tab_content_text(&self, cx: &App) -> SharedString {
        self.source_item.tab_content_text(cx)
    }
    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        self.source_item
            .item_path(cx)
            .map(SerializedPaneItem::Preview)
    }
    fn is_dirty(&self, cx: &App) -> bool {
        self.source_item.is_dirty(cx)
    }
    fn item_path(&self, cx: &App) -> Option<PathBuf> {
        self.source_item.item_path(cx)
    }
    fn breadcrumbs(
        &self,
        rel: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        self.source_item.breadcrumbs(rel, cx)
    }
    fn multi_buffer(&self, cx: &App) -> Option<Entity<MultiBuffer>> {
        self.source_item.multi_buffer(cx)
    }
    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}
impl PreviewItem for FakePreviewItem {
    fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
        self.source_item.boxed_clone()
    }
}

struct FakePreviewProvider;
impl PreviewProvider for FakePreviewProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension().and_then(|e| e.to_str()) == Some("svg")
    }
    fn create(&self, document: PreviewDocument, cx: &mut App) -> Box<dyn ItemHandle> {
        let PreviewDocument { source_item, .. } = document;
        Box::new(cx.new(|cx| FakePreviewItem {
            _subscription: crate::subscribe_to_preview_source(
                source_item.as_ref(),
                cx,
                |_, _, _| {},
            ),
            source_item,
            focus: cx.focus_handle(),
        }))
    }
}

fn assert_active_is_preview(pane: &Pane, cx: &App, expected: bool) {
    assert_eq!(
        pane.active_item().map(|i| is_preview_item(i, cx)),
        Some(expected)
    );
}

#[test]
fn dirty_indicator_takes_priority_over_preview_indicator() {
    assert_eq!(tab_end_state(false, false), TabEndState::Close);
    assert_eq!(tab_end_state(false, true), TabEndState::Preview);
    assert_eq!(tab_end_state(true, false), TabEndState::Dirty);
    assert_eq!(tab_end_state(true, true), TabEndState::Dirty);
}

#[gpui::test]
fn pane_toolbar_sync_ownership_and_path_dedup(cx: &mut TestAppContext) {
    let pane = init_pane(cx, false);
    let buffer = test_buffer(cx, "工具区同步");
    cx.add_window_view(|window, cx| {
        let recorder = cx.new(|_| RecordingPaneToolbarItem { active_item: None });
        pane.update(cx, |p, cx| {
            p.toolbar()
                .update(cx, |tb, cx| tb.add_item(recorder.clone(), window, cx));
            let item =
                cx.new(|cx| TestSourceItem::new(buffer.clone(), PathBuf::from("toolbar.txt"), cx));
            p.open_item(Box::new(item), false, window, cx);
        });
        assert_eq!(
            recorder.read(cx).active_item,
            pane.read(cx).active_item().map(ItemHandle::item_id)
        );
        TestView
    });

    // 同路径复用且脏状态同步
    let pane = init_pane(cx, false);
    open_item_in_test(cx, &pane, "demo.txt", "首次", false);
    open_item_in_test(cx, &pane, "demo.txt", "重复", false);
    let item = cx.read_entity(&pane, |p, cx| {
        p.active_item()
            .unwrap()
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    cx.read_entity(&item, |i, cx| assert!(!i.is_dirty(cx)));
    cx.update_entity(&item, |i, cx| i.set_text("已编辑", cx));
    cx.read_entity(&item, |i, cx| assert!(i.is_dirty(cx)));
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 1);
        assert_eq!(
            p.tabs[0].item_path(cx).as_deref(),
            Some(Path::new("demo.txt"))
        );
        assert_eq!(p.active, Some(p.tabs[0].item_id()));
    });
}

#[gpui::test]
fn transient_tab_replacement_promotion_and_edit_pinning(cx: &mut TestAppContext) {
    let pane = init_pane(cx, false);
    open_item_in_test(cx, &pane, "permanent.txt", "固定", false);
    open_item_in_test(cx, &pane, "first.txt", "第一个", true);
    open_item_in_test(cx, &pane, "second.txt", "第二个", true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 2);
        assert_eq!(
            p.tabs[1].item_path(cx).as_deref(),
            Some(Path::new("second.txt"))
        );
        assert!(p.is_transient_item(p.tabs[1].item_id()));
    });

    // 同路径固定打开提升临时标签，后续新临时标签不再替换它
    open_item_in_test(cx, &pane, "second.txt", "重复", false);
    cx.read_entity(&pane, |p, _| {
        assert!(p.tabs.len() == 2 && p.transient_items.is_empty())
    });
    open_item_in_test(cx, &pane, "third.txt", "第三个", true);
    cx.read_entity(&pane, |p, _| assert_eq!(p.tabs.len(), 3));

    // 编辑临时标签自动提升
    let pane = init_pane(cx, false);
    open_item_in_test(cx, &pane, "edited.txt", "临时", true);
    let item = cx.read_entity(&pane, |p, cx| {
        p.active_item()
            .unwrap()
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    cx.update_entity(&item, |i, cx| i.set_text("已修改", cx));
    cx.run_until_parked();
    cx.read_entity(&pane, |p, _| assert!(p.transient_items.is_empty()));
    open_item_in_test(cx, &pane, "next.txt", "下一项", true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 2);
        assert!(
            p.tabs
                .iter()
                .any(|i| i.item_path(cx).as_deref() == Some(Path::new("edited.txt")))
        );
    });

    // 双击提升临时标签（含源码与预览）
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "preview.txt", "临时", true);
    let id = cx.read_entity(&pane, |p, _| p.active.unwrap());
    cx.update_entity(&pane, |p, cx| p.promote_transient_tab(id, cx));
    cx.read_entity(&pane, |p, _| {
        assert!(p.transient_items.is_empty() && p.active == Some(id))
    });

    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "previewed.svg", SVG, true);
    let id = cx.read_entity(&pane, |p, _| p.active.unwrap());
    cx.update_entity(&pane, |p, cx| p.promote_transient_tab(id, cx));
    cx.read_entity(&pane, |p, cx| {
        assert!(p.transient_items.is_empty() && p.active == Some(id));
        assert_active_is_preview(p, cx, true);
    });
}

#[gpui::test]
fn preview_open_replace_toggle_reuse_and_source_edit_pinning(cx: &mut TestAppContext) {
    // 单击开预览、双击换固定源码、再次单击其他 svg 替换前预览
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "icon.svg", SVG, true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 1);
        assert!(p.is_transient_item(p.active.unwrap()));
        assert_active_is_preview(p, cx, true);
        assert_eq!(p.active_item().unwrap().tab_content_text(cx), "icon.svg");
    });
    open_item_in_test(cx, &pane, "icon.svg", "固定源码", false);
    cx.read_entity(&pane, |p, cx| {
        assert!(p.transient_items.is_empty() && p.tabs.len() == 1);
        assert_active_is_preview(p, cx, false);
    });

    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "first.svg", SVG, true);
    open_item_in_test(cx, &pane, "second.svg", SVG, true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 1);
        assert_eq!(
            p.tabs[0].item_path(cx).as_deref(),
            Some(Path::new("second.svg"))
        );
    });

    // 非临时 svg 与普通文本不默认进预览
    let p1 = init_pane(cx, true);
    open_item_in_test(cx, &p1, "permanent.svg", SVG, false);
    cx.read_entity(&p1, |p, cx| assert_active_is_preview(p, cx, false));
    let p2 = init_pane(cx, true);
    open_item_in_test(cx, &p2, "preview.txt", "普通文本", true);
    cx.read_entity(&p2, |p, cx| assert_active_is_preview(p, cx, false));

    // 固定预览与源码共享文档并跨打开复用
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "shared.svg", SVG, false);
    let src_doc = cx.read_entity(&pane, |p, cx| {
        p.active_item().unwrap().multi_buffer(cx).unwrap()
    });
    open_fixed_preview(cx, &pane);
    let preview_id = cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 2);
        assert_eq!(
            p.active_item()
                .unwrap()
                .multi_buffer(cx)
                .unwrap()
                .entity_id(),
            src_doc.entity_id()
        );
        assert_active_is_preview(p, cx, true);
        p.active.unwrap()
    });
    open_item_in_test(cx, &pane, "shared.svg", SVG, true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!((p.tabs.len(), p.active), (2, Some(preview_id)));
        assert_active_is_preview(p, cx, true);
    });

    // 跨分屏切换预览保留临时标签，不支持的文件不切预览
    with_transient_file(cx, "toggle.svg", |workspace, window, cx| {
        let left = workspace.active_pane().clone();
        let preview = left.read(cx).active_item().unwrap();
        let preview_id = preview.item_id();
        let source_id = preview
            .as_preview_item(cx)
            .unwrap()
            .source_item(cx)
            .item_id();
        workspace.toggle_preview(preview_id, window, cx);
        let right = workspace.active_pane().clone();
        assert_eq!(workspace.panes(), vec![left.clone(), right.clone()]);
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), source_id);
        assert!(
            right.read(cx).is_transient_item(source_id)
                && left.read(cx).is_transient_item(preview_id)
        );
        workspace.toggle_preview(source_id, window, cx);
        assert!(
            workspace.is_active_pane(&left)
                && left.read(cx).active_item().unwrap().item_id() == preview_id
        );
    });
    with_transient_file(cx, "plain.txt", |workspace, window, cx| {
        let pane = workspace.active_pane().clone();
        let id = pane.read(cx).active_item().unwrap().item_id();
        workspace.toggle_preview(id, window, cx);
        assert_eq!(
            (workspace.pane_count(), pane.read(cx).tabs().count()),
            (1, 1)
        );
    });

    // 编辑临时预览持有的源码会固定该预览
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "hidden-source.svg", SVG, true);
    let source = pane.read_with(cx, |p, cx| {
        p.active_item()
            .unwrap()
            .as_preview_item(cx)
            .unwrap()
            .source_item(cx)
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    source.update(cx, |s, cx| s.set_text("已修改", cx));
    cx.run_until_parked();
    pane.read_with(cx, |p, cx| {
        assert!(p.tabs().len() == 1 && p.transient_items.is_empty());
        assert_eq!(
            p.serialized(cx).items,
            vec![SerializedPaneItem::Preview(PathBuf::from(
                "hidden-source.svg"
            ))]
        );
    });
}

#[gpui::test]
fn serialized_pane_and_restored_preview_behavior(cx: &mut TestAppContext) {
    // 固定源码+固定预览保留顺序与活动位
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "persisted.svg", SVG, false);
    open_fixed_preview(cx, &pane);
    cx.read_entity(&pane, |p, cx| {
        let state = p.serialized(cx);
        assert_eq!(
            state.items,
            vec![
                SerializedPaneItem::File(PathBuf::from("persisted.svg")),
                SerializedPaneItem::Preview(PathBuf::from("persisted.svg")),
            ]
        );
        assert_eq!(state.active_item, Some(1));
    });

    // 临时预览不序列化
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "transient.svg", SVG, true);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.serialized(cx), SerializedPane::default())
    });

    // 固定自定义组合文档正确序列化
    let pane = init_pane(cx, false);
    cx.add_window_view(|w, cx| {
        pane.update(cx, |p, cx| {
            let item = cx.new(|cx| TestCompositeItem {
                focus: cx.focus_handle(),
            });
            p.open_item(Box::new(item), false, w, cx);
        });
        TestView
    });
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(
            p.serialized(cx),
            SerializedPane {
                items: vec![SerializedPaneItem::Custom {
                    kind: "test-composite".into(),
                    state: serde_json::json!({ "group": "staged" }),
                }],
                active_item: Some(0),
            }
        );
    });

    // 恢复的预览是固定标签
    let pane = init_pane(cx, true);
    let buf = test_buffer(cx, SVG);
    cx.add_window_view(|w, cx| {
        pane.update(cx, |p, cx| {
            let source =
                cx.new(|cx| TestSourceItem::new(buf.clone(), PathBuf::from("restored.svg"), cx));
            let ctx = PreviewContext {
                project: p.project.clone(),
                open_path: None,
            };
            open_persistent_preview(p, Box::new(source), &ctx, w, cx).unwrap();
        });
        TestView
    });
    cx.read_entity(&pane, |p, cx| {
        let preview = p.active_item().unwrap();
        assert!(is_preview_item(preview, cx) && !p.is_transient_item(preview.item_id()));
    });
}

#[gpui::test]
async fn closing_preview_or_source_and_reopening_source(cx: &mut TestAppContext) {
    // 关闭预览保留源码
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "close.svg", SVG, false);
    open_fixed_preview(cx, &pane);
    let preview_id = cx.read_entity(&pane, |p, _| p.active.unwrap());
    close_tab_in_test(cx, &pane, preview_id).await.unwrap();
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 1);
        assert!(!is_preview_item(p.active_item().unwrap(), cx));
    });

    // 关闭源码保留预览，再次打开源码复用预览底层源
    let pane = init_pane(cx, true);
    open_item_in_test(cx, &pane, "orphaned.svg", SVG, false);
    open_fixed_preview(cx, &pane);
    let source_id = cx.read_entity(&pane, |p, cx| {
        p.tabs
            .iter()
            .find(|i| !is_preview_item(i.as_ref(), cx))
            .unwrap()
            .item_id()
    });
    close_tab_in_test(cx, &pane, source_id).await.unwrap();
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 1);
        assert!(is_preview_item(p.active_item().unwrap(), cx));
    });
    open_item_in_test(cx, &pane, "other.txt", "另一个标签", false);
    open_item_in_test(cx, &pane, "orphaned.svg", "", false);
    cx.read_entity(&pane, |p, cx| {
        assert_eq!(p.tabs.len(), 3);
        assert!(is_preview_item(p.tabs[0].as_ref(), cx));
        assert_eq!(
            p.tabs[1].item_path(cx).as_deref(),
            Some(Path::new("other.txt"))
        );
        assert_eq!(
            p.tabs[2].item_path(cx).as_deref(),
            Some(Path::new("orphaned.svg"))
        );
        assert_eq!(p.active, Some(source_id));
    });
}

#[gpui::test]
fn move_tab_reorders_tabs_correctly(cx: &mut TestAppContext) {
    let pane = init_pane(cx, false);
    for i in 0..4 {
        open_item_in_test(cx, &pane, format!("file{i}.txt"), format!("内容{i}"), false);
    }
    let names = |cx: &mut TestAppContext, pane: &Entity<Pane>| {
        cx.read_entity(pane, |p, cx| {
            p.tabs
                .iter()
                .map(|t| t.tab_content_text(cx).to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        names(cx, &pane),
        ["file0.txt", "file1.txt", "file2.txt", "file3.txt"]
    );
    cx.update_entity(&pane, |p, _| p.move_tab(2, 0));
    assert_eq!(
        names(cx, &pane),
        ["file2.txt", "file0.txt", "file1.txt", "file3.txt"]
    );
    cx.update_entity(&pane, |p, _| p.move_tab(0, 3));
    assert_eq!(
        names(cx, &pane),
        ["file0.txt", "file1.txt", "file3.txt", "file2.txt"]
    );
    cx.update_entity(&pane, |p, _| p.move_tab(1, 1));
    assert_eq!(names(cx, &pane)[0], "file0.txt");

    let single = init_pane(cx, false);
    open_item_in_test(cx, &single, "solo.txt", "仅一个标签", false);
    for to in [0, 1] {
        cx.update_entity(&single, |p, _| p.move_tab(0, to));
        assert_eq!(names(cx, &single), ["solo.txt"]);
    }
}

#[gpui::test]
async fn close_events_unmounted_failure_and_subscription_lifecycle(cx: &mut TestAppContext) {
    // close_tab 与 ItemEvent::Close 都发射 Removed，并保留其他标签
    let pane = init_pane(cx, false);
    open_item_in_test(cx, &pane, "a.txt", "内容", false);
    let item_id = cx.read_entity(&pane, |p, _| p.active.unwrap());
    let removed = Rc::new(RefCell::new(Vec::new()));
    let obs = Rc::clone(&removed);
    let _sub = cx.update(|cx| {
        cx.subscribe(&pane, move |_, e, _| {
            if matches!(e, PaneEvent::RemovedItem { .. }) {
                obs.borrow_mut().push(e.clone());
            }
        })
    });
    close_tab_in_test(cx, &pane, item_id).await.unwrap();
    assert_eq!(removed.borrow().len(), 1);

    let b1 = test_buffer(cx, "文件一");
    let b2 = test_buffer(cx, "文件二");
    let i1 = cx.new(|cx| TestSourceItem::new(b1, PathBuf::from("dir/first.txt"), cx));
    let i2 = cx.new(|cx| TestSourceItem::new(b2, PathBuf::from("dir/second.txt"), cx));
    let i2_id = i2.entity_id();
    cx.add_window_view(|w, cx| {
        pane.update(cx, |p, cx| {
            p.add_item_at(Box::new(i1.clone()), None, false, w, cx);
            p.add_item_at(Box::new(i2.clone()), None, false, w, cx);
        });
        TestView
    });
    i1.update(cx, |_, cx| cx.emit(TestEvent::Close));
    cx.run_until_parked();
    assert_eq!(removed.borrow().len(), 2);
    cx.read_entity(&pane, |p, _| {
        assert!(p.tabs.len() == 1 && p.tabs[0].item_id() == i2_id)
    });

    // 未挂载 Pane 关闭报错且不移除标签
    let unmounted = init_pane(cx, false);
    open_item_in_test(cx, &unmounted, "unmounted.txt", "未挂载", false);
    let uid = cx.read_entity(&unmounted, |p, _| p.active.unwrap());
    let mut close = None;
    cx.add_window_view(|w, cx| {
        close = Some(unmounted.update(cx, |p, cx| p.close_tab(uid, w, cx)));
        TestView
    });
    assert!(close.unwrap().await.is_err());
    cx.read_entity(&unmounted, |p, _| assert_eq!(p.tabs.len(), 1));

    // 移除标签停止消费其错误事件，重新打开只订阅一次
    let pane = init_pane(cx, false);
    let buf = test_buffer(cx, "订阅");
    let source = cx.new(|cx| TestSourceItem::new(buf, PathBuf::from("sub.txt"), cx));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let reported = errors.clone();
    let _err_sub = cx.update(|cx| {
        cx.subscribe(&pane, move |_, e, _| {
            if let PaneEvent::ItemError { message } = e {
                reported.borrow_mut().push(message.clone());
            }
        })
    });
    cx.add_window_view(|w, cx| {
        pane.update(cx, |p, cx| {
            p.open_item(Box::new(source.clone()), false, w, cx);
            p.remove_tab(source.entity_id(), w, cx);
        });
        TestView
    });
    source.update(cx, |_, cx| cx.emit(TestEvent::Failed));
    cx.run_until_parked();
    assert!(errors.borrow().is_empty());
    cx.add_window_view(|w, cx| {
        pane.update(cx, |p, cx| {
            p.open_item(Box::new(source.clone()), false, w, cx)
        });
        TestView
    });
    source.update(cx, |_, cx| cx.emit(TestEvent::Failed));
    cx.run_until_parked();
    assert_eq!(*errors.borrow(), vec!["标签订阅诊断"]);
}

#[gpui::test]
fn empty_pane_tab_bar_visibility_and_focus_click(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = test_pane(cx);
        p.enable_closed_tabs();
        p
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("tab-bar-area").is_none());
    assert!(cx.debug_bounds("default-page-empty").is_some());

    // 点击空白 pane 转移焦点到 pane 自身
    let external_focus = cx.update(|_, app| app.focus_handle());
    cx.update(|w, cx| w.focus(&external_focus, cx));
    cx.run_until_parked();
    assert!(cx.update(|w, _| external_focus.is_focused(w)));
    let bounds = cx.update(|w, _| w.bounds());
    let click: Point<Pixels> = Point::new(bounds.size.width / 4.0, bounds.size.height / 4.0);
    cx.simulate_mouse_down(click, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(!external_focus.is_focused(w) && pane.read(cx).focus.is_focused(w));
    });

    // 打开活动项后恢复 TabBar
    let buffer = test_buffer(cx, "内容");
    cx.update(|w, cx| {
        pane.update(cx, |p, cx| {
            let item = cx.new(|cx| TestSourceItem::new(buffer, PathBuf::from("demo.txt"), cx));
            p.open_item(Box::new(item), false, w, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("tab-bar-area").is_some());
}

#[gpui::test]
fn external_preview_opens_only_on_explicit_toggle(cx: &mut TestAppContext) {
    struct ExternalPreview(Arc<OnceLock<PathBuf>>);
    impl crate::ExternalPreviewProvider for ExternalPreview {
        fn supports(&self, path: &Path, _: &App) -> bool {
            path.extension().is_some_and(|e| e == "svg")
        }
        fn label(&self, _cx: &App) -> &'static str {
            "外部预览"
        }
        fn open(
            &self,
            _: &mut Workspace,
            _: Box<dyn ItemHandle>,
            path: PathBuf,
            _: &mut Window,
            _: &mut Context<Workspace>,
        ) {
            self.0.set(path).unwrap();
        }
    }

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let opened = Arc::new(OnceLock::new());
    cx.update(|cx| crate::register_external_preview(ExternalPreview(opened.clone()), cx));
    let composite = cx.new(MultiBuffer::empty);
    let source = cx.new(|cx| TestSourceItem::new(composite, "paper.svg".into(), cx));
    cx.update(|cx| assert!(crate::preview::PreviewAction::for_item(&source, cx).is_none()));
    with_transient_file(cx, "paper.svg", |workspace, window, cx| {
        assert!(opened.get().is_none());
        let pane = workspace.active_pane().clone();
        let id = pane.read(cx).active_item().unwrap().item_id();
        workspace.toggle_preview(id, window, cx);
        assert_eq!(
            opened.get().map(PathBuf::as_path),
            Some(Path::new("paper.svg"))
        );
        assert_eq!(
            (workspace.pane_count(), pane.read(cx).tabs().count()),
            (1, 1)
        );

        register(FakePreviewProvider, cx);
        workspace.toggle_preview(id, window, cx);
        assert_eq!(workspace.pane_count(), 2);
        assert_active_is_preview(workspace.active_pane().read(cx), cx, true);
    });
}

#[gpui::test]
fn tab_right_click_context_menu_supports_path_copy_and_batch_close(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (pane, cx) = cx.add_window_view(|_, cx| test_pane(cx));

    let open_path = |cx: &mut gpui::VisualTestContext, name: &str| {
        let buffer = cx.update(|_, cx| {
            let text = Buffer::from_text("content".to_owned(), BufferConfig::default()).unwrap();
            let lang =
                cx.new(|cx| LanguageBuffer::new(text, None, Arc::new(LanguageRegistry::new()), cx));
            cx.new(|cx| MultiBuffer::singleton(lang, cx))
        });
        let item = cx.new(|cx| TestSourceItem::new(buffer, directory.path().join(name), cx));
        let id = item.entity_id();
        cx.update(|w, cx| pane.update(cx, |p, cx| p.open_item(Box::new(item), false, w, cx)));
        id
    };
    let run_menu = |cx: &mut gpui::VisualTestContext, id: EntityId, x: f32, steps: usize| {
        cx.update(|w, cx| {
            pane.update(cx, |p, cx| {
                p.deploy_tab_context_menu(id, gpui::point(px(x), px(12.0)), w, cx)
            })
        });
        cx.run_until_parked();
        for _ in 0..steps {
            cx.dispatch_action(zcv_actions::menu::SelectNext);
        }
        cx.dispatch_action(zcv_actions::menu::Confirm);
        cx.run_until_parked();
    };
    let tab_ids = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| p.tabs().map(|t| t.item_id()).collect::<Vec<_>>())
    };

    let (a_id, b_id, c_id) = (
        open_path(cx, "a.rs"),
        open_path(cx, "b.rs"),
        open_path(cx, "c.rs"),
    );
    cx.run_until_parked();
    assert_eq!(
        pane.read_with(cx, |p, _| p.active_item().map(|i| i.item_id())),
        Some(c_id)
    );

    // 右键非活动标签 a.rs 不切换活动标签，选第 6 项复制绝对路径
    cx.update(|w, cx| {
        pane.update(cx, |p, cx| {
            p.deploy_tab_context_menu(a_id, gpui::point(px(20.0), px(12.0)), w, cx)
        })
    });
    cx.run_until_parked();
    assert!(pane.read_with(cx, |p, _| p.context_menu.is_open()));
    assert_eq!(
        pane.read_with(cx, |p, _| p.active_item().map(|i| i.item_id())),
        Some(c_id)
    );
    for _ in 0..6 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    assert!(!pane.read_with(cx, |p, _| p.context_menu.is_open()));
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())),
        Some(directory.path().join("a.rs").to_string_lossy().into_owned())
    );

    // 批量关闭：右侧 → 左侧 → 其他
    run_menu(cx, b_id, 80.0, 6);
    assert_eq!(tab_ids(cx), vec![a_id, b_id]);

    let d_id = open_path(cx, "d.rs");
    cx.run_until_parked();
    run_menu(cx, b_id, 80.0, 5);
    assert_eq!(tab_ids(cx), vec![b_id, d_id]);

    run_menu(cx, b_id, 80.0, 4);
    assert_eq!(tab_ids(cx), vec![b_id]);
}

#[gpui::test]
fn dragging_first_tab_to_empty_tab_bar_space_moves_it_to_end(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let b1 = test_buffer(cx, "first");
    let b2 = test_buffer(cx, "second");
    let first = cx.new(|cx| TestSourceItem::new(b1, PathBuf::from("first.rs"), cx));
    let second = cx.new(|cx| TestSourceItem::new(b2, PathBuf::from("second.rs"), cx));
    let first_id = first.entity_id();
    let second_id = second.entity_id();
    let (pane, cx) = cx.add_window_view(|window, cx| {
        let mut pane = Pane::new(empty_project(Arc::new(LanguageRegistry::new()), cx), cx);
        pane.add_item_at(Box::new(first), None, false, window, cx);
        pane.add_item_at(Box::new(second), None, false, window, cx);
        pane
    });
    cx.run_until_parked();
    cx.refresh().unwrap();

    let tab_bar = cx.debug_bounds("tab-bar-area").unwrap();
    let drop_target = cx.debug_bounds("tab-bar-drop-target").unwrap();
    assert!(
        drop_target.size.height > px(0.0) && drop_target.size.width > px(0.0),
        "标签栏末尾空白落点应具有非零宽高"
    );

    let first_tab_point = gpui::point(tab_bar.left() + px(24.0), tab_bar.center().y);
    let drop_point = drop_target.center();
    cx.simulate_mouse_down(first_tab_point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drop_point, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(drop_point, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();

    let order: Vec<_> = pane.read_with(cx, |p, _| p.tabs.iter().map(|i| i.item_id()).collect());
    assert_eq!(order, vec![second_id, first_id]);
}

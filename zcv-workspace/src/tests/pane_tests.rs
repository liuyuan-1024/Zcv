use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AppContext, Context, EventEmitter, FocusHandle, Focusable, Pixels, Point, Render, SharedString,
    TestAppContext, Window, div,
};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{MultiBuffer, MultiBufferAnchor};
use zcv_text::{Buffer, BufferConfig};

use super::*;
use crate::{
    Item, PreviewDocument, PreviewItem, PreviewItemHandle, PreviewProvider, SerializedPaneItem,
    pane_toolbar::{PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView},
    register,
    test_support::empty_project,
};
use zcv_settings::{SettingsStore, UserSettings};

fn test_pane(cx: &mut Context<Pane>) -> Pane {
    let project = empty_project(Arc::new(LanguageRegistry::new()), cx);
    Pane::new(project, cx)
}

struct PaneTestHost {
    pane: Entity<Pane>,
}

impl Render for PaneTestHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.pane.clone())
    }
}

fn close_tab_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    item_id: EntityId,
) -> Task<anyhow::Result<()>> {
    let (_, visual) = cx.add_window_view(|_, _| PaneTestHost { pane: pane.clone() });
    visual.update(|window, cx| {
        // GPUI 在渲染时登记实体的窗口归属，异步交互必须使用已挂载的 Pane。
        window.draw(cx).clear(cx);
        pane.update(cx, |pane, cx| pane.close_tab(item_id, window, cx))
    })
}

/// 辅助视图类型，仅用于测试中创建窗口。
struct TestView;
impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 记录最近一次活动 Item 的工具项，用于断言 Pane 会把活动项同步给工具区。
struct RecordingPaneToolbarItem {
    active_item: Option<gpui::EntityId>,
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
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_item = item.map(ItemHandle::item_id);
        if item.is_some() {
            PaneToolbarItemLocation::PrimaryLeft
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

/// Pane 在活动项变化后把新活动项同步给工具区。
#[gpui::test]
fn pane_syncs_pane_toolbar_with_active_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "工具区同步");
    let pane = cx.new(test_pane);
    cx.add_window_view(|window, cx| {
        let recorder = cx.new(|_| RecordingPaneToolbarItem { active_item: None });
        pane.update(cx, |pane, cx| {
            pane.toolbar().update(cx, |pane_toolbar, cx| {
                pane_toolbar.add_item(recorder.clone(), window, cx)
            });
        });
        let item =
            cx.new(|cx| TestSourceItem::new(buffer.clone(), PathBuf::from("toolbar.txt"), cx));
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(item), false, window, cx)
        });

        let active = pane.read(cx).active_item().map(ItemHandle::item_id);
        assert!(active.is_some(), "打开 Item 后应有活动项");
        assert_eq!(
            recorder.read(cx).active_item,
            active,
            "Pane 应把活动项同步给工具区"
        );
        TestView
    });
}

#[test]
fn dirty_indicator_takes_priority_over_preview_indicator() {
    assert_eq!(tab_end_state(false, false), TabEndState::Close);
    assert_eq!(tab_end_state(false, true), TabEndState::Preview);
    assert_eq!(tab_end_state(true, false), TabEndState::Dirty);
    assert_eq!(tab_end_state(true, true), TabEndState::Dirty);
}

/// 辅助：用 add_window_view 提供 window 上下文，以源码 Item 打开文件。
fn open_item_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    path: PathBuf,
    multi_buffer: Entity<MultiBuffer>,
    allow_transient: bool,
) {
    cx.add_window_view(|window, cx| {
        pane.update(cx, |p, cx| {
            let item = cx.new(|cx| TestSourceItem::new(multi_buffer.clone(), path.clone(), cx));
            let context = crate::preview::PreviewContext {
                project: p.project.clone(),
                open_path: None,
            };
            crate::preview::open_source(p, Box::new(item), allow_transient, &context, window, cx);
        });
        TestView
    });
}

fn open_file_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    path: PathBuf,
    multi_buffer: Entity<MultiBuffer>,
) {
    open_item_in_test(cx, pane, path, multi_buffer, false);
}

fn open_transient_file_in_test(
    cx: &mut TestAppContext,
    pane: &Entity<Pane>,
    path: PathBuf,
    multi_buffer: Entity<MultiBuffer>,
) {
    open_item_in_test(cx, pane, path, multi_buffer, true);
}

fn toggle_preview_in_pane(
    pane: &mut Pane,
    context: &crate::preview::PreviewContext,
    window: &mut Window,
    cx: &mut Context<Pane>,
) -> Option<PathBuf> {
    let item = pane.active_item()?.boxed_clone();
    let item_id = item.item_id();
    let transient = pane.is_transient_item(item_id);
    if let Some(preview) = item.as_preview_item(cx) {
        let source = preview.source_item(cx);
        let source_id = source.item_id();
        if let Some(index) = pane.index_for_item(source_id) {
            pane.activate_item_at(index, window, cx);
        } else {
            pane.add_item_at(source, None, transient, window, cx);
        }
        return None;
    }
    match crate::preview::SourcePreview::for_item(item.as_ref(), cx)? {
        crate::preview::SourcePreview::External { path, .. } => {
            assert_eq!(item.item_path(cx).as_deref(), Some(path.as_path()));
            Some(path)
        }
        crate::preview::SourcePreview::Tab { provider, path } => {
            let existing = pane.tabs().position(|tab| {
                tab.as_preview_item(cx).is_some()
                    && tab.item_path(cx).as_deref() == Some(path.as_path())
            });
            if let Some(index) = existing {
                pane.activate_item_at(index, window, cx);
            } else {
                let index = pane.index_for_item(item_id)?;
                let preview = provider.create(
                    crate::PreviewDocument {
                        path,
                        multi_buffer: item.multi_buffer(cx)?,
                        source_item: item,
                        project: context.project.clone(),
                        open_path: context.open_path.clone(),
                    },
                    cx,
                );
                pane.add_item_at(preview, Some(index + 1), transient, window, cx);
            }
            None
        }
    }
}

fn toggle_preview_in_test(cx: &mut TestAppContext, pane: &Entity<Pane>) -> Option<PathBuf> {
    let mut external_path = None;
    cx.add_window_view(|window, cx| {
        external_path = pane.update(cx, |pane, cx| {
            let context = crate::preview::PreviewContext {
                project: pane.project.clone(),
                open_path: None,
            };
            toggle_preview_in_pane(pane, &context, window, cx)
        });
        TestView
    });
    external_path
}

fn test_buffer(cx: &mut TestAppContext, text: impl Into<String>) -> Entity<MultiBuffer> {
    let buffer =
        Buffer::from_text(text.into(), BufferConfig::default()).expect("应创建测试 Buffer");
    let language_buffer =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    cx.new(|cx| MultiBuffer::singleton(language_buffer, cx))
}

/// 测试专用的源码 Item：编辑时标记脏并发射 Edit 事件（Pane 依赖它提升临时标签）。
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

    /// 模拟用户编辑：标记脏并发射编辑事件。
    fn set_text(&mut self, _text: &str, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.emit(TestEvent::Edited);
        cx.notify();
    }
}

impl EventEmitter<TestEvent> for TestSourceItem {}

impl Focusable for TestSourceItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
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

    fn tab_content_text(&self, _cx: &App) -> SharedString {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into()
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            TestEvent::Edited => emit(ItemEvent::Edit),
            TestEvent::Failed => emit(ItemEvent::Error("标签订阅诊断".into())),
        }
    }

    fn is_dirty(&self, _cx: &App) -> bool {
        self.dirty
    }

    fn item_path(&self, _cx: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }

    fn visible_source_anchor(&mut self, _cx: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        Some(MultiBufferAnchor::Max)
    }
}

struct TestCompositeItem {
    focus: FocusHandle,
}

impl EventEmitter<TestEvent> for TestCompositeItem {}

impl Focusable for TestCompositeItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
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

    fn tab_content_text(&self, _cx: &App) -> SharedString {
        "组合文档".into()
    }

    fn serialized_pane_item(&self, _cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: "test-composite".into(),
            state: serde_json::json!({ "group": "staged" }),
        })
    }
}

/// 测试专用的假预览 Item：转发源码 Item 元数据，展示键为 Preview("fake")。
struct FakePreviewItem {
    source_item: Box<dyn ItemHandle>,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl EventEmitter<ItemEvent> for FakePreviewItem {}

impl Focusable for FakePreviewItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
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
        relative_path: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        self.source_item.breadcrumbs(relative_path, cx)
    }

    fn multi_buffer(&self, cx: &App) -> Option<Entity<MultiBuffer>> {
        self.source_item.multi_buffer(cx)
    }

    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}

impl PreviewItem for FakePreviewItem {
    fn source_item(&self, _cx: &App) -> Box<dyn ItemHandle> {
        self.source_item.boxed_clone()
    }
}

/// 测试专用的假预览 Provider：匹配 svg 扩展名，创建 [`FakePreviewItem`]。
struct FakePreviewProvider;

impl PreviewProvider for FakePreviewProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension == "svg")
    }

    fn create(&self, document: PreviewDocument, cx: &mut App) -> Box<dyn ItemHandle> {
        let PreviewDocument { source_item, .. } = document;
        let view = cx.new(|cx| {
            let subscription =
                crate::subscribe_to_preview_source(source_item.as_ref(), cx, |_, _, _| {});
            FakePreviewItem {
                source_item,
                focus: cx.focus_handle(),
                _subscription: subscription,
            }
        });
        Box::new(view)
    }
}

fn init_previews(cx: &mut TestAppContext) {
    cx.update(|cx| register(FakePreviewProvider, cx));
}

/// 断言辅助：当前活动标签是否预览视图。
fn assert_active_is_preview(pane: &Pane, cx: &App, expected: bool) {
    assert_eq!(
        pane.active_item().map(|item| is_preview_item(item, cx)),
        Some(expected),
        "活动标签的预览状态应一致"
    );
}

#[gpui::test]
fn pane_owns_file_path_and_item_backed_by_the_given_buffer(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "真实编辑器");
    let pane = cx.new(test_pane);
    open_file_in_test(cx, &pane, PathBuf::from("demo.txt"), buffer.clone());

    let item = cx.read_entity(&pane, |pane, cx| {
        pane.active_item()
            .unwrap()
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    cx.read_entity(&item, |item, cx| assert!(!item.is_dirty(cx)));
    cx.update_entity(&item, |item, cx| item.set_text("阶段七", cx));
    cx.read_entity(&item, |item, cx| assert!(item.is_dirty(cx)));

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(
            pane.tabs[0]
                .item_path(cx)
                .as_deref()
                .map(|p| p.to_string_lossy().to_string()),
            Some("demo.txt".to_string())
        );
        assert_eq!(pane.active, Some(pane.tabs[0].item_id()));
        assert!(
            pane.active_item()
                .unwrap()
                .act_as::<TestSourceItem>(cx)
                .is_some()
        );
    });
}

#[gpui::test]
fn opening_the_same_path_reuses_the_pane_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first_buffer = test_buffer(cx, "首次");
    let second_buffer = test_buffer(cx, "重复");

    let pane = cx.new(test_pane);
    open_file_in_test(cx, &pane, PathBuf::from("demo.txt"), first_buffer);
    open_file_in_test(cx, &pane, PathBuf::from("demo.txt"), second_buffer);

    // 同一路径不应创建重复标签
    cx.read_entity(&pane, |pane, _| assert_eq!(pane.tabs.len(), 1));
}

#[gpui::test]
fn transient_tab_is_replaced_and_permanent_open_promotes_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    let permanent_buffer = test_buffer(cx, "固定");
    open_file_in_test(cx, &pane, PathBuf::from("permanent.txt"), permanent_buffer);
    let first_buffer = test_buffer(cx, "第一个临时标签");
    open_transient_file_in_test(cx, &pane, PathBuf::from("first.txt"), first_buffer);
    let second_buffer = test_buffer(cx, "第二个临时标签");
    open_transient_file_in_test(cx, &pane, PathBuf::from("second.txt"), second_buffer);

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2, "新临时标签应替换旧临时标签");
        assert_eq!(
            pane.tabs[1].item_path(cx).as_deref(),
            Some(Path::new("second.txt"))
        );
        assert!(pane.is_transient_item(pane.tabs[1].item_id()));
    });

    // 模拟双击的第二次打开：同一路径固定打开，临时标签应被提升而非重复创建。
    let duplicate_buffer = test_buffer(cx, "不会替换已有 buffer");
    open_file_in_test(cx, &pane, PathBuf::from("second.txt"), duplicate_buffer);
    cx.read_entity(&pane, |pane, _| {
        assert_eq!(pane.tabs.len(), 2);
        assert!(pane.transient_items.is_empty());
    });

    let third_buffer = test_buffer(cx, "第三个临时标签");
    open_transient_file_in_test(cx, &pane, PathBuf::from("third.txt"), third_buffer);
    cx.read_entity(&pane, |pane, _| assert_eq!(pane.tabs.len(), 3));
}

#[gpui::test]
fn editing_transient_tab_promotes_it_before_next_transient_tab(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    let edited_buffer = test_buffer(cx, "临时标签");
    open_transient_file_in_test(cx, &pane, PathBuf::from("edited.txt"), edited_buffer);
    let item = cx.read_entity(&pane, |pane, cx| {
        pane.active_item()
            .unwrap()
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    cx.update_entity(&item, |item, cx| item.set_text("已修改", cx));
    cx.run_until_parked();
    cx.read_entity(&pane, |pane, _| assert!(pane.transient_items.is_empty()));

    let next_buffer = test_buffer(cx, "下一项");
    open_transient_file_in_test(cx, &pane, PathBuf::from("next.txt"), next_buffer);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2, "已编辑的原临时标签不应被替换");
        assert!(
            pane.tabs
                .iter()
                .any(|item| { item.item_path(cx).as_deref() == Some(Path::new("edited.txt")) })
        );
    });
}

#[gpui::test]
fn single_click_opens_preview_but_double_click_replaces_it_with_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let svg_buffer = test_buffer(
        cx,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><circle cx="8" cy="8" r="8"/></svg>"#,
    );
    open_transient_file_in_test(cx, &pane, PathBuf::from("icon.svg"), svg_buffer);

    cx.read_entity(&pane, |pane, cx| {
        let preview_id = pane.active.unwrap();
        assert_eq!(pane.tabs.len(), 1);
        assert!(pane.is_transient_item(preview_id));
        assert_eq!(pane.transient_items.len(), 1);
        assert_active_is_preview(pane, cx, true);
        assert_eq!(pane.active_item().unwrap().tab_content_text(cx), "icon.svg");
    });

    // 双击文件关闭临时预览，并在其位置打开固定源码。
    let source_buffer = test_buffer(cx, "固定源码");
    open_file_in_test(cx, &pane, PathBuf::from("icon.svg"), source_buffer);
    cx.read_entity(&pane, |pane, cx| {
        assert!(pane.transient_items.is_empty());
        assert_eq!(pane.tabs.len(), 1);
        assert_active_is_preview(pane, cx, false);
    });
}

#[gpui::test]
fn opening_another_transient_preview_replaces_the_previous_preview(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let first_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("first.svg"), first_buffer);
    let second_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("second.svg"), second_buffer);

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert!(
            pane.tabs
                .iter()
                .all(|item| { item.item_path(cx).as_deref() == Some(Path::new("second.svg")) })
        );
    });
}

#[gpui::test]
fn preview_toggle_switches_tabs_and_preserves_transient_lifecycle(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let svg_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("toggle.svg"), svg_buffer);

    let preview_id = cx.read_entity(&pane, |pane, _| {
        let preview_id = pane.active.unwrap();
        assert_eq!(pane.tabs.len(), 1);
        assert!(pane.is_transient_item(preview_id));
        assert_eq!(pane.transient_items.len(), 1);
        preview_id
    });
    let source_id = cx.read_entity(&pane, |pane, cx| {
        pane.tabs[0]
            .as_preview_item(cx)
            .map(|preview| preview.source_item(cx))
            .unwrap()
            .item_id()
    });
    toggle_preview_in_test(cx, &pane);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2);
        assert!(pane.is_transient_item(source_id));
        assert!(pane.is_transient_item(preview_id));
        assert_eq!(pane.active, Some(source_id));
        assert!(is_preview_item(pane.tabs[0].as_ref(), cx));
        assert!(!is_preview_item(pane.tabs[1].as_ref(), cx));
        assert_active_is_preview(pane, cx, false);
    });
    toggle_preview_in_test(cx, &pane);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2);
        assert_eq!(pane.active, Some(preview_id));
        assert_active_is_preview(pane, cx, true);
    });
}

#[gpui::test]
fn only_transient_svg_files_open_in_preview_by_default(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let permanent_pane = cx.new(test_pane);
    let permanent_svg = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(
        cx,
        &permanent_pane,
        PathBuf::from("permanent.svg"),
        permanent_svg,
    );
    cx.read_entity(&permanent_pane, |pane, cx| {
        assert_active_is_preview(pane, cx, false);
    });

    let text_pane = cx.new(test_pane);
    let text_buffer = test_buffer(cx, "普通文本");
    open_transient_file_in_test(cx, &text_pane, PathBuf::from("preview.txt"), text_buffer);
    cx.read_entity(&text_pane, |pane, cx| {
        assert_active_is_preview(pane, cx, false);
    });
}

#[gpui::test]
fn preview_is_unique_and_shares_the_source_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let svg_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(cx, &pane, PathBuf::from("shared.svg"), svg_buffer);
    let source_document = cx.read_entity(&pane, |pane, cx| {
        pane.active_item().unwrap().multi_buffer(cx).unwrap()
    });
    toggle_preview_in_test(cx, &pane);
    toggle_preview_in_test(cx, &pane);
    toggle_preview_in_test(cx, &pane);

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2, "源码和预览应分别保留为两个标签");
        let active_document = pane.active_item().unwrap().multi_buffer(cx).unwrap();
        assert_eq!(source_document.entity_id(), active_document.entity_id());
        assert_active_is_preview(pane, cx, true);
    });
}

#[gpui::test]
fn fixed_preview_is_reused_after_source_is_opened_again(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    let path = PathBuf::from("shared.svg");

    open_transient_file_in_test(cx, &pane, path.clone(), buffer.clone());
    let preview_id = cx.read_entity(&pane, |pane, _| pane.active.expect("单击应打开预览"));
    pane.update(cx, |pane, cx| pane.promote_transient_tab(preview_id, cx));
    open_file_in_test(cx, &pane, path, buffer);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2);
        assert_active_is_preview(pane, cx, false);
    });

    toggle_preview_in_test(cx, &pane);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2, "同一路径只能有一个预览标签");
        assert_eq!(pane.active, Some(preview_id));
        assert_active_is_preview(pane, cx, true);
    });

    let same_file = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("shared.svg"), same_file);
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 2, "再次单击也应复用固定预览");
        assert_eq!(pane.active, Some(preview_id));
        assert_active_is_preview(pane, cx, true);
    });
}

#[gpui::test]
fn serialized_pane_keeps_fixed_preview_and_its_active_position(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(cx, &pane, PathBuf::from("persisted.svg"), buffer);
    toggle_preview_in_test(cx, &pane);

    cx.read_entity(&pane, |pane, cx| {
        let state = pane.serialized(cx);
        assert_eq!(
            state.items,
            vec![
                SerializedPaneItem::File(PathBuf::from("persisted.svg")),
                SerializedPaneItem::Preview(PathBuf::from("persisted.svg")),
            ]
        );
        assert_eq!(state.active_item, Some(1));
    });
}

#[gpui::test]
fn serialized_pane_omits_transient_preview(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("transient.svg"), buffer);

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.serialized(cx), SerializedPane::default());
    });
}

#[gpui::test]
fn serialized_pane_keeps_fixed_custom_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            let item = cx.new(|cx| TestCompositeItem {
                focus: cx.focus_handle(),
            });
            pane.open_item(Box::new(item), false, window, cx);
        });
        TestView
    });

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(
            pane.serialized(cx),
            SerializedPane {
                items: vec![SerializedPaneItem::Custom {
                    kind: "test-composite".into(),
                    state: serde_json::json!({ "group": "staged" }),
                }],
                active_item: Some(0),
            }
        );
    });
}

#[gpui::test]
fn restored_preview_is_fixed(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);

    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            let source =
                cx.new(|cx| TestSourceItem::new(buffer.clone(), PathBuf::from("restored.svg"), cx));
            let context = crate::preview::PreviewContext {
                project: pane.project.clone(),
                open_path: None,
            };
            crate::preview::open_persistent_preview(pane, Box::new(source), &context, window, cx)
                .expect("已注册的预览应能恢复");
        });
        TestView
    });

    cx.read_entity(&pane, |pane, cx| {
        let preview = pane.active_item().expect("预览应被加入标签栏");
        assert!(is_preview_item(preview, cx));
        assert!(!pane.is_transient_item(preview.item_id()));
    });
}

#[gpui::test]
fn unsupported_file_does_not_open_a_preview_tab(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let text_buffer = test_buffer(cx, "普通文本");
    open_file_in_test(cx, &pane, PathBuf::from("plain.txt"), text_buffer);
    toggle_preview_in_test(cx, &pane);
    cx.read_entity(&pane, |pane, _| assert_eq!(pane.tabs.len(), 1));
}

#[gpui::test]
async fn closing_preview_keeps_the_source_tab(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let svg_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(cx, &pane, PathBuf::from("close.svg"), svg_buffer);
    toggle_preview_in_test(cx, &pane);
    let preview_id = cx.read_entity(&pane, |pane, _| pane.active.unwrap());

    close_tab_in_test(cx, &pane, preview_id)
        .await
        .expect("已挂载 Pane 的关闭任务应成功");
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert!(!is_preview_item(pane.active_item().unwrap(), cx));
        assert!(pane.active.is_some());
    });
}

#[gpui::test]
async fn closing_source_keeps_its_preview(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(cx, &pane, PathBuf::from("close-source.svg"), buffer);
    toggle_preview_in_test(cx, &pane);
    let source_id = cx.read_entity(&pane, |pane, cx| {
        pane.tabs
            .iter()
            .find(|item| !is_preview_item(item.as_ref(), cx))
            .unwrap()
            .item_id()
    });

    close_tab_in_test(cx, &pane, source_id)
        .await
        .expect("已挂载 Pane 的关闭任务应成功");
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert!(is_preview_item(pane.active_item().unwrap(), cx));
        assert!(pane.active.is_some());
    });
}

#[gpui::test]
async fn showing_source_from_an_orphaned_preview_appends_a_tab(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let svg_buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_file_in_test(cx, &pane, PathBuf::from("orphaned.svg"), svg_buffer);
    toggle_preview_in_test(cx, &pane);
    let source_id = cx.read_entity(&pane, |pane, cx| {
        pane.tabs
            .iter()
            .find(|item| !is_preview_item(item.as_ref(), cx))
            .unwrap()
            .item_id()
    });

    close_tab_in_test(cx, &pane, source_id)
        .await
        .expect("已挂载 Pane 的关闭任务应成功");
    let text_buffer = test_buffer(cx, "另一个标签");
    open_file_in_test(cx, &pane, PathBuf::from("other.txt"), text_buffer);
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.activate_item_at(0, window, cx);
            let context = crate::preview::PreviewContext {
                project: pane.project.clone(),
                open_path: None,
            };
            toggle_preview_in_pane(pane, &context, window, cx);
        });
        TestView
    });

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 3);
        assert!(is_preview_item(pane.tabs[0].as_ref(), cx));
        assert_eq!(
            pane.tabs[1].item_path(cx).as_deref(),
            Some(Path::new("other.txt"))
        );
        assert_eq!(
            pane.tabs[2].item_path(cx).as_deref(),
            Some(Path::new("orphaned.svg"))
        );
        assert_eq!(pane.active, Some(pane.tabs[2].item_id()));
    });
}

#[gpui::test]
fn double_clicking_a_transient_tab_promotes_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, "临时标签");
    open_transient_file_in_test(cx, &pane, PathBuf::from("preview.txt"), buffer);
    let item_id = cx.read_entity(&pane, |pane, _| pane.active.unwrap());

    cx.update_entity(&pane, |pane, cx| {
        pane.promote_transient_tab(item_id, cx);
    });
    cx.read_entity(&pane, |pane, _| {
        assert!(pane.transient_items.is_empty());
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(pane.active, Some(item_id));
    });
}

#[gpui::test]
fn double_clicking_a_preview_tab_keeps_its_preview_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
    open_transient_file_in_test(cx, &pane, PathBuf::from("previewed.svg"), buffer);
    let item_id = cx.read_entity(&pane, |pane, _| pane.active.unwrap());

    cx.update_entity(&pane, |pane, cx| {
        pane.promote_transient_tab(item_id, cx);
    });
    cx.read_entity(&pane, |pane, cx| {
        assert!(pane.transient_items.is_empty());
        assert_eq!(pane.active, Some(item_id));
        assert_active_is_preview(pane, cx, true);
    });
}

#[gpui::test]
fn move_tab_reorders_tabs_correctly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);

    // 用 scratch Buffer 模拟多个标签
    for i in 0..4 {
        let buffer = test_buffer(cx, format!("内容{i}"));
        let path = PathBuf::from(format!("file{i}.txt"));
        open_file_in_test(cx, &pane, path, buffer);
    }

    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 4);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "file0.txt");
        assert_eq!(pane.tabs[1].tab_content_text(cx).as_ref(), "file1.txt");
        assert_eq!(pane.tabs[2].tab_content_text(cx).as_ref(), "file2.txt");
        assert_eq!(pane.tabs[3].tab_content_text(cx).as_ref(), "file3.txt");
    });

    // 移动：将索引 2 移到索引 0
    cx.update_entity(&pane, |pane, _| pane.move_tab(2, 0));
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 4);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "file2.txt");
        assert_eq!(pane.tabs[1].tab_content_text(cx).as_ref(), "file0.txt");
        assert_eq!(pane.tabs[2].tab_content_text(cx).as_ref(), "file1.txt");
        assert_eq!(pane.tabs[3].tab_content_text(cx).as_ref(), "file3.txt");
    });

    // 移动：将索引 0 移到索引 3（拖到末尾）
    cx.update_entity(&pane, |pane, _| pane.move_tab(0, 3));
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 4);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "file0.txt");
        assert_eq!(pane.tabs[1].tab_content_text(cx).as_ref(), "file1.txt");
        assert_eq!(pane.tabs[2].tab_content_text(cx).as_ref(), "file3.txt");
        assert_eq!(pane.tabs[3].tab_content_text(cx).as_ref(), "file2.txt");
    });

    // 移动：不动（自身）
    cx.update_entity(&pane, |pane, _| pane.move_tab(1, 1));
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 4);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "file0.txt");
    });

    // 移动：单标签拖到末尾 → 不应闪退
    let single_pane = cx.new(test_pane);
    let buffer = test_buffer(cx, "仅一个标签");
    open_file_in_test(cx, &single_pane, PathBuf::from("solo.txt"), buffer);
    cx.read_entity(&single_pane, |pane, _cx| {
        assert_eq!(pane.tabs.len(), 1);
    });
    // 拖到自身（from == to）— 无操作
    cx.update_entity(&single_pane, |pane, _| pane.move_tab(0, 0));
    cx.read_entity(&single_pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "solo.txt");
    });
    // 拖到末尾（to_ix 超出范围）— clamp 后不应闪退
    cx.update_entity(&single_pane, |pane, _| pane.move_tab(0, 1));
    cx.read_entity(&single_pane, |pane, cx| {
        assert_eq!(pane.tabs.len(), 1);
        assert_eq!(pane.tabs[0].tab_content_text(cx).as_ref(), "solo.txt");
    });
}

#[gpui::test]
async fn every_close_path_emits_removed(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 用户关闭标签和删除文件都必须通知项目树等订阅方。
    let buffer = test_buffer(cx, "内容");
    let pane = cx.new(test_pane);
    open_file_in_test(cx, &pane, PathBuf::from("a.txt"), buffer);
    let item_id = cx.read_entity(&pane, |pane, _| pane.active.unwrap());

    let removed = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&removed);
    let _subscription = cx.update(|cx| {
        cx.subscribe(&pane, move |_, event, _| {
            if matches!(event, PaneEvent::RemovedItem { .. }) {
                observed.borrow_mut().push(event.clone());
            }
        })
    });

    // 路径 1：close_tab 直接关闭 → Removed。
    close_tab_in_test(cx, &pane, item_id)
        .await
        .expect("已挂载 Pane 的关闭任务应成功");
    assert_eq!(removed.borrow().len(), 1, "close_tab 应发射 Removed");

    // 路径 2：删除文件触发 remove_path 关闭 → Removed。
    let buffer = test_buffer(cx, "内容");
    open_file_in_test(cx, &pane, PathBuf::from("b.txt"), buffer);
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.remove_path(Path::new("b.txt"), window, cx);
        });
        TestView
    });
    assert_eq!(
        removed.borrow().len(),
        2,
        "remove_path 关闭 tab 应发射 Removed"
    );
    cx.read_entity(&pane, |pane, _| assert!(pane.tabs.is_empty()));
}

#[gpui::test]
fn tab_bar_is_only_rendered_when_pane_has_an_active_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut pane = test_pane(cx);
        pane.enable_closed_tabs();
        pane
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");
    assert!(
        cx.debug_bounds("tab-bar-area").is_none(),
        "启用关闭历史后，空 Pane 仍不应渲染 TabBar"
    );

    assert!(
        cx.debug_bounds("default-page-empty").is_some(),
        "没有活动标签时使用共享默认默认内容"
    );
    let buffer = test_buffer(cx, "内容");
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            let item = cx.new(|cx| TestSourceItem::new(buffer, PathBuf::from("demo.txt"), cx));
            pane.open_item(Box::new(item), false, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");
    assert!(
        cx.debug_bounds("tab-bar-area").is_some(),
        "存在活动项时应恢复 TabBar"
    );
}

#[gpui::test]
fn clicking_empty_pane_area_moves_focus_to_pane(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 决定性验证：点击空白 pane（无活动文件）后，焦点转移给 pane 自身
    // （gpui 对 track_focus 元素的"聚焦点击"内建行为：mouse down Bubble 阶段自动 window.focus）。
    // 这解释了"项目树/终端点击空白 pane 后失焦"——焦点去了 pane，行为正确；
    // 终端光标消失依赖 on_blur（焦点事件在下一帧绘制时分发），测试环境窗口不激活、
    // 焦点事件路径被清空，无法在单测中验证 on_blur 时序。
    let (pane, cx) = cx.add_window_view(|_, cx| test_pane(cx));
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 用一个独立的焦点句柄模拟"外部组件（如终端）持有焦点"。
    let external_focus = cx.update(|_, app| app.focus_handle());
    cx.update(|window, cx| window.focus(&external_focus, cx));
    cx.run_until_parked();
    cx.update(|window, _| {
        assert!(external_focus.is_focused(window), "前置：外部句柄应已聚焦");
    });

    // 点击默认页面操作区之外的空白位置。
    let bounds = cx.update(|window, _| window.bounds());
    let click: Point<Pixels> = Point::new(bounds.size.width / 4.0, bounds.size.height / 4.0);
    cx.simulate_mouse_down(click, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.run_until_parked();

    cx.update(|window, cx| {
        assert!(
            !external_focus.is_focused(window),
            "点击空白 pane 转移了焦点"
        );
        assert!(
            pane.read(cx).focus.is_focused(window),
            "焦点应转移到 pane 自身（track_focus 的聚焦点击）"
        );
    });
}

#[gpui::test]
fn external_preview_opens_only_on_explicit_toggle(cx: &mut TestAppContext) {
    struct ExternalPreview;

    impl crate::ExternalPreviewProvider for ExternalPreview {
        fn supports(&self, _: &dyn ItemHandle, path: &Path, _: &App) -> bool {
            path.extension().is_some_and(|extension| extension == "svg")
        }

        fn label(&self) -> &'static str {
            "外部预览"
        }

        fn open(
            &self,
            _: &mut crate::Workspace,
            _: Box<dyn ItemHandle>,
            _: PathBuf,
            _: &mut Window,
            _: &mut Context<crate::Workspace>,
        ) {
        }
    }

    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::register_external_preview(ExternalPreview, cx));
    let pane = cx.new(test_pane);
    let path = PathBuf::from("paper.svg");
    let buffer = test_buffer(cx, "论文");
    open_transient_file_in_test(cx, &pane, path.clone(), buffer);

    let external = toggle_preview_in_test(cx, &pane);
    assert_eq!(external.as_ref(), Some(&path));
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs().len(), 1);
        assert_eq!(pane.active_path(cx), Some(path));
    });

    // 同一源码有多个适用的预览实现时，显式操作使用最后注册的实现。
    init_previews(cx);
    assert!(toggle_preview_in_test(cx, &pane).is_none());
    cx.read_entity(&pane, |pane, cx| {
        assert!(pane.active_item().unwrap().as_preview_item(cx).is_some());
    });
}

#[gpui::test]
async fn closing_an_unmounted_pane_reports_failure_without_removing_the_item(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, "未挂载的文档");
    open_file_in_test(cx, &pane, PathBuf::from("unmounted.txt"), buffer);
    let item_id = cx.read_entity(&pane, |pane, _| pane.active.unwrap());
    let mut close = None;
    cx.add_window_view(|window, cx| {
        close = Some(pane.update(cx, |pane, cx| pane.close_tab(item_id, window, cx)));
        TestView
    });
    let result = close.expect("关闭入口必须返回任务").await;
    assert!(result.is_err(), "缺少真实窗口归属不能伪装为关闭成功");
    cx.read_entity(&pane, |pane, _| assert_eq!(pane.tabs.len(), 1));
}

/// 源码标签未加入 Pane 时，编辑事实仍应固定唯一的临时预览并允许持久化。
#[gpui::test]
fn editing_source_held_by_transient_preview_pins_the_preview(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_previews(cx);
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, "<svg/>");
    open_transient_file_in_test(cx, &pane, PathBuf::from("hidden-source.svg"), buffer);
    let source = pane.read_with(cx, |pane, cx| {
        pane.active_item()
            .unwrap()
            .as_preview_item(cx)
            .unwrap()
            .source_item(cx)
            .act_as::<TestSourceItem>(cx)
            .unwrap()
    });
    source.update(cx, |source, cx| source.set_text("已修改", cx));
    cx.run_until_parked();
    pane.read_with(cx, |pane, cx| {
        assert_eq!(pane.tabs().len(), 1);
        assert!(pane.transient_items.is_empty());
        assert_eq!(
            pane.serialized(cx).items,
            vec![SerializedPaneItem::Preview(PathBuf::from(
                "hidden-source.svg"
            ))]
        );
    });
}

/// 标签移除即停止消费其事件；同一源码重新加入后也只能有一份标签订阅。
#[gpui::test]
fn removed_item_stops_reporting_errors_and_reopen_subscribes_once(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane = cx.new(test_pane);
    let buffer = test_buffer(cx, "订阅生命周期");
    let source = cx.new(|cx| TestSourceItem::new(buffer, PathBuf::from("subscription.txt"), cx));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let reported = errors.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&pane, move |_, event, _| {
            if let PaneEvent::ItemError { message } = event {
                reported.borrow_mut().push(message.clone());
            }
        })
    });
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(source.clone()), false, window, cx);
            pane.remove_tab(source.entity_id(), window, cx);
        });
        TestView
    });
    source.update(cx, |_, cx| cx.emit(TestEvent::Failed));
    cx.run_until_parked();
    assert!(errors.borrow().is_empty());
    cx.add_window_view(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(source.clone()), false, window, cx)
        });
        TestView
    });
    source.update(cx, |_, cx| cx.emit(TestEvent::Failed));
    cx.run_until_parked();
    assert_eq!(*errors.borrow(), vec!["标签订阅诊断"]);
}

#[gpui::test]
fn tab_right_click_context_menu_supports_path_copy_and_batch_close(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (pane, cx) = cx.add_window_view(|_, cx| test_pane(cx));

    let open_path = |cx: &mut gpui::VisualTestContext, name: &str| {
        let buffer = cx.update(|_, cx| {
            let text = Buffer::from_text("content".to_owned(), BufferConfig::default())
                .expect("应创建 Buffer");
            let lang =
                cx.new(|cx| LanguageBuffer::new(text, None, Arc::new(LanguageRegistry::new()), cx));
            cx.new(|cx| MultiBuffer::singleton(lang, cx))
        });
        let path = directory.path().join(name);
        let item = cx.new(|cx| TestSourceItem::new(buffer, path, cx));
        let item_id = item.entity_id();
        cx.update(|window, cx| {
            pane.update(cx, |pane, cx| {
                pane.open_item(Box::new(item), false, window, cx);
            });
        });
        item_id
    };

    let a_id = open_path(cx, "a.rs");
    let b_id = open_path(cx, "b.rs");
    let c_id = open_path(cx, "c.rs");
    cx.run_until_parked();
    assert_eq!(
        pane.read_with(cx, |pane, _| pane.active_item().map(|item| item.item_id())),
        Some(c_id)
    );

    // 对非活动标签 a.rs 打开右键菜单：不应切换当前活动标签，且可复制其绝对路径。
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.deploy_tab_context_menu(a_id, gpui::point(px(20.0), px(12.0)), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(pane.read_with(cx, |pane, _| pane.context_menu.is_open()));
    assert_eq!(
        pane.read_with(cx, |pane, _| pane.active_item().map(|item| item.item_id())),
        Some(c_id),
        "右键非活动标签不应切换当前活动标签"
    );

    // 对 a.rs：启用项顺序为 0=向右分屏，1=向下分屏，2=关闭当前标签，3=关闭其他标签，4=关闭右侧所有标签（左侧禁用），5=复制绝对路径...
    for _ in 0..6 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    assert!(!pane.read_with(cx, |pane, _| pane.context_menu.is_open()));
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(directory.path().join("a.rs").to_string_lossy().into_owned())
    );

    // 对 b.rs 选“关闭右侧所有标签”：启用项 0=向右分屏，1=向下分屏，2=关闭当前标签，3=关闭其他标签，4=关闭左侧所有标签，5=关闭右侧所有标签。
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.deploy_tab_context_menu(b_id, gpui::point(px(80.0), px(12.0)), window, cx);
        });
    });
    cx.run_until_parked();
    for _ in 0..6 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    let remaining: Vec<_> =
        pane.read_with(cx, |pane, _| pane.tabs().map(|tab| tab.item_id()).collect());
    assert_eq!(remaining, vec![a_id, b_id]);

    // 再开 d.rs，对 b.rs 选“关闭左侧所有标签”：仅关闭 a.rs，保留 b.rs 和 d.rs。
    let d_id = open_path(cx, "d.rs");
    cx.run_until_parked();
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.deploy_tab_context_menu(b_id, gpui::point(px(80.0), px(12.0)), window, cx);
        });
    });
    cx.run_until_parked();
    for _ in 0..5 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    let remaining: Vec<_> =
        pane.read_with(cx, |pane, _| pane.tabs().map(|tab| tab.item_id()).collect());
    assert_eq!(remaining, vec![b_id, d_id]);

    // 对 b.rs 选“关闭其他标签”：只剩 b.rs。
    cx.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.deploy_tab_context_menu(b_id, gpui::point(px(80.0), px(12.0)), window, cx);
        });
    });
    cx.run_until_parked();
    for _ in 0..4 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    let remaining: Vec<_> =
        pane.read_with(cx, |pane, _| pane.tabs().map(|tab| tab.item_id()).collect());
    assert_eq!(remaining, vec![b_id]);
}

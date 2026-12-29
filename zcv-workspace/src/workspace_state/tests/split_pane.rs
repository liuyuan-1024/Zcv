//! 多 Pane 分屏、克隆、源码与预览分屏、跨 Pane 拖拽与递归持久化行为测试。

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Modifiers, Render, SharedString,
    TestAppContext, VisualTestContext, Window, div,
};
use zcv_actions::TogglePreview;
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::MultiBuffer;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::super::*;
use crate::{
    Item, ItemEvent, ItemHandle, ItemProvider, LoadedFile, PreviewControls, PreviewDocument,
    PreviewItem, PreviewItemHandle, PreviewProvider, SplitDirection, StatusItemView, WindowZoom,
    layout_state::{SerializedAxis, WorkspaceLayout},
    register, register_item_provider,
    test_support::{empty_project_default, empty_workspace, init_test_storage, workspace_in_dir},
};

fn activate_next_pane(
    ws: &mut Workspace,
    delta: isize,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let panes = ws.center.panes();
    if panes.len() <= 1 {
        return;
    }
    let current = panes
        .iter()
        .position(|pane| *pane == ws.active_pane)
        .unwrap_or(0);
    let next = (current as isize + delta).rem_euclid(panes.len() as isize) as usize;
    ws.activate_pane(panes[next].clone(), window, cx);
}

struct SplitTestItem {
    title: SharedString,
    path: Option<PathBuf>,
    multi_buffer: Option<Entity<MultiBuffer>>,
    cloneable: bool,
    focus: FocusHandle,
}

impl SplitTestItem {
    fn cloneable(title: impl Into<SharedString>, path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            path: Some(path),
            multi_buffer: None,
            cloneable: true,
            focus: cx.focus_handle(),
        }
    }

    fn non_cloneable(title: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            path: None,
            multi_buffer: None,
            cloneable: false,
            focus: cx.focus_handle(),
        }
    }
}

impl EventEmitter<ItemEvent> for SplitTestItem {}
impl Focusable for SplitTestItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SplitTestItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus).child(self.title.clone())
    }
}
impl Item for SplitTestItem {
    type Event = ItemEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        self.title.clone()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        self.path.clone()
    }
    fn multi_buffer(&self, _: &App) -> Option<Entity<MultiBuffer>> {
        self.multi_buffer.clone()
    }
    fn clone_on_split(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn ItemHandle>> {
        if !self.cloneable {
            return None;
        }
        let (title, path, multi_buffer) = (
            self.title.clone(),
            self.path.clone(),
            self.multi_buffer.clone(),
        );
        Some(Box::new(cx.new(|cx| Self {
            title,
            path,
            multi_buffer,
            cloneable: true,
            focus: cx.focus_handle(),
        })))
    }
}

struct SplitPreviewView {
    path: PathBuf,
    source: Box<dyn ItemHandle>,
    focus: FocusHandle,
}

impl EventEmitter<ItemEvent> for SplitPreviewView {}
impl Focusable for SplitPreviewView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SplitPreviewView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus).child("preview")
    }
}
impl Item for SplitPreviewView {
    type Event = ItemEvent;
    fn tab_content_text(&self, _: &App) -> SharedString {
        "预览".into()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}
impl PreviewItem for SplitPreviewView {
    fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
        self.source.boxed_clone()
    }
}

struct MarkdownTestPreviewProvider;
impl PreviewProvider for MarkdownTestPreviewProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension().and_then(|ext| ext.to_str()) == Some("md")
    }
    fn create(&self, document: PreviewDocument, cx: &mut App) -> Box<dyn ItemHandle> {
        Box::new(cx.new(|cx| SplitPreviewView {
            path: document.path,
            source: document.source_item,
            focus: cx.focus_handle(),
        }))
    }
}

struct SplitFileProvider;
impl ItemProvider for SplitFileProvider {
    fn supports(&self, _: &Path, _: &App) -> bool {
        true
    }
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        _: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        let title: SharedString = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
            .into();
        Task::ready(Ok(LoadedFile::new(path.clone(), move |cx| {
            Box::new(cx.new(|cx| SplitTestItem::cloneable(title, path, cx)))
        })))
    }
}

struct RecordingStatusItem(Rc<RefCell<Vec<Option<String>>>>);
impl Render for RecordingStatusItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl StatusItemView for RecordingStatusItem {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self.0
            .borrow_mut()
            .push(item.map(|item| item.tab_content_text(cx).to_string()));
    }
}

fn open_in(pane: &Entity<Pane>, item: Box<dyn ItemHandle>, window: &mut Window, cx: &mut App) {
    pane.update(cx, |pane, cx| pane.open_item(item, false, window, cx));
}

fn markdown_source(cx: &mut App) -> Entity<SplitTestItem> {
    let buffer = Buffer::from_text("# 标题".to_string(), BufferConfig::default()).unwrap();
    let lang =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(lang, cx));
    cx.new(|cx| SplitTestItem {
        title: "README.md".into(),
        path: Some(PathBuf::from("README.md")),
        multi_buffer: Some(multi_buffer),
        cloneable: true,
        focus: cx.focus_handle(),
    })
}

fn markdown_preview(source: Entity<SplitTestItem>, cx: &mut App) -> Entity<SplitPreviewView> {
    cx.new(|cx| SplitPreviewView {
        path: PathBuf::from("README.md"),
        source: Box::new(source),
        focus: cx.focus_handle(),
    })
}

fn preview_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register(MarkdownTestPreviewProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        empty_workspace(Arc::new(LanguageRegistry::new()), window, cx)
    });
    visual.run_until_parked();
    (workspace, visual)
}

fn attach_preview_controls(pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Workspace>) {
    let owner = cx.weak_entity();
    let controls = cx.new(|_| PreviewControls::new(owner));
    let toolbar = pane.read(cx).toolbar().clone();
    toolbar.update(cx, |toolbar, cx| toolbar.add_item(controls, window, cx));
}

#[gpui::test]
fn split_clones_or_moves_items_and_auto_removes_empty_split_pane(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let pane_init_count = Arc::new(AtomicUsize::new(0));
    let init_counter = pane_init_count.clone();
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project_default(cx),
            dir.path().to_path_buf(),
            dir.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |ws, window, cx| {
                ws.on_pane_added(
                    move |_, _, _| {
                        init_counter.fetch_add(1, Ordering::SeqCst);
                    },
                    window,
                    cx,
                );
            },
        )
    });
    visual.run_until_parked();
    assert_eq!(pane_init_count.load(Ordering::SeqCst), 1);

    // 1. 可克隆项分屏产生独立实体；关闭最后一个标签后右侧分屏自动移除。
    let (left_pane, right_pane, right_item_id) = workspace.update_in(visual, |ws, window, cx| {
        let left = ws.active_pane().clone();
        let item = cx.new(|cx| SplitTestItem::cloneable("a.rs", PathBuf::from("a.rs"), cx));
        let item_id = item.entity_id();
        open_in(&left, Box::new(item), window, cx);

        let right = ws
            .split_pane(left.clone(), SplitDirection::Right, window, cx)
            .expect("克隆分屏应创建新 Pane");
        assert_eq!(ws.pane_count(), 2);
        assert!(ws.is_active_pane(&right));
        assert_eq!(pane_init_count.load(Ordering::SeqCst), 2);

        let right_item = right.read(cx).active_item().unwrap();
        let right_id = right_item.item_id();
        assert_ne!(right_id, item_id, "克隆分屏应产生独立的视图实体");
        assert_eq!(right_item.item_path(cx), Some(PathBuf::from("a.rs")));
        (left, right, right_id)
    });
    right_pane.update_in(visual, |pane, window, cx| {
        pane.remove_tab(right_item_id, window, cx)
    });
    visual.run_until_parked();
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.pane_count(), 1);
        assert!(ws.is_active_pane(&left_pane));
        assert_eq!(left_pane.read(cx).tabs().count(), 1);
    });

    // 2. 单个不可克隆项不拆空分屏；多标签时将不可克隆项移到新分屏。
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        empty_workspace(Arc::new(LanguageRegistry::new()), window, cx)
    });
    visual.run_until_parked();
    workspace.update_in(visual, |ws, window, cx| {
        let pane = ws.active_pane().clone();
        let first = cx.new(|cx| SplitTestItem::non_cloneable("only", cx));
        open_in(&pane, Box::new(first), window, cx);
        assert!(
            ws.split_pane(pane.clone(), SplitDirection::Right, window, cx)
                .is_none()
        );
        assert_eq!(ws.pane_count(), 1);

        let second = cx.new(|cx| SplitTestItem::non_cloneable("second", cx));
        let second_id = second.entity_id();
        open_in(&pane, Box::new(second), window, cx);
        let right = ws
            .split_pane(pane.clone(), SplitDirection::Right, window, cx)
            .expect("多标签时应移动不可克隆标签到新分屏");
        assert_eq!(ws.pane_count(), 2);
        assert_eq!(pane.read(cx).tabs().count(), 1);
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), second_id);
    });
}

#[gpui::test]
fn toggle_preview_opens_source_on_right_and_reuses_right_pane(cx: &mut TestAppContext) {
    let (workspace, visual) = preview_workspace(cx);

    workspace.update_in(visual, |ws, window, cx| {
        let preview_pane = ws.active_pane().clone();
        let source = markdown_source(cx);
        let source_id = source.entity_id();
        let preview = markdown_preview(source, cx);
        let preview_id = preview.entity_id();
        open_in(&preview_pane, Box::new(preview), window, cx);

        ws.toggle_preview(preview_id, window, cx);
        let right = ws.active_pane().clone();
        assert_eq!(ws.panes(), vec![preview_pane.clone(), right.clone()]);
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), source_id);
        assert_eq!(preview_pane.read(cx).tabs().count(), 1);
    });
    visual.run_until_parked();

    workspace.update_in(visual, |ws, window, cx| {
        let right = ws.active_pane().clone();
        let preview_pane = ws.panes()[0].clone();
        let source_id = right.read(cx).active_item().unwrap().item_id();
        right.update(cx, |pane, cx| {
            let other = cx.new(|cx| SplitTestItem::non_cloneable("其他", cx));
            pane.open_item(Box::new(other), false, window, cx);
            pane.remove_tab(source_id, window, cx);
        });
        ws.toggle_preview(
            preview_pane.read(cx).active_item().unwrap().item_id(),
            window,
            cx,
        );
        assert_eq!(ws.pane_count(), 2);
        assert!(ws.is_active_pane(&right));
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), source_id);
        assert_eq!(right.read(cx).tabs().count(), 2);
    });
}

#[gpui::test]
fn preview_button_reopens_preview_and_reuses_existing_preview(cx: &mut TestAppContext) {
    // 1. 关闭原预览标签后，点击源码侧预览按钮重新打开预览。
    let (workspace, visual) = preview_workspace(cx);
    workspace.update_in(visual, |ws, window, cx| {
        let origin = ws.active_pane().clone();
        let preview = markdown_preview(markdown_source(cx), cx);
        let id = preview.entity_id();
        origin.update(cx, |pane, cx| {
            let other = cx.new(|cx| SplitTestItem::non_cloneable("其他", cx));
            pane.open_item(Box::new(other), false, window, cx);
            pane.open_item(Box::new(preview), false, window, cx);
        });
        ws.toggle_preview(id, window, cx);
        attach_preview_controls(ws.active_pane(), window, cx);
        ws.activate_pane(origin.clone(), window, cx);
        origin.update(cx, |pane, cx| pane.remove_tab(id, window, cx));
    });
    visual.run_until_parked();
    assert_eq!(visual.read_entity(&workspace, |ws, _| ws.pane_count()), 2);
    let button = visual.debug_bounds("document-preview").unwrap();
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.pane_count(), 3);
        assert!(
            ws.active_pane()
                .read(cx)
                .active_item()
                .unwrap()
                .as_preview_item(cx)
                .is_some()
        );
    });

    // 2. 源码侧点击预览按钮在右侧分屏打开并复用已有预览，快捷键在两侧切换。
    let (workspace, visual) = preview_workspace(cx);
    workspace.update_in(visual, |ws, window, cx| {
        let source_pane = ws.active_pane().clone();
        let source = markdown_source(cx);
        open_in(&source_pane, Box::new(source), window, cx);
        attach_preview_controls(&source_pane, window, cx);
    });
    visual.run_until_parked();

    for _ in 0..2 {
        let button = visual.debug_bounds("document-preview").unwrap();
        visual.simulate_click(button.center(), Modifiers::default());
        visual.run_until_parked();
        workspace.update_in(visual, |ws, window, cx| {
            assert_eq!(ws.pane_count(), 2);
            let right = ws.panes()[1].clone();
            assert!(ws.is_active_pane(&right));
            let item = right.read(cx).active_item().unwrap();
            assert!(item.as_preview_item(cx).is_some());
            assert!(item.item_focus_handle(cx).is_focused(window));
        });
    }

    let panes = visual.read_entity(&workspace, |ws, _| ws.panes());
    for expected in &panes {
        visual.dispatch_action(TogglePreview);
        visual.run_until_parked();
        visual.read_entity(&workspace, |ws, _| {
            assert!(ws.is_active_pane(expected));
            assert_eq!(ws.panes(), panes);
        });
    }
}

#[gpui::test]
fn move_item_across_panes_drop_to_split_and_status_bar_follows_active_pane(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let recorded_titles = Rc::new(RefCell::new(Vec::new()));
    let titles_for_status = recorded_titles.clone();

    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project_default(cx),
            dir.path().to_path_buf(),
            dir.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |ws, _, cx| {
                let status = cx.new(|_| RecordingStatusItem(titles_for_status));
                ws.status_bar()
                    .update(cx, |bar, cx| bar.add_left_item(status, cx));
            },
        )
    });
    visual.run_until_parked();

    workspace.update_in(visual, |ws, window, cx| {
        let left = ws.active_pane().clone();
        let a = cx.new(|cx| SplitTestItem::cloneable("a.rs", PathBuf::from("a.rs"), cx));
        let b = cx.new(|cx| SplitTestItem::cloneable("b.rs", PathBuf::from("b.rs"), cx));
        let (a_id, b_id) = (a.entity_id(), b.entity_id());
        open_in(&left, Box::new(a), window, cx);
        open_in(&left, Box::new(b), window, cx);

        ws.drop_item_to_split(
            left.clone(),
            b_id,
            left.clone(),
            SplitDirection::Down,
            window,
            cx,
        );
        assert_eq!(ws.pane_count(), 2);
        let bottom = ws.active_pane().clone();
        assert_eq!(left.read(cx).tabs().count(), 1);
        assert_eq!(bottom.read(cx).active_item().unwrap().item_id(), b_id);

        activate_next_pane(ws, 1, window, cx);
        assert!(ws.is_active_pane(&left));
        assert_eq!(
            recorded_titles
                .borrow()
                .last()
                .cloned()
                .flatten()
                .as_deref(),
            Some("a.rs")
        );

        ws.move_item_to_pane(left, a_id, bottom.clone(), Some(0), window, cx);
        assert_eq!(ws.pane_count(), 1);
        assert!(ws.is_active_pane(&bottom));
        let titles: Vec<_> = bottom
            .read(cx)
            .tabs()
            .map(|tab| tab.tab_content_text(cx).to_string())
            .collect();
        assert_eq!(titles, vec!["a.rs", "b.rs"]);
    });
}

#[gpui::test]
fn nested_split_layout_round_trips_and_collapses_empty_splits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [a, b, c] = ["a.rs", "b.rs", "c.rs"].map(|name| {
        let p = dir.path().join(name);
        fs::write(&p, name).unwrap();
        AbsolutePathBuf::canonicalize(&p).unwrap().into_path_buf()
    });
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(SplitFileProvider, cx);
    });

    // 1. 嵌套三 Pane 分屏持久化与恢复。
    let layout_dir = dir.path().join("layouts");
    fs::create_dir(&layout_dir).unwrap();
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        workspace_in_dir(
            empty_project_default(cx),
            layout_dir.clone(),
            dir.path().join("bounds.json"),
            window,
            cx,
        )
    });
    visual.run_until_parked();
    workspace.update_in(visual, |ws, window, cx| {
        let p1 = ws.active_pane().clone();
        open_in(
            &p1,
            Box::new(cx.new(|cx| SplitTestItem::cloneable("a.rs", a.clone(), cx))),
            window,
            cx,
        );
        let p2 = ws
            .split_pane(p1, SplitDirection::Right, window, cx)
            .unwrap();
        open_in(
            &p2,
            Box::new(cx.new(|cx| SplitTestItem::cloneable("b.rs", b.clone(), cx))),
            window,
            cx,
        );
        let p3 = ws.split_pane(p2, SplitDirection::Down, window, cx).unwrap();
        open_in(
            &p3,
            Box::new(cx.new(|cx| SplitTestItem::cloneable("c.rs", c.clone(), cx))),
            window,
            cx,
        );
        assert_eq!(ws.pane_count(), 3);
        ws.flush_layout(cx).expect("应保存嵌套分屏布局");
    });

    let (restored, visual) = cx.add_window_view(|window, cx| {
        workspace_in_dir(
            empty_project_default(cx),
            layout_dir,
            dir.path().join("bounds.json"),
            window,
            cx,
        )
    });
    visual.run_until_parked();
    visual.read_entity(&restored, |ws, cx| {
        assert_eq!(ws.pane_count(), 3);
        let paths: Vec<_> = ws
            .panes()
            .into_iter()
            .map(|p| p.read(cx).active_path(cx))
            .collect();
        assert_eq!(paths, vec![Some(a), Some(b), Some(c)]);
    });

    // 2. 启动时自动收起已保存的空分屏并写回单个默认编辑区。
    let empty_dir = tempfile::tempdir().unwrap();
    let layout_path = layout_state::path_in(empty_dir.path(), &[]);
    let empty = SerializedPaneGroup::default();
    let saved_layout = WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        center: SerializedPaneGroup::Axis {
            axis: SerializedAxis::Horizontal,
            members: vec![empty.clone(), empty.clone()],
            flexes: vec![1., 1.],
        },
        ..Default::default()
    };
    fs::write(&layout_path, serde_json::to_vec(&saved_layout).unwrap()).unwrap();

    let (workspace, visual) = cx.add_window_view(|window, cx| {
        workspace_in_dir(
            empty_project_default(cx),
            empty_dir.path().to_path_buf(),
            empty_dir.path().join("bounds.json"),
            window,
            cx,
        )
    });
    visual.run_until_parked();
    workspace.update(visual, |ws, cx| {
        assert_eq!(ws.pane_count(), 1, "启动时只显示一个默认编辑区");
        assert!(ws.active_pane().read(cx).is_empty());
        ws.flush_layout(cx).unwrap();
    });
    let saved: WorkspaceLayout = serde_json::from_slice(&fs::read(layout_path).unwrap()).unwrap();
    assert_eq!(saved.center, empty, "保存已收起空分屏的实际布局");
}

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
    register, register_item_provider,
    test_support::{QuietWatcher, empty_workspace, init_test_storage},
};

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

    fn with_buffer(
        title: impl Into<SharedString>,
        path: PathBuf,
        buffer: Entity<MultiBuffer>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            title: title.into(),
            path: Some(path),
            multi_buffer: Some(buffer),
            cloneable: true,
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn ItemHandle>> {
        if !self.cloneable {
            return None;
        }
        let title = self.title.clone();
        let path = self.path.clone();
        let multi_buffer = self.multi_buffer.clone();
        let cloned = cx.new(|cx| Self {
            title,
            path,
            multi_buffer,
            cloneable: true,
            focus: cx.focus_handle(),
        });
        Some(Box::new(cloned))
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
        _project: Entity<Project>,
        _cx: &mut App,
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

struct RecordingStatusItem {
    titles: Rc<RefCell<Vec<Option<String>>>>,
}

impl Render for RecordingStatusItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl StatusItemView for RecordingStatusItem {
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>) {
        self.titles
            .borrow_mut()
            .push(item.map(|item| item.tab_content_text(cx).to_string()));
    }
}

fn empty_project(cx: &mut App) -> Entity<Project> {
    cx.new(|cx| {
        Project::new_with_watcher(
            Vec::new(),
            Arc::new(QuietWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    })
}

#[gpui::test]
fn split_clones_cloneable_item_and_auto_removes_empty_split_pane(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let pane_init_count = Arc::new(AtomicUsize::new(0));
    let init_counter = pane_init_count.clone();
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                workspace.on_pane_added(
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

    let (left_pane, right_pane, right_item_id) =
        workspace.update_in(visual, |workspace, window, cx| {
            let left_pane = workspace.active_pane().clone();
            let item = cx.new(|cx| SplitTestItem::cloneable("a.rs", PathBuf::from("a.rs"), cx));
            let item_id = item.entity_id();
            left_pane.update(cx, |pane, cx| {
                pane.open_item(Box::new(item), false, window, cx)
            });

            let right_pane = workspace
                .split_pane(left_pane.clone(), SplitDirection::Right, window, cx)
                .expect("克隆分屏应创建新 Pane");
            assert_eq!(workspace.pane_count(), 2);
            assert!(workspace.is_active_pane(&right_pane));
            assert_eq!(pane_init_count.load(Ordering::SeqCst), 2);

            let right_item_id = right_pane.read(cx).active_item().unwrap().item_id();
            assert_ne!(right_item_id, item_id, "克隆分屏应产生独立的视图实体");
            assert_eq!(
                right_pane.read(cx).active_item().unwrap().item_path(cx),
                Some(PathBuf::from("a.rs"))
            );
            (left_pane, right_pane, right_item_id)
        });

    // 关闭右侧分屏的最后一个标签后，右侧分屏自动收敛移除，活跃态回到左侧根 Pane。
    right_pane.update_in(visual, |pane, window, cx| {
        pane.remove_tab(right_item_id, window, cx);
    });
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 1);
        assert!(workspace.is_active_pane(&left_pane));
        assert_eq!(left_pane.read(cx).tabs().count(), 1);
    });
}

#[gpui::test]
fn split_moves_non_cloneable_item_and_skips_single_non_cloneable_tab(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();

    workspace.update_in(visual, |workspace, window, cx| {
        let pane = workspace.active_pane().clone();
        let first = cx.new(|cx| SplitTestItem::non_cloneable("only", cx));
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(first), false, window, cx)
        });

        // 单个不可克隆标签时不拆分出空分屏。
        assert!(
            workspace
                .split_pane(pane.clone(), SplitDirection::Right, window, cx)
                .is_none()
        );
        assert_eq!(workspace.pane_count(), 1);

        // 打开第二个不可克隆标签后，分屏将其移动到新 Pane。
        let second = cx.new(|cx| SplitTestItem::non_cloneable("second", cx));
        let second_id = second.entity_id();
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(second), false, window, cx)
        });

        let right = workspace
            .split_pane(pane.clone(), SplitDirection::Right, window, cx)
            .expect("多标签时应移动不可克隆标签到新分屏");
        assert_eq!(workspace.pane_count(), 2);
        assert_eq!(pane.read(cx).tabs().count(), 1);
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), second_id);
    });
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
    let workspace = cx.weak_entity();
    let controls = cx.new(|_| PreviewControls::new(workspace));
    let toolbar = pane.read(cx).toolbar().clone();
    toolbar.update(cx, |toolbar, cx| toolbar.add_item(controls, window, cx));
}

#[gpui::test]
fn toggle_preview_opens_source_on_right_and_reuses_right_pane(cx: &mut TestAppContext) {
    let (workspace, visual) = preview_workspace(cx);

    workspace.update_in(visual, |workspace, window, cx| {
        let preview_pane = workspace.active_pane().clone();
        let source = markdown_source(cx);
        let source_id = source.entity_id();
        let preview = cx.new(|cx| SplitPreviewView {
            path: PathBuf::from("README.md"),
            source: Box::new(source),
            focus: cx.focus_handle(),
        });
        let preview_id = preview.entity_id();
        preview_pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(preview), false, window, cx)
        });

        workspace.toggle_preview(preview_id, window, cx);
        let right = workspace.active_pane().clone();
        assert_eq!(workspace.panes(), vec![preview_pane.clone(), right.clone()]);
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), source_id);
        assert_eq!(preview_pane.read(cx).tabs().count(), 1);
    });
    visual.run_until_parked();

    workspace.update_in(visual, |workspace, window, cx| {
        let right = workspace.active_pane().clone();
        let preview_pane = workspace.panes()[0].clone();
        let source_id = right.read(cx).active_item().unwrap().item_id();
        right.update(cx, |pane, cx| {
            let other = cx.new(|cx| SplitTestItem::non_cloneable("其他", cx));
            pane.open_item(Box::new(other), false, window, cx);
            pane.remove_tab(source_id, window, cx);
        });
        workspace.toggle_preview(
            preview_pane.read(cx).active_item().unwrap().item_id(),
            window,
            cx,
        );
        assert_eq!(workspace.pane_count(), 2);
        assert!(workspace.is_active_pane(&right));
        assert_eq!(right.read(cx).active_item().unwrap().item_id(), source_id);
        assert_eq!(right.read(cx).tabs().count(), 2);
    });
}

fn markdown_source(cx: &mut App) -> Entity<SplitTestItem> {
    let buffer = Buffer::from_text("# 标题".to_string(), BufferConfig::default()).unwrap();
    let lang_buffer =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(lang_buffer, cx));
    cx.new(|cx| {
        SplitTestItem::with_buffer("README.md", PathBuf::from("README.md"), multi_buffer, cx)
    })
}

#[gpui::test]
fn preview_button_reopens_preview_after_closing_original_tab(cx: &mut TestAppContext) {
    let (workspace, visual) = preview_workspace(cx);

    workspace.update_in(visual, |workspace, window, cx| {
        let origin = workspace.active_pane().clone();
        let source = markdown_source(cx);
        let preview = cx.new(|cx| SplitPreviewView {
            path: PathBuf::from("README.md"),
            source: Box::new(source),
            focus: cx.focus_handle(),
        });
        let id = preview.entity_id();
        origin.update(cx, |pane, cx| {
            let other = cx.new(|cx| SplitTestItem::non_cloneable("其他", cx));
            pane.open_item(Box::new(other), false, window, cx);
            pane.open_item(Box::new(preview), false, window, cx);
        });
        workspace.toggle_preview(id, window, cx);
        attach_preview_controls(workspace.active_pane(), window, cx);

        workspace.activate_pane(origin.clone(), window, cx);
        origin.update(cx, |pane, cx| pane.remove_tab(id, window, cx));
    });
    visual.run_until_parked();
    assert_eq!(
        visual.read_entity(&workspace, |workspace, _| workspace.pane_count()),
        2
    );
    let button = visual.debug_bounds("document-preview").unwrap();
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 3);
        assert!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .unwrap()
                .as_preview_item(cx)
                .is_some()
        );
    });
}

#[gpui::test]
fn toggle_preview_opens_in_right_split_and_reuses_existing_preview(cx: &mut TestAppContext) {
    let (workspace, visual) = preview_workspace(cx);

    workspace.update_in(visual, |workspace, window, cx| {
        let source_pane = workspace.active_pane().clone();
        let source_item = markdown_source(cx);
        source_pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(source_item), false, window, cx)
        });

        attach_preview_controls(&source_pane, window, cx);
    });
    visual.run_until_parked();

    // 分屏后按钮位置改变，第二次仍点击源码侧的预览按钮。
    for _ in 0..2 {
        let button = visual.debug_bounds("document-preview").unwrap();
        visual.simulate_click(button.center(), Modifiers::default());
        visual.run_until_parked();
        workspace.update_in(visual, |workspace, window, cx| {
            assert_eq!(workspace.pane_count(), 2);
            let right = workspace.panes()[1].clone();
            assert!(workspace.is_active_pane(&right));
            let item = right.read(cx).active_item().unwrap();
            assert!(item.as_preview_item(cx).is_some());
            assert!(item.item_focus_handle(cx).is_focused(window));
        });
    }

    // 快捷键跟随工作区活动标签，在已有的源码和预览之间切换。
    let panes = visual.read_entity(&workspace, |workspace, _| workspace.panes());
    for expected in &panes {
        visual.dispatch_action(TogglePreview);
        visual.run_until_parked();
        visual.read_entity(&workspace, |workspace, _| {
            assert!(workspace.is_active_pane(expected));
            assert_eq!(workspace.panes(), panes);
        });
    }
}

#[gpui::test]
fn move_item_across_panes_drop_to_split_and_status_bar_follows_active_pane(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let recorded_titles = Rc::new(RefCell::new(Vec::new()));
    let titles_for_status = recorded_titles.clone();

    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |workspace, _, cx| {
                let status_item = cx.new(|_| RecordingStatusItem {
                    titles: titles_for_status,
                });
                workspace
                    .status_bar()
                    .update(cx, |bar, cx| bar.add_left_item(status_item, cx));
            },
        )
    });
    visual.run_until_parked();

    workspace.update_in(visual, |workspace, window, cx| {
        let left = workspace.active_pane().clone();
        let a = cx.new(|cx| SplitTestItem::cloneable("a.rs", PathBuf::from("a.rs"), cx));
        let b = cx.new(|cx| SplitTestItem::cloneable("b.rs", PathBuf::from("b.rs"), cx));
        let a_id = a.entity_id();
        let b_id = b.entity_id();
        left.update(cx, |pane, cx| {
            pane.open_item(Box::new(a), false, window, cx);
            pane.open_item(Box::new(b), false, window, cx);
        });

        // 拖到边缘触发向下分屏，将 b.rs 移入新分屏。
        workspace.drop_item_to_split(
            left.clone(),
            b_id,
            left.clone(),
            SplitDirection::Down,
            window,
            cx,
        );
        assert_eq!(workspace.pane_count(), 2);
        let bottom = workspace.active_pane().clone();
        assert_eq!(left.read(cx).tabs().count(), 1);
        assert_eq!(bottom.read(cx).active_item().unwrap().item_id(), b_id);

        // 切换活跃 Pane 回 left，StatusBar 同步收到 a.rs。
        workspace.activate_next_pane(1, window, cx);
        assert!(workspace.is_active_pane(&left));
        assert_eq!(
            recorded_titles
                .borrow()
                .last()
                .cloned()
                .flatten()
                .as_deref(),
            Some("a.rs")
        );

        // 将 left 中仅剩的 a.rs 跨 Pane 移动到 bottom，left 变空后自动移除。
        workspace.move_item_to_pane(left, a_id, bottom.clone(), Some(0), window, cx);
        assert_eq!(workspace.pane_count(), 1);
        assert!(workspace.is_active_pane(&bottom));
        let titles: Vec<String> = bottom
            .read(cx)
            .tabs()
            .map(|tab| tab.tab_content_text(cx).to_string())
            .collect();
        assert_eq!(titles, vec!["a.rs", "b.rs"]);
    });
}

#[gpui::test]
fn nested_split_layout_round_trips_on_restart(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let a = directory.path().join("a.rs");
    let b = directory.path().join("b.rs");
    let c = directory.path().join("c.rs");
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    fs::write(&c, "c").unwrap();
    let a = AbsolutePathBuf::canonicalize(&a).unwrap().into_path_buf();
    let b = AbsolutePathBuf::canonicalize(&b).unwrap().into_path_buf();
    let c = AbsolutePathBuf::canonicalize(&c).unwrap().into_path_buf();

    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(SplitFileProvider, cx);
    });

    let layout_dir = directory.path().join("layouts");
    fs::create_dir(&layout_dir).unwrap();
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            layout_dir.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();

    workspace.update_in(visual, |workspace, window, cx| {
        let p1 = workspace.active_pane().clone();
        let item_a = cx.new(|cx| SplitTestItem::cloneable("a.rs", a.clone(), cx));
        p1.update(cx, |pane, cx| {
            pane.open_item(Box::new(item_a), false, window, cx)
        });

        let p2 = workspace
            .split_pane(p1.clone(), SplitDirection::Right, window, cx)
            .unwrap();
        let item_b = cx.new(|cx| SplitTestItem::cloneable("b.rs", b.clone(), cx));
        p2.update(cx, |pane, cx| {
            pane.open_item(Box::new(item_b), false, window, cx)
        });

        let p3 = workspace
            .split_pane(p2.clone(), SplitDirection::Down, window, cx)
            .unwrap();
        let item_c = cx.new(|cx| SplitTestItem::cloneable("c.rs", c.clone(), cx));
        p3.update(cx, |pane, cx| {
            pane.open_item(Box::new(item_c), false, window, cx)
        });

        assert_eq!(workspace.pane_count(), 3);
        workspace.flush_layout(cx).expect("应保存嵌套分屏布局");
    });

    let (restored, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            layout_dir,
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();

    visual.read_entity(&restored, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 3);
        let panes = workspace.panes();
        assert_eq!(panes[0].read(cx).active_path(cx), Some(a));
        assert_eq!(panes[1].read(cx).active_path(cx), Some(b));
        assert_eq!(panes[2].read(cx).active_path(cx), Some(c));
    });
}

#[gpui::test]
fn workspace_startup_collapses_saved_empty_splits_and_saves_one_default_pane(
    cx: &mut TestAppContext,
) {
    use crate::layout_state::{SerializedAxis, WorkspaceLayout};

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let layout_path = layout_state::path_in(directory.path(), &[]);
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
        init_test_storage(cx);
        Workspace::build(
            empty_project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();

    workspace.update(visual, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 1, "启动时只显示一个默认编辑区");
        assert!(workspace.active_pane().read(cx).is_empty());
        workspace.flush_layout(cx).unwrap();
    });
    let saved: WorkspaceLayout = serde_json::from_slice(&fs::read(layout_path).unwrap()).unwrap();
    assert_eq!(saved.center, empty, "保存已收起空分屏的实际布局");
}

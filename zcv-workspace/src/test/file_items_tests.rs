//! 文件打开、标签持久化及恢复的跨模块行为测试。

use std::{path::Path, sync::Arc};

use crate::{Item, ItemProvider, register_item_provider};
use gpui::{EventEmitter, Focusable, TestAppContext};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;
use zcv_settings::UserSettings;

use super::*;

/// 文件内容由领域模块负责；工作区测试只替换路径到 Item 的创建边界。
struct FileProvider;

struct FileItem {
    path: PathBuf,
    focus: FocusHandle,
}

impl EventEmitter<()> for FileItem {}

impl Focusable for FileItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FileItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for FileItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> SharedString {
        "文件".into()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
}

impl ItemProvider for FileProvider {
    fn supports(&self, _: &Path, _: &App) -> bool {
        true
    }
    fn open_item(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        Task::ready(Ok(Box::new(cx.new(|cx| FileItem {
            path,
            focus: cx.focus_handle(),
        }))))
    }
}

struct QuietWatcher;

impl Watcher for QuietWatcher {
    fn add(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn watch(&self, _: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn project(cx: &mut App) -> Entity<Project> {
    cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(QuietWatcher),
            cx,
        )
    })
}

/// 不同扩展名的普通文件共用打开与恢复管线，标签顺序和活动位置保持不变。
#[gpui::test]
fn fixed_file_items_survive_layout_round_trip(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let image = directory.path().join("pixel.ppm");
    let text = directory.path().join("notes.txt");
    let layout_path = directory.path().join("layout.json");
    std::fs::write(&image, b"P6\n1 1\n255\n\xff\x00\x00").expect("应写入图片");
    std::fs::write(&text, "文本内容").expect("应写入文本");
    let image = std::fs::canonicalize(image).expect("应规范化图片路径");
    let text = std::fs::canonicalize(text).expect("应规范化文本路径");
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        Workspace::build(
            project(cx),
            layout_path.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_paths(vec![text.clone(), image.clone()], window, cx);
    });
    visual.run_until_parked();
    workspace.update(visual, |workspace, cx| {
        let pane = workspace.pane.read(cx);
        let active = pane.active_item().expect("应激活图片");
        assert_eq!(active.item_path(cx), Some(image.clone()));
        assert!(active.as_preview_item(cx).is_none(), "图片是独立文件 Item");
        assert_eq!(
            pane.serialized(cx).items,
            vec![
                SerializedPaneItem::File(text.clone()),
                SerializedPaneItem::File(image.clone()),
            ]
        );
        workspace.flush_layout(cx).expect("应保存布局");
    });
    let saved = layout_state::load(&layout_path).expect("应保存布局");
    assert_eq!(saved.pane.active_item, Some(1));

    let (restored, visual) = cx.add_window_view(|window, cx| {
        Workspace::build(
            project(cx),
            layout_path.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    visual.run_until_parked();
    visual.read_entity(&restored, |workspace, cx| {
        assert_eq!(workspace.pane.read(cx).serialized(cx), saved.pane);
        assert_eq!(
            workspace.pane.read(cx).active_item().unwrap().item_path(cx),
            Some(image)
        );
    });
}

#[gpui::test]
fn transient_file_item_is_not_persisted(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let image = directory.path().join("pixel.ppm");
    std::fs::write(&image, b"P6\n1 1\n255\n\xff\x00\x00").expect("应写入图片");
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        Workspace::build(
            project(cx),
            directory.path().join("layout.json"),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(image, false, window, cx)
    });
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        let pane = workspace.pane.read(cx);
        assert!(pane.active_item().is_some(), "单击应打开图片");
        assert!(pane.serialized(cx).items.is_empty(), "临时图片不能写入布局");
    });
}

/// 恢复工厂在外部输入完成前保持挂起，用于验证真实异步依赖。
struct DelayedProvider(std::sync::Mutex<Option<futures::channel::oneshot::Receiver<()>>>);

impl ItemProvider for DelayedProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "slow")
    }
    fn open_item(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let input = self.0.lock().unwrap().take().expect("恢复文件只打开一次");
        let item: Box<dyn ItemHandle> = Box::new(cx.new(|cx| FileItem {
            path,
            focus: cx.focus_handle(),
        }));
        cx.spawn(async move |_| {
            input.await?;
            Ok(item)
        })
    }
}

#[gpui::test]
fn file_open_waits_for_asynchronous_restoration(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join("restored.slow");
    let new = directory.path().join("requested.txt");
    std::fs::write(&old, "旧标签").unwrap();
    std::fs::write(&new, "新请求").unwrap();
    let old = std::fs::canonicalize(old).unwrap();
    let new = std::fs::canonicalize(new).unwrap();
    let layout_path = directory.path().join("layout.json");
    let layout = WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        pane: SerializedPane {
            items: vec![SerializedPaneItem::File(old.clone())],
            active_item: Some(0),
        },
        ..Default::default()
    };
    layout_state::save(&layout_path, &layout).unwrap();
    let (release, input) = futures::channel::oneshot::channel();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
        register_item_provider(DelayedProvider(std::sync::Mutex::new(Some(input))), cx);
    });
    let (owner, visual) = cx.add_window_view(|window, cx| {
        Workspace::build(
            project(cx),
            layout_path.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    owner.update_in(visual, |workspace, window, cx| {
        workspace.open_path(new.clone(), true, window, cx)
    });
    visual.run_until_parked();
    visual.read_entity(&owner, |workspace, cx| {
        assert!(
            workspace.pane.read(cx).tabs().is_empty(),
            "恢复完成前不能发布后来的打开请求"
        );
    });
    release.send(()).unwrap();
    visual.run_until_parked();
    visual.read_entity(&owner, |workspace, cx| {
        let pane = workspace.pane.read(cx);
        assert_eq!(
            pane.serialized(cx).items,
            vec![
                SerializedPaneItem::File(old),
                SerializedPaneItem::File(new.clone())
            ]
        );
        assert_eq!(pane.active_item().unwrap().item_path(cx), Some(new));
    });
}

//! 文件打开、标签持久化及恢复的跨模块行为测试。

use std::{
    fs,
    path::Path,
    slice,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    Item, ItemProvider, LoadedFile, OpenOptions, register_item_provider, test_support::QuietWatcher,
};
use gpui::{EventEmitter, Focusable, Modifiers, TestAppContext};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::UserSettings;

use super::super::*;
use crate::layout_state::{SerializedPane, SerializedPaneGroup, SerializedPaneItem};

fn single_pane(center: &SerializedPaneGroup) -> &SerializedPane {
    match center {
        SerializedPaneGroup::Pane(pane) => pane,
        SerializedPaneGroup::Axis { .. } => panic!("预期单 Pane 布局"),
    }
}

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
        div().track_focus(&self.focus)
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
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        _cx: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        Task::ready(Ok(LoadedFile::new(path.clone(), move |cx| {
            Box::new(cx.new(|cx| FileItem {
                path,
                focus: cx.focus_handle(),
            }))
        })))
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
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    fs::write(&image, b"P6\n1 1\n255\n\xff\x00\x00").expect("应写入图片");
    fs::write(&text, "文本内容").expect("应写入文本");
    let image = AbsolutePathBuf::canonicalize(&image)
        .expect("应规范化图片路径")
        .into_path_buf();
    let text = AbsolutePathBuf::canonicalize(&text)
        .expect("应规范化文本路径")
        .into_path_buf();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            layout_path.parent().unwrap().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_paths(
            vec![text.clone(), image.clone()],
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
    workspace.update(visual, |workspace, cx| {
        let pane = workspace.active_pane.read(cx);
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
    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局");
    assert_eq!(single_pane(&saved.center).active_item, Some(1));

    let (restored, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            layout_path.parent().unwrap().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    visual.read_entity(&restored, |workspace, cx| {
        assert_eq!(
            workspace.active_pane.read(cx).serialized(cx),
            *single_pane(&saved.center)
        );
        assert_eq!(
            workspace
                .active_pane
                .read(cx)
                .active_item()
                .unwrap()
                .item_path(cx),
            Some(image)
        );
    });
}

#[gpui::test]
fn closing_the_last_tab_collapses_the_split_and_transfers_its_history(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ["left.txt", "first.txt", "last.txt", "left-closed.txt"].map(|name| {
        let path = directory.path().join(name);
        fs::write(&path, name).unwrap();
        AbsolutePathBuf::canonicalize(&path)
            .unwrap()
            .into_path_buf()
    });
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
        zcv_keymap::init(cx).unwrap();
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    let [left_path, first, last, left_closed] = paths;
    let options = OpenOptions {
        focus: true,
        transient: false,
    };
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_paths(vec![left_path.clone(), first.clone()], options, window, cx);
    });
    visual.run_until_parked();
    let (left, right) = workspace.update_in(visual, |workspace, window, cx| {
        let left = workspace.active_pane().clone();
        let right = workspace
            .split_pane(left.clone(), SplitDirection::Right, window, cx)
            .expect("把活动文件移到右侧分屏");
        workspace.open_path(last.clone(), options, window, cx);
        (left, right)
    });
    visual.run_until_parked();

    visual.dispatch_action(zcv_actions::CloseTab);
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.activate_pane(left.clone(), window, cx);
        workspace.open_path(left_closed.clone(), options, window, cx);
    });
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::CloseTab);
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.activate_pane(right.clone(), window, cx);
    });
    visual.dispatch_action(zcv_actions::CloseTab);
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 1, "关闭最后一个标签应立即收起分屏");
        assert!(workspace.is_active_pane(&left));
        assert!(right.read(cx).is_empty());
        assert_eq!(left.read(cx).active_path(cx), Some(left_path));
    });

    let selector = format!("reopen-closed-tab-{}", left.entity_id()).leak();
    let button = visual
        .debug_bounds(selector)
        .expect("保留的分屏应显示恢复按钮");
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.pane_count(), 1, "恢复标签不重新创建分屏");
        assert_eq!(left.read(cx).active_path(cx), Some(first));
    });

    #[cfg(target_os = "macos")]
    visual.simulate_keystrokes("cmd-shift-t");
    #[cfg(not(target_os = "macos"))]
    visual.simulate_keystrokes("ctrl-shift-t");
    visual.read_entity(&workspace, |_, cx| {
        assert_eq!(left.read(cx).active_path(cx), Some(left_closed));
        assert_eq!(left.read(cx).tabs().count(), 3);
    });
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&workspace, |_, cx| {
        assert_eq!(left.read(cx).active_path(cx), Some(last));
        assert_eq!(left.read(cx).tabs().count(), 4);
    });
    visual.simulate_click(button.center(), Modifiers::default());
    visual.read_entity(&workspace, |_, cx| {
        assert_eq!(left.read(cx).tabs().count(), 4, "历史用完后按钮无效");
    });
}

#[gpui::test]
fn transient_file_item_is_not_persisted(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let image = directory.path().join("pixel.ppm");
    fs::write(&image, b"P6\n1 1\n255\n\xff\x00\x00").expect("应写入图片");
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory
                .path()
                .join(format!(
                    "{}.json",
                    crate::persistence::workspace_identity(&[])
                ))
                .parent()
                .unwrap()
                .to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            image,
            OpenOptions {
                focus: false,
                transient: true,
            },
            window,
            cx,
        )
    });
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        let pane = workspace.active_pane.read(cx);
        assert!(pane.active_item().is_some(), "单击应打开图片");
        assert!(pane.serialized(cx).items.is_empty(), "临时图片不能写入布局");
    });
}

/// 恢复工厂在外部输入完成前保持挂起，用于验证真实异步依赖。
struct DelayedProvider(Mutex<Option<futures::channel::oneshot::Receiver<()>>>);

impl ItemProvider for DelayedProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "slow")
    }
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        let input = self.0.lock().unwrap().take().expect("恢复文件只打开一次");
        cx.spawn(async move |_| {
            input.await?;
            Ok(LoadedFile::new(path.clone(), move |cx| {
                Box::new(cx.new(|cx| FileItem {
                    path,
                    focus: cx.focus_handle(),
                }))
            }))
        })
    }
}

#[gpui::test]
fn file_open_waits_for_asynchronous_restoration(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join("restored.slow");
    let new = directory.path().join("requested.txt");
    fs::write(&old, "旧标签").unwrap();
    fs::write(&new, "新请求").unwrap();
    let old = AbsolutePathBuf::canonicalize(&old).unwrap().into_path_buf();
    let new = AbsolutePathBuf::canonicalize(&new).unwrap().into_path_buf();
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let layout = WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: vec![SerializedPaneItem::File(old.clone())],
            active_item: Some(0),
        }),
        ..Default::default()
    };
    layout_state::save(&layout_path, &layout).unwrap();
    let (release, input) = futures::channel::oneshot::channel();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
        register_item_provider(DelayedProvider(Mutex::new(Some(input))), cx);
    });
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            layout_path.parent().unwrap().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                workspace.open_path(
                    new.clone(),
                    OpenOptions {
                        focus: true,
                        transient: false,
                    },
                    window,
                    cx,
                )
            },
        )
    });
    visual.run_until_parked();
    visual.read_entity(&owner, |workspace, cx| {
        assert!(
            workspace.active_pane.read(cx).is_empty(),
            "恢复完成前不能发布后来的打开请求"
        );
    });
    release.send(()).unwrap();
    visual.run_until_parked();
    visual.read_entity(&owner, |workspace, cx| {
        let pane = workspace.active_pane.read(cx);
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

#[gpui::test]
fn changed_project_roots_save_and_restore_layout_under_current_identity(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let layouts = directory.path().join("layouts");
    let a = directory.path().join("a");
    let b = directory.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let a = AbsolutePathBuf::canonicalize(&a).unwrap().into_path_buf();
    let b = AbsolutePathBuf::canonicalize(&b).unwrap().into_path_buf();
    let file = a.join("document.txt");
    fs::write(&file, "正文").unwrap();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            layouts.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    workspace.update(visual, |workspace, cx| workspace.flush_layout(cx).unwrap());
    let empty_path = layout_state::path_in(&layouts, &[]);
    let empty = fs::read(&empty_path).unwrap();
    workspace.update(visual, |workspace, cx| {
        workspace.project.update(cx, |project, cx| {
            project.add_worktree(a.clone(), cx).unwrap();
            project.add_worktree(b.clone(), cx).unwrap();
        })
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            file.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        )
    });
    visual.run_until_parked();
    workspace.update(visual, |workspace, cx| workspace.flush_layout(cx).unwrap());
    let roots = [a.clone(), b.clone()];
    visual.read(|cx| {
        let recent_path = crate::WorkspaceStorage::directory(cx).join("recent_projects.json");
        assert!(recent_path.is_file(), "根变化应写入当前 App 的最近项目存储");
        assert_eq!(crate::most_recent_valid_project(cx), Some(roots.to_vec()));
    });
    let saved = layout_state::load(&layout_state::path_in(&layouts, &roots))
        .unwrap()
        .unwrap();
    assert_eq!(
        single_pane(&saved.center).items,
        [SerializedPaneItem::File(file.clone())]
    );
    assert_eq!(
        fs::read(&empty_path).unwrap(),
        empty,
        "新增根不能覆盖空工作区布局"
    );
    let (restored, visual) = cx.add_window_view(|window, cx| {
        let project = cx.new(|cx| {
            Project::new_with_watcher(
                roots.to_vec(),
                Arc::new(QuietWatcher),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
            .unwrap()
        });
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project,
            layouts.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    visual.read_entity(&restored, |workspace, cx| {
        assert_eq!(
            workspace.active_pane.read(cx).serialized(cx),
            *single_pane(&saved.center)
        )
    });
    restored.update(visual, |workspace, cx| {
        workspace
            .project
            .update(cx, |project, cx| project.remove_worktree(&b, cx).unwrap())
    });
    visual.run_until_parked();
    restored.update(visual, |workspace, cx| workspace.flush_layout(cx).unwrap());
    assert!(
        layout_state::load(&layout_state::path_in(&layouts, slice::from_ref(&a)))
            .unwrap()
            .is_some()
    );
    let renamed = a.with_file_name("renamed");
    restored.update(visual, |workspace, cx| {
        workspace.project.update(cx, |project, cx| {
            project.rename_path(&a, &renamed, cx).unwrap()
        })
    });
    visual.run_until_parked();
    restored.update(visual, |workspace, cx| workspace.flush_layout(cx).unwrap());
    assert!(
        layout_state::load(&layout_state::path_in(&layouts, &[renamed]))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        layout_state::load(&layout_state::path_in(&layouts, &roots))
            .unwrap()
            .unwrap()
            .center,
        saved.center,
        "后续根变化不能覆盖原根集合的布局"
    );
}

struct CountingProvider(Arc<AtomicUsize>);
impl ItemProvider for CountingProvider {
    fn supports(&self, _: &Path, _: &App) -> bool {
        true
    }
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        _: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        let builds = self.0.clone();
        Task::ready(Ok(LoadedFile::new(path.clone(), move |cx| {
            builds.fetch_add(1, Ordering::SeqCst);
            Box::new(cx.new(|cx| FileItem {
                path,
                focus: cx.focus_handle(),
            }))
        })))
    }
}

#[gpui::test]
fn concurrent_file_opens_reuse_one_item_without_rebuilding_views(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("same.txt");
    fs::write(&file, "正文").unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(CountingProvider(builds.clone()), cx);
    });
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    owner.update_in(visual, |workspace, window, cx| {
        for _ in 0..2 {
            workspace.open_path(
                file.clone(),
                OpenOptions {
                    focus: true,
                    transient: false,
                },
                window,
                cx,
            );
        }
    });
    visual.run_until_parked();
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    visual.read_entity(&owner, |workspace, cx| {
        assert_eq!(workspace.active_pane.read(cx).tabs().len(), 1)
    });
    owner.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            file,
            OpenOptions {
                focus: false,
                transient: false,
            },
            window,
            cx,
        )
    });
    visual.run_until_parked();
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[gpui::test]
fn focus_and_transient_tab_options_are_independent(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("options.txt");
    fs::write(&file, "正文").unwrap();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    owner.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            file.clone(),
            OpenOptions {
                focus: true,
                transient: true,
            },
            window,
            cx,
        )
    });
    visual.run_until_parked();
    owner.update_in(visual, |workspace, window, cx| {
        let pane = workspace.active_pane.read(cx);
        assert!(pane.serialized(cx).items.is_empty());
        assert!(
            pane.active_item()
                .unwrap()
                .item_focus_handle(cx)
                .is_focused(window)
        );
        window.focus(&workspace.focus, cx);
        workspace.open_path(
            file,
            OpenOptions {
                focus: false,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
    owner.update_in(visual, |workspace, window, cx| {
        assert_eq!(workspace.active_pane.read(cx).serialized(cx).items.len(), 1);
        assert!(
            workspace.focus.is_focused(window),
            "固定标签不应隐式取得焦点"
        );
    });
}

struct FailingProvider;
impl ItemProvider for FailingProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "broken")
    }
    fn load(
        &self,
        _: PathBuf,
        _: Entity<Project>,
        _: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        Task::ready(Err(anyhow::anyhow!("测试文件加载失败")))
    }
}

#[gpui::test]
fn partial_restoration_preserves_original_layout_until_user_resets_it(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let good = directory.path().join("good.txt");
    let bad = directory.path().join("bad.broken");
    fs::write(&good, "可恢复").unwrap();
    fs::write(&bad, "暂不可恢复").unwrap();
    let good = AbsolutePathBuf::canonicalize(&good)
        .unwrap()
        .into_path_buf();
    let bad = AbsolutePathBuf::canonicalize(&bad).unwrap().into_path_buf();
    let path = layout_state::path_in(directory.path(), &[]);
    let layout = WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: vec![
                SerializedPaneItem::File(good.clone()),
                SerializedPaneItem::File(bad),
            ],
            active_item: Some(0),
        }),
        ..Default::default()
    };
    layout_state::save(&path, &layout).unwrap();
    let original = fs::read(&path).unwrap();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
        register_item_provider(FailingProvider, cx);
    });
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(workspace.active_pane.read(cx).tabs().len(), 1);
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    assert_eq!(fs::read(&path).unwrap(), original);
    let blocked_commit = path.with_extension("json.tmp");
    fs::create_dir(&blocked_commit).unwrap();
    let action = visual
        .debug_bounds("toast-action-0-0")
        .expect("应提供重置布局操作");
    visual.simulate_click(action.center(), Modifiers::default());
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    assert_eq!(
        fs::read(&path).unwrap(),
        original,
        "重置写入失败不能提前解除保护"
    );
    fs::remove_dir(blocked_commit).unwrap();
    let retry = visual
        .debug_bounds("toast-action-1-0")
        .expect("重置失败后应能重试");
    visual.simulate_click(retry.center(), Modifiers::default());
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Written);
    });
    let current = layout_state::load(&path).unwrap().unwrap();
    assert_eq!(
        single_pane(&current.center).items,
        [SerializedPaneItem::File(good)]
    );
}

#[gpui::test]
fn malformed_layout_is_preserved_when_workspace_closes(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(directory.path(), &[]);
    fs::write(&path, "损坏的布局内容").unwrap();
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Preserved)
    });
    owner.update_in(visual, |workspace, window, cx| {
        workspace.close_window(window, cx)
    });
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(path).unwrap(), "损坏的布局内容");
}

#[gpui::test]
fn missing_custom_item_provider_does_not_erase_serialized_item(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(directory.path(), &[]);
    let layout = WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        center: SerializedPaneGroup::Pane(SerializedPane {
            items: vec![SerializedPaneItem::Custom {
                kind: "missing-provider".into(),
                state: serde_json::json!({"value": 42}),
            }],
            active_item: Some(0),
        }),
        ..Default::default()
    };
    layout_state::save(&path, &layout).unwrap();
    let original = fs::read(&path).unwrap();
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Preserved)
    });
    assert_eq!(fs::read(path).unwrap(), original);
}

#[gpui::test]
fn obsolete_layout_resets_silently_and_normal_save_replaces_the_same_file(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let layouts = directory.path().join("layouts");
    fs::create_dir(&layouts).unwrap();
    let path = layout_state::path_in(&layouts, &[]);
    let legacy = serde_json::json!({
        "version": layout_state::LAYOUT_VERSION - 1,
        "pane": { "items": [{ "Source": "/old/document.txt" }] }
    });
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (owner, visual) = cx.add_window_view(|window, cx| {
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project(cx),
            layouts.clone(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |_, _, _| {},
        )
    });
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert!(workspace.active_pane.read(cx).is_empty());
        assert_eq!(workspace.flush_layout(cx).unwrap(), LayoutCommit::Written);
    });
    assert!(
        visual.debug_bounds("toast-0").is_none(),
        "淘汰旧版本布局不应产生用户提示"
    );
    let saved = layout_state::load(&path).unwrap().unwrap();
    assert_eq!(saved.version, layout_state::LAYOUT_VERSION);
    assert!(single_pane(&saved.center).items.is_empty());
    assert_eq!(
        fs::read_dir(&layouts).unwrap().count(),
        1,
        "正常保存只替换原路径，不生成另一份布局文件"
    );
}

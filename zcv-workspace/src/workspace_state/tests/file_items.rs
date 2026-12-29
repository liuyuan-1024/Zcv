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

use gpui::{EventEmitter, Focusable, Modifiers, TestAppContext, VisualTestContext};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::UserSettings;

use super::super::*;
use crate::{
    Item, ItemProvider, LoadedFile, OpenOptions,
    layout_state::{SerializedPane, SerializedPaneGroup, SerializedPaneItem},
    persistence::tests::block_file_write,
    register_item_provider,
    test_support::{QuietWatcher, empty_project_default, init_test_storage, workspace_in_dir},
};

fn single_pane(center: &SerializedPaneGroup) -> &SerializedPane {
    match center {
        SerializedPaneGroup::Pane(pane) => pane,
        SerializedPaneGroup::Axis { .. } => panic!("预期单 Pane 布局"),
    }
}

fn write_canonical(dir: &Path, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    AbsolutePathBuf::canonicalize(&path)
        .unwrap()
        .into_path_buf()
}

fn open_opts(focus: bool, transient: bool) -> OpenOptions {
    OpenOptions { focus, transient }
}

fn init_file_env(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(FileProvider, cx);
    });
}

fn build_ws<'a>(
    cx: &'a mut TestAppContext,
    layout_dir: PathBuf,
    bounds_dir: &Path,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let bounds_path = bounds_dir.join("bounds.json");
    cx.add_window_view(move |window, cx| {
        workspace_in_dir(
            empty_project_default(cx),
            layout_dir,
            bounds_path,
            window,
            cx,
        )
    })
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

fn file_loaded(path: PathBuf) -> LoadedFile {
    LoadedFile::new(path.clone(), move |cx| {
        Box::new(cx.new(|cx| FileItem {
            path,
            focus: cx.focus_handle(),
        }))
    })
}

impl ItemProvider for FileProvider {
    fn supports(&self, _: &Path, _: &App) -> bool {
        true
    }
    fn load(
        &self,
        path: PathBuf,
        _: Entity<Project>,
        _: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        Task::ready(Ok(file_loaded(path)))
    }
}

/// 不同扩展名的普通文件共用打开与恢复管线，标签顺序和活动位置保持不变。
#[gpui::test]
fn fixed_file_items_survive_layout_round_trip(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let image = write_canonical(dir.path(), "pixel.ppm", b"P6\n1 1\n255\n\xff\x00\x00");
    let text = write_canonical(dir.path(), "notes.txt", "文本内容");
    let layout_path = layout_state::path_in(dir.path(), &[]);
    init_file_env(cx);

    let (workspace, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    workspace.update_in(visual, |ws, window, cx| {
        ws.open_paths(
            vec![text.clone(), image.clone()],
            open_opts(true, false),
            window,
            cx,
        );
    });
    visual.run_until_parked();
    workspace.update(visual, |ws, cx| {
        let pane = ws.active_pane.read(cx);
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
        ws.flush_layout(cx).expect("应保存布局");
    });
    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局");
    assert_eq!(single_pane(&saved.center).active_item, Some(1));

    let (restored, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    visual.run_until_parked();
    visual.read_entity(&restored, |ws, cx| {
        assert_eq!(
            ws.active_pane.read(cx).serialized(cx),
            *single_pane(&saved.center)
        );
        assert_eq!(
            ws.active_pane.read(cx).active_item().unwrap().item_path(cx),
            Some(image)
        );
    });
}

#[gpui::test]
fn closing_the_last_tab_collapses_the_split_and_transfers_its_history(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let [left_path, first, last, left_closed] =
        ["left.txt", "first.txt", "last.txt", "left-closed.txt"]
            .map(|name| write_canonical(dir.path(), name, name));
    init_file_env(cx);
    cx.update(|cx| zcv_keymap::init(cx).unwrap());

    let (workspace, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    visual.run_until_parked();
    let opts = open_opts(true, false);
    workspace.update_in(visual, |ws, window, cx| {
        ws.open_paths(vec![left_path.clone(), first.clone()], opts, window, cx);
    });
    visual.run_until_parked();
    let (left, right) = workspace.update_in(visual, |ws, window, cx| {
        let left = ws.active_pane().clone();
        let right = ws
            .split_pane(left.clone(), SplitDirection::Right, window, cx)
            .expect("把活动文件移到右侧分屏");
        ws.open_path(last.clone(), opts, window, cx);
        (left, right)
    });
    visual.run_until_parked();

    visual.dispatch_action(zcv_actions::CloseTab);
    workspace.update_in(visual, |ws, window, cx| {
        ws.activate_pane(left.clone(), window, cx);
        ws.open_path(left_closed.clone(), opts, window, cx);
    });
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::CloseTab);
    workspace.update_in(visual, |ws, window, cx| {
        ws.activate_pane(right.clone(), window, cx);
    });
    visual.dispatch_action(zcv_actions::CloseTab);
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.pane_count(), 1, "关闭最后一个标签应立即收起分屏");
        assert!(ws.is_active_pane(&left));
        assert!(right.read(cx).is_empty());
        assert_eq!(left.read(cx).active_path(cx), Some(left_path));
    });

    let selector = format!("reopen-closed-tab-{}", left.entity_id()).leak();
    let button = visual
        .debug_bounds(selector)
        .expect("保留的分屏应显示恢复按钮");
    visual.simulate_click(button.center(), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.pane_count(), 1, "恢复标签不重新创建分屏");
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

/// 临时标签不写入布局，且焦点与临时属性彼此独立。
#[gpui::test]
fn transient_and_focus_tab_options_are_independent(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("pixel.ppm");
    let file = dir.path().join("options.txt");
    fs::write(&image, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    fs::write(&file, "正文").unwrap();
    init_file_env(cx);

    let (ws, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    ws.update_in(visual, |ws, window, cx| {
        ws.open_path(image, open_opts(false, true), window, cx);
    });
    visual.run_until_parked();
    visual.read_entity(&ws, |ws, cx| {
        let pane = ws.active_pane.read(cx);
        assert!(pane.active_item().is_some(), "单击应打开图片");
        assert!(pane.serialized(cx).items.is_empty(), "临时图片不能写入布局");
    });

    ws.update_in(visual, |ws, window, cx| {
        ws.open_path(file.clone(), open_opts(true, true), window, cx);
    });
    visual.run_until_parked();
    ws.update_in(visual, |ws, window, cx| {
        let pane = ws.active_pane.read(cx);
        assert!(pane.serialized(cx).items.is_empty());
        assert!(
            pane.active_item()
                .unwrap()
                .item_focus_handle(cx)
                .is_focused(window)
        );
        window.focus(&ws.focus, cx);
        ws.open_path(file, open_opts(false, false), window, cx);
    });
    visual.run_until_parked();
    ws.update_in(visual, |ws, window, cx| {
        assert_eq!(ws.active_pane.read(cx).serialized(cx).items.len(), 1);
        assert!(ws.focus.is_focused(window), "固定标签不应隐式取得焦点");
    });
}

/// 恢复工厂在外部输入完成前保持挂起，用于验证真实异步依赖。
struct DelayedProvider(Mutex<Option<futures::channel::oneshot::Receiver<()>>>);

impl ItemProvider for DelayedProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension().is_some_and(|ext| ext == "slow")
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
            Ok(file_loaded(path))
        })
    }
}

#[gpui::test]
fn file_open_waits_for_asynchronous_restoration(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let old = write_canonical(dir.path(), "restored.slow", "旧标签");
    let new = write_canonical(dir.path(), "requested.txt", "新请求");
    let layout_path = layout_state::path_in(dir.path(), &[]);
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
    init_file_env(cx);
    cx.update(|cx| register_item_provider(DelayedProvider(Mutex::new(Some(input))), cx));

    let (owner, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::build(
            empty_project_default(cx),
            dir.path().to_path_buf(),
            dir.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |ws, window, cx| ws.open_path(new.clone(), open_opts(true, false), window, cx),
        )
    });
    visual.run_until_parked();
    visual.read_entity(&owner, |ws, cx| {
        assert!(
            ws.active_pane.read(cx).is_empty(),
            "恢复完成前不能发布后来的打开请求"
        );
    });
    release.send(()).unwrap();
    visual.run_until_parked();
    visual.read_entity(&owner, |ws, cx| {
        let pane = ws.active_pane.read(cx);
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
    let dir = tempfile::tempdir().unwrap();
    let layouts = dir.path().join("layouts");
    let [a, b] = ["a", "b"].map(|name| {
        let p = dir.path().join(name);
        fs::create_dir(&p).unwrap();
        AbsolutePathBuf::canonicalize(&p).unwrap().into_path_buf()
    });
    let file = a.join("document.txt");
    fs::write(&file, "正文").unwrap();
    init_file_env(cx);

    let (workspace, visual) = build_ws(cx, layouts.clone(), dir.path());
    visual.run_until_parked();
    workspace.update(visual, |ws, cx| ws.flush_layout(cx).unwrap());
    let empty_path = layout_state::path_in(&layouts, &[]);
    let empty = fs::read(&empty_path).unwrap();

    workspace.update(visual, |ws, cx| {
        ws.project.update(cx, |project, cx| {
            project.add_worktree(a.clone(), cx).unwrap();
            project.add_worktree(b.clone(), cx).unwrap();
        })
    });
    workspace.update_in(visual, |ws, window, cx| {
        ws.open_path(file.clone(), open_opts(true, false), window, cx)
    });
    visual.run_until_parked();
    workspace.update(visual, |ws, cx| ws.flush_layout(cx).unwrap());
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
        [SerializedPaneItem::File(file)]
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
        workspace_in_dir(
            project,
            layouts.clone(),
            dir.path().join("bounds.json"),
            window,
            cx,
        )
    });
    visual.run_until_parked();
    visual.read_entity(&restored, |ws, cx| {
        assert_eq!(
            ws.active_pane.read(cx).serialized(cx),
            *single_pane(&saved.center)
        );
    });

    restored.update(visual, |ws, cx| {
        ws.project
            .update(cx, |p, cx| p.remove_worktree(&b, cx).unwrap());
    });
    visual.run_until_parked();
    restored.update(visual, |ws, cx| ws.flush_layout(cx).unwrap());
    assert!(
        layout_state::load(&layout_state::path_in(&layouts, slice::from_ref(&a)))
            .unwrap()
            .is_some()
    );

    let renamed = a.with_file_name("renamed");
    restored.update(visual, |ws, cx| {
        ws.project
            .update(cx, |p, cx| p.rename_path(&a, &renamed, cx).unwrap());
    });
    visual.run_until_parked();
    restored.update(visual, |ws, cx| ws.flush_layout(cx).unwrap());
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
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("same.txt");
    fs::write(&file, "正文").unwrap();
    let builds = Arc::new(AtomicUsize::new(0));
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        register_item_provider(CountingProvider(builds.clone()), cx);
    });

    let (owner, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    owner.update_in(visual, |ws, window, cx| {
        for _ in 0..2 {
            ws.open_path(file.clone(), open_opts(true, false), window, cx);
        }
    });
    visual.run_until_parked();
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    visual.read_entity(&owner, |ws, cx| {
        assert_eq!(ws.active_pane.read(cx).tabs().len(), 1)
    });

    owner.update_in(visual, |ws, window, cx| {
        ws.open_path(file, open_opts(false, false), window, cx);
    });
    visual.run_until_parked();
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

struct FailingProvider;
impl ItemProvider for FailingProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension().is_some_and(|ext| ext == "broken")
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
    let dir = tempfile::tempdir().unwrap();
    let good = write_canonical(dir.path(), "good.txt", "可恢复");
    let bad = write_canonical(dir.path(), "bad.broken", "暂不可恢复");
    let path = layout_state::path_in(dir.path(), &[]);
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

    let (owner, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(ws.active_pane.read(cx).tabs().len(), 1);
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    assert_eq!(fs::read(&path).unwrap(), original);

    let blocked_commit = block_file_write(&path);
    let action = visual
        .debug_bounds("toast-action-0-0")
        .expect("应提供重置布局操作");
    visual.simulate_click(action.center(), Modifiers::default());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    assert_eq!(
        fs::read(&path).unwrap(),
        original,
        "重置写入失败不能提前解除保护"
    );

    drop(blocked_commit);
    let retry = visual
        .debug_bounds("toast-action-1-0")
        .expect("重置失败后应能重试");
    visual.simulate_click(retry.center(), Modifiers::default());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Written);
    });
    let current = layout_state::load(&path).unwrap().unwrap();
    assert_eq!(
        single_pane(&current.center).items,
        [SerializedPaneItem::File(good)]
    );
}

/// 损坏布局、缺失自定义 Provider 的布局均保留原文件，淘汰的旧版本布局静默重置并覆盖原路径。
#[gpui::test]
fn layout_preservation_and_obsolete_reset(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 损坏布局在关闭窗口时保持原样。
    let dir = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(dir.path(), &[]);
    fs::write(&path, "损坏的布局内容").unwrap();
    let (owner, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    owner.update_in(visual, |ws, window, cx| ws.close_window(window, cx));
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "损坏的布局内容");

    // 2. 缺失自定义 ItemProvider 时不擦除已序列化条目。
    let dir = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(dir.path(), &[]);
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
    let (owner, visual) = build_ws(cx, dir.path().to_path_buf(), dir.path());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Preserved);
    });
    assert_eq!(fs::read(&path).unwrap(), original);

    // 3. 淘汰旧版本布局静默重置，正常保存替换同一文件且不弹提示。
    let dir = tempfile::tempdir().unwrap();
    let layouts = dir.path().join("layouts");
    fs::create_dir(&layouts).unwrap();
    let path = layout_state::path_in(&layouts, &[]);
    let legacy = serde_json::json!({
        "version": layout_state::LAYOUT_VERSION - 1,
        "pane": { "items": [{ "Source": "/old/document.txt" }] }
    });
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let (owner, visual) = build_ws(cx, layouts.clone(), dir.path());
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert!(ws.active_pane.read(cx).is_empty());
        assert_eq!(ws.flush_layout(cx).unwrap(), LayoutCommit::Written);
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

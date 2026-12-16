use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, FocusHandle, Modifiers, Render, TestAppContext, Window, div, prelude::*};
use zcv_actions::{AddDirectoryToProject, FocusQuickAccess, OpenLocalDirectory, OpenLocalFile};
use zcv_settings::{SettingsStore, UserSettings};

use super::DefaultPage;

struct DefaultPageHost {
    focus: FocusHandle,
    quick_access_triggered: Arc<AtomicBool>,
}

impl Render for DefaultPageHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let quick_access = self.quick_access_triggered.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_action(move |_: &FocusQuickAccess, _, _| {
                quick_access.store(true, Ordering::SeqCst);
            })
            .child(DefaultPage::empty())
    }
}

#[gpui::test]
fn empty_default_page_renders_shortcuts_and_dispatches_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        zcv_keymap::init(cx).expect("内置快捷键应加载成功");
    });

    let quick_access_triggered = Arc::new(AtomicBool::new(false));
    let (host, visual) = cx.add_window_view(|_, cx| DefaultPageHost {
        focus: cx.focus_handle(),
        quick_access_triggered: quick_access_triggered.clone(),
    });
    host.update_in(visual, |host, window, cx| {
        window.focus(&host.focus, cx);
    });
    visual.run_until_parked();

    for (entry_selector, shortcut_selector) in [
        (
            "default-page-entry-quick-access",
            "default-page-shortcut-quick-access",
        ),
        (
            "default-page-entry-project-find",
            "default-page-shortcut-project-find",
        ),
        (
            "default-page-entry-settings",
            "default-page-shortcut-settings",
        ),
    ] {
        assert!(
            visual.debug_bounds(entry_selector).is_some(),
            "空默认页应展示入口 {entry_selector}"
        );
        assert!(
            visual.debug_bounds(shortcut_selector).is_some(),
            "加载默认快捷键后入口 {shortcut_selector} 应展示对应快捷键"
        );
    }
    assert!(
        visual.debug_bounds("default-page-entry-commands").is_none(),
        "空默认页不再展示命令面板入口"
    );

    let quick_access_bounds = visual
        .debug_bounds("default-page-entry-quick-access")
        .unwrap();
    visual.simulate_click(quick_access_bounds.center(), Modifiers::default());
    visual.run_until_parked();
    assert!(quick_access_triggered.load(Ordering::SeqCst));
}

#[gpui::test]
fn empty_default_page_orders_open_entries_and_dispatches_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let file_triggered = Arc::new(AtomicBool::new(false));
    let directory_triggered = Arc::new(AtomicBool::new(false));
    let add_triggered = Arc::new(AtomicBool::new(false));
    cx.update(|cx| {
        let file_triggered = file_triggered.clone();
        let directory_triggered = directory_triggered.clone();
        let add_triggered = add_triggered.clone();
        cx.on_action(move |_: &OpenLocalFile, _| file_triggered.store(true, Ordering::SeqCst));
        cx.on_action(move |_: &OpenLocalDirectory, _| {
            directory_triggered.store(true, Ordering::SeqCst)
        });
        cx.on_action(move |_: &AddDirectoryToProject, _| {
            add_triggered.store(true, Ordering::SeqCst)
        });
    });
    let (_host, visual) = cx.add_window_view(|_, cx| DefaultPageHost {
        focus: cx.focus_handle(),
        quick_access_triggered: Arc::new(AtomicBool::new(false)),
    });
    visual.run_until_parked();

    let file = visual
        .debug_bounds("default-page-entry-open-file")
        .expect("默认页应显示打开本地文件");
    let directory = visual
        .debug_bounds("default-page-entry-open-directory")
        .expect("默认页应显示打开本地目录");
    let add = visual
        .debug_bounds("default-page-entry-add-directory-to-project")
        .expect("默认页应显示添加目录到项目");
    assert!(directory.top() >= file.bottom(), "文件入口应排在目录入口前");
    assert!(
        add.top() >= directory.bottom(),
        "目录入口应排在添加目录入口前"
    );

    for (bounds, triggered) in [
        (file, file_triggered),
        (directory, directory_triggered),
        (add, add_triggered),
    ] {
        visual.simulate_click(bounds.center(), Modifiers::default());
        visual.run_until_parked();
        assert!(triggered.load(Ordering::SeqCst), "点击入口应派发对应命令");
    }
}

#[gpui::test]
fn empty_default_page_lists_valid_recent_projects_and_opens_on_click(cx: &mut TestAppContext) {
    use std::{cell::RefCell, fs, path::PathBuf, rc::Rc};
    use zcv_language::LanguageRegistry;
    use zcv_path::AbsolutePathBuf;

    let temp = tempfile::tempdir().unwrap();
    let project_a = temp.path().join("alpha");
    let missing = temp.path().join("deleted");
    fs::create_dir(&project_a).unwrap();
    let project_a = AbsolutePathBuf::canonicalize(&project_a)
        .unwrap()
        .into_path_buf();

    let storage_dir = temp.path().join("storage");
    fs::create_dir(&storage_dir).unwrap();
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        cx.set_global(crate::WorkspaceStorage::new(storage_dir));
        crate::add_to_recent(std::slice::from_ref(&missing), cx).unwrap();
        crate::add_to_recent(std::slice::from_ref(&project_a), cx).unwrap();
    });

    let selected: Rc<RefCell<Option<Vec<PathBuf>>>> = Rc::new(RefCell::new(None));
    let selected_cb = selected.clone();
    let languages = Arc::new(LanguageRegistry::new());
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        let project = crate::test_support::empty_project(languages, cx);
        crate::Workspace::new_with_project(
            project,
            crate::WindowZoom::default(),
            window,
            cx,
            |ws, _, _| {
                ws.set_project_opener(Rc::new(move |paths, _, _| {
                    *selected_cb.borrow_mut() = Some(paths);
                    gpui::Task::ready(())
                }));
            },
        )
    });
    let _ = workspace;
    visual.run_until_parked();

    assert!(
        visual
            .debug_bounds("default-page-recent-projects")
            .is_some(),
        "存在有效最近项目时应展示最近项目列表"
    );
    let first_bounds = visual
        .debug_bounds("default-page-recent-project-0")
        .expect("应展示首个有效最近项目");
    assert!(
        visual
            .debug_bounds("default-page-recent-project-1")
            .is_none(),
        "失效目录不应出现在首页最近项目列表中"
    );

    visual.simulate_click(first_bounds.center(), Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        selected.borrow().as_deref(),
        Some(std::slice::from_ref(&project_a))
    );
}

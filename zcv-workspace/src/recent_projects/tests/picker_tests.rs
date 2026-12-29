use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use gpui::{AppContext, Modifiers, Task, TestAppContext, px, size};
use zcv_actions::{AddDirectoryToProject, OpenLocalDirectory, OpenLocalFile};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::test_support::{
    QuietWatcher, empty_project_default, empty_workspace, init_test_storage,
};

fn init_picker_env(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(LanguageRegistry::new())));
}

fn entry(paths: &[&str]) -> ProjectEntry {
    ProjectEntry {
        paths: paths.iter().map(|p| (*p).into()).collect(),
    }
}

fn noop_opener() -> ProjectOpener {
    Rc::new(|_, _, _| Task::ready(()))
}

fn make_delegate(entries: Vec<ProjectEntry>, cx: &mut App) -> RecentProjectsDelegate {
    RecentProjectsDelegate::new(
        empty_project_default(cx),
        entries,
        noop_opener(),
        Rc::new(|_, _| {}),
        cx,
    )
}

fn test_delegate(cx: &mut App) -> RecentProjectsDelegate {
    make_delegate(
        vec![entry(&["/tmp/a"]), entry(&["/tmp/b"]), entry(&["/tmp/c"])],
        cx,
    )
}

fn test_project_roots(
    roots: Vec<PathBuf>,
    languages: Arc<LanguageRegistry>,
    cx: &mut App,
) -> Entity<Project> {
    init_test_storage(cx);
    cx.new(|cx| {
        Project::new_with_watcher(roots, Arc::new(QuietWatcher), languages, cx)
            .expect("测试项目根目录应可规范化")
    })
}

fn test_project(root: PathBuf, languages: Arc<LanguageRegistry>, cx: &mut App) -> Entity<Project> {
    test_project_roots(vec![root], languages, cx)
}

#[gpui::test]
fn confirm_invokes_on_selected(cx: &mut TestAppContext) {
    init_picker_env(cx);
    let triggered = Rc::new(Cell::new(None::<Vec<PathBuf>>));
    let on_selected: ProjectOpener = {
        let triggered = triggered.clone();
        Rc::new(move |paths, _, _| {
            triggered.set(Some(paths));
            Task::ready(())
        })
    };
    let delegate = cx.update(|cx| {
        RecentProjectsDelegate::new(
            empty_project_default(cx),
            vec![entry(&["/tmp/test-project"])],
            on_selected,
            Rc::new(|_, _| {}),
            cx,
        )
    });
    let (_, visual) = cx.add_window_view(|window, cx| {
        empty_workspace(Arc::new(LanguageRegistry::new()), window, cx)
    });
    visual.update(|window, cx| {
        let picker = cx.new(|cx| Picker::new(delegate, PICKER_WIDTH, window, cx));
        picker.update(cx, |picker, cx| picker.delegate_mut().confirm(window, cx));
    });
    assert_eq!(
        triggered.take(),
        Some(vec![PathBuf::from("/tmp/test-project")])
    );
}

#[gpui::test]
fn picker_footer_layout_and_empty_workspace_rendering(cx: &mut TestAppContext) {
    init_picker_env(cx);
    let file_triggered = Rc::new(Cell::new(false));
    let dir_triggered = Rc::new(Cell::new(false));
    let add_triggered = Rc::new(Cell::new(false));
    cx.update(|cx| {
        let (f, d, a) = (
            file_triggered.clone(),
            dir_triggered.clone(),
            add_triggered.clone(),
        );
        cx.on_action(move |_: &OpenLocalFile, _| f.set(true));
        cx.on_action(move |_: &OpenLocalDirectory, _| d.set(true));
        cx.on_action(move |_: &AddDirectoryToProject, _| a.set(true));
    });

    // 1. 底部入口顺序、点击派发，以及空工作区不标记任何当前项目对勾。
    let (picker, visual) =
        cx.add_window_view(|window, cx| Picker::new(test_delegate(cx), PICKER_WIDTH, window, cx));
    assert_eq!(
        visual.read_entity(&picker, |p, _| p.delegate().selected_index()),
        0
    );
    assert!(visual.debug_bounds("current-project-check").is_none());

    let file = visual
        .debug_bounds("open-local-file-footer")
        .expect("应显示打开本地文件");
    let directory = visual
        .debug_bounds("open-local-directory-footer")
        .expect("应显示打开本地目录");
    let add = visual
        .debug_bounds("add-directory-to-project-footer")
        .expect("应显示添加目录到项目");
    assert!(directory.top() >= file.bottom(), "文件入口应排在目录入口前");
    assert!(
        add.top() >= directory.bottom(),
        "目录入口应排在添加目录入口前"
    );
    for (bounds, flag) in [
        (file, &file_triggered),
        (directory, &dir_triggered),
        (add, &add_triggered),
    ] {
        visual.simulate_click(bounds.center(), Modifiers::default());
        assert!(flag.get());
    }

    // 2. 多根条目逐行渲染每个路径。
    let (_, visual) = cx.add_window_view(|window, cx| {
        Picker::new(
            make_delegate(vec![entry(&["/tmp/workspace-a", "/tmp/workspace-b"])], cx),
            PICKER_WIDTH,
            window,
            cx,
        )
    });
    let first = visual
        .debug_bounds("recent-project-path-0-0")
        .expect("应显示第一个路径");
    let second = visual
        .debug_bounds("recent-project-path-0-1")
        .expect("应显示第二个路径");
    assert!(second.top() >= first.bottom(), "两个路径应各占一行");
}

#[gpui::test]
fn delegate_filtering_and_in_memory_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 删除后保持过滤条件。
    let mut delegate = cx.update(test_delegate);
    delegate.query = "tmp".into();
    delegate.do_filter();
    delegate.remove_project_in_memory(2);
    assert_eq!(delegate.projects.len(), 2);
    assert!(
        delegate
            .projects
            .iter()
            .all(|p| !p.paths.iter().any(|path| path == "/tmp/c"))
    );
    assert_eq!(delegate.filtered, vec![0, 1]);

    // 2. 非连续字符模糊匹配。
    let mut delegate = cx.update(|cx| {
        make_delegate(
            vec![entry(&["/tmp/alpha-project"]), entry(&["/tmp/beta"])],
            cx,
        )
    });
    delegate.query = "apj".into();
    delegate.do_filter();
    assert_eq!(delegate.filtered, vec![0]);

    // 3. 移除选中项选下一项；移除最后一项时夹紧选中索引。
    for (initial, remove_idx, expected_idx, expected_label) in [(1, 1, 1, "c"), (1, 2, 1, "b")] {
        let mut delegate = cx.update(test_delegate);
        delegate.selected_index = initial;
        delegate.remove_project_in_memory(remove_idx);
        assert_eq!(delegate.projects.len(), 2);
        assert_eq!(delegate.selected_index, expected_idx);
        assert_eq!(
            delegate.projects[delegate.selected_index].label(),
            expected_label
        );
    }
}

#[gpui::test]
fn current_project_cannot_be_removed_from_recent_projects(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let current_dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let reported = Rc::new(Cell::new(None::<String>));
    let (mut delegate, current) = cx.update(|cx| {
        let project = test_project(
            current_dir.path().to_path_buf(),
            Arc::new(LanguageRegistry::new()),
            cx,
        );
        let current = project
            .read(cx)
            .main_root()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let delegate = RecentProjectsDelegate::new(
            project,
            vec![
                entry(&[&other_dir.path().to_string_lossy()]),
                entry(&[&current]),
            ],
            noop_opener(),
            {
                let reported = reported.clone();
                Rc::new(move |message, _| reported.set(Some(message)))
            },
            cx,
        );
        (delegate, current)
    });

    assert!(!cx.update(|cx| delegate.remove_project(1, cx)).unwrap());
    assert_eq!(delegate.projects.len(), 2);
    assert_eq!(delegate.selected_index, 1);
    assert_eq!(delegate.projects[1].paths, vec![current.clone()]);
    assert_eq!(reported.take().as_deref(), Some("不允许删除当前项目"));

    assert!(cx.update(|cx| delegate.remove_project(0, cx)).unwrap());
    assert_eq!(delegate.projects.len(), 1);
    assert_eq!(delegate.projects[0].paths, vec![current]);
    assert!(
        reported.take().is_none(),
        "移除其他项目不应提示当前项目错误"
    );
}

#[gpui::test]
fn current_project_is_selected_by_path_and_check_stays_after_its_name(cx: &mut TestAppContext) {
    init_picker_env(cx);
    let directory = tempfile::tempdir().unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    let (picker, cx) = cx.add_window_view(|window, cx| {
        let project = test_project(directory.path().to_path_buf(), languages, cx);
        let root = project.read(cx).main_root().unwrap().to_owned();
        let current = root.to_string_lossy().into_owned();
        let same_name = format!(
            "/another-parent/{}",
            root.file_name().unwrap().to_string_lossy()
        );
        let delegate = RecentProjectsDelegate::new(
            project,
            vec![
                entry(&[&same_name]),
                entry(&["/tmp/other"]),
                entry(&[&current]),
            ],
            noop_opener(),
            Rc::new(|_, _| {}),
            cx,
        );
        Picker::new(delegate, PICKER_WIDTH, window, cx)
    });
    let window = *cx.windows().last().unwrap();
    cx.simulate_window_resize(window, size(px(700.0), px(600.0)));
    assert_eq!(
        cx.read_entity(&picker, |p, _| p.delegate().selected_index()),
        2
    );
    let current_name = cx
        .debug_bounds("project-name-2")
        .expect("当前项目名称应可见");
    let current_path = cx
        .debug_bounds("recent-project-path-2-0")
        .expect("当前项目路径应可见");
    let check = cx
        .debug_bounds("current-project-check")
        .expect("当前项目应显示对勾");
    assert!(check.left() >= current_name.right(), "对勾应位于右侧槽位");
    assert!(
        check.center().y >= current_name.top() && check.center().y <= current_path.bottom(),
        "对勾应与当前项目行纵向居中对齐"
    );

    let initial_check_y = check.center().y;
    picker.update(cx, |picker, cx| {
        picker.delegate_mut().set_selected_index(0);
        cx.notify();
    });
    let check = cx
        .debug_bounds("current-project-check")
        .expect("改变高亮后仍显示当前项目对勾");
    let current_name = cx.debug_bounds("project-name-2").unwrap();
    assert!(check.left() >= current_name.right());
    assert_eq!(
        check.center().y,
        initial_check_y,
        "对勾不能跟随高亮移到同名项目"
    );

    picker.update(cx, |picker, cx| picker.set_query("/tmp/other", cx));
    cx.read_entity(&picker, |picker, _| {
        assert_eq!(picker.delegate().filtered.len(), 1);
        assert_eq!(picker.delegate().match_count(), 1);
    });
    assert!(
        cx.debug_bounds("current-project-check").is_none(),
        "过滤掉当前项目后不应显示对勾"
    );
}

#[gpui::test]
fn reopening_selects_current_project_and_clears_previous_search(cx: &mut TestAppContext) {
    init_picker_env(cx);
    let directory = tempfile::tempdir().unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    let (selector, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages.clone(), window, cx));
        let project = test_project(directory.path().to_path_buf(), languages, cx);
        RecentProjects::new(
            noop_opener(),
            project,
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });
    let picker = cx.read_entity(&selector, |s, _| s.popover.picker().clone());
    let assert_current_selected = |cx: &mut gpui::VisualTestContext| {
        cx.read_entity(&picker, |picker, cx| {
            let delegate = picker.delegate();
            let selected = &delegate.projects[delegate.filtered[delegate.selected_index()]];
            let selected_paths: Vec<_> = selected
                .paths
                .iter()
                .map(|p| PathBuf::from(p.as_str()))
                .collect();
            let project_roots: Vec<_> = delegate
                .project
                .read(cx)
                .roots()
                .map(Path::to_path_buf)
                .collect();
            assert_eq!(selected_paths, project_roots);
            assert_eq!(picker.search_input().text(cx), "");
        });
    };

    for query in ["不会匹配的搜索", "另一次搜索"] {
        picker.update(cx, |p, cx| p.set_query(query, cx));
        cx.update(|window, cx| selector.update(cx, |s, cx| s.toggle(window, cx)));
        assert_current_selected(cx);
        assert!(cx.debug_bounds("current-project-check").is_some());
        cx.update(|window, cx| selector.update(cx, |s, cx| s.toggle(window, cx)));
    }
}

#[gpui::test]
fn project_button_label_tracks_active_repo_and_limits_width(cx: &mut TestAppContext) {
    init_picker_env(cx);
    let dir = tempfile::tempdir().unwrap();
    let [frontend, backend, shared] = ["frontend", "backend", "shared"].map(|name| {
        let p = dir.path().join(name);
        fs::create_dir_all(&p).unwrap();
        zcv_path::AbsolutePathBuf::canonicalize(&p)
            .unwrap()
            .into_path_buf()
    });
    for root in [&frontend, &backend] {
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(root)
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    let languages = Arc::new(LanguageRegistry::new());
    let project = cx.update(|cx| {
        test_project_roots(
            vec![frontend, backend.clone(), shared],
            languages.clone(),
            cx,
        )
    });
    let button_text = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let (name, suffix) = project_button_parts(project.read(cx), cx);
            format!("{name}{}", suffix.expect("多项目应显示数量后缀"))
        })
    };
    // 扫描完成前没有活动仓库，按钮以首个根为显示基准；数量按项目根计算。
    assert_eq!(button_text(cx), "frontend...+2");

    let store = project.read_with(cx, |project, _| project.git_store());
    for _ in 0..20 {
        cx.run_until_parked();
        if cx.read_entity(&store, |s, _| s.repositories().count()) == 2 {
            break;
        }
    }
    assert_eq!(cx.read_entity(&store, |s, _| s.repositories().count()), 2);
    store.update(cx, |store, cx| {
        store.set_active_repository(
            zcv_path::AbsolutePathBuf::canonicalize(&backend).unwrap(),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(button_text(cx), "backend...+2");

    // 超长项目名截断在按钮宽度上限内，数量后缀保持可见。
    let long_root = dir.path().join("x".repeat(120));
    let short_root = dir.path().join("short");
    fs::create_dir_all(&long_root).unwrap();
    fs::create_dir_all(&short_root).unwrap();
    let (_, visual) = cx.add_window_view(|window, cx| {
        let project = test_project_roots(vec![long_root, short_root], languages.clone(), cx);
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        RecentProjects::new(
            noop_opener(),
            project,
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });
    let label = visual
        .debug_bounds("recent-projects-label")
        .expect("项目按钮名称应完成布局");
    assert!(
        label.size.width <= px(190.0),
        "长项目名应限制宽度，实际 {}",
        label.size.width
    );
    assert!(
        visual.debug_bounds("recent-projects-count").is_some(),
        "数量后缀应可见"
    );
}

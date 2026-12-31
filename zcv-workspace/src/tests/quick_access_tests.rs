use std::{fs, sync::Mutex};

use gpui::{
    EventEmitter, FocusHandle, Focusable, Modifiers, SharedString, TestAppContext,
    VisualTestContext, px, size,
};
use zcv_actions::picker;
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::TitleBar;

use super::*;
use crate::test_support::{QuietWatcher, empty_workspace, workspace_with_project};
use zcv_i18n::key;

struct StubItem {
    focus: FocusHandle,
    navigable: bool,
}

impl Focusable for StubItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EventEmitter<()> for StubItem {}
impl Render for StubItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}
impl crate::Item for StubItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> SharedString {
        if self.navigable {
            "测试文档"
        } else {
            "不支持行列导航的文档"
        }
        .into()
    }
    fn can_navigate_to_line_column(&self, _: &App) -> bool {
        self.navigable
    }
    fn navigate_to_line_column(&mut self, _: usize, _: usize, _: &mut Context<Self>) -> bool {
        self.navigable
    }
}

struct FocusHost {
    search: Entity<QuickAccess>,
    workspace: Entity<Workspace>,
    previous: FocusHandle,
    other: FocusHandle,
}

impl Render for FocusHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(div().track_focus(&self.previous))
            .child(div().track_focus(&self.other))
            .child(self.search.clone())
    }
}

struct OffsetHost {
    search: Entity<QuickAccess>,
    workspace: Entity<Workspace>,
    previous: FocusHandle,
}

impl Render for OffsetHost {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().track_focus(&self.previous))
            .child(
                div()
                    .ml(px(220.0))
                    .mt(px(180.0))
                    .w(EXPANDED_WIDTH)
                    .max_w(window.viewport_size().width - px(240.0))
                    .child(self.search.clone()),
            )
    }
}

struct TitleBarHost {
    title_bar: TitleBar,
    search: Entity<QuickAccess>,
    _workspace: Entity<Workspace>,
}

impl Render for TitleBarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self
            .title_bar
            .render(
                "test-title-bar",
                div().w_full().justify_center().child(self.search.clone()),
                window,
                cx,
            )
            .debug_selector(|| "test-title-bar".into());
        div().size_full().flex().flex_col().child(bar)
    }
}

fn init_env(cx: &mut TestAppContext, languages: Arc<LanguageRegistry>) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, languages));
}

fn new_qa(
    workspace: &Entity<Workspace>,
    project: Entity<Project>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<QuickAccess> {
    let pane = workspace.read(cx).active_pane().clone();
    let weak = workspace.downgrade();
    cx.new(|cx| QuickAccess::new(project, pane, weak, PopoverLayer::default(), window, cx))
}

fn spawn_focus_host(cx: &mut TestAppContext) -> (Entity<FocusHost>, &mut VisualTestContext) {
    let languages = Arc::new(LanguageRegistry::new());
    init_env(cx, languages.clone());
    cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        FocusHost {
            search: new_qa(&workspace, project, window, cx),
            workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    })
}

fn spawn_offset_host(
    cx: &mut TestAppContext,
    with_keymap: bool,
) -> (Entity<OffsetHost>, &mut VisualTestContext) {
    let languages = Arc::new(LanguageRegistry::new());
    init_env(cx, languages.clone());
    if with_keymap {
        cx.update(|cx| zcv_keymap::init(cx).unwrap());
    }
    cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        OffsetHost {
            search: new_qa(&workspace, project, window, cx),
            workspace,
            previous: cx.focus_handle(),
        }
    })
}

fn spawn_title_bar_host(cx: &mut TestAppContext) -> (Entity<TitleBarHost>, &mut VisualTestContext) {
    let languages = Arc::new(LanguageRegistry::new());
    init_env(cx, languages.clone());
    cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        TitleBarHost {
            title_bar: TitleBar::default(),
            search: new_qa(&workspace, project, window, cx),
            _workspace: workspace,
        }
    })
}

fn spawn_project_qa(
    cx: &mut TestAppContext,
    root: PathBuf,
    languages: Arc<LanguageRegistry>,
) -> (Entity<FocusHost>, &mut VisualTestContext) {
    cx.add_window_view(|window, cx| {
        let project = cx.new(|cx| {
            Project::new_with_watcher(vec![root], Arc::new(QuietWatcher), languages, cx).unwrap()
        });
        let workspace = cx.new(|cx| workspace_with_project(project.clone(), window, cx));
        FocusHost {
            search: new_qa(&workspace, project, window, cx),
            workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    })
}

#[gpui::test]
fn escape_and_click_restore_previous_focus(cx: &mut TestAppContext) {
    let (host, cx) = spawn_focus_host(cx);
    let (search, previous, other) = cx.read_entity(&host, |h, _| {
        (h.search.clone(), h.previous.clone(), h.other.clone())
    });

    cx.update(|w, cx| w.focus(&previous, cx));
    search.update_in(cx, |s, w, cx| s.focus(w, cx));
    let input_focus = cx.read_entity(&search, |s, cx| {
        s.picker.read(cx).search_input().focus_handle(cx)
    });
    cx.update(|w, _| assert!(input_focus.is_focused(w)));

    search.update_in(cx, |s, w, cx| s.focus(w, cx));
    cx.dispatch_action(picker::Cancel);
    cx.update(|w, _| assert!(previous.is_focused(w)));

    search.update_in(cx, |s, w, cx| s.focus(w, cx));
    cx.update(|w, cx| w.focus(&other, cx));
    cx.dispatch_action(picker::Cancel);
    cx.update(|w, _| assert!(other.is_focused(w)));

    // 点击触发条同样记录并归还之前的焦点
    cx.run_until_parked();
    cx.update(|w, cx| w.focus(&previous, cx));
    let trigger = cx.debug_bounds("quick-access-input").unwrap();
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|w, _| assert!(input_focus.is_focused(w)));
    cx.dispatch_action(picker::Cancel);
    cx.update(|w, _| assert!(previous.is_focused(w)));
}

#[gpui::test]
fn line_column_entry_for_navigable_and_unsupported_items(cx: &mut TestAppContext) {
    let (host, cx) = spawn_focus_host(cx);
    let (search, workspace, other) = cx.read_entity(&host, |h, _| {
        (h.search.clone(), h.workspace.clone(), h.other.clone())
    });
    workspace.update_in(cx, |ws, w, cx| {
        let item = cx.new(|cx| StubItem {
            focus: cx.focus_handle(),
            navigable: true,
        });
        ws.open_item(Box::new(item), w, cx);
    });
    let original_input = cx.read_entity(&search, |s, cx| s.picker.read(cx).search_input().clone());

    search.update_in(cx, |s, w, cx| s.focus_line_column(w, cx));
    search.update_in(cx, |s, _, cx| {
        s.picker.update(cx, |p, cx| {
            assert_eq!(p.search_input().text(cx), ":");
            p.set_query(":1", cx);
            assert_eq!(
                p.delegate().results,
                vec![SearchResult::LineColumn { line: 0, column: 0 }]
            );
            p.set_query(":阿斯顿佛12南山大佛34还有56", cx);
            assert_eq!(
                p.delegate().results,
                vec![SearchResult::LineColumn {
                    line: 11,
                    column: 33
                }]
            );
        });
    });

    cx.run_until_parked();
    let trigger = cx.debug_bounds("quick-access-input").unwrap();
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    search.update_in(cx, |s, _, cx| {
        s.picker.update(cx, |p, cx| {
            assert!(matches!(
                input_mode(&p.search_input().text(cx)),
                InputMode::LineColumn(_)
            ));
            p.set_query(":sad分12阿斯顿发记录4", cx);
            assert_eq!(
                p.delegate().results,
                vec![SearchResult::LineColumn {
                    line: 11,
                    column: 3
                }]
            );
        });
    });

    cx.update(|w, cx| w.focus(&other, cx));
    cx.run_until_parked();
    let trigger = cx.debug_bounds("quick-access-input").unwrap();
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    search.update_in(cx, |s, _, cx| {
        s.picker.update(cx, |p, cx| {
            assert!(Arc::ptr_eq(&original_input, p.search_input()));
            p.set_query("1", cx);
            assert!(matches!(
                input_mode(&p.search_input().text(cx)),
                InputMode::Mixed { .. }
            ));
            assert!(
                !p.delegate()
                    .results
                    .iter()
                    .any(|r| matches!(r, SearchResult::LineColumn { .. }))
            );
        });
    });

    // 不支持行列导航的文档不产出导航结果
    workspace.update_in(cx, |ws, w, cx| {
        let item = cx.new(|cx| StubItem {
            focus: cx.focus_handle(),
            navigable: false,
        });
        ws.open_item(Box::new(item), w, cx);
    });
    search.update_in(cx, |s, w, cx| {
        s.focus_line_column(w, cx);
        s.picker.update(cx, |p, cx| {
            assert!(!p.delegate().active_item_supports_line_column(cx));
            p.set_query(":42:8", cx);
            assert!(p.delegate().results.is_empty());
        });
    });
}

#[gpui::test]
fn command_confirmation_empty_confirm_and_described_candidates(cx: &mut TestAppContext) {
    struct CommandDispatchHost {
        search: Entity<QuickAccess>,
        _workspace: Entity<Workspace>,
        previous: FocusHandle,
        observed: Rc<Cell<Option<(bool, bool)>>>,
    }
    impl Render for CommandDispatchHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .on_action(cx.listener(|host, _: &zcv_actions::Save, window, cx| {
                    host.observed.set(Some((
                        host.previous.is_focused(window),
                        !host.search.read(cx).host.is_open(),
                    )));
                }))
                .child(div().track_focus(&self.previous))
                .child(self.search.clone())
        }
    }

    let languages = Arc::new(LanguageRegistry::new());
    init_env(cx, languages.clone());
    let observed = Rc::new(Cell::new(None));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        CommandDispatchHost {
            search: new_qa(&workspace, project, window, cx),
            _workspace: workspace,
            previous: cx.focus_handle(),
            observed: observed.clone(),
        }
    });
    let (search, previous) =
        visual.read_entity(&host, |h, _| (h.search.clone(), h.previous.clone()));

    // 空查询确认保持浮层打开
    search.update_in(visual, |s, w, cx| s.focus(w, cx));
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    visual.read_entity(&search, |s, cx| {
        assert!(s.host.is_open());
        assert_eq!(s.picker.read(cx).delegate().match_count(), 0);
        // 命令候选仅来自已描述动作，排除低信噪比内部动作
        let cmds = &s.picker.read(cx).delegate().commands;
        assert!(cmds.iter().any(|c| c.action_name == "workspace::Save"
            && zcv_i18n::t_for(zcv_i18n::Locale::ZhCn, c.title_key) == "保存"
            && zcv_i18n::t_for(zcv_i18n::Locale::EnUs, c.title_key) == "Save"
            && zcv_i18n::t_for(zcv_i18n::Locale::ZhCn, c.description_key) == "保存当前文档"
            && zcv_i18n::t_for(zcv_i18n::Locale::EnUs, c.description_key)
                == "Save the current document"));
        for excluded in [
            "editor::Copy",
            "editor::Undo",
            "workspace::FocusLineColumn",
            "app::Quit",
            "dock::ToggleLeftDock",
            "picker::Confirm",
        ] {
            assert!(!cmds.iter().any(|c| c.action_name == excluded));
        }
    });

    // 命令确认先关闭浮层并归还焦点再派发动作
    visual.dispatch_action(picker::Cancel);
    visual.update(|w, cx| w.focus(&previous, cx));
    search.update_in(visual, |s, w, cx| {
        s.focus(w, cx);
        s.picker
            .update(cx, |p, cx| p.set_query("> workspace::Save", cx));
    });
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    assert_eq!(observed.get(), Some((true, true)));
}

#[gpui::test]
fn asynchronous_files_refresh_and_preserve_selection_on_rescan(cx: &mut TestAppContext) {
    let languages = Arc::new(LanguageRegistry::new());
    init_env(cx, languages.clone());
    let dir = tempfile::tempdir().unwrap();
    let second = dir.path().join("second.rs");
    fs::write(dir.path().join("first.rs"), "first").unwrap();
    fs::write(&second, "second").unwrap();
    fs::write(dir.path().join("alpha-match.rs"), "fn alpha() {}\n").unwrap();
    fs::write(dir.path().join("beta-match.rs"), "fn beta() {}\n").unwrap();
    let second = AbsolutePathBuf::canonicalize(&second)
        .unwrap()
        .into_path_buf();

    let (host, visual) = spawn_project_qa(cx, dir.path().to_path_buf(), languages);
    let search = visual.read_entity(&host, |h, _| h.search.clone());
    let input = visual.read_entity(&search, |s, cx| s.picker.read(cx).search_input().clone());

    search.update_in(visual, |s, w, cx| {
        s.focus(w, cx);
        s.picker.update(cx, |p, cx| {
            p.set_query("first", cx);
            p.set_query("second", cx);
        });
    });
    visual.run_until_parked();
    visual.read_entity(&search, |s, cx| {
        let p = s.picker.read(cx);
        assert!(Arc::ptr_eq(&input, p.search_input()));
        assert_eq!(p.search_input().text(cx), "second");
        assert_eq!(p.delegate().file_index.scan_state, ScanState::Fresh);
        assert!(
            p.delegate()
                .results
                .iter()
                .any(|r| matches!(r, SearchResult::File { file, .. } if file.path == second))
        );
        assert!(
            !p.delegate()
                .results
                .iter()
                .any(|r| matches!(r, SearchResult::File { file, .. } if file.name == "first.rs"))
        );
    });

    // 后台重扫期间保留旧结果与当前选中项，且合并连续失效信号
    search.update_in(visual, |s, _, cx| {
        s.picker.update(cx, |p, cx| p.set_query("match", cx));
    });
    visual.run_until_parked();
    visual.dispatch_action(picker::SelectNext);
    let selected_before = visual.read_entity(&search, |s, cx| {
        let d = s.picker.read(cx).delegate();
        assert_eq!((d.results.len(), d.selected_index), (2, 1));
        d.results[1].clone()
    });
    search.update_in(visual, |s, _, cx| {
        s.picker.update(cx, |p, cx| {
            let d = p.delegate_mut();
            d.file_index.mark_stale();
            d.ensure_files_fresh(cx);
            assert_eq!(d.file_index.scan_state, ScanState::Scanning);
            assert_eq!(d.results.len(), 2);
            assert!(!d.file_index.is_initial_loading());
            d.file_index.mark_stale();
            assert_eq!(d.file_index.scan_state, ScanState::ScanningStale);
        });
    });
    fs::write(dir.path().join("gamma-match.rs"), "fn gamma() {}\n").unwrap();
    visual.run_until_parked();
    visual.read_entity(&search, |s, cx| {
        let d = s.picker.read(cx).delegate();
        assert_eq!(d.file_index.scan_state, ScanState::Fresh);
        assert_eq!(d.results.len(), 3);
        assert_eq!(d.results.get(d.selected_index), Some(&selected_before));
    });
}

fn sample_files() -> Vec<Arc<FileCandidate>> {
    let roots = [PathBuf::from("/project")];
    [
        "/project/src/quick_access.rs",
        "/project/test/search.rs",
        "/project/src/search.rs",
        "/project/src/main.rs",
    ]
    .into_iter()
    .map(|p| Arc::new(FileCandidate::new(PathBuf::from(p), &roots)))
    .collect()
}

#[test]
fn pure_ranking_prefix_routing_and_location_parsing() {
    // 文件模糊匹配与空查询
    let files = sample_files();
    let f = |i: usize| SearchResult::File {
        file: files[i].clone(),
        location: None,
    };
    assert_eq!(ranked_results(&files, &[], "SEARCH.RS"), vec![f(2), f(1)]);
    assert_eq!(ranked_results(&files, &[], "test/search"), vec![f(1)]);
    assert_eq!(ranked_results(&files, &[], "qckaccs"), vec![f(0)]);
    assert_eq!(ranked_results(&files, &[], "srchrs"), vec![f(2), f(1)]);
    assert!(ranked_results(&files, &[], "not-found").is_empty());
    assert!(ranked_results(&files, &[], " ").is_empty());

    // 统一前缀路由与混合结果
    assert_eq!(input_mode("  "), InputMode::Empty);
    assert_eq!(
        input_mode("src/main"),
        InputMode::Mixed {
            query: "src/main",
            location: None
        }
    );
    assert_eq!(
        input_mode("src/main.rs:42:8"),
        InputMode::Mixed {
            query: "src/main.rs",
            location: Some((41, 7))
        }
    );
    assert_eq!(input_mode("> save"), InputMode::Commands("save"));
    assert_eq!(input_mode(":42:8"), InputMode::LineColumn("42:8"));
    assert_eq!(input_mode("@render"), InputMode::Symbols("render"));

    static SAVE_CMD: CommandMetadata = CommandMetadata {
        action_name: "workspace::Save",
        title_key: key::commands::SAVE_TITLE,
        description_key: key::commands::SAVE_DESC,
        action: || Box::new(zcv_actions::Save),
    };
    static SELECT_ALL_CMD: CommandMetadata = CommandMetadata {
        action_name: "editor::SelectAll",
        title_key: key::menu::SELECT_ALL,
        description_key: key::menu::SELECT_ALL,
        action: || Box::new(zcv_actions::SelectAll),
    };
    let save_file = [Arc::new(FileCandidate::new(
        PathBuf::from("/project/save.rs"),
        &[PathBuf::from("/project")],
    ))];
    let commands = [&SAVE_CMD];
    let mixed = ranked_results(&save_file, &commands, "save");
    assert!(mixed.contains(&SearchResult::File {
        file: save_file[0].clone(),
        location: None
    }));
    assert!(mixed.contains(&SearchResult::Command(0)));
    assert_eq!(
        ranked_results(&save_file, &commands, "save.rs:12:3"),
        vec![SearchResult::File {
            file: save_file[0].clone(),
            location: Some((11, 2))
        }]
    );
    for q in [">save", "> ", "保存", ">Save"] {
        assert_eq!(
            ranked_results(&save_file, &commands, q),
            vec![SearchResult::Command(0)]
        );
    }
    assert!(ranked_results(&save_file, &commands, ":42").is_empty());
    assert!(ranked_results(&save_file, &commands, "@main").is_empty());

    let num_files = [Arc::new(FileCandidate::new(
        PathBuf::from("/project/42.rs"),
        &[PathBuf::from("/project")],
    ))];
    assert!(ranked_results(&num_files, &[&SAVE_CMD, &SELECT_ALL_CMD], "").is_empty());
    assert_eq!(
        ranked_results(&num_files, &[&SAVE_CMD, &SELECT_ALL_CMD], "save"),
        vec![SearchResult::Command(0)]
    );
    assert_eq!(
        ranked_results(&num_files, &[&SAVE_CMD, &SELECT_ALL_CMD], "42"),
        vec![SearchResult::File {
            file: num_files[0].clone(),
            location: None
        }]
    );

    // 行列解析与文件位置切分
    for (input, expected) in [
        ("42", Some((41, 0))),
        ("42:", Some((41, 0))),
        ("42:8", Some((41, 7))),
        ("42,8", Some((41, 7))),
        ("42.8", Some((41, 7))),
        ("42/8", Some((41, 7))),
        ("42-8", Some((41, 7))),
        ("42，8", Some((41, 7))),
        ("42。8", Some((41, 7))),
        ("42→8", Some((41, 7))),
        ("42abc8", Some((41, 7))),
        ("42 8", Some((41, 7))),
        ("42::8", Some((41, 7))),
        ("第42行学习行为发生地放第8列", Some((41, 7))),
        ("42，", Some((41, 0))),
        ("第42行", Some((41, 0))),
        ("阿斯顿佛12南山大佛34", Some((11, 33))),
        ("sad分12阿斯顿发记录4", Some((11, 3))),
        ("***123***123**123**123**", Some((122, 122))),
        ("1:2:3", Some((0, 1))),
        (
            "184467440737095516160000000000000000000:99999999999999999999999999999",
            Some((usize::MAX - 1, usize::MAX - 1)),
        ),
        ("", None),
        ("0", None),
        ("1:0", None),
        ("abc", None),
        ("行学习行为发生地放列", None),
    ] {
        assert_eq!(parse_line_column(input), expected, "{input}");
    }

    for (input, expected) in [
        ("pane.rs:42", ("pane.rs", Some((41, 0)))),
        ("pane.rs:42:8", ("pane.rs", Some((41, 7)))),
        ("pane.rs:42:", ("pane.rs", Some((41, 0)))),
        ("pane.rs:", ("pane.rs", None)),
        ("workspace::Save", ("workspace::Save", None)),
        ("workspace::", ("workspace::", None)),
        (
            r"C:\project\pane.rs:12",
            (r"C:\project\pane.rs", Some((11, 0))),
        ),
        (
            r"C:\project\pane.rs:12:3",
            (r"C:\project\pane.rs", Some((11, 2))),
        ),
        (r"C:\project\pane.rs", (r"C:\project\pane.rs", None)),
        ("pane.rs:0", ("pane.rs:0", None)),
    ] {
        assert_eq!(split_file_location(input), expected, "{input}");
    }

    // 缓存替换与元数据
    let mut index = FileIndex::new();
    index.finish_scan(
        vec![PathBuf::from("/project/src/main.rs")],
        &[PathBuf::from("/project")],
    );
    let results = ranked_results(index.files(), &[], "main");
    index.mark_stale();
    assert_eq!(ranked_results(index.files(), &[], "main").len(), 1);
    index.finish_scan(Vec::new(), &[PathBuf::from("/project")]);
    assert!(ranked_results(index.files(), &[], "main").is_empty());
    let SearchResult::File { file, location } = &results[0] else {
        panic!()
    };
    assert_eq!(
        (
            *location,
            file.path.as_path(),
            file.name.as_str(),
            file.parent.as_str(),
            file.relative.as_str()
        ),
        (
            None,
            Path::new("/project/src/main.rs"),
            "main.rs",
            "src",
            "src/main.rs"
        )
    );
    let root_file = FileCandidate::new(
        PathBuf::from("/project/Cargo.toml"),
        &[PathBuf::from("/project")],
    );
    assert_eq!(
        (root_file.name.as_str(), root_file.parent.as_str()),
        ("Cargo.toml", "")
    );
}

#[gpui::test]
fn palette_centering_shortcuts_workspace_reentry_and_hover_navigation(cx: &mut TestAppContext) {
    let (host, visual) = spawn_offset_host(cx, true);
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(860.0), px(600.0)));
    let (workspace, search, previous) = visual.read_entity(&host, |h, _| {
        (h.workspace.clone(), h.search.clone(), h.previous.clone())
    });

    // 在 Workspace 可变借用中聚焦不重入
    workspace.update_in(visual, |_, w, cx| search.update(cx, |s, cx| s.focus(w, cx)));
    visual.run_until_parked();
    assert!(visual.read_entity(&search, |s, _| s.host.is_open()));
    visual.dispatch_action(picker::Cancel);

    // 快捷键仅在绑定时显示
    search.update_in(visual, |s, w, cx| {
        s.focus_commands(w, cx);
        s.picker
            .update(cx, |p, cx| p.set_query("> workspace::Save", cx));
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("quick-access-shortcut-0").is_some());
    search.update_in(visual, |s, _, cx| {
        s.picker.update(cx, |p, cx| p.set_query("> app::About", cx));
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("quick-access-shortcut-0").is_none());
    visual.dispatch_action(picker::Cancel);

    // 居中展开、悬停选中、键盘续导、窗口缩放约束、外部点击关闭并归还焦点
    visual.update(|w, cx| w.focus(&previous, cx));
    search.update_in(visual, |s, w, cx| s.focus(w, cx));
    visual.run_until_parked();
    let trigger = visual.debug_bounds("quick-access-input").unwrap();
    let palette = visual.debug_bounds("quick-access-palette").unwrap();
    assert!((palette.top() - trigger.top()).abs() <= px(1.0));
    assert!((palette.center().x - trigger.center().x).abs() <= px(1.0));
    assert!(palette.size.width >= trigger.size.width);

    visual.simulate_click(palette.center(), Modifiers::default());
    assert!(visual.read_entity(&search, |s, _| s.host.is_open()));

    search.update(visual, |s, cx| {
        s.picker.update(cx, |p, cx| {
            p.delegate_mut().file_index.finish_scan(
                vec![
                    PathBuf::from("/project/main-one.rs"),
                    PathBuf::from("/project/main-two.rs"),
                ],
                &[PathBuf::from("/project")],
            );
            p.set_query("main-", cx);
        });
    });
    let row = visual.debug_bounds("picker-match-1").unwrap();
    visual.simulate_mouse_move(row.center(), None, Modifiers::default());
    visual.read_entity(&search, |s, cx| {
        assert!(s.host.is_open());
        assert_eq!(s.picker.read(cx).delegate().selected_index, 1);
    });
    visual.dispatch_action(picker::SelectNext);
    assert_eq!(
        visual.read_entity(&search, |s, cx| s.picker.read(cx).delegate().selected_index),
        0
    );

    for width in [540.0, 900.0] {
        visual.simulate_window_resize(window, size(px(width), px(600.0)));
        visual.run_until_parked();
        let trigger = visual.debug_bounds("quick-access-input").unwrap();
        let palette = visual.debug_bounds("quick-access-palette").unwrap();
        assert!((palette.top() - trigger.top()).abs() <= px(1.0));
        assert!(palette.left() >= px(0.0) && palette.right() <= px(width));
    }

    visual.simulate_click(point(px(20.0), px(20.0)), Modifiers::default());
    visual.run_until_parked();
    assert!(!visual.read_entity(&search, |s, _| s.host.is_open()));
    visual.update(|w, _| assert!(previous.is_focused(w)));
}

#[gpui::test]
fn palette_layout_typography_zoom_and_expand_animation(cx: &mut TestAppContext) {
    let (host, visual) = spawn_title_bar_host(cx);
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(860.0), px(600.0)));
    let search = visual.read_entity(&host, |h, _| h.search.clone());
    search.update_in(visual, |s, w, cx| s.focus(w, cx));

    for ui_size in [12.0, 14.0, 18.0, 22.0] {
        visual.update(|w, _| {
            w.set_rem_size(px(ui_size));
            w.refresh();
        });
        visual.run_until_parked();
        assert_eq!(
            visual.debug_bounds("quick-access-palette").unwrap().top(),
            visual.debug_bounds("quick-access-input").unwrap().top()
        );
        assert_eq!(
            visual
                .debug_bounds("quick-access-divider")
                .unwrap()
                .bottom(),
            visual.debug_bounds("test-title-bar").unwrap().bottom()
        );
    }

    for (query, selector) in [
        ("> workspace::Save", "quick-access-description-0"),
        ("zoom-target", "quick-access-parent-0"),
    ] {
        search.update_in(visual, |s, _, cx| {
            s.picker.update(cx, |p, cx| {
                p.delegate_mut().file_index.finish_scan(
                    vec![PathBuf::from("/project/src/zoom-target.rs")],
                    &[PathBuf::from("/project")],
                );
                p.set_query(query, cx);
            });
        });
        for sz in [14.0, 22.0, 10.0] {
            let expected = visual.update(|w, cx| {
                w.set_rem_size(px(sz));
                w.refresh();
                TextSize::Sm.resolve(w.rem_size(), cx).1
            });
            visual.run_until_parked();
            assert_eq!(visual.debug_bounds(selector).unwrap().size.height, expected);
            if selector == "quick-access-parent-0" {
                let mode_x = visual
                    .debug_bounds("quick-access-mode-icon")
                    .unwrap()
                    .center()
                    .x;
                let file_x = visual
                    .debug_bounds("quick-access-file-icon-0")
                    .unwrap()
                    .center()
                    .x;
                assert!((mode_x - file_x).abs() <= px(1.0));
            }
        }
    }

    // 对称展开动画与减弱动态效果
    let (host, visual) = spawn_title_bar_host(cx);
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(1200.0), px(600.0)));
    visual.run_until_parked();
    let search = visual.read_entity(&host, |h, _| h.search.clone());
    let trigger = visual.debug_bounds("quick-access-input").unwrap();
    let expected_trigger = visual.update(|w, _| scale::to_pixels(TRIGGER_WIDTH, w));
    let expected_expanded = visual.update(|w, _| scale::to_pixels(EXPANDED_WIDTH, w));
    assert!((trigger.size.width - expected_trigger).abs() <= px(1.0));

    search.update_in(visual, |s, w, cx| s.focus(w, cx));
    visual.run_until_parked();
    let start = visual.debug_bounds("quick-access-palette").unwrap();
    assert!((start.size.width - trigger.size.width).abs() <= px(1.0));
    assert!((start.center().x - trigger.center().x).abs() <= px(1.0));

    visual.executor().advance_clock(EXPAND_DURATION / 2);
    visual.update(|w, cx| w.simulate_next_frame(cx));
    visual.run_until_parked();
    let mid = visual.debug_bounds("quick-access-palette").unwrap();
    assert!(mid.size.width > start.size.width && mid.size.width < expected_expanded);
    assert!((mid.center().x - trigger.center().x).abs() <= px(1.0));

    visual.executor().advance_clock(EXPAND_DURATION);
    visual.update(|w, cx| w.simulate_next_frame(cx));
    visual.run_until_parked();
    let end = visual.debug_bounds("quick-access-palette").unwrap();
    assert!((end.size.width - expected_expanded).abs() <= px(1.0));
    assert!((end.center().x - trigger.center().x).abs() <= px(1.0));

    search.update_in(visual, |s, w, cx| s.focus_commands(w, cx));
    visual.run_until_parked();
    assert!(
        (visual
            .debug_bounds("quick-access-palette")
            .unwrap()
            .size
            .width
            - expected_expanded)
            .abs()
            <= px(1.0)
    );

    visual.dispatch_action(picker::Cancel);
    visual.run_until_parked();
    visual.update(|_, cx| cx.set_reduce_motion(true));
    search.update_in(visual, |s, w, cx| s.focus(w, cx));
    visual.run_until_parked();
    assert!(
        (visual
            .debug_bounds("quick-access-palette")
            .unwrap()
            .size
            .width
            - expected_expanded)
            .abs()
            <= px(1.0)
    );
}

struct RecordingFileItem {
    focus: FocusHandle,
    path: PathBuf,
    multi_buffer: Entity<zcv_multi_buffer::MultiBuffer>,
    navigated_line_column: Arc<Mutex<Option<(usize, usize)>>>,
    navigated_anchor_range: Arc<Mutex<Option<Range<zcv_multi_buffer::MultiBufferAnchor>>>>,
}

impl Focusable for RecordingFileItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EventEmitter<()> for RecordingFileItem {}
impl Render for RecordingFileItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}
impl crate::Item for RecordingFileItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> SharedString {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
            .into()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn multi_buffer(&self, _: &App) -> Option<Entity<zcv_multi_buffer::MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }
    fn can_navigate_to_line_column(&self, _: &App) -> bool {
        true
    }
    fn navigate_to_line_column(&mut self, line: usize, col: usize, _: &mut Context<Self>) -> bool {
        *self.navigated_line_column.lock().unwrap() = Some((line, col));
        true
    }
    fn navigate_to_anchor_range(
        &mut self,
        range: Range<zcv_multi_buffer::MultiBufferAnchor>,
        _: &mut Context<Self>,
    ) -> bool {
        *self.navigated_anchor_range.lock().unwrap() = Some(range);
        true
    }
}

struct RecordingFileProvider {
    navigated_line_column: Arc<Mutex<Option<(usize, usize)>>>,
    navigated_anchor_range: Arc<Mutex<Option<Range<zcv_multi_buffer::MultiBufferAnchor>>>>,
}

impl crate::ItemProvider for RecordingFileProvider {
    fn supports(&self, path: &Path, _: &App) -> bool {
        path.extension().and_then(|ext| ext.to_str()) == Some("rs")
    }
    fn load(
        &self,
        path: PathBuf,
        project: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<crate::LoadedFile>> {
        let (nlc, nar) = (
            self.navigated_line_column.clone(),
            self.navigated_anchor_range.clone(),
        );
        let lb = match project.update(cx, |p, cx| p.open_buffer(&path, cx)) {
            Ok(b) => b,
            Err(e) => return Task::ready(Err(e.into())),
        };
        let multi_buffer = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(lb, cx));
        Task::ready(Ok(crate::LoadedFile::new(path.clone(), move |cx| {
            Box::new(cx.new(|cx| RecordingFileItem {
                focus: cx.focus_handle(),
                path,
                multi_buffer,
                navigated_line_column: nlc,
                navigated_anchor_range: nar,
            })) as Box<dyn crate::ItemHandle>
        })))
    }
}

#[gpui::test]
fn file_location_and_symbol_prefix_navigation(cx: &mut TestAppContext) {
    let languages = Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));
    let nav_lc = Arc::new(Mutex::new(None));
    let nav_anchor = Arc::new(Mutex::new(None));
    init_env(cx, languages.clone());
    cx.update(|cx| {
        crate::register_item_provider(
            RecordingFileProvider {
                navigated_line_column: nav_lc.clone(),
                navigated_anchor_range: nav_anchor.clone(),
            },
            cx,
        );
    });
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let target = root.join("target.rs");
    let demo = root.join("demo.rs");
    fs::write(&target, "line1\nline2\nabcdefg\n").unwrap();
    fs::write(
        &demo,
        "struct Alpha;\n\nfn first_fn() {}\n\nfn target_helper() {}\n",
    )
    .unwrap();

    let (host, visual) = spawn_project_qa(cx, root, languages);
    let (search, workspace) =
        visual.read_entity(&host, |h, _| (h.search.clone(), h.workspace.clone()));
    visual.run_until_parked();

    // target.rs:3:4 打开并定位行列
    search.update_in(visual, |s, w, cx| {
        s.focus(w, cx);
        s.picker
            .update(cx, |p, cx| p.set_query("target.rs:3:4", cx));
    });
    visual.run_until_parked();
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    assert_eq!(*nav_lc.lock().unwrap(), Some((2, 3)));

    // @ 前缀列出、过滤并跳转活动文件符号
    workspace.update_in(visual, |ws, w, cx| {
        ws.open_path(
            demo,
            OpenOptions {
                focus: true,
                transient: false,
            },
            w,
            cx,
        );
    });
    visual.run_until_parked();
    search.update_in(visual, |s, w, cx| s.open_with_query("@", w, cx));
    visual.run_until_parked();
    visual.read_entity(&search, |s, cx| {
        let p = s.picker.read(cx);
        assert_eq!(p.search_input().text(cx), "@");
        assert!(p.delegate().results.len() >= 3);
    });
    search.update_in(visual, |s, _, cx| {
        s.picker
            .update(cx, |p, cx| p.set_query("@target_helper", cx));
    });
    visual.run_until_parked();
    let expected_range = visual.read_entity(&search, |s, cx| {
        let Some(SearchResult::Symbol { symbol, .. }) =
            s.picker.read(cx).delegate().results.first()
        else {
            panic!("应匹配到 target_helper 符号");
        };
        assert_eq!(
            (symbol.entry.item.name.as_str(), symbol.line),
            ("target_helper", Some(5))
        );
        symbol.entry.item.name_range.clone()
    });
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    assert_eq!(nav_anchor.lock().unwrap().take(), Some(expected_range));
    assert!(!visual.read_entity(&search, |s, _| s.host.is_open()));
}

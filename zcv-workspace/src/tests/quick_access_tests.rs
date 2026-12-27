use std::fs;

use gpui::{
    EventEmitter, FocusHandle, Focusable, Modifiers, SharedString, TestAppContext, px, size,
};
use zcv_actions::picker;
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::TitleBar;

use super::*;
use crate::test_support::{QuietWatcher, empty_workspace, workspace_with_project};

struct NavigableItem {
    focus: FocusHandle,
}

struct UnsupportedItem {
    focus: FocusHandle,
}

impl Focusable for UnsupportedItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<()> for UnsupportedItem {}

impl crate::Item for UnsupportedItem {
    type Event = ();

    fn tab_content_text(&self, _: &App) -> SharedString {
        "不支持行列导航的文档".into()
    }
}

impl Render for UnsupportedItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

impl Focusable for NavigableItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<()> for NavigableItem {}

impl crate::Item for NavigableItem {
    type Event = ();

    fn tab_content_text(&self, _: &App) -> SharedString {
        "测试文档".into()
    }

    fn can_navigate_to_line_column(&self, _cx: &App) -> bool {
        true
    }

    fn navigate_to_line_column(
        &mut self,
        _line: usize,
        _column: usize,
        _: &mut Context<Self>,
    ) -> bool {
        true
    }
}

impl Render for NavigableItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

struct FocusHost {
    search: Entity<QuickAccess>,
    _workspace: Entity<Workspace>,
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

#[gpui::test]
fn escape_restores_the_focus_before_quick_access(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        let pane = workspace.read(cx).active_pane().clone();
        let search = cx.new(|cx| {
            QuickAccess::new(
                project,
                pane,
                workspace.downgrade(),
                PopoverLayer::default(),
                window,
                cx,
            )
        });
        FocusHost {
            search,
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (search, previous, other) = cx.read_entity(&host, |host, _| {
        (
            host.search.clone(),
            host.previous.clone(),
            host.other.clone(),
        )
    });

    cx.update(|window, cx| window.focus(&previous, cx));
    search.update_in(cx, |search, window, cx| search.focus(window, cx));
    let input_focus = cx.read_entity(&search, |search, cx| {
        search.picker.read(cx).search_input().focus_handle(cx)
    });
    cx.update(|window, _| assert!(input_focus.is_focused(window)));

    search.update_in(cx, |search, window, cx| search.focus(window, cx));
    cx.dispatch_action(picker::Cancel);
    cx.update(|window, _| assert!(previous.is_focused(window)));

    search.update_in(cx, |search, window, cx| search.focus(window, cx));
    cx.update(|window, cx| window.focus(&other, cx));
    cx.dispatch_action(picker::Cancel);
    cx.update(|window, _| assert!(other.is_focused(window)));
}

#[gpui::test]
fn clicking_quick_access_records_the_focus_before_the_input_takes_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        FocusHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (search, previous) = cx.read_entity(&host, |host, _| {
        (host.search.clone(), host.previous.clone())
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.focus(&previous, cx));
    let trigger = cx
        .debug_bounds("quick-access-input")
        .expect("应显示快速访问触发条");
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    let input_focus = cx.read_entity(&search, |search, cx| {
        search.picker.read(cx).search_input().focus_handle(cx)
    });
    cx.update(|window, _| assert!(input_focus.is_focused(window)));
    cx.dispatch_action(picker::Cancel);
    cx.update(|window, _| assert!(previous.is_focused(window)));
}

#[gpui::test]
fn line_column_entry_reuses_input_and_normal_search_does_not_offer_navigation(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages.clone(), window, cx));
        let editor = cx.new(|cx| NavigableItem {
            focus: cx.focus_handle(),
        });
        workspace.update(cx, |workspace, cx| {
            workspace.open_item(Box::new(editor), window, cx)
        });
        let project = workspace.read(cx).project().clone();
        FocusHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (search, other) =
        cx.read_entity(&host, |host, _| (host.search.clone(), host.other.clone()));
    let original_input = cx.read_entity(&search, |search, cx| {
        search.picker.read(cx).search_input().clone()
    });
    search.update_in(cx, |search, window, cx| {
        search.focus_line_column(window, cx);
    });
    search.update_in(cx, |search, _, cx| {
        search.picker.update(cx, |picker, cx| {
            assert_eq!(picker.search_input().text(cx), ":");
            picker.set_query(":1", cx);
            assert_eq!(
                picker.delegate().results,
                vec![SearchResult::LineColumn { line: 0, column: 0 }]
            );
            picker.set_query(":阿斯顿佛12南山大佛34还有56", cx);
            assert_eq!(
                picker.delegate().results,
                vec![SearchResult::LineColumn {
                    line: 11,
                    column: 33
                }]
            );
        });
    });
    cx.run_until_parked();
    let trigger = cx
        .debug_bounds("quick-access-input")
        .expect("应显示快速访问触发条");
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    search.update_in(cx, |search, _, cx| {
        search.picker.update(cx, |picker, cx| {
            assert!(matches!(
                input_mode(&picker.search_input().text(cx)),
                InputMode::LineColumn(_)
            ));
            picker.set_query(":sad分12阿斯顿发记录4", cx);
            assert_eq!(
                picker.delegate().results,
                vec![SearchResult::LineColumn {
                    line: 11,
                    column: 3
                }]
            );
        });
    });
    cx.update(|window, cx| window.focus(&other, cx));
    cx.run_until_parked();
    let trigger = cx
        .debug_bounds("quick-access-input")
        .expect("应显示快速访问触发条");
    cx.simulate_click(trigger.center(), Modifiers::default());
    cx.run_until_parked();
    search.update_in(cx, |search, _, cx| {
        search.picker.update(cx, |picker, cx| {
            assert!(Arc::ptr_eq(&original_input, picker.search_input()));
            picker.set_query("1", cx);
            assert!(matches!(
                input_mode(&picker.search_input().text(cx)),
                InputMode::Mixed { .. }
            ));
            assert!(
                !picker
                    .delegate()
                    .results
                    .iter()
                    .any(|result| matches!(result, SearchResult::LineColumn { .. }))
            );
        });
    });
}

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

#[gpui::test]
fn command_confirmation_closes_picker_and_restores_focus_before_dispatch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let observed = Rc::new(Cell::new(None));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        CommandDispatchHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    workspace.read(cx).project().clone(),
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            observed: observed.clone(),
        }
    });
    let (search, previous) = visual.read_entity(&host, |host, _| {
        (host.search.clone(), host.previous.clone())
    });
    visual.update(|window, cx| window.focus(&previous, cx));
    search.update_in(visual, |search, window, cx| {
        search.focus(window, cx);
        search
            .picker
            .update(cx, |picker, cx| picker.set_query("> workspace::Save", cx));
    });
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    assert_eq!(
        observed.get(),
        Some((true, true)),
        "命令应在关闭浮层并归还焦点后分发"
    );
}

#[gpui::test]
fn confirming_an_empty_query_keeps_quick_access_open(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (search, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        QuickAccess::new(
            workspace.read(cx).project().clone(),
            workspace.read(cx).active_pane().clone(),
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });
    search.update_in(visual, |search, window, cx| search.focus(window, cx));
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();
    visual.read_entity(&search, |search, cx| {
        assert!(search.host.is_open());
        assert_eq!(search.picker.read(cx).delegate().match_count(), 0);
    });
}

#[gpui::test]
fn asynchronous_files_refresh_current_picker_query_and_keep_single_input(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let directory = tempfile::tempdir().expect("应能创建项目目录");
    let file = directory.path().join("second.rs");
    fs::write(directory.path().join("first.rs"), "first").unwrap();
    fs::write(&file, "second").unwrap();
    let file = AbsolutePathBuf::canonicalize(&file)
        .expect("测试路径应可规范化")
        .into_path_buf();
    let (search, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages.clone(), window, cx));
        let project = cx.new(|cx| {
            Project::new_with_watcher(
                vec![directory.path().to_path_buf()],
                Arc::new(QuietWatcher),
                languages,
                cx,
            )
            .expect("应能创建项目")
        });
        QuickAccess::new(
            project,
            workspace.read(cx).active_pane().clone(),
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });
    let input = visual.read_entity(&search, |search, cx| {
        search.picker.read(cx).search_input().clone()
    });
    search.update_in(visual, |search, window, cx| {
        search.focus(window, cx);
        search.picker.update(cx, |picker, cx| {
            picker.set_query("first", cx);
            picker.set_query("second", cx);
        });
    });
    visual.run_until_parked();
    visual.read_entity(&search, |search, cx| {
        let picker = search.picker.read(cx);
        assert!(Arc::ptr_eq(&input, picker.search_input()));
        assert_eq!(picker.search_input().text(cx), "second");
        assert!(
            picker.delegate().file_index.scan_state == ScanState::Fresh,
            "后台扫描应已完成"
        );
        assert!(picker.delegate().results.iter().any(
            |result| matches!(result, SearchResult::File { file: candidate, .. } if candidate.path == file)
        ));
        assert!(!picker.delegate().results.iter().any(
            |result| matches!(result, SearchResult::File { file: candidate, .. } if candidate.name == "first.rs")
        ));
    });
}

#[gpui::test]
fn line_column_entry_for_unsupported_item_has_no_navigation_result(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, cx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        FocusHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (search, workspace) = cx.read_entity(&host, |host, _| {
        (host.search.clone(), host._workspace.clone())
    });
    workspace.update_in(cx, |workspace, window, cx| {
        let item = cx.new(|cx| UnsupportedItem {
            focus: cx.focus_handle(),
        });
        workspace.open_item(Box::new(item), window, cx);
    });
    search.update_in(cx, |search, window, cx| {
        search.focus_line_column(window, cx);
        search.picker.update(cx, |picker, cx| {
            assert!(!picker.delegate().active_item_supports_line_column(cx));
            picker.set_query(":42:8", cx);
            assert!(picker.delegate().results.is_empty());
        });
    });
}

struct OffsetQuickAccessHost {
    search: Entity<QuickAccess>,
    _workspace: Entity<Workspace>,
    previous: FocusHandle,
}

impl Render for OffsetQuickAccessHost {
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

fn files() -> Vec<Arc<FileCandidate>> {
    let roots = [PathBuf::from("/project")];
    [
        "/project/src/quick_access.rs",
        "/project/test/search.rs",
        "/project/src/search.rs",
        "/project/src/main.rs",
    ]
    .into_iter()
    .map(|path| Arc::new(FileCandidate::new(PathBuf::from(path), &roots)))
    .collect()
}

#[test]
fn matches_file_name_and_project_relative_path() {
    let files = files();
    let search = |query| ranked_results(&files, &[], query);
    assert_eq!(
        search("SEARCH.RS"),
        vec![
            SearchResult::File {
                file: files[2].clone(),
                location: None,
            },
            SearchResult::File {
                file: files[1].clone(),
                location: None,
            }
        ]
    );
    assert_eq!(
        search("test/search"),
        vec![SearchResult::File {
            file: files[1].clone(),
            location: None,
        }]
    );
    assert_eq!(
        search("qckaccs"),
        vec![SearchResult::File {
            file: files[0].clone(),
            location: None,
        }]
    );
    assert_eq!(
        search("srchrs"),
        vec![
            SearchResult::File {
                file: files[2].clone(),
                location: None,
            },
            SearchResult::File {
                file: files[1].clone(),
                location: None,
            }
        ]
    );
    assert!(search("not-found").is_empty());
}

#[test]
fn empty_query_does_not_show_arbitrary_project_files() {
    assert!(ranked_results(&files(), &[], " ").is_empty());
}

#[test]
fn unified_prefixes_route_mixed_commands_line_column_and_symbols() {
    assert_eq!(input_mode("  "), InputMode::Empty);
    assert_eq!(
        input_mode("src/main"),
        InputMode::Mixed {
            query: "src/main",
            location: None,
        }
    );
    assert_eq!(
        input_mode("src/main.rs:42:8"),
        InputMode::Mixed {
            query: "src/main.rs",
            location: Some((41, 7)),
        }
    );
    assert_eq!(input_mode("> save"), InputMode::Commands("save"));
    assert_eq!(input_mode(":42:8"), InputMode::LineColumn("42:8"));
    assert_eq!(input_mode("@render"), InputMode::Symbols("render"));
    let files = [Arc::new(FileCandidate::new(
        PathBuf::from("/project/save.rs"),
        &[PathBuf::from("/project")],
    ))];
    static SAVE_CMD: CommandMetadata = CommandMetadata {
        action_name: "workspace::Save",
        title: "保存",
        description: "保存当前文档",
        action: || Box::new(zcv_actions::Save),
    };
    let commands = [&SAVE_CMD];
    let mixed = ranked_results(&files, &commands, "save");
    assert!(mixed.contains(&SearchResult::File {
        file: files[0].clone(),
        location: None,
    }));
    assert!(mixed.contains(&SearchResult::Command(0)));
    assert_eq!(
        ranked_results(&files, &commands, "save.rs:12:3"),
        vec![SearchResult::File {
            file: files[0].clone(),
            location: Some((11, 2)),
        }]
    );
    assert_eq!(
        ranked_results(&files, &commands, ">save"),
        vec![SearchResult::Command(0)]
    );
    assert_eq!(
        ranked_results(&files, &commands, "> "),
        vec![SearchResult::Command(0)]
    );
    assert_eq!(
        ranked_results(&files, &commands, "保存"),
        vec![SearchResult::Command(0)]
    );
    assert!(ranked_results(&files, &commands, ":42").is_empty());
    assert!(ranked_results(&files, &commands, "@main").is_empty());
}

#[test]
fn line_column_extracts_first_two_positive_numbers() {
    assert_eq!(parse_line_column("42"), Some((41, 0)));
    assert_eq!(parse_line_column("42:"), Some((41, 0)));
    assert_eq!(parse_line_column("42:8"), Some((41, 7)));
    for input in [
        "42,8",
        "42.8",
        "42/8",
        "42-8",
        "42，8",
        "42。8",
        "42→8",
        "42abc8",
        "42 8",
        "42::8",
        "第42行学习行为发生地放第8列",
    ] {
        assert_eq!(parse_line_column(input), Some((41, 7)), "{input}");
    }
    assert_eq!(parse_line_column("42，"), Some((41, 0)));
    assert_eq!(parse_line_column("第42行"), Some((41, 0)));
    assert_eq!(parse_line_column("阿斯顿佛12南山大佛34"), Some((11, 33)));
    assert_eq!(parse_line_column("sad分12阿斯顿发记录4"), Some((11, 3)));
    assert_eq!(
        parse_line_column("***123***123**123**123**"),
        Some((122, 122))
    );
    for input in ["", "0", "1:0", "abc", "行学习行为发生地放列"] {
        assert_eq!(parse_line_column(input), None, "{input}");
    }
    assert_eq!(parse_line_column("1:2:3"), Some((0, 1)));
    assert_eq!(
        parse_line_column("184467440737095516160000000000000000000:99999999999999999999999999999"),
        Some((usize::MAX - 1, usize::MAX - 1))
    );
}

#[test]
fn numeric_query_only_offers_matching_files_and_commands() {
    static SAVE_CMD: CommandMetadata = CommandMetadata {
        action_name: "workspace::Save",
        title: "保存",
        description: "保存当前文档",
        action: || Box::new(zcv_actions::Save),
    };
    static SELECT_ALL_CMD: CommandMetadata = CommandMetadata {
        action_name: "editor::SelectAll",
        title: "全选",
        description: "选中当前文档的全部内容",
        action: || Box::new(zcv_actions::SelectAll),
    };
    let names = [&SAVE_CMD, &SELECT_ALL_CMD];
    let files = [Arc::new(FileCandidate::new(
        PathBuf::from("/project/42.rs"),
        &[PathBuf::from("/project")],
    ))];
    assert!(ranked_results(&files, &names, "").is_empty());
    assert_eq!(
        ranked_results(&files, &names, "save"),
        vec![SearchResult::Command(0)]
    );
    assert_eq!(
        ranked_results(&files, &names, "42"),
        vec![SearchResult::File {
            file: files[0].clone(),
            location: None,
        }]
    );
}

#[gpui::test]
fn command_candidates_come_from_described_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (search, _) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        QuickAccess::new(
            workspace.read(cx).project().clone(),
            workspace.read(cx).active_pane().clone(),
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });
    cx.read_entity(&search, |search, cx| {
        let picker = search.picker.read(cx);
        let search = picker.delegate();
        assert!(
            search
                .commands
                .iter()
                .any(|command| command.action_name == "workspace::Save"
                    && command.title == "保存"
                    && command.description == "保存当前文档")
        );
        for excluded in [
            "editor::Copy",
            "editor::Undo",
            "workspace::FocusLineColumn",
            "app::Quit",
            "dock::ToggleLeftDock",
            "picker::Confirm",
        ] {
            assert!(
                !search
                    .commands
                    .iter()
                    .any(|command| command.action_name == excluded),
                "命令面板不应包含低信噪比或内部动作：{excluded}"
            );
        }
    });
}

/// 一体化浮层覆盖在顶栏触发条上方居中展开，并随窗口尺寸自适应约束边界。
#[gpui::test]
fn palette_merges_input_and_results_centered_on_trigger(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        OffsetQuickAccessHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
        }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(860.0), px(600.0)));
    let (search, previous) = visual.read_entity(&host, |host, _| {
        (host.search.clone(), host.previous.clone())
    });
    visual.update(|window, cx| window.focus(&previous, cx));
    search.update_in(visual, |search, window, cx| search.focus(window, cx));
    visual.run_until_parked();

    let trigger = visual
        .debug_bounds("quick-access-input")
        .expect("顶栏触发条必须完成布局");
    let palette = visual
        .debug_bounds("quick-access-palette")
        .expect("一体化浮层必须完成布局");
    assert!(
        (palette.top() - trigger.top()).abs() <= px(1.0),
        "一体化浮层顶部应与触发条齐平：触发条 {trigger:?}，浮层 {palette:?}"
    );
    assert!(
        (palette.center().x - trigger.center().x).abs() <= px(1.0),
        "宽窗口下一体化浮层应以触发条水平居中：触发条 {trigger:?}，浮层 {palette:?}"
    );
    assert!(
        palette.size.width >= trigger.size.width,
        "一体化浮层宽度应不小于触发条"
    );

    visual.simulate_click(palette.center(), Modifiers::default());
    visual.read_entity(&search, |search, _| assert!(search.host.is_open()));

    search.update(visual, |search, cx| {
        search.picker.update(cx, |picker, cx| {
            picker.delegate_mut().file_index.finish_scan(
                vec![
                    PathBuf::from("/project/main-one.rs"),
                    PathBuf::from("/project/main-two.rs"),
                ],
                &[PathBuf::from("/project")],
            );
            picker.set_query("main-", cx);
        });
    });
    let row = visual
        .debug_bounds("picker-match-1")
        .expect("第二个搜索结果应可见");
    visual.simulate_mouse_move(row.center(), None, Modifiers::default());
    visual.read_entity(&search, |search, cx| {
        assert!(search.host.is_open(), "移过候选项不应执行确认");
        assert_eq!(search.picker.read(cx).delegate().selected_index, 1);
    });
    visual.dispatch_action(picker::SelectNext);
    visual.read_entity(&search, |search, cx| {
        assert_eq!(
            search.picker.read(cx).delegate().selected_index,
            0,
            "键盘应从鼠标选中项继续导航"
        );
    });

    for width in [540.0, 900.0] {
        visual.simulate_window_resize(window, size(px(width), px(600.0)));
        visual.run_until_parked();
        let trigger = visual.debug_bounds("quick-access-input").unwrap();
        let palette = visual.debug_bounds("quick-access-palette").unwrap();
        assert!(
            (palette.top() - trigger.top()).abs() <= px(1.0),
            "调整窗口后一体化浮层顶部仍应与触发条齐平"
        );
        assert!(
            palette.left() >= px(0.0) && palette.right() <= px(width),
            "调整窗口后一体化浮层不应超出窗口边界"
        );
    }

    visual.simulate_click(point(px(20.0), px(20.0)), Modifiers::default());
    visual.run_until_parked();
    visual.read_entity(&search, |search, _| assert!(!search.host.is_open()));
    visual.update(|window, _| assert!(previous.is_focused(window)));
}

#[test]
fn ranked_file_result_survives_file_cache_replacement() {
    let mut index = FileIndex::new();
    index.finish_scan(
        vec![PathBuf::from("/project/src/main.rs")],
        &[PathBuf::from("/project")],
    );
    let results = ranked_results(index.files(), &[], "main");
    index.mark_stale();
    assert_eq!(
        ranked_results(index.files(), &[], "main").len(),
        1,
        "失效但尚未落地新快照时应保留旧候选"
    );
    index.finish_scan(Vec::new(), &[PathBuf::from("/project")]);
    assert!(
        ranked_results(index.files(), &[], "main").is_empty(),
        "新快照落地后应原子替换旧候选"
    );

    let SearchResult::File { file, location } = &results[0] else {
        panic!("文件搜索结果应保留文件候选");
    };
    assert_eq!(*location, None);
    assert_eq!(file.path, Path::new("/project/src/main.rs"));
    assert_eq!(file.name, "main.rs");
    assert_eq!(file.parent, "src");
    assert_eq!(file.relative, "src/main.rs");

    let root_file = FileCandidate::new(
        PathBuf::from("/project/Cargo.toml"),
        &[PathBuf::from("/project")],
    );
    assert_eq!(root_file.name, "Cargo.toml");
    assert_eq!(root_file.parent, "");
}

#[gpui::test]
fn command_match_renders_shortcut_only_when_bound(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| {
        zcv_editor::init(cx, languages.clone());
        zcv_keymap::init(cx).expect("内置快捷键应加载成功");
    });
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        OffsetQuickAccessHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    workspace.read(cx).active_pane().clone(),
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
        }
    });
    let search = visual.read_entity(&host, |host, _| host.search.clone());
    search.update_in(visual, |search, window, cx| {
        search.focus_commands(window, cx);
        search
            .picker
            .update(cx, |picker, cx| picker.set_query("> workspace::Save", cx));
    });
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("quick-access-shortcut-0").is_some(),
        "绑定了快捷键的命令应在右侧展示快捷键"
    );

    search.update_in(visual, |search, _, cx| {
        search
            .picker
            .update(cx, |picker, cx| picker.set_query("> app::About", cx));
    });
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("quick-access-shortcut-0").is_none(),
        "未绑定快捷键的命令不应展示空的快捷键槽"
    );
}

#[gpui::test]
fn focusing_quick_access_inside_workspace_update_does_not_reenter_workspace(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        let pane = workspace.read(cx).active_pane().clone();
        OffsetQuickAccessHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    pane,
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
        }
    });
    let (workspace, search) = visual.read_entity(&host, |host, _| {
        (host._workspace.clone(), host.search.clone())
    });
    // 模拟真实快捷键通过 Workspace::on_action 触发：此时 Workspace 正处于可变借用中。
    workspace.update_in(visual, |_workspace, window, cx| {
        search.update(cx, |search, cx| search.focus(window, cx));
    });
    visual.run_until_parked();
    visual.read_entity(&search, |search, _| assert!(search.host.is_open()));
}

struct TitleBarQuickAccessHost {
    title_bar: TitleBar,
    search: Entity<QuickAccess>,
    _workspace: Entity<Workspace>,
}

impl Render for TitleBarQuickAccessHost {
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

#[gpui::test]
fn palette_layout_and_result_typography_follow_window_zoom(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        let pane = workspace.read(cx).active_pane().clone();
        TitleBarQuickAccessHost {
            title_bar: TitleBar::default(),
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    pane,
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
        }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(860.0), px(600.0)));
    let search = visual.read_entity(&host, |host, _| host.search.clone());
    search.update_in(visual, |search, window, cx| search.focus(window, cx));

    for ui_size in [12.0, 14.0, 18.0, 22.0] {
        visual.update(|window, _| {
            window.set_rem_size(px(ui_size));
            window.refresh();
        });
        visual.run_until_parked();

        let title_bar = visual
            .debug_bounds("test-title-bar")
            .expect("标题栏应完成布局");
        let trigger = visual
            .debug_bounds("quick-access-input")
            .expect("触发条应完成布局");
        let palette = visual
            .debug_bounds("quick-access-palette")
            .expect("浮层应完成布局");
        let divider = visual
            .debug_bounds("quick-access-divider")
            .expect("快速访问中间分隔线应完成布局");
        assert_eq!(
            palette.top(),
            trigger.top(),
            "UI 字号 {ui_size}px 下，浮层顶边应与触发条完全齐平"
        );
        assert_eq!(
            divider.bottom(),
            title_bar.bottom(),
            "UI 字号 {ui_size}px 下，快速访问分隔线底边应与标题栏底线严格重合"
        );
    }

    for (query, selector) in [
        ("> workspace::Save", "quick-access-description-0"),
        ("zoom-target", "quick-access-parent-0"),
    ] {
        search.update_in(visual, |search, _, cx| {
            search.picker.update(cx, |picker, cx| {
                picker.delegate_mut().file_index.finish_scan(
                    vec![PathBuf::from("/project/src/zoom-target.rs")],
                    &[PathBuf::from("/project")],
                );
                picker.set_query(query, cx);
            });
        });
        for size in [14.0, 22.0, 10.0] {
            let expected = visual.update(|window, cx| {
                window.set_rem_size(px(size));
                window.refresh();
                TextSize::Sm.resolve(window.rem_size(), cx).1
            });
            visual.run_until_parked();
            let metadata = visual.debug_bounds(selector).expect("应显示结果的次级文字");
            assert_eq!(
                metadata.size.height, expected,
                "次级文字行高应随窗口字号变化"
            );
            if selector == "quick-access-parent-0" {
                let mode_icon = visual
                    .debug_bounds("quick-access-mode-icon")
                    .expect("应显示输入框模式图标");
                let file_icon = visual
                    .debug_bounds("quick-access-file-icon-0")
                    .expect("应显示结果项左侧图标");
                assert!(
                    (mode_icon.center().x - file_icon.center().x).abs() <= px(1.0),
                    "字号 {size}px 下，结果项左侧图标与输入框模式图标应处于同一垂直中心线"
                );
            }
        }
    }
}

#[test]
fn split_file_location_handles_line_column_and_preserves_non_location_colons() {
    assert_eq!(
        split_file_location("pane.rs:42"),
        ("pane.rs", Some((41, 0)))
    );
    assert_eq!(
        split_file_location("pane.rs:42:8"),
        ("pane.rs", Some((41, 7)))
    );
    assert_eq!(
        split_file_location("pane.rs:42:"),
        ("pane.rs", Some((41, 0)))
    );
    assert_eq!(split_file_location("pane.rs:"), ("pane.rs", None));
    assert_eq!(
        split_file_location("workspace::Save"),
        ("workspace::Save", None)
    );
    assert_eq!(split_file_location("workspace::"), ("workspace::", None));
    assert_eq!(
        split_file_location(r"C:\project\pane.rs:12"),
        (r"C:\project\pane.rs", Some((11, 0)))
    );
    assert_eq!(
        split_file_location(r"C:\project\pane.rs:12:3"),
        (r"C:\project\pane.rs", Some((11, 2)))
    );
    assert_eq!(
        split_file_location(r"C:\project\pane.rs"),
        (r"C:\project\pane.rs", None)
    );
    assert_eq!(split_file_location("pane.rs:0"), ("pane.rs:0", None));
}

struct RecordingFileItem {
    focus: FocusHandle,
    path: PathBuf,
    multi_buffer: Entity<zcv_multi_buffer::MultiBuffer>,
    navigated_line_column: Arc<std::sync::Mutex<Option<(usize, usize)>>>,
    navigated_anchor_range:
        Arc<std::sync::Mutex<Option<Range<zcv_multi_buffer::MultiBufferAnchor>>>>,
}

impl Focusable for RecordingFileItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<()> for RecordingFileItem {}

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

    fn navigate_to_line_column(
        &mut self,
        line: usize,
        column: usize,
        _: &mut Context<Self>,
    ) -> bool {
        *self.navigated_line_column.lock().unwrap() = Some((line, column));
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

impl Render for RecordingFileItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

struct RecordingFileProvider {
    navigated_line_column: Arc<std::sync::Mutex<Option<(usize, usize)>>>,
    navigated_anchor_range:
        Arc<std::sync::Mutex<Option<Range<zcv_multi_buffer::MultiBufferAnchor>>>>,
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
        let navigated_line_column = self.navigated_line_column.clone();
        let navigated_anchor_range = self.navigated_anchor_range.clone();
        let language_buffer = match project.update(cx, |project, cx| project.open_buffer(&path, cx))
        {
            Ok(buffer) => buffer,
            Err(error) => return Task::ready(Err(error.into())),
        };
        let multi_buffer =
            cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(language_buffer, cx));
        let loaded = crate::LoadedFile::new(path.clone(), move |cx| {
            let item = cx.new(|cx| RecordingFileItem {
                focus: cx.focus_handle(),
                path,
                multi_buffer,
                navigated_line_column,
                navigated_anchor_range,
            });
            Box::new(item) as Box<dyn crate::ItemHandle>
        });
        Task::ready(Ok(loaded))
    }
}

#[gpui::test]
fn file_with_line_column_opens_file_at_target_location(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    let navigated_line_column = Arc::new(std::sync::Mutex::new(None));
    let navigated_anchor_range = Arc::new(std::sync::Mutex::new(None));
    cx.update(|cx| {
        zcv_editor::init(cx, languages.clone());
        crate::register_item_provider(
            RecordingFileProvider {
                navigated_line_column: navigated_line_column.clone(),
                navigated_anchor_range: navigated_anchor_range.clone(),
            },
            cx,
        );
    });
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let root = temp.path().to_path_buf();
    let file = root.join("target.rs");
    fs::write(&file, "line1\nline2\nabcdefg\n").expect("应写入测试文件");

    let (host, visual) = cx.add_window_view(|window, cx| {
        let project = cx.new(|cx| {
            Project::new_with_watcher(
                vec![root.clone()],
                Arc::new(QuietWatcher),
                languages.clone(),
                cx,
            )
            .expect("应创建本地项目")
        });
        let workspace = cx.new(|cx| workspace_with_project(project.clone(), window, cx));
        let pane = workspace.read(cx).active_pane().clone();
        FocusHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    pane,
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let search = visual.read_entity(&host, |host, _| host.search.clone());
    visual.run_until_parked();
    search.update_in(visual, |search, window, cx| {
        search.focus(window, cx);
        search.picker.update(cx, |picker, cx| {
            picker.set_query("target.rs:3:4", cx);
        });
    });
    visual.run_until_parked();
    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();

    assert_eq!(
        *navigated_line_column.lock().unwrap(),
        Some((2, 3)),
        "输入 target.rs:3:4 确认后应打开文件并定位到第 3 行第 4 列"
    );
}

#[gpui::test]
fn symbol_prefix_lists_filters_and_navigates_active_editor_symbols(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));
    let navigated_line_column = Arc::new(std::sync::Mutex::new(None));
    let navigated_anchor_range = Arc::new(std::sync::Mutex::new(None));
    cx.update(|cx| {
        zcv_editor::init(cx, languages.clone());
        crate::register_item_provider(
            RecordingFileProvider {
                navigated_line_column: navigated_line_column.clone(),
                navigated_anchor_range: navigated_anchor_range.clone(),
            },
            cx,
        );
    });
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let root = temp.path().to_path_buf();
    let file = root.join("demo.rs");
    fs::write(
        &file,
        "struct Alpha;\n\nfn first_fn() {}\n\nfn target_helper() {}\n",
    )
    .expect("应写入 Rust 测试文件");

    let (host, visual) = cx.add_window_view(|window, cx| {
        let project = cx.new(|cx| {
            Project::new_with_watcher(
                vec![root.clone()],
                Arc::new(QuietWatcher),
                languages.clone(),
                cx,
            )
            .expect("应创建本地项目")
        });
        let workspace = cx.new(|cx| workspace_with_project(project.clone(), window, cx));
        let pane = workspace.read(cx).active_pane().clone();
        FocusHost {
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    pane,
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (search, workspace) = visual.read_entity(&host, |host, _| {
        (host.search.clone(), host._workspace.clone())
    });
    visual.run_until_parked();
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            file.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();

    search.update_in(visual, |search, window, cx| {
        search.focus_symbols(window, cx);
    });
    visual.run_until_parked();
    visual.read_entity(&search, |search, cx| {
        let picker = search.picker.read(cx);
        assert_eq!(picker.search_input().text(cx), "@");
        assert!(
            picker.delegate().results.len() >= 3,
            "空 @ 应列出当前文件的全部语法符号"
        );
    });

    search.update_in(visual, |search, _, cx| {
        search.picker.update(cx, |picker, cx| {
            picker.set_query("@target_helper", cx);
        });
    });
    visual.run_until_parked();
    let expected_range = visual.read_entity(&search, |search, cx| {
        let picker = search.picker.read(cx);
        let Some(SearchResult::Symbol { symbol, .. }) = picker.delegate().results.first() else {
            panic!("应匹配到 target_helper 符号");
        };
        assert_eq!(symbol.entry.item.name, "target_helper");
        assert_eq!(symbol.line, Some(5));
        symbol.entry.item.name_range.clone()
    });

    visual.dispatch_action(picker::Confirm);
    visual.run_until_parked();

    assert_eq!(
        navigated_anchor_range.lock().unwrap().take(),
        Some(expected_range),
        "确认符号后应定位到该符号的名称锚点范围"
    );
    visual.read_entity(&search, |search, _| {
        assert!(!search.host.is_open(), "确认符号跳转后应关闭浮层");
    });
}

#[gpui::test]
fn palette_expands_symmetrically_from_compact_trigger_and_respects_reduce_motion(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (host, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let project = workspace.read(cx).project().clone();
        let pane = workspace.read(cx).active_pane().clone();
        TitleBarQuickAccessHost {
            title_bar: TitleBar::default(),
            search: cx.new(|cx| {
                QuickAccess::new(
                    project,
                    pane,
                    workspace.downgrade(),
                    PopoverLayer::default(),
                    window,
                    cx,
                )
            }),
            _workspace: workspace,
        }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(1200.0), px(600.0)));
    visual.run_until_parked();
    let search = visual.read_entity(&host, |host, _| host.search.clone());

    let trigger = visual
        .debug_bounds("quick-access-input")
        .expect("收起态触发条应完成布局");
    let expected_trigger = visual.update(|window, _| scale::to_pixels(TRIGGER_WIDTH, window));
    let expected_expanded = visual.update(|window, _| scale::to_pixels(EXPANDED_WIDTH, window));
    assert!(
        (trigger.size.width - expected_trigger).abs() <= px(1.0),
        "宽窗口下收起态触发条应保持紧凑宽度"
    );

    search.update_in(visual, |search, window, cx| search.focus(window, cx));
    visual.run_until_parked();
    let start = visual
        .debug_bounds("quick-access-palette")
        .expect("展开首帧浮层应完成布局");
    assert!((start.size.width - trigger.size.width).abs() <= px(1.0));
    assert!((start.center().x - trigger.center().x).abs() <= px(1.0));

    visual.executor().advance_clock(EXPAND_DURATION / 2);
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    let mid = visual
        .debug_bounds("quick-access-palette")
        .expect("展开中段浮层应完成布局");
    assert!(
        mid.size.width > start.size.width && mid.size.width < expected_expanded,
        "展开中段浮层宽度应介于触发条与目标宽度之间：start={:?}, mid={:?}, target={:?}",
        start.size.width,
        mid.size.width,
        expected_expanded
    );
    assert!((mid.center().x - trigger.center().x).abs() <= px(1.0));

    visual.executor().advance_clock(EXPAND_DURATION);
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    let end = visual
        .debug_bounds("quick-access-palette")
        .expect("展开完成浮层应完成布局");
    assert!((end.size.width - expected_expanded).abs() <= px(1.0));
    assert!((end.center().x - trigger.center().x).abs() <= px(1.0));

    // 已展开时切换模式不应重播展开动画。
    search.update_in(visual, |search, window, cx| {
        search.focus_commands(window, cx);
    });
    visual.run_until_parked();
    let switched = visual
        .debug_bounds("quick-access-palette")
        .expect("切换模式后浮层应保持布局");
    assert!((switched.size.width - expected_expanded).abs() <= px(1.0));

    // 开启减弱动态效果后应首帧直接到达目标宽度。
    visual.dispatch_action(picker::Cancel);
    visual.run_until_parked();
    visual.update(|_, cx| cx.set_reduce_motion(true));
    search.update_in(visual, |search, window, cx| search.focus(window, cx));
    visual.run_until_parked();
    let reduced = visual
        .debug_bounds("quick-access-palette")
        .expect("减弱动态效果下浮层应直接完成布局");
    assert!((reduced.size.width - expected_expanded).abs() <= px(1.0));
}

#[gpui::test]
fn filesystem_refresh_keeps_previous_results_and_preserves_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let directory = tempfile::tempdir().expect("应能创建临时目录");
    let alpha = directory.path().join("alpha-match.rs");
    let beta = directory.path().join("beta-match.rs");
    fs::write(&alpha, "fn alpha() {}\n").expect("应能写入文件");
    fs::write(&beta, "fn beta() {}\n").expect("应能写入文件");

    let (search, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages.clone(), window, cx));
        let project = cx.new(|cx| {
            Project::new_with_watcher(
                vec![directory.path().to_path_buf()],
                Arc::new(QuietWatcher),
                languages,
                cx,
            )
            .expect("应能创建项目")
        });
        QuickAccess::new(
            project,
            workspace.read(cx).active_pane().clone(),
            workspace.downgrade(),
            PopoverLayer::default(),
            window,
            cx,
        )
    });

    search.update_in(visual, |search, window, cx| {
        search.focus(window, cx);
        search.picker.update(cx, |picker, cx| {
            picker.set_query("match", cx);
        });
    });
    visual.run_until_parked();

    // 选中第二项，模拟用户在浏览结果时触发文件系统失效与后台重扫。
    visual.dispatch_action(picker::SelectNext);
    let selected_before = visual.read_entity(&search, |search, cx| {
        let delegate = search.picker.read(cx).delegate();
        assert_eq!(delegate.results.len(), 2);
        assert_eq!(delegate.selected_index, 1);
        delegate.results[1].clone()
    });

    // 失效并启动重扫的瞬间，旧快照仍应保留，列表不会塌陷清空。
    search.update_in(visual, |search, _, cx| {
        search.picker.update(cx, |picker, cx| {
            let delegate = picker.delegate_mut();
            delegate.file_index.mark_stale();
            delegate.ensure_files_fresh(cx);
            assert_eq!(
                delegate.file_index.scan_state,
                ScanState::Scanning,
                "应进入后台扫描状态"
            );
            assert_eq!(
                delegate.results.len(),
                2,
                "后台重扫期间不应清空已有搜索结果"
            );
            assert!(
                !delegate.file_index.is_initial_loading(),
                "已有快照时不应回退到首次加载占位态"
            );
            // 扫描进行中再次收到失效信号，应合并为 ScanningStale 而非取消在途任务。
            delegate.file_index.mark_stale();
            assert_eq!(delegate.file_index.scan_state, ScanState::ScanningStale);
        });
    });

    // 在合并补扫落地前新增第三个匹配文件。
    let gamma = directory.path().join("gamma-match.rs");
    fs::write(&gamma, "fn gamma() {}\n").expect("应能写入新增文件");
    visual.run_until_parked();

    visual.read_entity(&search, |search, cx| {
        let delegate = search.picker.read(cx).delegate();
        assert_eq!(
            delegate.file_index.scan_state,
            ScanState::Fresh,
            "合并补扫完成后应回到 Fresh 状态"
        );
        assert_eq!(
            delegate.results.len(),
            3,
            "合并补扫应拾取扫描期间新增的文件"
        );
        assert_eq!(
            delegate.results.get(delegate.selected_index),
            Some(&selected_before),
            "后台更新结果后应按候选项身份保留用户当前选中项"
        );
    });
}

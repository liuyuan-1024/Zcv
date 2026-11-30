use std::sync::Arc;

use gpui::{
    AppContext, Context, FocusHandle, Render, TestAppContext, VisualTestContext, Window, div,
};
use zcv_actions::DeployFind;
use zcv_workspace::{Item, SearchableItem};

use super::*;
use zcv_settings::{SettingsStore, UserSettings};

struct SearchBarHost {
    bar: Entity<SearchBar>,
}

impl Render for SearchBarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bar.update(cx, |bar, cx| {
            bar.render(SearchBarSlots::default(), window, cx)
        })
    }
}

struct FocusSearchBarHost {
    bar: Entity<SearchBar>,
    editor: Entity<Editor>,
    other: FocusHandle,
}

impl Render for FocusSearchBarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(self.bar.update(cx, |bar, cx| {
                bar.render(SearchBarSlots::default(), window, cx)
            }))
            .child(self.editor.clone())
            .child(div().track_focus(&self.other))
    }
}

#[gpui::test]
fn closing_document_search_only_returns_focus_when_search_owns_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let (host, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(registry.clone(), cx));
        let bar = cx.new(|cx| {
            SearchBar::new(
                SearchBarConfig {
                    id_prefix: "test-search-focus",
                    key_context: "BufferSearchBar",
                    query_placeholder: "搜索...",
                    replace_placeholder: "替换为...",
                    presentation: SearchBarPresentation::OnDemand,
                },
                registry,
                cx,
            )
        });
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
        });
        FocusSearchBarHost {
            bar,
            editor,
            other: cx.focus_handle(),
        }
    });
    let (bar, editor, other) = cx.read_entity(&host, |host, _| {
        (host.bar.clone(), host.editor.clone(), host.other.clone())
    });
    let editor_focus = cx.read_entity(&editor, |editor, _| editor.focus_handle());

    bar.update_in(cx, |bar, window, cx| bar.deploy(None, window, cx));
    bar.update_in(cx, |bar, window, cx| bar.close(window, cx));
    cx.update(|window, _| assert!(editor_focus.is_focused(window)));

    bar.update_in(cx, |bar, window, cx| bar.deploy(None, window, cx));
    cx.update(|window, cx| window.focus(&other, cx));
    bar.update_in(cx, |bar, window, cx| bar.close(window, cx));
    cx.update(|window, _| assert!(other.is_focused(window)));
}

#[gpui::test]
fn find_from_query_input_uses_target_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let editor = cx.new({
        let registry = Arc::clone(&registry);
        move |cx| Editor::single_line(registry, cx)
    });
    editor.update(cx, |editor, cx| editor.set_text("alpha beta", cx));
    let bar = cx.new(|cx| {
        SearchBar::new(
            SearchBarConfig {
                id_prefix: "test-find-input",
                key_context: "BufferSearchBar",
                query_placeholder: "搜索...",
                replace_placeholder: "替换为...",
                presentation: SearchBarPresentation::OnDemand,
            },
            registry,
            cx,
        )
    });
    let (_, cx) = cx.add_window_view({
        let bar = bar.clone();
        move |_, _| SearchBarHost { bar }
    });
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
            bar.deploy(None, window, cx);
            bar.focus_query(window, cx);
        });
    });
    editor.update(cx, |editor, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(editor, 6..10, cx));
    });
    cx.refresh().unwrap();
    cx.dispatch_action(DeployFind);
    assert_eq!(bar.read_with(cx, |bar, cx| bar.query_text(cx)), "beta");
    editor.update(cx, |editor, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(editor, 0..5, cx));
    });
    cx.dispatch_action(zcv_actions::DeployReplace);
    assert_eq!(bar.read_with(cx, |bar, cx| bar.query_text(cx)), "alpha");
    cx.refresh().unwrap();
    cx.dispatch_action(zcv_actions::DeployReplace);
    assert!(
        bar.read_with(cx, |bar, _| bar.show_replace),
        "输入框内重复部署应保持替换行展开"
    );
}

#[gpui::test]
fn deploy_replace_from_hidden_opens_search_bar_with_replace(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let editor = cx.new({
        let registry = Arc::clone(&registry);
        move |cx| Editor::single_line(registry, cx)
    });
    editor.update(cx, |editor, cx| editor.set_text("alpha beta", cx));
    let bar = cx.new(|cx| {
        SearchBar::new(
            SearchBarConfig {
                id_prefix: "test-toggle-replace",
                key_context: "BufferSearchBar",
                query_placeholder: "搜索...",
                replace_placeholder: "替换为...",
                presentation: SearchBarPresentation::OnDemand,
            },
            registry,
            cx,
        )
    });
    let (_, cx) = cx.add_window_view({
        let bar = bar.clone();
        move |_, _| SearchBarHost { bar }
    });
    // 选中 "beta"：从编辑器直接进入替换时用它作为查询种子。
    editor.update(cx, |editor, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(editor, 6..10, cx));
    });
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
            assert!(!bar.visible(), "前置条件：搜索栏应处于关闭态");
            bar.deploy_replace(window, cx);
        });
    });
    cx.update(|window, cx| {
        let bar = bar.read(cx);
        assert!(bar.visible(), "关闭态触发替换应打开搜索栏");
        assert!(bar.show_replace, "关闭态触发替换应展开替换行");
        assert!(
            bar.replace_input.read(cx).focus_handle().is_focused(window),
            "存在选区时焦点应落在替换框"
        );
    });
    assert_eq!(bar.read_with(cx, |bar, cx| bar.query_text(cx)), "beta");
}

fn search_bar_with_text<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    query: &str,
    replacement: &str,
    options: MatchOptions,
) -> (Entity<Editor>, Entity<SearchBar>, &'a mut VisualTestContext) {
    let registry = Arc::new(LanguageRegistry::new());
    let (editor, cx) = cx.add_window_view({
        let registry = Arc::clone(&registry);
        move |_, cx| Editor::single_line(registry, cx)
    });
    editor.update(cx, |editor, cx| editor.set_text(text, cx));
    let bar = cx.new(|cx| {
        SearchBar::new(
            SearchBarConfig {
                id_prefix: "test-search",
                key_context: "BufferSearchBar",
                query_placeholder: "搜索...",
                replace_placeholder: "替换为...",
                presentation: SearchBarPresentation::OnDemand,
            },
            registry,
            cx,
        )
    });
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.restore(query, options, cx);
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
            bar.replace_input
                .update(cx, |editor, cx| editor.set_text(replacement, cx));
            bar.deploy(None, window, cx);
        });
    });
    (editor, bar, cx)
}

#[gpui::test]
fn replace_next_visits_each_remaining_match_in_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) =
        search_bar_with_text(cx, "abc abc abc", "abc", "X", MatchOptions::default());
    for (text, count) in [("X abc abc", 2), ("X X abc", 1), ("X X X", 0)] {
        cx.update(|window, cx| {
            bar.update(cx, |bar, cx| bar.replace_next(window, cx));
        });
        cx.read_entity(&editor, |editor, cx| {
            assert_eq!(editor.text(cx), text);
            assert_eq!(editor.search_count(cx), (count, (count > 0).then_some(0)));
            if count > 0 {
                assert_eq!(editor.query_suggestion(cx).as_deref(), Some("abc"));
            }
        });
    }
}

#[gpui::test]
fn replace_next_wraps_after_the_last_match(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) =
        search_bar_with_text(cx, "abc abc abc", "abc", "X", MatchOptions::default());
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.move_active(Direction::Next, window, cx);
            bar.move_active(Direction::Next, window, cx);
            bar.replace_next(window, cx);
        });
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "abc abc X");
        assert_eq!(editor.search_count(cx), (2, Some(0)));
        assert_eq!(editor.query_suggestion(cx).as_deref(), Some("abc"));
    });
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| bar.replace_next(window, cx));
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "X abc X");
    });
}

#[gpui::test]
fn replace_next_skips_matches_created_inside_the_replacement(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) =
        search_bar_with_text(cx, "abc abc abc", "abc", "abcabc", MatchOptions::default());
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| bar.replace_next(window, cx));
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "abcabc abc abc");
        assert_eq!(editor.search_count(cx), (4, Some(2)));
    });
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| bar.replace_next(window, cx));
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "abcabc abcabc abc");
        assert_eq!(editor.search_count(cx), (5, Some(4)));
    });
}

#[gpui::test]
fn replace_next_deletes_adjacent_matches_in_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) =
        search_bar_with_text(cx, "abcabcabc", "abc", "", MatchOptions::default());
    for (text, count) in [("abcabc", 2), ("abc", 1), ("", 0)] {
        cx.update(|window, cx| {
            bar.update(cx, |bar, cx| bar.replace_next(window, cx));
        });
        cx.read_entity(&editor, |editor, cx| {
            assert_eq!(editor.text(cx), text);
            assert_eq!(editor.search_count(cx), (count, (count > 0).then_some(0)));
        });
    }
}

#[gpui::test]
fn replace_next_uses_regex_capture_replacement_lengths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) = search_bar_with_text(
        cx,
        "a1 a22 a333",
        r"a(\d+)",
        "[$1]",
        MatchOptions {
            regex: true,
            ..MatchOptions::default()
        },
    );
    for (text, count) in [
        ("[1] a22 a333", 2),
        ("[1] [22] a333", 1),
        ("[1] [22] [333]", 0),
    ] {
        cx.update(|window, cx| {
            bar.update(cx, |bar, cx| bar.replace_next(window, cx));
        });
        cx.read_entity(&editor, |editor, cx| {
            assert_eq!(editor.text(cx), text);
            assert_eq!(editor.search_count(cx), (count, (count > 0).then_some(0)));
        });
    }
}

#[gpui::test]
fn replace_command_refreshes_existing_query_from_target_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, bar, cx) = search_bar_with_text(
        cx,
        "alpha beta",
        "alpha",
        "replacement",
        MatchOptions::default(),
    );
    for range in [6..10, 0..5] {
        editor.update(cx, |editor, cx| {
            assert!(<Editor as Item>::navigate_to_byte_range(
                editor,
                range.clone(),
                cx
            ));
        });
        bar.update_in(cx, |bar, window, cx| bar.focus_query(window, cx));
        cx.refresh().unwrap();
        bar.update_in(cx, |bar, window, cx| {
            bar.handle_deploy_replace(&zcv_actions::DeployReplace, window, cx);
        });
        cx.read_entity(&bar, |bar, cx| {
            assert_eq!(bar.query_text(cx), &"alpha beta"[range.clone()]);
            assert!(bar.visible());
            assert!(bar.show_replace, "重复部署不能收起替换行");
            assert_eq!(bar.replace_input.read(cx).text(cx), "replacement");
        });
        cx.update(|window, cx| {
            assert!(
                bar.read(cx)
                    .replace_input
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            );
        });
    }
}

#[gpui::test]
fn replace_deployment_preserves_query_without_selection_and_escapes_selected_text(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let options = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };
    let (editor, bar, cx) = search_bar_with_text(cx, "a.b beta", "beta", "X", options);
    editor.update(cx, |editor, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(editor, 0..0, cx));
    });
    bar.update_in(cx, |bar, window, cx| {
        bar.deploy_replace(window, cx);
        assert_eq!(bar.query_text(cx), "beta", "无选区时保留查询");
        assert!(bar.query_input.read(cx).focus_handle().is_focused(window));
    });
    editor.update(cx, |editor, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(editor, 0..3, cx));
    });
    bar.update_in(cx, |bar, window, cx| {
        bar.toggle_replace(window, cx);
        assert!(!bar.show_replace);
        assert_eq!(bar.query_text(cx), "beta", "按钮不以目标选区覆盖查询");
        bar.deploy_replace(window, cx);
        assert!(bar.show_replace);
        assert_eq!(bar.query_text(cx), r"a\.b", "选区作为字面文本查询");
        assert_eq!(bar.options(), options);
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx).0, 1, "部署后应更新目标匹配结果");
    });
}

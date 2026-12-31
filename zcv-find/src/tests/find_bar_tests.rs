use std::sync::Arc;

use gpui::{
    App, AppContext, Context, FocusHandle, Render, TestAppContext, VisualTestContext, Window, div,
};

use zcv_actions::{DeployDocumentFind, DeployDocumentReplace};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{Item, SearchableItem};

use super::*;
use zcv_i18n::key;

struct FindBarHost {
    bar: Entity<FindBar>,
}

impl Render for FindBarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bar.update(cx, |bar, cx| bar.render(window, cx))
    }
}

struct FocusFindBarHost {
    bar: Entity<FindBar>,
    editor: Entity<Editor>,
    other: FocusHandle,
}

type SequentialReplaceCase = (
    &'static str,
    &'static str,
    &'static str,
    MatchOptions,
    &'static [(&'static str, usize, bool)],
);

impl Render for FocusFindBarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(self.bar.update(cx, |bar, cx| bar.render(window, cx)))
            .child(self.editor.clone())
            .child(div().track_focus(&self.other))
    }
}

fn new_find_bar(
    id_prefix: &'static str,
    registry: Arc<LanguageRegistry>,
    cx: &mut App,
) -> Entity<FindBar> {
    cx.new(|cx| {
        FindBar::new(
            FindBarConfig {
                id_prefix,
                key_context: "DocumentFindBar",
                query_placeholder: key::find::QUERY_DOCUMENT,
                replace_placeholder: key::find::REPLACE_PLACEHOLDER,
                presentation: FindBarPresentation::OnDemand,
            },
            registry,
            cx,
        )
    })
}

fn setup_editor_and_bar<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<Editor>, Entity<FindBar>, &'a mut VisualTestContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let editor = cx.new({
        let registry = Arc::clone(&registry);
        move |cx| Editor::single_line(registry, cx)
    });
    editor.update(cx, |editor, cx| editor.set_text(text, cx));
    let bar = cx.update(|cx| new_find_bar("test-search", registry, cx));
    let (_, visual) = cx.add_window_view({
        let bar = bar.clone();
        move |_, _| FindBarHost { bar }
    });
    visual.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
        });
    });
    (editor, bar, visual)
}

fn configure_replace_session(
    editor: &Entity<Editor>,
    bar: &Entity<FindBar>,
    cx: &mut VisualTestContext,
    text: &str,
    query: &str,
    replacement: &str,
    options: MatchOptions,
) {
    editor.update(cx, |editor, cx| editor.set_text(text, cx));
    cx.update(|window, cx| {
        bar.update(cx, |bar, cx| {
            bar.close(window, cx);
            bar.restore(query, options, cx);
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
            bar.replace_input
                .update(cx, |e, cx| e.set_text(replacement, cx));
            bar.deploy(None, window, cx);
        });
    });
}

#[gpui::test]
fn closing_document_find_only_returns_focus_when_search_owns_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let registry = Arc::new(LanguageRegistry::new());
    let (host, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(registry.clone(), cx));
        let bar = new_find_bar("test-search-focus", registry, cx);
        bar.update(cx, |bar, cx| {
            bar.set_target(Some(Box::new(editor.downgrade())), window, cx);
        });
        FocusFindBarHost {
            bar,
            editor,
            other: cx.focus_handle(),
        }
    });
    let (bar, editor, other) = cx.read_entity(&host, |h, _| {
        (h.bar.clone(), h.editor.clone(), h.other.clone())
    });
    let editor_focus = cx.read_entity(&editor, |e, _| e.focus_handle());

    bar.update_in(cx, |bar, window, cx| bar.deploy(None, window, cx));
    bar.update_in(cx, |bar, window, cx| bar.close(window, cx));
    cx.update(|window, _| assert!(editor_focus.is_focused(window)));

    bar.update_in(cx, |bar, window, cx| bar.deploy(None, window, cx));
    cx.update(|window, cx| window.focus(&other, cx));
    bar.update_in(cx, |bar, window, cx| bar.close(window, cx));
    cx.update(|window, _| assert!(other.is_focused(window)));
}

#[gpui::test]
fn find_and_replace_deploy_refresh_query_from_target_selection(cx: &mut TestAppContext) {
    let (editor, bar, cx) = setup_editor_and_bar(cx, "alpha beta");

    // 关闭态触发替换：用目标选区作为查询种子并聚焦替换框。
    editor.update(cx, |e, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(e, 6..10, cx))
    });
    bar.update_in(cx, |bar, window, cx| {
        assert!(!bar.visible(), "前置条件：查找栏应处于关闭态");
        bar.deploy_replace(window, cx);
    });
    cx.update(|window, cx| {
        let b = bar.read(cx);
        assert!(b.visible() && b.show_replace);
        assert!(b.replace_input.read(cx).focus_handle().is_focused(window));
        assert_eq!(b.query_text(cx), "beta");
    });

    // 在查询输入框内重复触发查找与替换，应刷新选区种子且保持替换行展开。
    bar.update_in(cx, |bar, window, cx| bar.focus_query(window, cx));
    editor.update(cx, |e, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(e, 6..10, cx))
    });
    cx.refresh().unwrap();
    cx.dispatch_action(DeployDocumentFind);
    assert_eq!(bar.read_with(cx, |b, cx| b.query_text(cx)), "beta");

    bar.update(cx, |bar, cx| {
        bar.replace_input
            .update(cx, |e, cx| e.set_text("replacement", cx));
    });
    for range in [0..5, 6..10] {
        editor.update(cx, |e, cx| {
            assert!(<Editor as Item>::navigate_to_byte_range(
                e,
                range.clone(),
                cx
            ));
        });
        bar.update_in(cx, |bar, window, cx| bar.focus_query(window, cx));
        cx.refresh().unwrap();
        cx.dispatch_action(DeployDocumentReplace);
        cx.update(|window, cx| {
            let b = bar.read(cx);
            assert_eq!(b.query_text(cx), &"alpha beta"[range.clone()]);
            assert!(b.visible() && b.show_replace, "重复部署不能收起替换行");
            assert_eq!(b.replace_input.read(cx).text(cx), "replacement");
            assert!(b.replace_input.read(cx).focus_handle().is_focused(window));
        });
    }
}

#[gpui::test]
fn replace_next_handles_order_wrapping_self_match_deletion_and_regex(cx: &mut TestAppContext) {
    let (editor, bar, cx) = setup_editor_and_bar(cx, "");
    let regex_opts = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };

    // 顺序替换、相邻删除、正则捕获替换长度。
    let sequential_cases: &[SequentialReplaceCase] = &[
        (
            "abc abc abc",
            "abc",
            "X",
            MatchOptions::default(),
            &[
                ("X abc abc", 2, true),
                ("X X abc", 1, true),
                ("X X X", 0, false),
            ],
        ),
        (
            "abcabcabc",
            "abc",
            "",
            MatchOptions::default(),
            &[("abcabc", 2, false), ("abc", 1, false), ("", 0, false)],
        ),
        (
            "a1 a22 a333",
            r"a(\d+)",
            "[$1]",
            regex_opts,
            &[
                ("[1] a22 a333", 2, false),
                ("[1] [22] a333", 1, false),
                ("[1] [22] [333]", 0, false),
            ],
        ),
    ];
    for &(text, query, replacement, options, steps) in sequential_cases {
        configure_replace_session(&editor, &bar, cx, text, query, replacement, options);
        for &(expected_text, count, check_suggestion) in steps {
            bar.update_in(cx, |bar, window, cx| bar.replace_next(window, cx));
            cx.read_entity(&editor, |editor, cx| {
                assert_eq!(editor.text(cx), expected_text);
                assert_eq!(editor.search_count(cx), (count, (count > 0).then_some(0)));
                if check_suggestion && count > 0 {
                    assert_eq!(editor.query_suggestion(cx).as_deref(), Some(query));
                }
            });
        }
    }

    // 末项替换后回绕到首项。
    configure_replace_session(
        &editor,
        &bar,
        cx,
        "abc abc abc",
        "abc",
        "X",
        MatchOptions::default(),
    );
    bar.update_in(cx, |bar, window, cx| {
        bar.move_active(Direction::Next, window, cx);
        bar.move_active(Direction::Next, window, cx);
        bar.replace_next(window, cx);
    });
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "abc abc X");
        assert_eq!(e.search_count(cx), (2, Some(0)));
        assert_eq!(e.query_suggestion(cx).as_deref(), Some("abc"));
    });
    bar.update_in(cx, |bar, window, cx| bar.replace_next(window, cx));
    assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)), "X abc X");

    // 跳过替换文本自身新产生的匹配。
    configure_replace_session(
        &editor,
        &bar,
        cx,
        "abc abc abc",
        "abc",
        "abcabc",
        MatchOptions::default(),
    );
    for (expected_text, expected_count) in [
        ("abcabc abc abc", (4, Some(2))),
        ("abcabc abcabc abc", (5, Some(4))),
    ] {
        bar.update_in(cx, |bar, window, cx| bar.replace_next(window, cx));
        cx.read_entity(&editor, |e, cx| {
            assert_eq!(e.text(cx), expected_text);
            assert_eq!(e.search_count(cx), expected_count);
        });
    }
}

#[gpui::test]
fn replace_deployment_preserves_query_without_selection_and_escapes_selected_text(
    cx: &mut TestAppContext,
) {
    let options = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };
    let (editor, bar, cx) = setup_editor_and_bar(cx, "a.b beta");
    configure_replace_session(&editor, &bar, cx, "a.b beta", "beta", "X", options);

    editor.update(cx, |e, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(e, 0..0, cx))
    });
    bar.update_in(cx, |bar, window, cx| {
        bar.deploy_replace(window, cx);
        assert_eq!(bar.query_text(cx), "beta", "无选区时保留查询");
        assert!(bar.query_input.read(cx).focus_handle().is_focused(window));
    });

    editor.update(cx, |e, cx| {
        assert!(<Editor as Item>::navigate_to_byte_range(e, 0..3, cx))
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
    assert_eq!(
        editor.read_with(cx, |e, cx| e.search_count(cx).0),
        1,
        "部署后应更新目标匹配结果"
    );
}

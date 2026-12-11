use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext, Entity, Focusable, TestAppContext};

use zcv_editor::Editor;
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{Item, ItemHandle, SearchableItem, ToolbarItemLocation, ToolbarItemView};

use super::support::*;
use crate::document_search::DocumentSearchButton;

fn document_search_button(cx: &mut TestAppContext) -> Entity<DocumentSearchButton> {
    cx.new(|cx| DocumentSearchButton::new(Arc::new(LanguageRegistry::new()), cx))
}

#[gpui::test]
fn buffer_search_does_not_require_an_active_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        editor.update(cx, |editor, cx| editor.set_text("needle", cx));
        let search_row = bar.update(cx, |bar, cx| bar.search_row(cx));
        let active = Some(&editor as &dyn ItemHandle);
        let location = bar.update(cx, |bar, cx| bar.set_active_pane_item(active, window, cx));
        assert_eq!(location, ToolbarItemLocation::PrimaryRight);
        assert_eq!(
            search_row.update(cx, |row, cx| row.set_active_pane_item(active, window, cx)),
            ToolbarItemLocation::Hidden
        );
        bar.update(cx, |bar, cx| bar.deploy(Some("needle".into()), window, cx));
        assert_eq!(
            search_row.update(cx, |row, cx| row.set_active_pane_item(active, window, cx)),
            ToolbarItemLocation::Secondary
        );
        assert_eq!(editor.read(cx).active_path(cx), None);
        assert_eq!(editor.read(cx).search_count(cx), (1, Some(0)));
        bar.update(cx, |bar, cx| bar.set_active_pane_item(None, window, cx));
        assert_eq!(
            search_row.update(cx, |row, cx| row.set_active_pane_item(None, window, cx)),
            ToolbarItemLocation::Hidden
        );
        TestView
    });
}

#[gpui::test]
fn buffer_search_does_not_use_a_path_as_search_capability(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let item = cx.new(|cx| TestItem {
            focus: cx.focus_handle(),
            path: Some(PathBuf::from("notes.txt")),
            exposes_search: false,
            last_query: None,
        });
        let location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&item as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, ToolbarItemLocation::Hidden);
        let item_focus = item.read(cx).focus_handle(cx);
        window.focus(&item_focus, cx);
        bar.update(cx, |bar, cx| bar.deploy(Some("needle".into()), window, cx));
        assert!(item_focus.is_focused(window));
        assert_eq!(item.read(cx).last_query, None);
        TestView
    });
}

/// 编辑器显示文档工具栏；无文件路径的其他 Item 由各自的工具项提供工具栏。
#[gpui::test]
fn search_button_is_visible_for_editor_and_hidden_for_other_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        let editor_location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx)
        });
        assert_eq!(editor_location, ToolbarItemLocation::PrimaryRight);

        let other = cx.new(|cx| TestItem {
            focus: cx.focus_handle(),
            path: None,
            exposes_search: true,
            last_query: None,
        });
        let other_location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&other as &dyn ItemHandle), window, cx)
        });
        assert_eq!(other_location, ToolbarItemLocation::Hidden);
        TestView
    });
}

/// 组合 Item 仅暴露内层编辑器时，编辑器搜索工具区必须隐藏（差异/提交图等由各自工具项承担搜索）。
#[gpui::test]
fn search_button_is_hidden_for_composite_items_that_expose_an_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let inner_editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        let composite = cx.new(|cx| CompositeItem {
            focus: cx.focus_handle(),
            inner_editor,
        });
        let location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&composite as &dyn ItemHandle), window, cx)
        });
        assert_eq!(
            location,
            ToolbarItemLocation::Hidden,
            "组合 Item 暴露内层编辑器时不应再显示编辑器搜索工具区"
        );
        TestView
    });
}

#[gpui::test]
fn hidden_document_search_does_not_search_a_composite_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let registry = Arc::new(LanguageRegistry::new());
        let document = cx.new({
            let registry = Arc::clone(&registry);
            move |cx| Editor::single_line(registry, cx)
        });
        document.update(cx, |editor, cx| editor.set_text("alpha", cx));
        bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&document as &dyn ItemHandle), window, cx);
            bar.deploy(Some("alpha".into()), window, cx);
        });

        let inner_editor = cx.new(move |cx| Editor::single_line(registry, cx));
        inner_editor.update(cx, |editor, cx| editor.set_text("alpha", cx));
        let composite = cx.new(|cx| CompositeItem {
            focus: cx.focus_handle(),
            inner_editor: inner_editor.clone(),
        });
        let location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&composite as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, ToolbarItemLocation::Hidden);
        assert_eq!(inner_editor.read(cx).search_count(cx), (0, None));
        let focus = inner_editor.read(cx).focus_handle();
        window.focus(&focus, cx);
        bar.update(cx, |bar, cx| bar.deploy(Some("alpha".into()), window, cx));
        assert!(focus.is_focused(window));
        TestView
    });
}

/// 项目搜索结果仍走 Editor 管线，但当前 Item 的搜索目标是项目搜索本身。
#[gpui::test]
fn project_search_view_acts_as_editor_and_owns_its_toolbar(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let root = AbsolutePathBuf::canonicalize(Path::new(".")).expect("测试项目目录应可规范化");
    let project = cx.new(|cx| Project::new(vec![root], Arc::new(LanguageRegistry::new()), cx));
    let view = cx.new(|cx| crate::project_search::ProjectSearchView::new(project, cx));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let handle: &dyn ItemHandle = &view;
        assert!(
            handle.act_as::<Editor>(cx).is_some(),
            "搜索结果同样是编辑器，应通过 act_as_type 暴露结果编辑器"
        );
        assert_eq!(
            handle
                .as_searchable(cx)
                .expect("项目搜索应可搜索")
                .item_id(),
            view.entity_id(),
        );
        let location = bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(handle), window, cx)
        });
        assert_eq!(
            location,
            ToolbarItemLocation::Hidden,
            "项目搜索视图自身不是编辑器实体，通用文档工具栏应隐藏"
        );
        let focus = handle
            .act_as::<Editor>(cx)
            .expect("项目搜索应暴露结果编辑器")
            .read(cx)
            .focus_handle();
        window.focus(&focus, cx);
        bar.update(cx, |bar, cx| bar.deploy(Some("needle".into()), window, cx));
        assert!(focus.is_focused(window), "隐藏的文档搜索栏不得抢走焦点");
        TestView
    });
}

/// 搜索条在新活动 Item 上部署搜索；查询被派发给当前 Item。
#[gpui::test]
fn document_toolbar_deploys_search_on_the_active_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_search_button(cx);
    cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        editor.update(cx, |editor, cx| editor.set_text("needle", cx));
        bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx);
            bar.deploy(Some("needle".into()), window, cx);
        });
        assert_eq!(editor.read(cx).search_count(cx), (1, Some(0)));
        TestView
    });
}

#[gpui::test]
fn editor_cancel_collapses_selection_first_then_dismisses_document_search(cx: &mut TestAppContext) {
    use gpui::{Context, Entity, Render, Window, div, prelude::*};
    use zcv_actions::{Cancel, SelectAll};
    use zcv_workspace::SearchableItem;

    struct Host {
        editor: Entity<Editor>,
        bar: Entity<DocumentSearchButton>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let bar = self.bar.clone();
            div()
                .size_full()
                .on_action(move |_: &Cancel, window, cx| {
                    bar.update(cx, |bar, cx| bar.dismiss_if_visible(window, cx));
                })
                .child(self.editor.clone())
        }
    }

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let bar = document_search_button(cx);
    let (host, visual) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(languages, cx));
        editor.update(cx, |editor, cx| editor.set_text("needle text", cx));
        bar.update(cx, |bar, cx| {
            bar.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx);
            bar.deploy(Some("needle".into()), window, cx);
        });
        Host {
            editor,
            bar: bar.clone(),
        }
    });
    let editor = visual.read_entity(&host, |host, _| host.editor.clone());
    editor.update_in(visual, |editor, window, cx| {
        window.focus(&editor.focus_handle(), cx);
    });
    visual.run_until_parked();

    visual.dispatch_action(SelectAll);
    visual.run_until_parked();
    assert_eq!(
        editor.read_with(visual, |e, cx| e.query_suggestion(cx)),
        Some("needle text".to_string())
    );
    assert_eq!(
        editor.read_with(visual, |e, cx| e.search_count(cx)),
        (1, Some(0))
    );

    // 第 1 次 Cancel：先收敛选区，搜索栏和高亮保持不变。
    visual.dispatch_action(Cancel);
    visual.run_until_parked();
    assert_eq!(
        editor.read_with(visual, |e, cx| e.query_suggestion(cx)),
        None
    );
    assert_eq!(
        editor.read_with(visual, |e, cx| e.search_count(cx)),
        (1, Some(0))
    );

    // 第 2 次 Cancel：无选区后冒泡到宿主，关闭文档搜索栏并清除高亮。
    visual.dispatch_action(Cancel);
    visual.run_until_parked();
    assert_eq!(
        editor.read_with(visual, |e, cx| e.search_count(cx)),
        (0, None)
    );
}

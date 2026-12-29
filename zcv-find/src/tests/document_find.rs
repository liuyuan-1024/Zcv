use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AppContext, Context, Entity, Focusable, Render, TestAppContext, Window, div, prelude::*,
};

use zcv_actions::{Cancel, SelectAll};
use zcv_editor::Editor;
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{
    Item, ItemHandle, PaneToolbarItemLocation, PaneToolbarItemView, SearchableItem,
};

use super::support::*;
use crate::document_find::DocumentFindButton;

fn document_find_button(cx: &mut TestAppContext) -> Entity<DocumentFindButton> {
    cx.new(|cx| DocumentFindButton::new(Arc::new(LanguageRegistry::new()), cx))
}

#[gpui::test]
fn document_find_visibility_and_deployment_depend_on_item_capability(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let bar = document_find_button(cx);
    cx.add_window_view(|window, cx| {
        // 无路径 Editor：按钮可见，部署后展开次级查找行并搜索当前编辑器。
        let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
        editor.update(cx, |e, cx| e.set_text("needle", cx));
        let find_row = bar.update(cx, |bar, cx| bar.find_row(cx));
        let active = Some(&editor as &dyn ItemHandle);
        assert_eq!(
            bar.update(cx, |b, cx| b.set_active_pane_item(active, window, cx)),
            PaneToolbarItemLocation::PrimaryRight
        );
        assert_eq!(
            find_row.update(cx, |r, cx| r.set_active_pane_item(active, window, cx)),
            PaneToolbarItemLocation::Hidden
        );
        bar.update(cx, |b, cx| b.deploy(Some("needle".into()), window, cx));
        assert_eq!(
            find_row.update(cx, |r, cx| r.set_active_pane_item(active, window, cx)),
            PaneToolbarItemLocation::Secondary
        );
        assert_eq!(editor.read(cx).active_path(cx), None);
        assert_eq!(editor.read(cx).search_count(cx), (1, Some(0)));
        bar.update(cx, |b, cx| b.set_active_pane_item(None, window, cx));
        assert_eq!(
            find_row.update(cx, |r, cx| r.set_active_pane_item(None, window, cx)),
            PaneToolbarItemLocation::Hidden
        );

        // 带路径但不暴露搜索能力的 Item：不因路径开启搜索，部署不抢焦点也不触发查询。
        let non_searchable = cx.new(|cx| TestItem {
            focus: cx.focus_handle(),
            path: Some(PathBuf::from("notes.txt")),
            exposes_search: false,
            last_query: None,
        });
        assert_eq!(
            bar.update(cx, |b, cx| b.set_active_pane_item(
                Some(&non_searchable as &dyn ItemHandle),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );
        let focus = non_searchable.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        bar.update(cx, |b, cx| b.deploy(Some("needle".into()), window, cx));
        assert!(focus.is_focused(window));
        assert_eq!(non_searchable.read(cx).last_query, None);

        // 非编辑器但可搜索的独立 Item：由各自工具项提供工具栏，通用文档按钮保持隐藏。
        let other = cx.new(|cx| TestItem {
            focus: cx.focus_handle(),
            path: None,
            exposes_search: true,
            last_query: None,
        });
        assert_eq!(
            bar.update(cx, |b, cx| b.set_active_pane_item(
                Some(&other as &dyn ItemHandle),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );
        TestView
    });
}

/// 组合 Item 与项目内查找视图虽暴露内层编辑器，但由各自工具项承担搜索，通用文档查找栏须隐藏且不抢焦点。
#[gpui::test]
fn hidden_document_find_does_not_search_composite_or_project_find_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let root = AbsolutePathBuf::canonicalize(Path::new(".")).expect("测试项目目录应可规范化");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.into_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let project_find = cx.new(|cx| crate::project_find::ProjectFindView::new(project, cx));
    let bar = document_find_button(cx);

    cx.add_window_view(|window, cx| {
        let registry = Arc::new(LanguageRegistry::new());
        let document = cx.new({
            let registry = Arc::clone(&registry);
            move |cx| Editor::single_line(registry, cx)
        });
        document.update(cx, |e, cx| e.set_text("alpha", cx));
        bar.update(cx, |b, cx| {
            b.set_active_pane_item(Some(&document as &dyn ItemHandle), window, cx);
            b.deploy(Some("alpha".into()), window, cx);
        });

        // 切换到暴露内层编辑器的组合 Item：按钮隐藏、不搜索内层编辑器、部署不抢焦点。
        let inner_editor = cx.new(move |cx| Editor::single_line(registry, cx));
        inner_editor.update(cx, |e, cx| e.set_text("alpha", cx));
        let composite = cx.new(|cx| CompositeItem {
            focus: cx.focus_handle(),
            inner_editor: inner_editor.clone(),
        });
        assert_eq!(
            bar.update(cx, |b, cx| b.set_active_pane_item(
                Some(&composite as &dyn ItemHandle),
                window,
                cx
            )),
            PaneToolbarItemLocation::Hidden
        );
        assert_eq!(inner_editor.read(cx).search_count(cx), (0, None));
        let focus = inner_editor.read(cx).focus_handle();
        window.focus(&focus, cx);
        bar.update(cx, |b, cx| b.deploy(Some("alpha".into()), window, cx));
        assert!(focus.is_focused(window));

        // ProjectFindView 通过 act_as_type 暴露结果编辑器，但搜索目标为自身，通用文档栏保持隐藏。
        let handle: &dyn ItemHandle = &project_find;
        assert!(handle.act_as::<Editor>(cx).is_some());
        assert_eq!(
            handle.as_searchable(cx).unwrap().item_id(),
            project_find.entity_id()
        );
        assert_eq!(
            bar.update(cx, |b, cx| b.set_active_pane_item(Some(handle), window, cx)),
            PaneToolbarItemLocation::Hidden
        );
        let focus = handle.act_as::<Editor>(cx).unwrap().read(cx).focus_handle();
        window.focus(&focus, cx);
        bar.update(cx, |b, cx| b.deploy(Some("needle".into()), window, cx));
        assert!(focus.is_focused(window), "隐藏的文档内查找栏不得抢走焦点");
        TestView
    });
}

#[gpui::test]
fn editor_cancel_collapses_selection_first_then_dismisses_document_find(cx: &mut TestAppContext) {
    struct Host {
        editor: Entity<Editor>,
        bar: Entity<DocumentFindButton>,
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
    let bar = document_find_button(cx);
    let (host, visual) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| Editor::single_line(languages, cx));
        editor.update(cx, |e, cx| e.set_text("needle text", cx));
        bar.update(cx, |b, cx| {
            b.set_active_pane_item(Some(&editor as &dyn ItemHandle), window, cx);
            b.deploy(Some("needle".into()), window, cx);
        });
        Host {
            editor,
            bar: bar.clone(),
        }
    });
    let editor = visual.read_entity(&host, |h, _| h.editor.clone());
    editor.update_in(visual, |e, window, cx| window.focus(&e.focus_handle(), cx));
    visual.run_until_parked();

    visual.dispatch_action(SelectAll);
    visual.run_until_parked();
    assert_eq!(
        editor
            .read_with(visual, |e, cx| e.query_suggestion(cx))
            .as_deref(),
        Some("needle text")
    );
    assert_eq!(
        editor.read_with(visual, |e, cx| e.search_count(cx)),
        (1, Some(0))
    );

    // 第 1 次 Cancel 收敛选区，第 2 次 Cancel 关闭文档内查找栏并清除高亮。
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

    visual.dispatch_action(Cancel);
    visual.run_until_parked();
    assert_eq!(
        editor.read_with(visual, |e, cx| e.search_count(cx)),
        (0, None)
    );
}

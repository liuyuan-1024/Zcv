use std::cell::Cell;

use gpui::TestAppContext;

use super::*;

fn branch(name: &str, is_head: bool) -> Branch {
    Branch {
        name: name.into(),
        is_head,
    }
}

fn filter_query(delegate: &mut BranchPickerDelegate, query: &str) {
    delegate.query = query.into();
    delegate.do_filter();
}

/// 构造三分支数据源，第 2 个是当前分支。
fn test_delegate() -> BranchPickerDelegate {
    BranchPickerDelegate::new(
        vec![
            branch("master", false),
            branch("feature", true),
            branch("hotfix", false),
        ],
        Rc::new(|_, _, _| {}),
    )
}

#[test]
fn display_name_and_filtering_behave_as_expected() {
    assert_eq!(
        branch_display_name(Some("feature"), None).as_deref(),
        Some("feature")
    );
    assert_eq!(
        branch_display_name(None, Some("0123456789abcdef")).as_deref(),
        Some("01234567")
    );
    assert_eq!(branch_display_name(None, None), None);

    // 空查询选中当前分支，不显示创建行。
    let mut d = test_delegate();
    assert_eq!(
        (d.selected_index, d.match_count(), d.create_row_visible()),
        (1, 3, false)
    );

    // 模糊匹配保留创建行；精确匹配隐藏创建行；无匹配仅显示创建行并选中。
    filter_query(&mut d, "ftr");
    assert_eq!(
        (&d.filtered, d.match_count(), d.create_row_visible()),
        (&vec![1], 2, true)
    );

    filter_query(&mut d, "feature");
    assert_eq!((&d.filtered, d.create_row_visible()), (&vec![1], false));

    filter_query(&mut d, "zzz");
    assert_eq!(
        (d.selected_index, d.match_count(), d.create_row_visible()),
        (0, 1, true)
    );
}

#[test]
fn reload_replaces_branches_and_keeps_query() {
    let mut d = test_delegate();
    filter_query(&mut d, "feat");
    d.reload(vec![branch("feat-x", true), branch("other", false)]);
    assert_eq!((&d.filtered, d.selected_index), (&vec![0], 0));

    d.reload(vec![branch("master", true)]);
    assert!(d.filtered.is_empty());
    assert!(d.create_row_visible());
    assert_eq!(d.selected_index, 0);
}

#[gpui::test]
fn confirm_invokes_create_or_checkout_callback(cx: &mut TestAppContext) {
    cx.set_global(zcv_settings::SettingsStore::new(
        zcv_settings::UserSettings::default(),
    ));
    cx.update(|cx| {
        zcv_editor::init(
            cx,
            std::sync::Arc::new(zcv_language::LanguageRegistry::new()),
        )
    });

    for (branches, query, select_create_row, expected_create, expected_name) in [
        (vec![], Some("new-feat"), false, true, "new-feat"),
        (
            vec![branch("feature", true)],
            Some("ftr"),
            true,
            true,
            "ftr",
        ),
        (
            vec![branch("feature", false)],
            None,
            false,
            false,
            "feature",
        ),
    ] {
        let triggered = Rc::new(Cell::new(None::<GitBranchAction>));
        let cb = triggered.clone();
        let mut delegate =
            BranchPickerDelegate::new(branches, Rc::new(move |a, _, _| cb.set(Some(a))));
        if let Some(q) = query {
            filter_query(&mut delegate, q);
        }
        if select_create_row {
            delegate.selected_index = delegate.filtered.len();
        }
        let (picker, visual) =
            cx.add_window_view(|window, cx| Picker::new(delegate, PICKER_WIDTH, window, cx));
        let input = picker.read_with(visual, |p, _| p.search_input().clone());
        visual.update(|w, cx| w.focus(&input.focus_handle(cx), cx));
        visual.dispatch_action(zcv_actions::picker::Confirm);

        match (expected_create, triggered.take()) {
            (true, Some(GitBranchAction::Create(name))) => assert_eq!(name, expected_name),
            (false, Some(GitBranchAction::Checkout(name))) => assert_eq!(name, expected_name),
            _ => panic!("意外的分支回调"),
        }
    }
}

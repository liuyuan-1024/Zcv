use gpui::{AppContext, TestAppContext};

use super::*;

#[gpui::test]
fn dropped_host_releases_shared_focus_session(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        let layer = PopoverLayer::default();
        let owner = cx.new(|_| ()).entity_id();
        let first_origin = cx.focus_handle();
        let first = PopoverHost::new(cx.focus_handle(), owner, layer.clone());
        let first_focus = first.focus_handle();
        window.focus(&first_origin, cx);
        first.open(first_focus.clone(), first_focus, window, cx);
        drop(first);

        let second_origin = cx.focus_handle();
        let second = PopoverHost::new(cx.focus_handle(), owner, layer);
        let second_focus = second.focus_handle();
        window.focus(&second_origin, cx);
        second.open(second_focus.clone(), second_focus, window, cx);
        second.dismiss(window, cx);

        assert!(second_origin.is_focused(window));
    });
}

use gpui::TestAppContext;
use zcv_theme::apply_theme;

use super::*;

#[test]
fn disabled_state_uses_not_allowed_cursor() {
    assert_eq!(
        cursor_for_state(true, true),
        Some(CursorStyle::OperationNotAllowed)
    );
    assert_eq!(
        cursor_for_state(true, false),
        Some(CursorStyle::OperationNotAllowed)
    );
}

#[test]
fn enabled_state_preserves_existing_interaction() {
    assert_eq!(
        cursor_for_state(false, true),
        Some(CursorStyle::PointingHand)
    );
    assert_eq!(cursor_for_state(false, false), None);
}

#[gpui::test]
fn solid_button_blends_hover_and_active_over_element_background(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_theme("light", cx);
        let light = *color::current(cx);
        let (ghost_hover, ghost_active) = interactive_backgrounds(ButtonStyle::Ghost, &light);
        assert_eq!(ghost_hover, light.element_hover);
        assert_eq!(ghost_active, light.element_active);

        let (solid_hover, solid_active) = interactive_backgrounds(ButtonStyle::Solid, &light);
        assert!(
            solid_hover.r < light.element_background.r,
            "浅色主题下 Solid 悬停应比常态更暗：{solid_hover:?} vs {:?}",
            light.element_background
        );
        assert!(
            solid_active.r < solid_hover.r,
            "浅色主题下 Solid 按下应比悬停更暗：{solid_active:?} vs {solid_hover:?}"
        );

        apply_theme("dark", cx);
        let dark = *color::current(cx);
        let (solid_hover, solid_active) = interactive_backgrounds(ButtonStyle::Solid, &dark);
        assert!(
            solid_hover.r > dark.element_background.r,
            "深色主题下 Solid 悬停应比常态更亮：{solid_hover:?} vs {:?}",
            dark.element_background
        );
        assert!(
            solid_active.r > solid_hover.r,
            "深色主题下 Solid 按下应比悬停更亮：{solid_active:?} vs {solid_hover:?}"
        );
    });
}

#[gpui::test]
fn solid_button_preserves_background_alpha_at_both_overlay_extremes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_theme("light", cx);
        let mut colors = *color::current(cx);
        colors.element_background = gpui::rgba(0x12345680);
        colors.element_hover = gpui::rgba(0xabcdef00);
        colors.element_active = gpui::rgba(0xabcdefff);
        let (hover, active) = interactive_backgrounds(ButtonStyle::Solid, &colors);
        assert_eq!(hover, colors.element_background);
        assert_eq!(active, gpui::rgba(0xabcdef80));
    });
}

#[gpui::test]
fn right_click_requires_press_and_release_on_the_same_control(cx: &mut TestAppContext) {
    use gpui::{Context, Modifiers, Render, point};
    use std::cell::Cell;

    struct Host(Rc<Cell<usize>>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.0.clone();
            div().size_full().child(
                div().w(px(80.)).child(
                    Clickable::new("target")
                        .child("菜单")
                        .on_right_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                ),
            )
        }
    }
    let clicks = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|_, _| Host(clicks.clone()));
    let inside = point(px(10.), px(10.));
    let outside = point(px(120.), px(120.));
    for (down, up) in [(outside, inside), (inside, outside), (inside, inside)] {
        cx.simulate_mouse_down(down, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(up, MouseButton::Right, Modifiers::default());
    }
    assert_eq!(clicks.get(), 1);
}

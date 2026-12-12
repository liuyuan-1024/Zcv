use gpui::{TestAppContext, WindowAppearance};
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
fn solid_button_blends_hover_and_active_over_panel_background(cx: &mut TestAppContext) {
    cx.update(|cx| {
        apply_theme(Some("light"), cx, WindowAppearance::Light);
        let light = *color::current(cx);
        let (ghost_hover, ghost_active) = interactive_backgrounds(ButtonStyle::Ghost, &light);
        assert_eq!(ghost_hover, light.element_hover);
        assert_eq!(ghost_active, light.element_active);

        let (solid_hover, solid_active) = interactive_backgrounds(ButtonStyle::Solid, &light);
        assert!(
            solid_hover.r < light.panel_background.r,
            "浅色主题下 Solid 悬停应比常态更暗：{solid_hover:?} vs {:?}",
            light.panel_background
        );
        assert!(
            solid_active.r < solid_hover.r,
            "浅色主题下 Solid 按下应比悬停更暗：{solid_active:?} vs {solid_hover:?}"
        );

        apply_theme(Some("dark"), cx, WindowAppearance::Dark);
        let dark = *color::current(cx);
        let (solid_hover, solid_active) = interactive_backgrounds(ButtonStyle::Solid, &dark);
        assert!(
            solid_hover.r > dark.panel_background.r,
            "深色主题下 Solid 悬停应比常态更亮：{solid_hover:?} vs {:?}",
            dark.panel_background
        );
        assert!(
            solid_active.r > solid_hover.r,
            "深色主题下 Solid 按下应比悬停更亮：{solid_active:?} vs {solid_hover:?}"
        );
    });
}

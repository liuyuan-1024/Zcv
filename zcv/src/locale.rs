//! 从用户设置派生应用级界面语言，并在变更时同步重建菜单与刷新窗口。

use gpui::App;
use zcv_i18n::Locale;
use zcv_settings::{LocaleSetting, SettingsStore};

use crate::app_menus;

fn resolve(setting: LocaleSetting, system_locale: Locale) -> Locale {
    match setting {
        LocaleSetting::System => system_locale,
        LocaleSetting::ZhCn => Locale::ZhCn,
        LocaleSetting::EnUs => Locale::EnUs,
    }
}

pub(crate) fn init(cx: &mut App) {
    init_with_system_locale(Locale::system(), cx);
}

pub(crate) fn init_with_system_locale(system_locale: Locale, cx: &mut App) {
    let mut active = resolve(SettingsStore::get(cx).locale, system_locale);
    zcv_i18n::set_locale(active, cx);

    cx.observe_global::<SettingsStore>(move |cx| {
        let next = resolve(SettingsStore::get(cx).locale, system_locale);
        if active == next {
            return;
        }
        active = next;
        zcv_i18n::set_locale(next, cx);
        app_menus::install(cx);
        cx.refresh_windows();
    })
    .detach();
}

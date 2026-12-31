//! 应用级设置命令与独立窗口装配。

mod window;

use std::sync::Arc;

use gpui::{App, AppContext as _, Focusable as _};
use zcv_actions::{OpenSettings, OpenSettingsFile};
use zcv_language::LanguageRegistry;

pub(crate) use window::SettingsWindow;

use crate::{
    feedback::report_error,
    workspace::{self, FileWatcherFactory},
};
use zcv_i18n::fmt;

pub(crate) fn install(
    cx: &mut App,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
) {
    cx.on_action(|_: &OpenSettings, cx| {
        cx.defer(|cx| {
            if let Err(error) = open(cx) {
                report_error(
                    fmt::settings::open_window_failed(cx, format_args!("{error:#}")),
                    cx,
                );
            }
        });
    });
    cx.on_action(move |_: &OpenSettingsFile, cx| {
        let languages = Arc::clone(&languages);
        let watcher_factory = Arc::clone(&watcher_factory);
        cx.defer(move |cx| {
            let path = match zcv_settings::ensure_user_settings_file() {
                Ok(path) => path,
                Err(error) => {
                    report_error(
                        fmt::settings::open_file_failed(cx, format_args!("{error:#}")),
                        cx,
                    );
                    return;
                }
            };
            let task = workspace::open_paths_in_workspace(
                vec![path],
                vec![],
                languages,
                watcher_factory,
                cx,
            );
            cx.spawn(async move |cx| {
                if let Err(error) = task.await {
                    cx.update(|cx| {
                        report_error(
                            fmt::settings::open_file_failed(cx, format_args!("{error:#}")),
                            cx,
                        );
                    });
                }
            })
            .detach();
        });
    });
}

fn open(cx: &mut App) -> anyhow::Result<()> {
    if let Some(existing) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<SettingsWindow>())
    {
        existing.update(cx, |_, window, _| window.activate_window())?;
        return Ok(());
    }

    let display_id = match cx.active_window() {
        Some(active) => active.update(cx, |_, window, cx| {
            window.display(cx).map(|display| display.id())
        })?,
        None => None,
    };
    let task = cx.open_window(SettingsWindow::options(display_id, cx), |window, cx| {
        crate::appearance::observe_window(window);
        let settings = cx.new(|cx| SettingsWindow::new(window, cx));
        let focus = settings.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        settings
    });
    cx.spawn(async move |cx| {
        if let Err(error) = task.await {
            cx.update(|cx| {
                report_error(
                    fmt::settings::open_window_failed(cx, format_args!("{error:#}")),
                    cx,
                );
            });
        }
    })
    .detach();
    Ok(())
}

//! 应用级窗口反馈：选择已有提示宿主，无窗口时使用启动错误呈现。

use crate::{reliability, settings_window::SettingsWindow, workspace};
use futures::channel::oneshot;
use gpui::{App, PromptLevel};
use std::time::Duration;
use zcv_ui::ToastKind;

pub(crate) fn report_error(message: String, cx: &mut App) {
    if let Some(settings) = cx
        .active_window()
        .and_then(|window| window.downcast::<SettingsWindow>())
        && settings
            .update(cx, |settings, _, cx| {
                settings.show_error(message.clone(), cx)
            })
            .is_ok()
    {
        return;
    }
    if let Some(window) = workspace::active_workspace_window(cx)
        && window
            .update(cx, |workspace, _, cx| {
                workspace.show_toast(
                    ToastKind::Error,
                    message.clone(),
                    vec![],
                    Some(Duration::from_secs(8)),
                    cx,
                );
            })
            .is_ok()
    {
        return;
    }
    // 没有可承载提示层的窗口时，仍通过系统提示报告窗口创建失败。
    if let Some(window) = cx.active_window() {
        let ok = zcv_i18n::t(cx, zcv_i18n::key::common::OK);
        let _ = window.update(cx, |_, window, cx| {
            let prompt = window.prompt(PromptLevel::Critical, &message, None, &[ok], cx);
            retain_prompt_until_answer(prompt, cx);
        });
    } else {
        reliability::startup_error(&message);
    }
}

pub(crate) fn retain_prompt_until_answer(prompt: oneshot::Receiver<usize>, cx: &App) {
    // Windows 原生对话框在接收端被丢弃时取消。
    cx.spawn(async move |_| {
        let _ = prompt.await;
    })
    .detach();
}

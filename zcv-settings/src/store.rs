//! 设置的运行时存储与错误上报。
//!
//! `SettingsStore` 是用户设置 global 的唯一载体；错误经 `SettingsErrorReporter` 通知装配层。

use std::path::Path;

use anyhow::Result;
use gpui::{App, BorrowAppContext as _, Context, Entity, EventEmitter, Global};

use super::{
    document::SettingsDocument,
    file::{read_user_settings_file_at, replace_user_settings_file, settings_file},
    merge::UserSettings,
    schema::{AutosaveSetting, SoftWrapMode, UserSettingsContent},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsError(pub String);

#[derive(Default)]
pub struct SettingsErrorReporter {
    pending: Option<String>,
}

impl EventEmitter<SettingsError> for SettingsErrorReporter {}

pub struct GlobalSettingsErrorReporter(pub Entity<SettingsErrorReporter>);

impl Global for GlobalSettingsErrorReporter {}

impl SettingsErrorReporter {
    pub fn take_pending(&mut self) -> Option<String> {
        self.pending.take()
    }

    pub(crate) fn report(&mut self, message: String, cx: &mut Context<Self>) {
        self.pending = Some(message.clone());
        cx.emit(SettingsError(message));
    }
}

/// 字段诊断与是否更新快照相互独立；整份文档无法处理时才返回错误。
#[derive(Debug, Default)]
pub struct SettingsChange {
    pub changed: bool,
    pub warning: Option<String>,
}

pub struct SettingsStore {
    settings: UserSettings,
    /// 当前生效的覆盖值；字段校验失败时仅保留该字段上次有效的覆盖。
    user_content: UserSettingsContent,
    last_user_settings_content: Option<String>,
}

impl Global for SettingsStore {}

impl SettingsStore {
    /// 从已解析的设置创建运行时存储；文件监听由初始化模块独立持有。
    pub fn new(settings: UserSettings) -> Self {
        Self {
            settings,
            user_content: UserSettingsContent::default(),
            last_user_settings_content: None,
        }
    }

    pub fn get(cx: &App) -> UserSettings {
        cx.global::<Self>().settings.clone()
    }

    pub fn soft_wrap(cx: &App) -> SoftWrapMode {
        cx.global::<Self>().settings.soft_wrap
    }

    /// 读取自动保存策略；Store 必须已在应用初始化时注册。
    pub fn autosave(cx: &App) -> AutosaveSetting {
        cx.global::<Self>().settings.autosave
    }

    /// 读取用户显式填写的覆盖值；未填写的字段为 `None`。
    pub fn user_settings_content(cx: &App) -> UserSettingsContent {
        cx.global::<Self>().user_content.clone()
    }

    /// 按引用读取渲染热路径使用的标量设置；Store 必须已在应用初始化时注册。
    pub fn minimum_contrast_for_highlights(cx: &App) -> f32 {
        cx.global::<Self>().settings.minimum_contrast_for_highlights
    }

    /// 读取扫描排除名单；Store 必须已在应用初始化时注册。
    pub fn file_scan_exclusions(cx: &App) -> Vec<String> {
        cx.global::<Self>().settings.file_scan_exclusions.clone()
    }

    fn prepare(&self, text: &str) -> Result<Option<(UserSettingsContent, Option<String>)>> {
        if self.last_user_settings_content.as_deref() == Some(text) {
            return Ok(None);
        }
        SettingsDocument::parse(text)?
            .resolve(&self.user_content)
            .map(Some)
    }

    /// GPUI 的可变全局访问本身会通知观察者，先排除重复事件和无法读取的文档。
    pub(crate) fn reload(text: &str, cx: &mut App) -> Result<SettingsChange> {
        let Some((content, warning)) = cx.global::<Self>().prepare(text)? else {
            return Ok(SettingsChange::default());
        };
        Ok(cx
            .update_global::<Self, _>(|store, _| store.apply_user_settings(content, text, warning)))
    }

    pub fn set_user_settings(&mut self, text: &str) -> Result<SettingsChange> {
        let Some((content, warning)) = self.prepare(text)? else {
            return Ok(SettingsChange::default());
        };
        Ok(self.apply_user_settings(content, text, warning))
    }

    fn apply_user_settings(
        &mut self,
        content: UserSettingsContent,
        text: &str,
        warning: Option<String>,
    ) -> SettingsChange {
        let settings = UserSettings::merge(content.clone());
        let changed = settings != self.settings || content != self.user_content;
        self.user_content = content;
        self.last_user_settings_content = Some(text.to_owned());
        self.settings = settings;
        SettingsChange { changed, warning }
    }
}

/// 基于磁盘原文编辑有效覆盖，保留未涉及的无效字段；原子写入成功后才发布快照。
pub fn update_user_settings(
    cx: &mut App,
    update: impl FnOnce(&mut UserSettingsContent),
) -> Result<SettingsChange> {
    update_user_settings_at(settings_file(), cx, update)
}

pub(crate) fn update_user_settings_at(
    path: &Path,
    cx: &mut App,
    update: impl FnOnce(&mut UserSettingsContent),
) -> Result<SettingsChange> {
    let old_text = read_user_settings_file_at(path)?;
    let (text, document) = SettingsDocument::parse(&old_text)?.edit(update)?;
    let store = cx.global::<SettingsStore>();
    let (content, warning) = document.resolve(&store.user_content)?;
    if text != old_text {
        replace_user_settings_file(path, &text)?;
    } else if store.last_user_settings_content.as_deref() == Some(&text) {
        return Ok(SettingsChange {
            changed: false,
            warning,
        });
    }
    Ok(cx.update_global::<SettingsStore, _>(|store, _| {
        store.apply_user_settings(content, &text, warning)
    }))
}

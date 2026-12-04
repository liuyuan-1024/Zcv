//! 同一保存入口明确区分自动策略、手动策略和操作失败。

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{EventEmitter, FocusHandle, Focusable, Render, SharedString, TestAppContext, div};
use zcv_settings::{AutosaveSetting, UserSettings};

use super::*;
use crate::{Item, test_support::empty_project};
use zcv_language::LanguageRegistry;

struct SaveItem {
    focus: FocusHandle,
    policies: Rc<RefCell<Vec<FileSaveConflictPolicy>>>,
    fail: bool,
}

impl EventEmitter<()> for SaveItem {}
impl Focusable for SaveItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SaveItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
    }
}
impl Item for SaveItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> SharedString {
        "保存目标".into()
    }
    fn can_save(&self, _: &App) -> bool {
        true
    }
    fn is_dirty(&self, _: &App) -> bool {
        true
    }
    fn save(
        &mut self,
        _: Entity<Project>,
        policy: FileSaveConflictPolicy,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.policies.borrow_mut().push(policy);
        Task::ready(if self.fail {
            Err(anyhow::anyhow!("测试保存失败"))
        } else {
            Ok(())
        })
    }
}

#[gpui::test]
async fn manual_saves_forward_conflict_policy_and_propagate_failure(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let policies = Rc::new(RefCell::new(Vec::new()));
    let project = cx.update(|cx| empty_project(Arc::new(LanguageRegistry::new()), cx));
    let (item, visual) = cx.add_window_view(|_, cx| SaveItem {
        focus: cx.focus_handle(),
        policies: policies.clone(),
        fail: false,
    });
    let task = visual.update(|window, cx| {
        save_item(
            &item,
            project.clone(),
            SaveIntent::Manual(FileSaveConflictPolicy::Overwrite),
            window,
            cx,
        )
    });
    assert_eq!(task.await.unwrap(), SaveOutcome::Completed);
    item.update(visual, |item, _| item.fail = true);
    let task = visual.update(|window, cx| {
        save_item(
            &item,
            project,
            SaveIntent::Manual(FileSaveConflictPolicy::Reject),
            window,
            cx,
        )
    });
    assert!(task.await.is_err());
    assert_eq!(
        *policies.borrow(),
        [
            FileSaveConflictPolicy::Overwrite,
            FileSaveConflictPolicy::Reject
        ]
    );
}

#[gpui::test]
async fn disabled_autosave_never_falls_back_to_manual_save(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let policies = Rc::new(RefCell::new(Vec::new()));
    let project = cx.update(|cx| empty_project(Arc::new(LanguageRegistry::new()), cx));
    let (item, visual) = cx.add_window_view(|_, cx| SaveItem {
        focus: cx.focus_handle(),
        policies: policies.clone(),
        fail: false,
    });
    let task =
        visual.update(|window, cx| save_item(&item, project, SaveIntent::Automatic, window, cx));
    assert_eq!(task.await.unwrap(), SaveOutcome::Completed);
    assert!(policies.borrow().is_empty());
}

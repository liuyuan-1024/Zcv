//! 同一保存入口明确区分自动策略、手动策略和操作失败。

use std::{cell::RefCell, rc::Rc};

use gpui::{EventEmitter, FocusHandle, Focusable, Render, SharedString, TestAppContext, div};
use zcv_settings::{AutosaveSetting, UserSettings};

use super::*;
use crate::{Item, test_support::empty_project_default};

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
async fn manual_and_automatic_save_policies(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let policies = Rc::new(RefCell::new(Vec::new()));
    let project = cx.update(empty_project_default);
    let (item, visual) = cx.add_window_view(|_, cx| SaveItem {
        focus: cx.focus_handle(),
        policies: policies.clone(),
        fail: false,
    });

    // 手动保存透传冲突策略并传播失败。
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
            project.clone(),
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

    // 关闭自动保存时，Automatic 不会回退为手动保存。
    policies.borrow_mut().clear();
    item.update(visual, |item, _| item.fail = false);
    visual.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::Off,
            ..Default::default()
        }));
    });
    let task =
        visual.update(|window, cx| save_item(&item, project, SaveIntent::Automatic, window, cx));
    assert_eq!(task.await.unwrap(), SaveOutcome::Completed);
    assert!(policies.borrow().is_empty());
}

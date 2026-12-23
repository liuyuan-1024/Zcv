//! 顶栏应用菜单的统一呈现入口；菜单内容由应用装配层安装。

use std::rc::Rc;

use gpui::{Action, App, Global, SharedString};

mod platform;

pub(super) use platform::ApplicationMenu;

/// 应用子菜单条目；类型上限制只包含命令、分隔线和只读信息。
pub enum AppSubmenuItem {
    Separator,
    Info(SharedString),
    Action {
        label: SharedString,
        action: Box<dyn Action>,
        checked: bool,
        disabled: bool,
    },
}

impl AppSubmenuItem {
    pub fn action(label: impl Into<SharedString>, action: impl Action) -> Self {
        Self::Action {
            label: label.into(),
            action: Box::new(action),
            checked: false,
            disabled: false,
        }
    }
}

/// 窗口内应用菜单的顶层条目。
pub enum AppMenuItem {
    Item(AppSubmenuItem),
    Submenu {
        label: SharedString,
        disabled: bool,
        items: Rc<[AppSubmenuItem]>,
    },
}

impl AppMenuItem {
    pub fn separator() -> Self {
        Self::Item(AppSubmenuItem::Separator)
    }

    pub fn info(label: impl Into<SharedString>) -> Self {
        Self::Item(AppSubmenuItem::Info(label.into()))
    }

    pub fn action(label: impl Into<SharedString>, action: impl Action) -> Self {
        Self::Item(AppSubmenuItem::action(label, action))
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<AppSubmenuItem>) -> Self {
        Self::Submenu {
            label: label.into(),
            disabled: false,
            items: items.into(),
        }
    }
}

/// 应用装配层注册的唯一窗口内菜单内容。
#[derive(Clone)]
pub struct ApplicationMenuSpec {
    items: Rc<[AppMenuItem]>,
}

impl Global for ApplicationMenuSpec {}

impl ApplicationMenuSpec {
    pub fn items(&self) -> &[AppMenuItem] {
        &self.items
    }
}

/// 由应用装配层安装窗口内应用菜单内容；工作区按此结构原样呈现。
pub fn set_application_menu(items: Vec<AppMenuItem>, cx: &mut App) {
    cx.set_global(ApplicationMenuSpec {
        items: items.into(),
    });
}

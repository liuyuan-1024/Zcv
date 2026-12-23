//! TopBar —— 窗口级顶部外壳。

use gpui::{AnyElement, AnyView, App, Context, Div, Entity, WeakEntity, Window, div, prelude::*};
use zcv_actions::OpenSettings;
use zcv_project::Project;
use zcv_theme::scale;
use zcv_title_bar::TitleBar;
use zcv_ui::{Button, PopoverLayer};

use crate::{
    Pane, ProjectOpener, Workspace, quick_access::QuickAccess, recent_projects::RecentProjects,
};

mod application_menu;

use application_menu::ApplicationMenu;
pub use application_menu::{
    AppMenuItem, AppSubmenuItem, ApplicationMenuSpec, set_application_menu,
};

pub struct TopBar {
    pub recent_projects: Entity<RecentProjects>,
    quick_access: Entity<QuickAccess>,
    /// 应用级更新控件由 binary 装配层注入；TopBar 只负责其固定布局位置。
    update_control: Option<AnyView>,
    title_bar: TitleBar,
    application_menu: ApplicationMenu,
}

impl TopBar {
    pub fn new(
        on_selected: ProjectOpener,
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        initial_pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker_layer = PopoverLayer::default();
        let application_menu = ApplicationMenu::new(picker_layer.clone(), cx);
        let recent_projects = cx.new(|cx| {
            RecentProjects::new(
                on_selected,
                project.clone(),
                workspace.clone(),
                picker_layer.clone(),
                window,
                cx,
            )
        });
        let quick_access = cx
            .new(|cx| QuickAccess::new(project, initial_pane, workspace, picker_layer, window, cx));
        Self {
            recent_projects,
            quick_access,
            update_control: None,
            title_bar: TitleBar::default(),
            application_menu,
        }
    }

    pub fn set_update_control(&mut self, update_control: AnyView, cx: &mut Context<Self>) {
        self.update_control = Some(update_control);
        cx.notify();
    }

    pub fn focus_quick_access(&self, window: &mut Window, cx: &mut App) {
        self.quick_access
            .update(cx, |search, cx| search.focus(window, cx));
    }

    pub fn focus_commands(&self, window: &mut Window, cx: &mut App) {
        self.quick_access
            .update(cx, |search, cx| search.focus_commands(window, cx));
    }

    pub fn focus_line_column(&self, window: &mut Window, cx: &mut App) {
        self.quick_access
            .update(cx, |search, cx| search.focus_line_column(window, cx));
    }

    pub fn focus_symbols(&self, window: &mut Window, cx: &mut App) {
        self.quick_access
            .update(cx, |search, cx| search.focus_symbols(window, cx));
    }
}

impl gpui::Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.title_bar.render_centered(
            "top-bar",
            cluster(leading_slots(self)),
            self.quick_access.clone(),
            cluster(trailing_slots(self.update_control.as_ref(), cx)),
            window,
            cx,
        )
    }
}

fn cluster(items: Vec<AnyElement>) -> Div {
    div().flex().items_center().gap(scale::S6).children(items)
}

fn leading_slots(top_bar: &TopBar) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = Vec::new();

    if let Some(menu) = top_bar.application_menu.leading_slot() {
        out.push(menu);
    }

    // 项目选择器
    out.push(top_bar.recent_projects.clone().into_any_element());

    out
}

fn trailing_slots(update_control: Option<&AnyView>, cx: &App) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(update_control) = update_control {
        out.push(update_control.clone().into_any_element());
    }
    out.push(
        div()
            .debug_selector(|| "top-bar-settings".into())
            .child(
                Button::icon("top-bar.settings", "icons/settings.svg")
                    .corner_radius(TitleBar::ITEM_RADIUS)
                    .label("设置")
                    .shortcut(zcv_keymap::display_shortcut(&OpenSettings, cx))
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(OpenSettings), cx);
                    }),
            )
            .into_any_element(),
    );
    out
}

#[cfg(test)]
#[path = "tests/top_bar_tests.rs"]
mod tests;

//! TopBar —— 窗口级顶部外壳。

use gpui::{AnyElement, AnyView, App, Context, Div, Entity, WeakEntity, Window, div, prelude::*};
use zcv_actions::OpenSettings;
use zcv_project::Project;
use zcv_theme::scale;
use zcv_title_bar::TitleBar;
use zcv_ui::{Button, PopoverLayer};

use crate::{
    OnProjectSelected, Pane, Workspace, quick_access::QuickAccess, recent_projects::RecentProjects,
};

mod application_menu;

use application_menu::ApplicationMenu;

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
        on_selected: OnProjectSelected,
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        pane: Entity<Pane>,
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
        let quick_access =
            cx.new(|cx| QuickAccess::new(project, pane, workspace, picker_layer, window, cx));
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

    pub fn focus_line_column(
        &self,
        target: Box<dyn crate::ItemHandle>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.quick_access.update(cx, |search, cx| {
            search.focus_line_column(target, window, cx)
        });
    }
}

impl gpui::Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        // 左右两翼等比伸缩，中间由补偿槽抵消原生窗口控制区造成的左侧额外留白，使 QuickAccess 触发条严格居中于整个窗口而不影响右端设置按钮的贴边同心圆角。
        let gap = scale::to_pixels(scale::S6, window);
        let compensation =
            (TitleBar::leading_trailing_delta(window, cx) - gap).max(gpui::Pixels::ZERO);
        let content = div()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .flex()
                    .items_center()
                    .justify_start()
                    .child(cluster(leading_slots(self, cx))),
            )
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .w(QuickAccess::TRIGGER_WIDTH)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.quick_access.clone()),
            )
            .when(compensation > gpui::Pixels::ZERO, |bar| {
                bar.child(div().flex_shrink(1.0).w(compensation))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(cluster(trailing_slots(self.update_control.as_ref(), cx))),
            );
        self.title_bar.render("top-bar", content, window, cx)
    }
}

fn cluster(items: Vec<AnyElement>) -> Div {
    div().flex().items_center().gap(scale::S6).children(items)
}

fn leading_slots(top_bar: &TopBar, cx: &App) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = Vec::new();

    if let Some(menu) = top_bar.application_menu.leading_slot() {
        out.push(menu);
    }
    if top_bar.application_menu.is_expanded(cx) {
        return out;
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
        Button::icon("top-bar.settings", "icons/settings.svg")
            .corner_radius(TitleBar::ITEM_RADIUS)
            .label("设置")
            .shortcut(zcv_keymap::display_shortcut(&OpenSettings, cx))
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(OpenSettings), cx);
            })
            .into_any_element(),
    );
    out
}

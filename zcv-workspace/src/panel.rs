//! Panel trait 系统 —— 每个面板是独立 Entity，拥有自己的生命周期、渲染和焦点。
//!
//! - `Panel` trait 定义面板接口
//! - `PanelHandle` trait object 抹消具体类型，使 Dock 能统一管理异构面板

use gpui::{
    AnyView, App, Bounds, Context, Entity, EntityId, EventEmitter, FocusHandle, Pixels, Render,
    Window, px,
};

mod controls;
pub(crate) use controls::PanelControls;

/// 面板按需提供的放大能力；状态随面板存活，不随 Dock 显隐而重置。
#[derive(Default)]
pub struct PanelMaximization {
    maximized: bool,
}

impl PanelMaximization {
    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.maximized = !self.maximized;
        cx.notify();
    }
}

// ═══ 面板事件 ═════════════════════════════════════════════════════

/// 面板对外发出的事件；宿主在注册面板时订阅并统一处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    /// 面板请求关闭（如终端最后一个会话关闭时折叠面板）。
    Close,
    /// 面板自持状态变化（如终端会话增删），宿主应保存布局。
    StateChanged,
}

// ═══ Panel trait ═══════════════════════════════════════════════════

/// 面板核心接口。每个面板是一个独立 Entity<T: Panel>。
pub trait Panel: Render + Sized + EventEmitter<PanelEvent> {
    /// 普通侧栏共享默认宽度，具有内容尺寸要求的面板在布局阶段测量。
    fn default_size(&self, _window: &mut Window, _cx: &mut App) -> Pixels {
        px(245.)
    }

    /// 面板图标 SVG 路径。
    fn icon() -> &'static str;

    /// 面板显示名称（中文）。
    fn label() -> &'static str;

    /// 跨版本持久化使用的稳定标识；不得使用本地化文案或注册顺序。
    fn persistent_name() -> &'static str;

    /// 面板焦点根；渲染根必须挂载它，以标识整棵面板焦点子树。
    fn focus_handle(&self, cx: &App) -> FocusHandle;

    /// 面板激活时接收焦点的目标，必须位于焦点根的子树内。
    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        self.focus_handle(cx)
    }

    /// 放大是显式可选能力；当前仅由底部面板消费，普通侧边面板不提供。
    fn maximization(&self, _cx: &App) -> Option<Entity<PanelMaximization>> {
        None
    }

    /// 面板是否自行渲染卡片表面（如内嵌 `PaneGroup` 的底部面板）；
    /// 返回 `true` 时 Dock 与最大化容器不再在外层包裹统一表面，避免遮盖分屏卡片间距。
    fn renders_own_surface(&self) -> bool {
        false
    }

    /// 面板内分屏叶画布的当前帧窗口边界；未分屏或单画布面板返回空。
    fn leaf_bounds(&self, _cx: &App) -> Vec<Bounds<Pixels>> {
        Vec::new()
    }

    /// 接收宿主提供的面板级布局控件（如底栏最大化/还原按钮），由面板自行锚定到当前活跃标签栏。
    fn set_panel_controls(&mut self, _controls: AnyView, _cx: &mut Context<Self>) {}

    /// 激活/停用回调。
    fn set_active(&mut self, _active: bool, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// 面板自持状态的序列化（如终端的会话列表）；None 表示无状态可持久化。
    fn serialized_state(&self, _cx: &App) -> Option<serde_json::Value> {
        None
    }

    /// 恢复面板自持状态；失败交给 Workspace 汇总并保护原布局。
    fn restore_state(
        &mut self,
        _state: serde_json::Value,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::bail!("面板 {} 不支持持久化状态恢复", Self::persistent_name())
    }
}

// ═══ PanelHandle trait object ══════════════════════════════════════

/// 抹消具体类型的面板句柄，供 Dock 统一存储和管理异构面板。
pub trait PanelHandle: Send + Sync {
    fn panel_id(&self) -> EntityId;
    fn default_size(&self, window: &mut Window, cx: &mut App) -> Pixels;
    fn maximization(&self, cx: &App) -> Option<Entity<PanelMaximization>>;
    fn renders_own_surface(&self, cx: &App) -> bool;
    fn leaf_bounds(&self, cx: &App) -> Vec<Bounds<Pixels>>;
    fn icon(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn persistent_name(&self) -> &'static str;
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    fn activation_focus_handle(&self, cx: &App) -> FocusHandle;
    fn set_active(&self, active: bool, window: &mut Window, cx: &mut App);
    /// 面板自持状态的序列化；None 表示无状态可持久化。
    fn serialized_state(&self, cx: &App) -> Option<serde_json::Value>;
    /// 恢复面板自持状态。
    fn restore_state(
        &self,
        state: serde_json::Value,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()>;
    /// 返回可渲染的 AnyView。
    fn to_any(&self) -> AnyView;
}

/// 桥接：任何 `Entity<T: Panel>` 自动实现 `PanelHandle`。
impl<T: Panel + 'static> PanelHandle for Entity<T> {
    fn default_size(&self, window: &mut Window, cx: &mut App) -> Pixels {
        self.update(cx, |panel, cx| panel.default_size(window, cx))
    }

    fn panel_id(&self) -> EntityId {
        self.entity_id()
    }

    fn maximization(&self, cx: &App) -> Option<Entity<PanelMaximization>> {
        self.read(cx).maximization(cx)
    }

    fn renders_own_surface(&self, cx: &App) -> bool {
        self.read(cx).renders_own_surface()
    }

    fn leaf_bounds(&self, cx: &App) -> Vec<Bounds<Pixels>> {
        self.read(cx).leaf_bounds(cx)
    }

    fn icon(&self) -> &'static str {
        T::icon()
    }

    fn label(&self) -> &'static str {
        T::label()
    }

    fn persistent_name(&self) -> &'static str {
        T::persistent_name()
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }

    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).activation_focus_handle(cx)
    }

    fn set_active(&self, active: bool, window: &mut Window, cx: &mut App) {
        self.update(cx, |this, cx| this.set_active(active, window, cx));
    }

    fn serialized_state(&self, cx: &App) -> Option<serde_json::Value> {
        self.read(cx).serialized_state(cx)
    }

    fn restore_state(
        &self,
        state: serde_json::Value,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        self.update(cx, |this, cx| this.restore_state(state, window, cx))
    }

    fn to_any(&self) -> AnyView {
        AnyView::from(self.clone())
    }
}

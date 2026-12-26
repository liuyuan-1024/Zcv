//! 工具栏当前呈现的查找会话绑定；查询状态与目标订阅仍由 FindBar 拥有。

use gpui::{App, Entity, Window};
use zcv_workspace::WeakSearchableItemHandle;

use crate::FindBar;

/// 随工具栏创建和销毁，集中管理活动查找会话的切换与解绑。
///
/// 视图持有各自的查找会话，工具栏只保留当前呈现的会话句柄。
/// 目标解析由宿主负责，绑定只接收弱目标，不延长目标生命周期。
#[derive(Default)]
pub(crate) struct FindBarBinding {
    active_bar: Option<Entity<FindBar>>,
}

impl FindBarBinding {
    pub(crate) fn active_bar(&self) -> Option<&Entity<FindBar>> {
        self.active_bar.as_ref()
    }

    /// 工具栏隐藏或释放时结束绑定，查找会话仍由其所属视图持有。
    pub(crate) fn clear(&mut self, cx: &mut App) {
        if let Some(previous) = self.active_bar.take() {
            previous.update(cx, |bar, cx| bar.clear_target(cx));
        }
    }

    pub(crate) fn bind(
        &mut self,
        bar: Entity<FindBar>,
        target: Box<dyn WeakSearchableItemHandle>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.active_bar.as_ref() != Some(&bar) {
            self.clear(cx);
        }
        bar.update(cx, |bar, cx| bar.set_target(Some(target), window, cx));
        self.active_bar = Some(bar);
    }
}

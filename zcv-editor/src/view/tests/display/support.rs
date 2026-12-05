use gpui::px;

use super::super::*;

/// 单行输入宿主：把编辑器约束到窄于文本的固定宽度，模拟项目树行内名称输入框。
pub(super) struct NarrowSingleLineHost {
    pub(super) editor: Entity<Editor>,
}

impl Render for NarrowSingleLineHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // 80px：NoopTextSystem 等宽度量下也足以让测试文本溢出，触发水平跟随。
        div().w(px(80.)).h(px(24.)).child(self.editor.clone())
    }
}

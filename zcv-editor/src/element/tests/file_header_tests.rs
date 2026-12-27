use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, prelude::*, px};
use zcv_theme::typography::{self, Typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle};

use super::FileHeader;

struct FileHeaderHost {
    typography: Typography,
}

impl Render for FileHeaderHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let header = FileHeader::new(
            "test-file-header",
            "zcv-workspace/src/view.rs",
            self.typography,
        )
        .start_slot(
            div()
                .debug_selector(|| "file-header-start-btn".into())
                .child(Button::icon(
                    "start-btn",
                    "icons/chevron_down.svg",
                    ButtonSize::Compact,
                )),
        )
        .end_slot(div().debug_selector(|| "file-header-end-btn".into()).child(
            Button::text("end-btn", "打开文件", ButtonSize::Compact).style(ButtonStyle::Solid),
        ));
        div().size_full().flex().flex_col().child(header)
    }
}

#[gpui::test]
fn file_header_controls_stay_inside_header_at_large_ui_sizes(cx: &mut TestAppContext) {
    let typography = cx.update(|cx| typography::current(cx));
    let (_, visual) = cx.add_window_view(|window, _| {
        window.set_rem_size(px(28.0));
        FileHeaderHost { typography }
    });
    visual.run_until_parked();

    let header = visual
        .debug_bounds("file-header-zcv-workspace/src/view.rs")
        .expect("文件头外框应完成布局");
    let start_btn = visual
        .debug_bounds("file-header-start-btn")
        .expect("前置按钮应完成布局");
    let end_btn = visual
        .debug_bounds("file-header-end-btn")
        .expect("后置按钮应完成布局");

    assert!(
        header.top() <= start_btn.top() && start_btn.bottom() <= header.bottom(),
        "大界面字号下前置按钮不应超出文件头纵向边界：header={header:?}, start_btn={start_btn:?}"
    );
    assert!(
        header.top() <= end_btn.top() && end_btn.bottom() <= header.bottom(),
        "大界面字号下后置按钮不应超出文件头纵向边界：header={header:?}, end_btn={end_btn:?}"
    );
    assert_eq!(
        visual.update(|window, _| window.rem_size()),
        px(28.0),
        "文件头局部缩放后必须恢复窗口全局 rem_size"
    );
}

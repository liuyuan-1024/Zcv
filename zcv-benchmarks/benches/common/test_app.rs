//! 基准共享的 GPUI 测试上下文初始化。
//!
//! 仅由需要 `TestAppContext` 的基准通过 `#[path]` 引入，避免在其它基准中产生未使用代码。

use gpui::{TestAppContext, TestDispatcher};
use zcv_settings::{SettingsStore, UserSettings};

pub(crate) fn new_test_app_context() -> TestAppContext {
    let cx = TestAppContext::build(TestDispatcher::new(1), None);
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    });
    cx
}

//! 未支持平台占位后端：返回空列表，由上层按约定回退英文。

pub(super) fn system_locales() -> Vec<String> {
    Vec::new()
}

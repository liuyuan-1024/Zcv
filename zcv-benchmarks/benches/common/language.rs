//! 基准共享的内置语言注册表。
//!
//! 仅由需要语法解析或语言缓冲区的基准通过 `#[path]` 引入，避免在其它基准中产生未使用代码；
//! 进程内通过 `OnceLock` 复用同一份注册表，避免在循环夹具中重复加载全部内置语法。

use std::sync::{Arc, OnceLock};

use zcv_language::LanguageRegistry;

pub(crate) fn shared_language_registry() -> Arc<LanguageRegistry> {
    static REGISTRY: OnceLock<Arc<LanguageRegistry>> = OnceLock::new();
    Arc::clone(REGISTRY.get_or_init(|| {
        Arc::new(LanguageRegistry::with_grammars(
            zcv_grammars::builtin_grammars(),
            zcv_grammars::query,
        ))
    }))
}

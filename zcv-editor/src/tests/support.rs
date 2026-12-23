use std::sync::Arc;
use zcv_language::LanguageRegistry;

pub(crate) fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

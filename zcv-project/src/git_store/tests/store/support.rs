use super::super::*;

/// 测试用语言注册表；GitStore 的修订文档按它解析语言。
pub(super) fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

pub(super) fn absolute(path: PathBuf) -> AbsolutePathBuf {
    AbsolutePathBuf::canonicalize(&path)
        .or_else(|_| AbsolutePathBuf::new(path))
        .expect("测试路径必须是绝对路径")
}

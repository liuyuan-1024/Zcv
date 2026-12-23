use std::{path::Path, sync::Arc, time::Duration};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;

/// 无事件监听器：避免真实 OS 监听线程跨线程唤醒 GPUI 测试调度器。
pub(crate) struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

pub(crate) fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

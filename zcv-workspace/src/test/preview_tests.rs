use super::*;
use gpui::TestAppContext;

struct DiagramProvider;
struct LaterDiagramProvider;

impl PreviewProvider for DiagramProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "diagram")
    }

    fn create(&self, _document: PreviewDocument, _cx: &mut App) -> Box<dyn ItemHandle> {
        panic!("注册表匹配测试不应创建视图")
    }
}

impl PreviewProvider for LaterDiagramProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        path.extension()
            .is_some_and(|extension| extension == "diagram")
    }

    fn create(&self, _document: PreviewDocument, _cx: &mut App) -> Box<dyn ItemHandle> {
        panic!("注册表优先级测试不应创建视图")
    }
}

#[gpui::test]
fn provider_is_discovered_and_duplicate_registration_is_ignored(cx: &mut TestAppContext) {
    cx.update(|cx| {
        register(DiagramProvider, cx);
        register(DiagramProvider, cx);
    });

    cx.read(|cx| {
        let provider = source_provider_for(Path::new("architecture.diagram"), cx)
            .expect("新格式应由注册的 Provider 匹配");
        assert!(provider.supports(Path::new("architecture.diagram"), cx));
        assert!(source_provider_for(Path::new("architecture.txt"), cx).is_none());
        assert_eq!(
            cx.global::<ProviderRegistry<RegisteredPreview>>()
                .providers
                .len(),
            1
        );
    });
}

#[gpui::test]
fn last_registered_matching_provider_takes_priority(cx: &mut TestAppContext) {
    cx.update(|cx| {
        register(DiagramProvider, cx);
        register(LaterDiagramProvider, cx);
    });

    cx.read(|cx| {
        let selected = source_provider_for(Path::new("architecture.diagram"), cx).unwrap();
        let registry = cx.global::<ProviderRegistry<RegisteredPreview>>();
        let RegisteredPreview::Tab(last) = registry.providers.last().unwrap().provider.as_ref()
        else {
            panic!("最后注册的应为标签页预览");
        };
        assert!(Arc::ptr_eq(&selected, last));
    });
}

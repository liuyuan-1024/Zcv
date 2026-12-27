use std::sync::Arc;

use gpui::TestAppContext;
use zcv_language::LanguageRegistry;

#[gpui::test]
fn input_factory_is_scoped_to_each_app(cx: &mut TestAppContext) {
    let mut other = cx.new_app();
    let register = |app: &mut TestAppContext| {
        let languages = Arc::new(LanguageRegistry::new());
        let registry = Arc::downgrade(&languages);
        app.update(move |cx| zcv_editor::init(cx, languages));
        registry
    };
    let first = register(cx);
    let second = register(&mut other);
    assert!(first.upgrade().is_some() && second.upgrade().is_some());
    other.quit();
    drop(other);
    assert!(
        second.upgrade().is_none(),
        "应用销毁后应释放自己的语言注册表"
    );
    assert!(first.upgrade().is_some(), "另一个应用仍能创建输入框");
}

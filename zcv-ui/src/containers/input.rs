//! 表单类界面消费统一 Editor 的类型擦除边界。
//!
//! # 契约
//!
//! `EditorFactory` 由当前 GPUI 应用持有：zcv-ui（设计系统 crate）不依赖任何实现方，由 **zcv_editor::init** 在应用启动时注册（`zcv-editor` 是当前唯一实现方）。
//! 因此：
//! - 任何 host 在使用本模块创建输入框**之前**必须先调用 `zcv_editor::init`；
//! - 工厂未注册属于应用装配错误；Picker 在构造时立即失败，不隐式隐藏输入区。
//!
//! `ErasedEditor` 是 **Editor 的类型擦除边界**：Zcv 只有一个编辑器实现，本 trait 面向"不能直接依赖 zcv-editor 的 crate"暴露其输入能力面——当前实现为 `Editor::single_line`，只承诺文本读写、占位符、全选、焦点与编辑事件。
//! 装配层（zcv 二进制）可直接依赖 `zcv_editor::Editor`，不需要经过本边界（如版本控制面板的多行提交信息框）。

use std::{rc::Rc, sync::Arc};

use gpui::{AnyElement, App, FocusHandle, Subscription, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErasedEditorEvent {
    Edited,
}

pub(crate) type ErasedEditorEventHandler =
    Box<dyn FnMut(ErasedEditorEvent, &mut Window, &mut App) + 'static>;
pub trait ErasedEditor: 'static {
    fn text(&self, cx: &App) -> String;
    fn set_text(&self, text: &str, cx: &mut App);
    fn set_placeholder_text(&self, text: &str, cx: &mut App);
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    fn select_all(&self, window: &mut Window, cx: &mut App);
    fn subscribe(
        &self,
        callback: ErasedEditorEventHandler,
        window: &mut Window,
        cx: &mut App,
    ) -> Subscription;
    fn render(&self) -> AnyElement;
}

type CreateEditor = dyn Fn(&mut App) -> Arc<dyn ErasedEditor>;

/// 当前应用的单行编辑器工厂，与应用共享语言注册表的生命周期。
pub struct EditorFactory(Rc<CreateEditor>);

impl gpui::Global for EditorFactory {}

impl EditorFactory {
    pub fn register(cx: &mut App, create: impl Fn(&mut App) -> Arc<dyn ErasedEditor> + 'static) {
        cx.set_global(Self(Rc::new(create)));
    }

    pub fn create(cx: &mut App) -> Arc<dyn ErasedEditor> {
        let factory = cx
            .try_global::<Self>()
            .expect("创建输入框前必须调用 zcv_editor::init 注册编辑器工厂");
        let create = Rc::clone(&factory.0);
        create(cx)
    }
}

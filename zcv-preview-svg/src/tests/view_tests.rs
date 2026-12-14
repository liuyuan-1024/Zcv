use std::{path::PathBuf, sync::Arc};

use gpui::{Entity, TestAppContext, px, size};
use zcv_editor::Editor;
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::{FileDiskState, FileHandle, LanguageRegistry};
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;

use super::*;
use zcv_settings::{SettingsStore, UserSettings};

/// 无事件监听器：避免真实 OS 监听线程在测试调度器上投递事件。
struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn test_project(cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| {
        Project::empty_with_watcher(Arc::new(LanguageRegistry::new()), Arc::new(TestWatcher), cx)
    })
}

#[test]
fn small_svg_gets_a_readable_initial_display_size() {
    let expected_scale = (SVG_PREVIEW_MIN_DISPLAY_EDGE / 16.).max(1.);
    assert_eq!(
        svg_display_scale(size(px(16.), px(16.)), 1.),
        expected_scale
    );
    assert_eq!(svg_display_scale(size(px(512.), px(256.)), 1.), 1.);
}

#[test]
fn zooming_out_keeps_the_base_raster_resolution() {
    assert_eq!(svg_raster_scale(0.8), 1.);
    assert_eq!(svg_raster_scale(1.), 1.);
    assert_eq!(svg_raster_scale(1.5), 1.5);
}

#[gpui::test]
fn preview_starts_loading_and_installs_background_result(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    editor.update(cx, |editor, cx| {
        editor.set_text(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"/>"#,
            cx,
        );
        editor
            .multi_buffer()
            .read(cx)
            .singleton_source()
            .expect("测试应为单文件文档")
            .update(cx, |buffer, cx| {
                buffer.file_updated(
                    FileHandle::new(PathBuf::from("icon.svg"), FileDiskState::Historic),
                    cx,
                )
            });
    });
    let multi_buffer = cx.read_entity(&editor, |editor, _| editor.multi_buffer());
    let project = test_project(cx);
    let view = cx.new(|cx| {
        SvgPreviewView::new(
            PreviewDocument {
                path: PathBuf::from("icon.svg"),
                source_item: Box::new(editor),
                multi_buffer,
                open_path: None,
                project: project.clone(),
            },
            cx,
        )
    });

    cx.read_entity(&view, |view, _| {
        assert!(matches!(view.state, SvgPreviewState::Loading));
        assert!(view.render_task.is_none());
    });
    view.update(cx, |view, cx| view.start_render(1., cx));
    cx.read_entity(&view, |view, _| {
        assert!(matches!(view.state, SvgPreviewState::Loading));
        assert!(view.render_task.is_some());
    });
    cx.run_until_parked();
    cx.read_entity(&view, |view, _| {
        assert!(matches!(view.state, SvgPreviewState::Ready(_)));
        assert!(view.render_task.is_none());
    });
}

/// 预览保持独立 Item 身份，源码只通过 PreviewItem 关系访问。
#[gpui::test]
fn preview_keeps_its_identity_and_exposes_source_explicitly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    editor.update(cx, |editor, cx| {
        editor.set_text(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"/>"#,
            cx,
        );
        editor
            .multi_buffer()
            .read(cx)
            .singleton_source()
            .expect("测试应为单文件文档")
            .update(cx, |buffer, cx| {
                buffer.file_updated(
                    FileHandle::new(PathBuf::from("icon.svg"), FileDiskState::Historic),
                    cx,
                )
            });
    });
    let multi_buffer = cx.read_entity(&editor, |editor, _| editor.multi_buffer());
    let project = test_project(cx);
    let view = cx.new(|cx| {
        SvgPreviewView::new(
            PreviewDocument {
                path: PathBuf::from("icon.svg"),
                source_item: Box::new(editor),
                multi_buffer,
                open_path: None,
                project: project.clone(),
            },
            cx,
        )
    });
    let item_id = view.entity_id();
    let handle: Box<dyn zcv_workspace::ItemHandle> = Box::new(view);
    cx.read(|cx| {
        assert!(handle.act_as::<Editor>(cx).is_none());
        let exposed = handle
            .as_preview_item(cx)
            .expect("预览应暴露预览身份")
            .source_item(cx)
            .act_as::<Editor>(cx)
            .expect("源码 Item 应为编辑器");
        assert_ne!(
            exposed.entity_id(),
            item_id,
            "预览暴露的是源码编辑器，自身不是编辑器 Item"
        );
    });
}

#[gpui::test]
fn preview_follows_source_location_and_dirty_state_without_duplicate_events(
    cx: &mut TestAppContext,
) {
    use std::{cell::RefCell, rc::Rc};
    use zcv_multi_buffer::MultiBuffer;
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    std::fs::create_dir(root.join("assets")).unwrap();
    let old = root.join("old.svg");
    let new = root.join("assets/new.svg");
    std::fs::write(
        &old,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"/>"#,
    )
    .unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let source = project
        .update(cx, |project, cx| project.open_buffer(&old, cx))
        .unwrap();
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi_buffer.clone(), cx));
    let view = cx.new(|cx| {
        SvgPreviewView::new(
            PreviewDocument {
                path: old.clone(),
                source_item: Box::new(editor.clone()),
                multi_buffer,
                open_path: None,
                project: project.clone(),
            },
            cx,
        )
    });
    view.update(cx, |view, cx| view.start_render(1.5, cx));
    cx.run_until_parked();
    let events = Rc::new(RefCell::new(Vec::new()));
    let observed = events.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &ItemEvent, _| {
            observed.borrow_mut().push(event.clone())
        })
    });
    project
        .update(cx, |project, cx| project.move_path(&old, &new, false, cx))
        .unwrap();
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.item_path(cx), Some(new.clone()));
        assert_eq!(view.resources_dir(cx).as_deref(), new.parent());
        assert_eq!(view.requested_scale, Some(1.5));
        assert!(matches!(view.state, SvgPreviewState::Ready(_)));
    });
    assert_eq!(
        *events.borrow(),
        vec![
            ItemEvent::PathChanged,
            ItemEvent::UpdateBreadcrumbs,
            ItemEvent::UpdateTab,
        ]
    );
    events.borrow_mut().clear();
    editor.update(cx, |editor, cx| {
        editor.set_text(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="8"/>"#,
            cx,
        )
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, cx| view.is_dirty(cx)));
    let events = events.borrow();
    assert_eq!(events.len(), 2, "编辑和脏状态通知应各转发一次");
    assert!(events.contains(&ItemEvent::Edit));
    assert!(events.contains(&ItemEvent::UpdateTab));
}

use std::{path::PathBuf, sync::Arc};

use gpui::{Entity, TestAppContext};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_workspace::{ItemProvider, SerializedPaneItem};

use crate::image::provider::ImageProvider;

use super::*;

struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn watch(&self, _latency: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn test_project(cx: &mut TestAppContext) -> Entity<Project> {
    cx.set_global(zcv_settings::SettingsStore::new(
        zcv_settings::UserSettings::default(),
    ));
    cx.new(|cx| {
        Project::empty_with_watcher(Arc::new(LanguageRegistry::new()), Arc::new(TestWatcher), cx)
    })
}

fn write_non_canonical(dir: &Path, name: &str, bytes: &[u8]) -> (PathBuf, PathBuf) {
    let raw = dir.join(name);
    std::fs::write(&raw, bytes).expect("应写入测试图片");
    let canonical = AbsolutePathBuf::canonicalize(&raw)
        .expect("应规范化图片路径")
        .into_path_buf();
    let requested = if cfg!(windows) {
        PathBuf::from(format!(r"\\?\{}", canonical.display()))
    } else {
        canonical
            .parent()
            .unwrap()
            .join(".")
            .join(canonical.file_name().unwrap())
    };
    (canonical, requested)
}

#[gpui::test]
async fn image_preview_loads_png_and_provides_breadcrumbs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("应创建临时目录");
    let png = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let (path, requested) = write_non_canonical(dir.path(), "pixel.png", &png);
    let project = test_project(cx);

    let file = cx
        .update(|cx| ImageProvider.load(requested, project.clone(), cx))
        .await
        .expect("文件工厂应加载图片");
    assert_eq!(file.path(), path.as_path());
    let item = cx.update(|cx| file.build(cx));
    let view = cx.read(|cx| {
        assert!(item.as_preview_item(cx).is_none());
        assert_eq!(
            item.serialized_pane_item(cx),
            Some(SerializedPaneItem::File(path))
        );
        item.act_as::<ImagePreviewView>(cx).expect("应创建图片视图")
    });
    cx.run_until_parked();
    cx.read_entity(&view, |v, cx| {
        assert!(
            v.image.read(cx).image().is_some(),
            "后台加载完成后应持有解码后的图片"
        );
    });

    // 无源码 Item 时仍提供文件身份与面包屑。
    let (icon_path, icon_req) = write_non_canonical(dir.path(), "icon.png", &[]);
    let image = project
        .update(cx, |p, cx| p.open_image(&icon_req, cx))
        .unwrap();
    let icon_view = cx.new(|cx| ImagePreviewView::new(image, cx));
    cx.read(|cx| {
        assert!(icon_view.read(cx).as_preview_item(&icon_view, cx).is_none());
        assert_eq!(
            icon_view.read(cx).serialized_pane_item(cx),
            Some(SerializedPaneItem::File(icon_path)),
        );
        let (segments, _) = icon_view
            .read(cx)
            .breadcrumbs(Some(Path::new("assets/icon.png")), cx)
            .expect("图片应提供文件面包屑");
        let segments: Vec<_> = segments.into_iter().map(|s| s.to_string()).collect();
        assert_eq!(segments, ["assets", "icon.png"]);
    });
}

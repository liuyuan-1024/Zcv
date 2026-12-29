use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Entity, Task};
use zcv_project::{Project, image_format_for_path};
use zcv_workspace::{ItemProvider, LoadedFile};

use crate::image::view::ImagePreviewView;

pub(crate) struct ImageProvider;

impl ItemProvider for ImageProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        image_format_for_path(path).is_some()
    }

    fn load(
        &self,
        path: PathBuf,
        project: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>> {
        let image = match project.update(cx, |project, cx| project.open_image(&path, cx)) {
            Ok(image) => image,
            Err(error) => return Task::ready(Err(error)),
        };
        let path = image.read(cx).path().to_path_buf();
        Task::ready(Ok(LoadedFile::new(path, move |cx| {
            Box::new(cx.new(|cx| ImagePreviewView::new(image, cx)))
        })))
    }
}

#[cfg(test)]
#[path = "tests/provider_tests.rs"]
mod tests;

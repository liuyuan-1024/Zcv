use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Entity, Task};
use zcv_project::{Project, image_format_for_path};
use zcv_workspace::{ItemHandle, ItemProvider};

use crate::view::ImagePreviewView;

pub(crate) struct ImageProvider;

impl ItemProvider for ImageProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        image_format_for_path(path).is_some()
    }

    fn open_item(
        &self,
        path: PathBuf,
        project: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let view = cx.new(|cx| ImagePreviewView::new(path, project, cx));
        Task::ready(Ok(Box::new(view)))
    }
}

#[cfg(test)]
#[path = "test/provider_tests.rs"]
mod tests;

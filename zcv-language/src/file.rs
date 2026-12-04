//! 文档关联的不可变文件元数据；本地文件由项目边界发布，历史来源不参与磁盘写入。

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use zcv_path::{DisplayPath, ProjectPath};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDiskState {
    Present {
        modified: Option<SystemTime>,
        size: u64,
    },
    Deleted,
    Historic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHandle {
    path: Arc<PathBuf>,
    disk_state: FileDiskState,
    project_location: Option<(ProjectPath, DisplayPath)>,
}

impl FileHandle {
    pub fn new(path: PathBuf, disk_state: FileDiskState) -> Self {
        Self {
            path: Arc::new(path),
            disk_state,
            project_location: None,
        }
    }

    pub fn with_project_location(mut self, location: Option<(ProjectPath, DisplayPath)>) -> Self {
        self.project_location = location;
        self
    }
    pub fn project_path(&self) -> Option<&ProjectPath> {
        self.project_location.as_ref().map(|(path, _)| path)
    }
    pub fn display_path(&self) -> Option<&DisplayPath> {
        self.project_location.as_ref().map(|(_, path)| path)
    }

    pub fn relocated(&self, path: PathBuf) -> Self {
        Self {
            path: Arc::new(path),
            ..self.clone()
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn disk_state(&self) -> FileDiskState {
        self.disk_state
    }
}

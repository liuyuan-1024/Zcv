//! 工作区布局状态的轻量持久化后端。
//!
//! 键控与写盘复用 persistence 共享原语，与窗口边界保持同一项目身份。

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, ensure};
use gpui::App;
use serde::{Deserialize, Serialize};

use crate::{WorkspaceStorage, dock::DockStructure, persistence};

pub(crate) const LAYOUT_VERSION: u32 = 7;

/// 版本信封独立于布局正文，淘汰旧记录时不解析已经废弃的内部类型。
#[derive(Deserialize)]
struct LayoutHeader {
    version: u32,
}

/// 可持久化的 Pane 标签类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerializedPaneItem {
    File(PathBuf),
    Preview(PathBuf),
    /// 由具体 Item 重新构建的非文件标签。
    Custom {
        kind: String,
        state: serde_json::Value,
    },
}

/// 中心 Pane 的固定标签快照；临时标签不写入布局。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SerializedPane {
    pub(crate) items: Vec<SerializedPaneItem>,
    pub(crate) active_item: Option<usize>,
}

/// 分屏轴方向的可持久化表示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SerializedAxis {
    Horizontal,
    Vertical,
}

impl From<gpui::Axis> for SerializedAxis {
    fn from(axis: gpui::Axis) -> Self {
        match axis {
            gpui::Axis::Horizontal => Self::Horizontal,
            gpui::Axis::Vertical => Self::Vertical,
        }
    }
}

impl From<SerializedAxis> for gpui::Axis {
    fn from(axis: SerializedAxis) -> Self {
        match axis {
            SerializedAxis::Horizontal => Self::Horizontal,
            SerializedAxis::Vertical => Self::Vertical,
        }
    }
}

/// 中心分屏树的持久化快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum SerializedPaneGroup {
    Pane(SerializedPane),
    Axis {
        axis: SerializedAxis,
        members: Vec<SerializedPaneGroup>,
        flexes: Vec<f32>,
    },
}

impl Default for SerializedPaneGroup {
    fn default() -> Self {
        Self::Pane(SerializedPane::default())
    }
}

impl SerializedPaneGroup {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Pane(pane) => {
                ensure!(
                    pane.active_item
                        .is_none_or(|index| index < pane.items.len()),
                    "工作区布局的活动标签索引越界"
                );
                Ok(())
            }
            Self::Axis {
                members, flexes, ..
            } => {
                ensure!(!members.is_empty(), "工作区布局的分屏轴不能为空");
                ensure!(
                    flexes.is_empty() || flexes.len() == members.len(),
                    "工作区布局的分屏比例长度不匹配"
                );
                for member in members {
                    member.validate()?;
                }
                Ok(())
            }
        }
    }
}

/// 面板自持状态（面板经 `Panel::serialized_state` 提供，如终端会话列表）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct PanelState {
    /// 面板持久化标识（persistent_name）。
    pub(crate) name: String,
    /// 面板自定义序列化数据。
    pub(crate) data: serde_json::Value,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct WorkspaceLayout {
    pub(crate) version: u32,
    pub(crate) docks: DockStructure,
    pub(crate) center: SerializedPaneGroup,
    pub(crate) panels: Vec<PanelState>,
}

pub(crate) fn directory(cx: &App) -> PathBuf {
    WorkspaceStorage::directory(cx).join("workspaces")
}

pub(crate) fn path_in(directory: &Path, roots: &[PathBuf]) -> PathBuf {
    directory.join(format!("{}.json", persistence::workspace_identity(roots)))
}

/// 不存在或旧版本的记录使用初始布局；读取失败、格式损坏及较新版本必须保留原记录。
pub(crate) fn load(path: &Path) -> Result<Option<WorkspaceLayout>> {
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("读取工作区布局失败"),
    };
    let header: LayoutHeader =
        serde_json::from_slice(&content).context("读取工作区布局版本失败")?;
    if header.version < LAYOUT_VERSION {
        return Ok(None);
    }
    ensure!(
        header.version == LAYOUT_VERSION,
        "该布局由较新版本的应用创建（布局版本 {}，当前支持 {}）",
        header.version,
        LAYOUT_VERSION
    );
    let layout: WorkspaceLayout = serde_json::from_slice(&content).context("解析工作区布局失败")?;
    layout.center.validate()?;
    Ok(Some(layout))
}

pub(crate) fn save(path: &Path, layout: &WorkspaceLayout) -> Result<()> {
    let content = serde_json::to_vec_pretty(layout)?;
    zcv_atomic_file::atomic_write(path, &content, None)
}

#[cfg(test)]
#[path = "tests/layout_state_tests.rs"]
mod tests;

//! 历史材料维护独立于当前日志写入，由应用在后台显式调用。
use crate::{
    Policy,
    session::{ClosedSession, MaintenanceSession},
};
use anyhow::{Context as _, Result};
use std::{
    fs::{self, DirEntry, File, Metadata, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

fn maintenance_lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("maintenance.lock"))
        .with_context(|| {
            format!(
                "打开日志维护锁失败：{}",
                root.join("maintenance.lock").display()
            )
        })?;
    file.lock()
        .with_context(|| format!("取得日志维护锁失败：{}", root.display()))?;
    Ok(file)
}

/// 清理已结束会话的材料；日志与事故预算分开，最近事故始终保留。
pub fn cleanup(root: &Path, policy: &Policy) -> Result<()> {
    let _maintenance = maintenance_lock(root)?;
    let mut inventory = Inventory::default();
    let mut closed = Vec::new();

    for entry in
        fs::read_dir(root).with_context(|| format!("读取日志根目录失败：{}", root.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        match MaintenanceSession::inspect(entry.path())? {
            Some(MaintenanceSession::Active(directory)) => inventory.scan(&directory, true)?,
            Some(MaintenanceSession::Closed(session)) => {
                inventory.scan(session.directory(), false)?;
                closed.push(session);
            }
            None => {}
        }
    }

    inventory.prune(policy)?;
    for session in closed {
        reclaim_if_empty(session)?;
    }
    Ok(())
}

#[derive(Default)]
struct Inventory {
    logs: Materials,
    incidents: Materials,
    latest_active_incident: Option<SystemTime>,
}

impl Inventory {
    fn scan(&mut self, directory: &Path, active: bool) -> Result<()> {
        for entry in fs::read_dir(directory)
            .with_context(|| format!("读取日志会话目录失败：{}", directory.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "log") {
                let Some(meta) = material_metadata(&entry, active)? else {
                    continue;
                };
                self.logs.record(path, meta.len(), meta.modified()?, active);
            } else if entry.file_name() == "incident"
                && entry.file_type()?.is_dir()
                && has_incident(&path)?
            {
                let Some(meta) = material_metadata(&entry, active)? else {
                    continue;
                };
                let time = meta.modified()?;
                let size = tree_size(&path, active)?;
                self.incidents.record(path, size, time, active);
                if active {
                    self.latest_active_incident = self.latest_active_incident.max(Some(time));
                }
            }
        }
        Ok(())
    }

    fn prune(self, policy: &Policy) -> Result<()> {
        let now = SystemTime::now();
        let keep_latest = self.latest_active_incident.is_none_or(|active| {
            self.incidents
                .history
                .iter()
                .any(|entry| entry.modified > active)
        });
        let logs = self
            .logs
            .expired(policy.log_budget_bytes, policy.log_days, now, false);
        let incidents = self.incidents.expired(
            policy.crash_budget_bytes,
            policy.crash_days,
            now,
            keep_latest,
        );

        for path in logs {
            fs::remove_file(&path)
                .with_context(|| format!("删除过期日志文件失败：{}", path.display()))?;
        }
        for path in incidents {
            fs::remove_dir_all(&path)
                .with_context(|| format!("删除过期事故材料失败：{}", path.display()))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Materials {
    active_bytes: u64,
    history: Vec<Material>,
}

struct Material {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

impl Materials {
    fn record(&mut self, path: PathBuf, size: u64, modified: SystemTime, active: bool) {
        if active {
            self.active_bytes += size;
        } else {
            self.history.push(Material {
                path,
                size,
                modified,
            });
        }
    }

    fn expired(
        mut self,
        budget: u64,
        days: u32,
        now: SystemTime,
        keep_latest: bool,
    ) -> impl Iterator<Item = PathBuf> {
        self.history.sort_unstable_by(|a, b| {
            a.modified
                .cmp(&b.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        let budget = budget.saturating_sub(self.active_bytes);
        let mut total: u64 = self.history.iter().map(|entry| entry.size).sum();
        if keep_latest {
            self.history.pop();
        }
        let lifetime = Duration::from_secs(u64::from(days) * 86400);
        self.history.into_iter().filter_map(move |entry| {
            let age = now.duration_since(entry.modified).unwrap_or(Duration::ZERO);
            if total > budget || age > lifetime {
                total -= entry.size;
                Some(entry.path)
            } else {
                None
            }
        })
    }
}

fn reclaim_if_empty(session: ClosedSession) -> Result<()> {
    let directory = session.directory();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("读取日志会话目录失败：{}", directory.display()))?
    {
        if entry?.path().extension().is_some_and(|ext| ext == "log") {
            return Ok(());
        }
    }
    if !has_incident(&directory.join("incident"))? {
        session.reclaim()?;
    }
    Ok(())
}

fn has_incident(directory: &Path) -> Result<bool> {
    for name in [
        "panic.txt",
        "dump.dmp",
        "dump.dmp.partial",
        "摘要.txt",
        "摘要.txt.partial",
    ] {
        match fs::metadata(directory.join(name)) {
            Ok(metadata) if metadata.len() > 0 => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("检查事故材料失败：{}", directory.join(name).display())
                });
            }
        }
    }
    Ok(false)
}
fn tree_size(path: &Path, active: bool) -> Result<u64> {
    let mut size = 0;
    let mut directories = vec![path.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(&directory)
            .with_context(|| format!("读取诊断材料目录失败：{}", directory.display()))?
        {
            let entry = entry?;
            let Some(meta) = material_metadata(&entry, active)? else {
                continue;
            };
            if meta.is_dir() {
                directories.push(entry.path());
            } else {
                size += meta.len();
            }
        }
    }
    Ok(size)
}

fn material_metadata(entry: &DirEntry, active: bool) -> Result<Option<Metadata>> {
    match entry.metadata() {
        Ok(meta) => Ok(Some(meta)),
        // 日志轮转和事故发布可能移除活跃会话中刚枚举到的路径。
        Err(error) if active && error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error)
            .with_context(|| format!("读取诊断材料元数据失败：{}", entry.path().display())),
    }
}

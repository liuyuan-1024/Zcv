//! 历史材料维护独立于当前日志写入，由应用在后台显式调用。
use crate::{Policy, SessionLease};
use anyhow::{Context as _, Result};
use std::{
    fs::{self, File, OpenOptions},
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

/// 清理非活跃会话；日志与事故预算分开，最近事故始终保留。
pub fn cleanup(root: &Path, policy: &Policy) -> Result<()> {
    let _maintenance = maintenance_lock(root)?;
    let mut sessions = Vec::new();
    let mut active_logs = 0u64;
    let mut active_crashes = 0u64;
    let mut latest_active_incident = None;
    for entry in
        fs::read_dir(root).with_context(|| format!("读取日志根目录失败：{}", root.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let directory = entry.path();
        if directory
            .join("retired")
            .try_exists()
            .with_context(|| format!("检查已撤销会话失败：{}", directory.display()))?
        {
            if let Some(lease) = SessionLease::acquire(&directory)? {
                withdraw_manifest(&directory)?;
                drop(lease);
                fs::remove_dir_all(&directory)
                    .with_context(|| format!("回收已撤销会话失败：{}", directory.display()))?;
            }
            continue;
        }
        // session.json 是发布标记；创建者在发布前已经持有共享保护。
        match fs::metadata(directory.join("session.json")) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("检查会话发布状态失败：{}", directory.display()));
            }
        }

        let Some(lease) = SessionLease::acquire(&directory)? else {
            for entry in fs::read_dir(&directory)
                .with_context(|| format!("读取日志会话目录失败：{}", directory.display()))?
            {
                let entry = entry?;
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "log")
                {
                    active_logs += entry
                        .metadata()
                        .with_context(|| {
                            format!("读取诊断材料元数据失败：{}", entry.path().display())
                        })?
                        .len();
                } else if entry.file_name() == "incident" && has_incident(&entry.path())? {
                    active_crashes += tree_size(&entry.path())?;
                    let time = entry
                        .metadata()
                        .with_context(|| {
                            format!("读取诊断材料元数据失败：{}", entry.path().display())
                        })?
                        .modified()?;
                    latest_active_incident = Some(
                        latest_active_incident
                            .map_or(time, |previous: SystemTime| previous.max(time)),
                    );
                }
            }
            continue;
        };
        sessions.push((directory, lease));
    }
    let mut logs = Vec::new();
    let mut crashes = Vec::new();
    for (directory, _) in &sessions {
        for entry in fs::read_dir(directory)
            .with_context(|| format!("读取诊断材料目录失败：{}", directory.display()))?
        {
            let entry = entry?;
            let meta = entry
                .metadata()
                .with_context(|| format!("读取诊断材料元数据失败：{}", entry.path().display()))?;
            if entry.file_name() == "incident" && meta.is_dir() && has_incident(&entry.path())? {
                crashes.push((entry.path(), tree_size(&entry.path())?, meta.modified()?));
            } else if entry.path().extension().is_some_and(|ext| ext == "log") {
                logs.push((entry.path(), meta.len(), meta.modified()?));
            }
        }
    }
    let keep_latest = latest_active_incident
        .is_none_or(|active| crashes.iter().any(|(_, _, time)| *time > active));
    prune_materials(
        logs,
        policy.log_budget_bytes.saturating_sub(active_logs),
        policy.log_days,
        false,
    )?;
    prune_materials(
        crashes,
        policy.crash_budget_bytes.saturating_sub(active_crashes),
        policy.crash_days,
        keep_latest,
    )?;
    for (directory, lease) in sessions {
        let has_logs = fs::read_dir(&directory)
            .with_context(|| format!("读取日志会话目录失败：{}", directory.display()))?
            .collect::<std::io::Result<Vec<_>>>()?
            .iter()
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "log"));
        if !has_logs && !has_incident(&directory.join("incident"))? {
            // 先记录不可逆的回收状态并撤销发布，再关闭会话句柄和删除目录。
            // 加入者在共享锁内检查发布和回收状态，不依赖全局维护锁。
            crate::create_file(&directory.join("retired"))?;
            withdraw_manifest(&directory)?;
            drop(lease);
            fs::remove_dir_all(&directory)
                .with_context(|| format!("回收日志会话失败：{}", directory.display()))?;
        }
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
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("检查事故材料失败：{}", directory.join(name).display())
                });
            }
        }
    }
    Ok(false)
}
fn tree_size(path: &Path) -> Result<u64> {
    let mut size = 0;
    for entry in
        fs::read_dir(path).with_context(|| format!("读取诊断材料目录失败：{}", path.display()))?
    {
        let entry = entry?;
        let meta = entry
            .metadata()
            .with_context(|| format!("读取诊断材料元数据失败：{}", entry.path().display()))?;
        size += if meta.is_dir() {
            tree_size(&entry.path())?
        } else {
            meta.len()
        };
    }
    Ok(size)
}
fn prune_materials(
    mut entries: Vec<(PathBuf, u64, SystemTime)>,
    budget: u64,
    days: u32,
    keep_latest: bool,
) -> Result<()> {
    entries.sort_by_key(|(_, _, time)| *time);
    let last = entries.last().map(|(path, _, _)| path.clone());
    let mut total: u64 = entries.iter().map(|(_, size, _)| size).sum();
    for (path, size, time) in entries {
        if keep_latest && Some(&path) == last.as_ref() {
            continue;
        }
        if total > budget
            || time.elapsed().unwrap_or(Duration::ZERO)
                > Duration::from_secs(u64::from(days) * 86400)
        {
            if path.is_dir() {
                fs::remove_dir_all(&path)
                    .with_context(|| format!("删除过期事故材料失败：{}", path.display()))?;
            } else {
                fs::remove_file(&path)
                    .with_context(|| format!("删除过期日志文件失败：{}", path.display()))?;
            }
            total -= size;
        }
    }
    Ok(())
}

fn withdraw_manifest(directory: &Path) -> Result<()> {
    let manifest = directory.join("session.json");
    match fs::remove_file(&manifest) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("撤销会话发布失败：{}", manifest.display()))
        }
    }
}

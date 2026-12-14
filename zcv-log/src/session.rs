//! 会话先取得保护再发布身份；历史维护不参与会话创建和加入。
use crate::{create_file, platform};
use anyhow::{Context as _, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 文件锁随句柄释放；清理者不依赖 PID 猜测会话是否活跃。
pub struct SessionLease {
    _file: File,
}
impl SessionLease {
    pub fn protect(directory: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.join("active.lock"))
            .with_context(|| format!("打开已发布会话保护文件失败：{}", directory.display()))?;
        file.try_lock_shared().with_context(|| {
            format!(
                "加入会话失败，会话正在回收或不可访问：{}",
                directory.display()
            )
        })?;
        // 迟到的采集器可能在维护释放独占锁后才取得共享锁。
        for marker in ["closed", "retired"] {
            ensure!(
                !has_marker(directory, marker)?,
                "会话已经结束：{}",
                directory.display()
            );
        }
        fs::metadata(directory.join("session.json"))
            .with_context(|| format!("会话尚未发布或已经回收：{}", directory.display()))?;
        Ok(Self { _file: file })
    }
    fn create(directory: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("active.lock"))
            .with_context(|| {
                format!(
                    "打开会话保护文件失败：{}",
                    directory.join("active.lock").display()
                )
            })?;
        file.lock_shared()
            .with_context(|| format!("取得会话共享锁失败：{}", directory.display()))?;
        Ok(Self { _file: file })
    }
    fn acquire(directory: &Path) -> Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("active.lock"))
            .with_context(|| {
                format!(
                    "打开会话保护文件失败：{}",
                    directory.join("active.lock").display()
                )
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(error).context("取得会话清理锁失败"),
        }
    }
}

pub(super) enum MaintenanceSession {
    Active(PathBuf),
    Closed(ClosedSession),
}

impl MaintenanceSession {
    /// 调用方持有根维护锁，串行推进历史会话的生命周期。
    pub(super) fn inspect(directory: PathBuf) -> Result<Option<Self>> {
        if has_marker(&directory, "retired")? {
            if let Some(lease) = SessionLease::acquire(&directory)? {
                withdraw_manifest(&directory)?;
                drop(lease);
                remove_session(&directory)?;
            }
            return Ok(None);
        }
        if !has_marker(&directory, "session.json")? {
            return Ok(None);
        }
        if !has_marker(&directory, "closed")? {
            let Some(_lease) = SessionLease::acquire(&directory)? else {
                return Ok(Some(Self::Active(directory)));
            };
            create_file(&directory.join("closed"))?;
        }
        Ok(Some(Self::Closed(ClosedSession(directory))))
    }
}

/// 会话结束后，只有持有根维护锁的维护者可以修改其材料。
pub(super) struct ClosedSession(PathBuf);

impl ClosedSession {
    pub(super) fn directory(&self) -> &Path {
        &self.0
    }

    pub(super) fn reclaim(self) -> Result<()> {
        create_file(&self.0.join("retired"))?;
        withdraw_manifest(&self.0)?;
        remove_session(&self.0)
    }
}

fn has_marker(directory: &Path, name: &str) -> Result<bool> {
    let path = directory.join(name);
    path.try_exists()
        .with_context(|| format!("检查会话标记失败：{}", path.display()))
}

fn withdraw_manifest(directory: &Path) -> Result<()> {
    let manifest = directory.join("session.json");
    match fs::remove_file(&manifest) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("撤销会话发布失败：{}", manifest.display()))
        }
    }
}

fn remove_session(directory: &Path) -> Result<()> {
    fs::remove_dir_all(directory)
        .with_context(|| format!("回收日志会话失败：{}", directory.display()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub process_id: u32,
    pub id: String,
    pub version: String,
    pub commit: String,
    pub build: String,
    pub os: String,
    pub arch: String,
}
impl Session {
    pub fn new(version: &str, commit: &str, build: &str) -> Self {
        let now = Utc::now();
        let process_id = std::process::id();
        Self {
            process_id,
            id: format!(
                "{}-{process_id}-{}",
                now.format("%Y%m%dT%H%M%S"),
                now.timestamp_subsec_nanos()
            ),
            version: version.into(),
            commit: commit.into(),
            build: build.into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        }
    }
}

/// 准备身份、目录与保护；日志与采集器共享同一个会话生命周期。
#[derive(Clone)]
pub struct PreparedSession {
    pub(super) directory: PathBuf,
    pub(super) lease: Arc<SessionLease>,
}
impl PreparedSession {
    pub fn new(root: &Path, session: &Session) -> Result<Self> {
        fs::create_dir_all(root)
            .with_context(|| format!("创建日志根目录失败：{}", root.display()))?;
        let directory = root.join(&session.id);
        platform::create_directory(&directory)
            .with_context(|| format!("创建独立日志会话失败：{}", directory.display()))?;
        let lease = Arc::new(SessionLease::create(&directory)?);
        let mut manifest = create_file(&directory.join("session.json"))?;
        serde_json::to_writer_pretty(&mut manifest, session)?;
        manifest
            .sync_all()
            .with_context(|| format!("同步会话身份失败：{}", directory.display()))?;
        Ok(Self { directory, lease })
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

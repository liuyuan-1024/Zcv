//! Zcv 自动更新的可信清单、产物校验与跨进程事务协议。
//!
//! 应用进程负责下载并验证更新；`zcv-update-helper` 只消费已经验证的事务，
//! 在应用退出后完成原子切换。
//! 该 crate 不持有 GPUI 状态，也不决定检查策略。

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read as _},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, ensure};
use async_zip::base::read::mem::ZipFileReader;
use base64::Engine as _;
use ring::{digest, signature};
pub use semver::Version;
use serde::{Deserialize, Serialize};
mod helper;
mod platform;

pub use helper::run_helper;
pub use platform::{UpdateInstallation, prepare_helper, verify_app};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
const TRANSACTION_SCHEMA_VERSION: u32 = 2;
pub const STABLE_CHANNEL: &str = "stable";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReleaseManifest {
    pub schema_version: u32,
    pub channel: String,
    pub version: Version,
    pub published_at: String,
    pub assets: BTreeMap<String, ReleaseAsset>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedRelease {
    pub version: Version,
    pub asset: ReleaseAsset,
}

impl ReleaseManifest {
    pub fn select_newer_release(
        &self,
        current_version: &Version,
        platform: &str,
    ) -> Result<Option<SelectedRelease>> {
        ensure!(
            self.schema_version == MANIFEST_SCHEMA_VERSION,
            "不支持更新清单 schema_version {}",
            self.schema_version
        );
        ensure!(self.channel == STABLE_CHANNEL, "更新清单不是 stable 通道");
        ensure!(!self.published_at.trim().is_empty(), "更新清单缺少发布时间");
        if self.version <= *current_version {
            return Ok(None);
        }

        let asset = self
            .assets
            .get(platform)
            .with_context(|| format!("更新清单缺少平台产物 {platform}"))?
            .clone();
        validate_asset(&asset)?;
        Ok(Some(SelectedRelease {
            version: self.version.clone(),
            asset,
        }))
    }
}

fn validate_asset(asset: &ReleaseAsset) -> Result<()> {
    ensure!(
        asset.url.starts_with("https://"),
        "更新产物必须使用 HTTPS 地址"
    );
    ensure!(asset.size > 0, "更新产物大小必须大于零");
    ensure!(asset.sha256.len() == 64, "更新产物 SHA-256 长度无效");
    ensure!(
        asset
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "更新产物 SHA-256 必须是小写十六进制"
    );
    Ok(())
}

pub fn verify_and_parse_manifest(
    manifest_bytes: &[u8],
    signature_base64: &[u8],
    public_key_base64: &str,
) -> Result<ReleaseManifest> {
    let public_key = base64::engine::general_purpose::STANDARD
        .decode(public_key_base64.trim())
        .context("更新公钥不是合法 Base64")?;
    ensure!(public_key.len() == 32, "更新公钥长度无效");
    let signature = base64::engine::general_purpose::STANDARD
        .decode(
            std::str::from_utf8(signature_base64)
                .context("更新清单签名不是 UTF-8")?
                .trim(),
        )
        .context("更新清单签名不是合法 Base64")?;
    signature::UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(manifest_bytes, &signature)
        .map_err(|_| anyhow::anyhow!("更新清单签名验证失败"))?;
    serde_json::from_slice(manifest_bytes).context("更新清单不是合法 JSON")
}

fn digest_hex(digest: digest::Digest) -> String {
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("无法打开更新产物 {}", path.display()))?;
    let mut context = digest::Context::new(&digest::SHA256);
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("无法读取更新产物 {}", path.display()))?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    Ok(digest_hex(context.finish()))
}

/// 流式下载的完整性校验器：边接收边约束大小上限，结束时校验精确大小与 SHA-256。
pub struct DownloadVerifier<'a> {
    asset: &'a ReleaseAsset,
    context: digest::Context,
    downloaded: u64,
}

impl<'a> DownloadVerifier<'a> {
    pub fn new(asset: &'a ReleaseAsset) -> Self {
        Self {
            asset,
            context: digest::Context::new(&digest::SHA256),
            downloaded: 0,
        }
    }

    /// 喂入一段下载数据，返回当前累计下载字节数；超出清单声明大小时立即失败。
    pub fn update(&mut self, chunk: &[u8]) -> Result<u64> {
        self.downloaded = self
            .downloaded
            .checked_add(chunk.len() as u64)
            .context("更新下载大小溢出")?;
        ensure!(
            self.downloaded <= self.asset.size,
            "更新下载超过清单声明大小"
        );
        self.context.update(chunk);
        Ok(self.downloaded)
    }

    /// 结束流式下载并校验最终大小与 SHA-256。
    pub fn finish(self) -> Result<()> {
        let actual = digest_hex(self.context.finish());
        verify_downloaded(self.downloaded, &actual, self.asset)
    }
}

pub fn verify_downloaded_asset(path: &Path, asset: &ReleaseAsset) -> Result<()> {
    let metadata =
        fs::metadata(path).with_context(|| format!("无法读取更新产物元数据 {}", path.display()))?;
    let actual = sha256_file(path)?;
    verify_downloaded(metadata.len(), &actual, asset)
}

/// 校验已计算的大小与 SHA-256 是否与清单产物一致。
///
/// 流式下载与落盘校验共用这一份不变量；`sha256` 必须是十六进制小写表示。
pub fn verify_downloaded(size: u64, sha256: &str, asset: &ReleaseAsset) -> Result<()> {
    ensure!(
        size == asset.size,
        "更新下载大小不匹配：预期 {} 字节，实际 {} 字节",
        asset.size,
        size
    );
    ensure!(sha256 == asset.sha256, "更新下载 SHA-256 不匹配");
    Ok(())
}

pub async fn extract_verified_archive(archive: &Path, destination: &Path) -> Result<PathBuf> {
    let bytes = smol::fs::read(archive)
        .await
        .with_context(|| format!("无法读取更新压缩包 {}", archive.display()))?;
    validate_archive(&bytes).await?;

    if smol::fs::metadata(destination).await.is_ok() {
        smol::fs::remove_dir_all(destination)
            .await
            .with_context(|| format!("无法清理旧暂存目录 {}", destination.display()))?;
    }
    smol::fs::create_dir_all(destination)
        .await
        .with_context(|| format!("无法创建暂存目录 {}", destination.display()))?;

    platform::extract_archive(archive, destination, bytes).await?;

    let app_path = destination.join(platform::APP_DIRECTORY_NAME);
    platform::validate_extracted_app(&app_path)?;
    Ok(app_path)
}

async fn validate_archive(bytes: &[u8]) -> Result<()> {
    let reader = ZipFileReader::new(bytes.to_vec())
        .await
        .context("更新产物不是合法 ZIP")?;
    ensure!(!reader.file().entries().is_empty(), "更新压缩包为空");
    let mut has_app = false;
    let mut total_uncompressed = 0_u64;
    for stored in reader.file().entries() {
        let entry = stored;
        let name = entry
            .filename()
            .as_str()
            .context("更新压缩包包含非 UTF-8 路径")?;
        validate_archive_entry_path(name)?;
        let app_name = platform::APP_DIRECTORY_NAME;
        has_app |= name == app_name || name.starts_with(&format!("{app_name}/"));
        total_uncompressed = total_uncompressed
            .checked_add(entry.uncompressed_size())
            .context("更新压缩包展开大小溢出")?;
        ensure!(
            total_uncompressed <= 2 * 1024 * 1024 * 1024,
            "更新压缩包展开后超过 2 GiB"
        );
        if let Some(mode) = entry.unix_permissions() {
            ensure!(mode & 0o170000 != 0o120000, "更新压缩包不允许符号链接");
        }
    }
    ensure!(has_app, "更新压缩包缺少应用目录");
    Ok(())
}

fn validate_archive_entry_path(name: &str) -> Result<()> {
    ensure!(!name.contains('\\'), "更新压缩包路径包含反斜杠");
    ensure!(!name.contains('\0'), "更新压缩包路径包含空字节");
    let path = Path::new(name);
    ensure!(!path.is_absolute(), "更新压缩包包含绝对路径");
    ensure!(
        path.components()
            .all(|component| matches!(component, Component::Normal(_))),
        "更新压缩包包含不安全路径 {name}"
    );
    let allowed = platform::archive_entry_is_allowed(name);
    ensure!(allowed, "更新压缩包包含意外顶层路径 {name}");
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct UpdateTransaction {
    pub schema_version: u32,
    pub id: String,
    pub from_version: Version,
    pub to_version: Version,
    pub install_path: PathBuf,
    pub staged_app_path: PathBuf,
    pub result_path: PathBuf,
}

impl UpdateTransaction {
    pub fn new(
        from_version: Version,
        to_version: Version,
        install_path: PathBuf,
        staged_app_path: PathBuf,
        result_path: PathBuf,
    ) -> Result<Self> {
        ensure!(to_version > from_version, "更新目标版本必须高于当前版本");
        ensure!(
            platform::is_application_directory(&install_path),
            "安装路径必须指向 Zcv 应用目录"
        );
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("系统时间早于 UNIX_EPOCH")?
            .as_nanos();
        Ok(Self {
            schema_version: TRANSACTION_SCHEMA_VERSION,
            id: format!("{}-{timestamp}", std::process::id()),
            from_version,
            to_version,
            install_path,
            staged_app_path,
            result_path,
        })
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == TRANSACTION_SCHEMA_VERSION,
            "不支持更新事务 schema_version {}",
            self.schema_version
        );
        ensure!(self.to_version > self.from_version, "更新事务版本顺序无效");
        ensure!(
            platform::is_application_directory(&self.install_path),
            "更新事务安装路径无效"
        );
        ensure!(
            platform::is_application_directory(&self.staged_app_path),
            "更新事务暂存路径无效"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateResultStatus {
    Applied,
    RolledBack,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct UpdateResult {
    pub transaction_id: String,
    pub from_version: Version,
    pub to_version: Version,
    pub status: UpdateResultStatus,
    pub error: Option<String>,
}

pub fn atomic_write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("JSON 路径没有父目录")?;
    fs::create_dir_all(parent).with_context(|| format!("无法创建目录 {}", parent.display()))?;
    let temporary = path.with_extension("json.tmp");
    let content = serde_json::to_vec_pretty(value).context("无法序列化 JSON")?;
    {
        let mut file = fs::File::create(&temporary)
            .with_context(|| format!("无法创建临时文件 {}", temporary.display()))?;
        io::Write::write_all(&mut file, &content)
            .with_context(|| format!("无法写入临时文件 {}", temporary.display()))?;
        file.sync_all()
            .with_context(|| format!("无法同步临时文件 {}", temporary.display()))?;
    }
    platform::replace_file(&temporary, path)
}

pub(crate) fn read_transaction(path: &Path) -> Result<UpdateTransaction> {
    let transaction: UpdateTransaction = serde_json::from_slice(
        &fs::read(path).with_context(|| format!("无法读取更新事务 {}", path.display()))?,
    )
    .context("更新事务不是合法 JSON")?;
    transaction.validate()?;
    Ok(transaction)
}

/// 更新确认文件名：与结果文件同目录，按事务 ID 区分。
pub(crate) fn acknowledgement_path(directory: &Path, transaction_id: &str) -> PathBuf {
    directory.join(format!("ack-{transaction_id}.json"))
}

/// 应用启动确认写入：校验路径属于当前事务后原子写入确认内容。
///
/// app 与 helper 共用同一路径契约；路径或命名不一致会在这里显式失败。
pub fn write_acknowledgement(
    directory: &Path,
    transaction_id: &str,
    ack_path: &Path,
) -> Result<()> {
    ensure!(
        ack_path == acknowledgement_path(directory, transaction_id),
        "更新确认路径与事务不匹配"
    );
    atomic_write_json(
        ack_path,
        &serde_json::json!({ "transaction_id": transaction_id }),
    )
    .with_context(|| format!("无法提交更新启动确认 {}", ack_path.display()))
}

/// 上一次更新结果的文件名（与事务确认文件同目录）。
const UPDATE_RESULT_FILE: &str = "last-result.json";

pub fn update_result_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join(UPDATE_RESULT_FILE)
}

/// 读取并消费上一次更新的落盘结果。
///
/// 返回 `Ok(None)` 表示没有待处理结果；读到结果后删除文件，保证只被消费一次。
pub fn take_update_result(updates_dir: &Path) -> Result<Option<UpdateResult>> {
    let path = update_result_path(updates_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("无法读取更新结果 {}", path.display()));
        }
    };
    let result: UpdateResult = serde_json::from_slice(&bytes).context("更新结果不是合法 JSON")?;
    ensure!(
        !result.transaction_id.trim().is_empty(),
        "更新结果缺少事务 ID"
    );
    ensure!(
        result.to_version > result.from_version,
        "更新结果版本顺序无效"
    );
    fs::remove_file(&path).with_context(|| format!("无法消费更新结果 {}", path.display()))?;
    Ok(Some(result))
}

#[cfg(test)]
#[path = "tests/update/mod.rs"]
mod tests;

//! 使用 CI 中的 Ed25519 私钥签署更新清单。

use std::{fs, path::PathBuf};

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};

fn main() {
    if let Err(error) = run() {
        eprintln!("签署更新清单失败：{error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let key_path = args.next().context("缺少私钥文件路径")?;
    let manifest_path = args.next().context("缺少清单文件路径")?;
    let signature_path = args.next().context("缺少签名输出路径")?;
    ensure!(args.next().is_none(), "参数过多");

    let encoded_key = fs::read_to_string(&key_path)
        .with_context(|| format!("无法读取私钥文件 {}", key_path.display()))?;
    let key_bytes: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(encoded_key.trim())
        .context("私钥不是合法 Base64")?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 私钥长度必须为 32 字节"))?;
    let signing_key = SigningKey::from_bytes(&key_bytes);
    let manifest = fs::read(&manifest_path)
        .with_context(|| format!("无法读取更新清单 {}", manifest_path.display()))?;
    let signature =
        base64::engine::general_purpose::STANDARD.encode(signing_key.sign(&manifest).to_bytes());
    fs::write(&signature_path, format!("{signature}\n"))
        .with_context(|| format!("无法写入签名文件 {}", signature_path.display()))?;

    println!(
        "{}",
        base64::engine::general_purpose::STANDARD.encode(signing_key.verifying_key().as_bytes())
    );
    Ok(())
}

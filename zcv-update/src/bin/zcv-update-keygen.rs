//! 生成用于签署 Zcv 更新清单的 Ed25519 密钥。

use std::{fs::OpenOptions, io::Write as _, path::PathBuf};

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use ed25519_dalek::SigningKey;

fn main() {
    if let Err(error) = run() {
        eprintln!("生成更新签名密钥失败：{error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let private_key_path = args.next().context("缺少私钥输出路径")?;
    ensure!(args.next().is_none(), "参数过多");

    let mut seed = [0_u8; 32];
    getrandom::fill(&mut seed).map_err(|error| anyhow::anyhow!("系统随机数生成失败：{error}"))?;
    let signing_key = SigningKey::from_bytes(&seed);
    let encoded_private_key = base64::engine::general_purpose::STANDARD.encode(seed);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        options.mode(0o600);
    }
    let mut file = options
        .open(&private_key_path)
        .with_context(|| format!("无法创建私钥文件 {}", private_key_path.display()))?;
    writeln!(file, "{encoded_private_key}")
        .with_context(|| format!("无法写入私钥文件 {}", private_key_path.display()))?;
    file.sync_all()
        .with_context(|| format!("无法同步私钥文件 {}", private_key_path.display()))?;

    println!(
        "{}",
        base64::engine::general_purpose::STANDARD.encode(signing_key.verifying_key().as_bytes())
    );
    Ok(())
}

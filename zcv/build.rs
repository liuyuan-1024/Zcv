#[cfg(windows)]
fn platform_resources() {
    use std::{env, fs, path::PathBuf};

    let icon = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .expect("zcv crate 应位于工作区目录下")
        .join("packaging/Zcv.ico");
    println!("cargo:rerun-if-changed={}", icon.display());

    assert!(
        icon.is_file(),
        "应用图标不存在（{}），请先运行 scripts/generate-app-icons",
        icon.display()
    );
    let icon_path = icon.to_string_lossy().replace('\\', "\\\\");
    let rc = PathBuf::from(env::var("OUT_DIR").unwrap()).join("zcv-icon.rc");
    fs::write(
        &rc,
        format!("#pragma code_page(65001)\n1 ICON \"{icon_path}\"\n"),
    )
    .expect("无法写入 Windows 图标资源文件");

    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .expect("无法将应用图标嵌入 Zcv.exe");
}

#[cfg(not(windows))]
fn platform_resources() {}

fn main() {
    use std::{
        env,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    println!("cargo:rerun-if-env-changed=ZCV_BUILD_ID");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/refs");
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("构建需要 Git 提交身份");
    assert!(output.status.success(), "无法取得构建源码提交");
    let commit = String::from_utf8(output.stdout).expect("Git 提交应为 UTF-8");
    let commit = commit.trim();
    let build = env::var("ZCV_BUILD_ID").unwrap_or_else(|_| {
        format!(
            "{}-{}-{}",
            commit,
            env::var("TARGET").expect("Cargo 应提供目标平台"),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("系统时间无效")
                .as_nanos()
        )
    });
    println!("cargo:rustc-env=ZCV_COMMIT={commit}");
    println!("cargo:rustc-env=ZCV_BUILD_ID={build}");
    platform_resources();
}

//! 规则区分大小写，目录只匹配仓库内的完整路径分量。
use std::path::Path;

use gpui::App;
use zcv_i18n::{key, t};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoiseKind {
    Lockfile,
    Minified,
    Snapshot,
}

impl NoiseKind {
    pub(super) fn label(self, cx: &App) -> &'static str {
        match self {
            Self::Lockfile => t(cx, key::version_control::NOISE_LOCKFILE),
            Self::Minified => t(cx, key::version_control::NOISE_MINIFIED),
            Self::Snapshot => t(cx, key::version_control::NOISE_SNAPSHOT),
        }
    }
}

pub(super) fn noise(path: &Path) -> Option<NoiseKind> {
    let name = path.file_name()?.to_str()?;
    if matches!(
        name,
        "Cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lockb"
            | "bun.lock"
            | "poetry.lock"
            | "Pipfile.lock"
            | "composer.lock"
            | "Gemfile.lock"
            | "go.sum"
            | "flake.lock"
            | "uv.lock"
            | "Podfile.lock"
            | "Package.resolved"
    ) {
        Some(NoiseKind::Lockfile)
    } else if [
        ".min.js",
        ".min.mjs",
        ".min.cjs",
        ".min.css",
        ".bundle.js",
        ".map",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
    {
        Some(NoiseKind::Minified)
    } else if name.ends_with(".snap") || name.ends_with(".snap.new") {
        Some(NoiseKind::Snapshot)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Role {
    Source,
    Test,
    ConfigAndLock,
    Docs,
}

impl Role {
    pub(crate) fn label(self, cx: &App) -> &'static str {
        match self {
            Self::Source => t(cx, key::version_control::ROLE_SOURCE),
            Self::Test => t(cx, key::version_control::ROLE_TEST),
            Self::ConfigAndLock => t(cx, key::version_control::ROLE_CONFIG_AND_LOCK),
            Self::Docs => t(cx, key::version_control::ROLE_DOCS),
        }
    }
}

pub(crate) fn role(path: &Path) -> Role {
    // 归类优先级与展示顺序独立：快照等生成文件优先，其次文档、测试、普通配置。
    if noise(path).is_some() {
        return Role::ConfigAndLock;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let under = |dirs: &[&str]| {
        path.parent().is_some_and(|p| {
            p.iter()
                .any(|part| part.to_str().is_some_and(|s| dirs.contains(&s)))
        })
    };
    if matches!(ext, "md" | "mdx" | "rst" | "txt" | "adoc")
        || under(&["docs", "doc"])
        || ["LICENSE", "CHANGELOG", "README"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        Role::Docs
    } else if under(&["tests", "test", "__tests__", "spec", "benches"])
        || name == "tests.rs"
        || ["_test.", "_tests.", ".test.", ".spec."]
            .iter()
            .any(|pattern| name.contains(pattern))
        || name.strip_prefix("test_").is_some_and(|s| s.contains('.'))
    {
        Role::Test
    } else if matches!(
        ext,
        "toml" | "yaml" | "yml" | "json" | "jsonc" | "ini" | "cfg" | "conf" | "lock"
    ) || name.contains(".env")
        || matches!(
            name,
            "Makefile" | ".gitignore" | ".gitattributes" | ".editorconfig"
        )
        || name.starts_with("Dockerfile")
        || name.starts_with("rust-toolchain")
    {
        Role::ConfigAndLock
    } else {
        Role::Source
    }
}

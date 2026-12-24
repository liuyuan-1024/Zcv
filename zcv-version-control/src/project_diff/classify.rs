//! 规则区分大小写，目录只匹配仓库内的完整路径分量。
use std::path::Path;

pub(super) fn noise(path: &Path) -> Option<&'static str> {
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
        Some("锁文件")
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
        Some("压缩产物")
    } else if name.ends_with(".snap") || name.ends_with(".snap.new") {
        Some("测试快照")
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
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Source => "核心源码",
            Self::Test => "测试",
            Self::ConfigAndLock => "配置与锁文件",
            Self::Docs => "文档",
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

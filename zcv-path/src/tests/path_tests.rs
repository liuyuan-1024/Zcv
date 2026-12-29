use super::*;
use std::cmp::Ordering;

fn rel(path: &str) -> RelativePathBuf {
    RelativePathBuf::from_path(Path::new(path)).unwrap()
}

fn root_display(id: u64, label: &str, full_path: AbsolutePathBuf) -> ProjectRootDisplay {
    ProjectRootDisplay {
        id: ProjectRootId::new(id),
        label: Arc::from(label),
        full_path,
    }
}

#[test]
fn path_ordering_rules_for_natural_and_tree_orders() {
    // 中文拼音与数字自然序在两种排序中一致。
    let input = ["中.txt", "波10.txt", "啊.txt", "波2.txt"];
    let expected = ["啊.txt", "波2.txt", "波10.txt", "中.txt"].map(Path::new);
    let mut natural = input.map(Path::new);
    natural.sort_by(|l, r| compare_natural_paths(l, r));
    assert_eq!(natural, expected);
    let mut tree = input.map(Path::new);
    tree.sort_by(|l, r| compare_tree_entries((l, false), (r, false)));
    assert_eq!(tree, expected);

    // 前置等价组件不覆盖后续名称或数字序。
    for (left, right) in [
        ("File2", "file10"),
        ("file02a", "file2b"),
        ("SRC/波2.txt", "src/波10.txt"),
        ("波/啊.txt", "波/中.txt"),
    ] {
        let (left, right) = (Path::new(left), Path::new(right));
        assert_eq!(compare_natural_paths(left, right), Ordering::Less);
        assert_eq!(
            compare_tree_entries((left, false), (right, false)),
            Ordering::Less
        );
    }

    // 树序将目录排在文件前，自然路径序不按目录分组。
    let mut tree_entries = [
        ("src/file10.rs", false),
        ("src/a.rs", false),
        ("src/Zip", true),
        ("src/file2.rs", false),
        ("src/apple", true),
        ("src/File2.rs", false),
    ]
    .map(|(p, is_dir)| (Path::new(p), is_dir));
    tree_entries.sort_by(|&l, &r| compare_tree_entries(l, r));
    assert_eq!(
        tree_entries.map(|(p, _)| p),
        [
            "src/apple",
            "src/Zip",
            "src/a.rs",
            "src/File2.rs",
            "src/file2.rs",
            "src/file10.rs",
        ]
        .map(Path::new)
    );

    let mut tree_files = ["a.rs", "src/z.rs", "src/B.rs"].map(Path::new);
    tree_files.sort_by(|&l, &r| compare_tree_entries((l, false), (r, false)));
    assert_eq!(tree_files, ["src/B.rs", "src/z.rs", "a.rs"].map(Path::new));

    let mut natural_paths =
        ["src/sub/b.rs", "a.rs", "src/file10.rs", "src/file2.rs"].map(Path::new);
    natural_paths.sort_by(|&l, &r| compare_natural_paths(l, r));
    assert_eq!(
        natural_paths,
        ["a.rs", "src/file2.rs", "src/file10.rs", "src/sub/b.rs"].map(Path::new)
    );
}

#[test]
fn path_orders_preserve_identity_antisymmetry_and_transitivity() {
    let entries = [
        ("", false),
        ("A", false),
        ("a", true),
        ("a/波2", false),
        ("A/波02", false),
        ("a/波10", false),
        ("啊", true),
        ("中", false),
        ("é", false),
        ("e\u{301}", false),
    ]
    .map(|(p, is_dir)| (Path::new(p), is_dir));
    for tree in [false, true] {
        let compare = |l: (&Path, bool), r: (&Path, bool)| {
            if tree {
                compare_tree_entries(l, r)
            } else {
                compare_natural_paths(l.0, r.0)
            }
        };
        for &left in &entries {
            for &right in &entries {
                let order = compare(left, right);
                assert_eq!(order, compare(right, left).reverse());
                assert_eq!(order.is_eq(), left.0 == right.0);
                for &last in &entries {
                    if order.is_le() && compare(right, last).is_le() {
                        assert!(compare(left, last).is_le());
                    }
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_names_remain_distinct_when_display_text_is_equivalent() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let left = Path::new(OsStr::from_bytes(b"file\xff"));
    let right = Path::new(OsStr::from_bytes(b"file\xfe"));
    assert_ne!(compare_natural_paths(left, right), Ordering::Equal);
    assert_ne!(
        compare_tree_entries((left, false), (right, false)),
        Ordering::Equal
    );
}

#[test]
fn relative_path_parsing_and_structural_helpers() {
    assert_eq!(
        RelativePathBuf::from_path_with_style(
            Path::new(r"src\\./editor/../main.rs"),
            PathStyle::Windows,
        )
        .unwrap()
        .as_str(),
        "src/main.rs"
    );
    assert!(RelativePathBuf::from_path(Path::new("/tmp/file")).is_err());
    assert!(
        RelativePathBuf::from_path_with_style(Path::new(r"C:\\tmp\\file"), PathStyle::Windows)
            .is_err()
    );

    for (input, components, parent, native) in [
        (RelativePathBuf::empty(), vec![], None, PathBuf::new()),
        (
            rel("Cargo.toml"),
            vec!["Cargo.toml"],
            Some(""),
            PathBuf::from("Cargo.toml"),
        ),
        (
            rel("zcv-workspace/src/file_actions.rs"),
            vec!["zcv-workspace", "src", "file_actions.rs"],
            Some("zcv-workspace/src"),
            PathBuf::from("zcv-workspace")
                .join("src")
                .join("file_actions.rs"),
        ),
    ] {
        assert_eq!(input.components().collect::<Vec<_>>(), components);
        assert_eq!(input.parent().as_ref().map(RelativePathBuf::as_str), parent);
        assert_eq!(input.to_native_path_buf(), native);
    }
}

#[test]
fn absolute_path_canonicalization_relativize_and_normalization() {
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    assert!(root.as_path().is_absolute());
    assert!(!root.to_string().starts_with(r"\\?\"));

    let file = root.as_path().join("src/main.rs");
    assert_eq!(root.relative_path(&file), Some(rel("src/main.rs")));
    let outside = root.as_path().parent().unwrap().join("other/file.rs");
    assert_eq!(root.relative_path(&outside), None);

    assert_eq!(stable_identity(Path::new("/tmp/project")), "/tmp/project");

    let missing = directory.path().join("missing").join("file.rs");
    let normalized = normalize_for_comparison(&missing).unwrap();
    assert_eq!(
        normalized.file_name().and_then(|name| name.to_str()),
        Some("file.rs")
    );
    assert!(normalized.starts_with(dunce::canonicalize(directory.path()).unwrap()));
}

#[test]
fn project_and_display_paths_identity_formatting_and_joining() {
    let (first_root, second_root) = (ProjectRootId::new(1), ProjectRootId::new(2));
    let relative = rel("src/main.rs");
    let first = ProjectPath::new(first_root, relative.clone());
    let second = ProjectPath::new(second_root, relative.clone());
    assert_eq!(first.root(), first_root);
    assert_eq!(first.relative().as_str(), "src/main.rs");
    assert_ne!(first, second, "相同相对路径在不同根下必须是不同身份");

    let directory = tempfile::tempdir().unwrap();
    let root_info = root_display(
        1,
        "apps/frontend",
        AbsolutePathBuf::canonicalize(directory.path()).unwrap(),
    );
    // 显示文本与复制文本统一使用 `/` 分隔符。
    let display = DisplayPath::new(root_info.clone(), relative);
    assert_eq!(display.to_display_string(), "apps/frontend/src/main.rs");
    assert_eq!(
        display.project_relative_path(false).as_deref(),
        Some("src/main.rs")
    );
    assert_eq!(
        display.project_relative_path(true).as_deref(),
        Some("apps/frontend/src/main.rs")
    );
    assert_eq!(display.root().id, first_root);

    let root_only = DisplayPath::new(root_info, rel(""));
    assert_eq!(root_only.to_display_string(), "apps/frontend");
    assert_eq!(root_only.project_relative_path(false), None);
    assert_eq!(
        root_only.project_relative_path(true).as_deref(),
        Some("apps/frontend")
    );

    // 卷根拼接不产生多余分隔符。
    #[cfg(target_os = "windows")]
    let (vol_label, vol_expected, native_root) = ("C:\\", "C:/main.rs", r"C:\Users\demo\Zcv");
    #[cfg(unix)]
    let (vol_label, vol_expected, native_root) = ("/", "/main.rs", "/tmp/Zcv");
    let vol_root = root_display(
        1,
        vol_label,
        AbsolutePathBuf::new(PathBuf::from(vol_label)).unwrap(),
    );
    assert_eq!(
        DisplayPath::new(vol_root, rel("main.rs")).to_display_string(),
        vol_expected
    );

    // join_relative 与 full_path 使用平台原生分隔符。
    let root = AbsolutePathBuf::new(PathBuf::from(native_root)).unwrap();
    let nested = rel("scripts/bundle-windows.ps1");
    let joined = root.join_relative(&nested);
    assert_eq!(
        joined.as_path(),
        root.as_path().join("scripts").join("bundle-windows.ps1")
    );
    if cfg!(target_os = "windows") {
        assert!(!joined.to_string().contains('/'));
    }
    assert_eq!(root.join_relative(&RelativePathBuf::empty()), root);
    assert_eq!(
        DisplayPath::new(root_display(1, "Zcv", root), nested).full_path(),
        joined
    );
}

use super::*;
use std::cmp::Ordering;

#[test]
fn chinese_names_use_pinyin_and_numeric_order_in_both_path_orders() {
    let input = ["中.txt", "波10.txt", "啊.txt", "波2.txt"];
    let expected = ["啊.txt", "波2.txt", "波10.txt", "中.txt"];
    let mut natural = input.map(Path::new);
    natural.sort_by(|left, right| compare_natural_paths(left, right));
    assert_eq!(natural, expected.map(Path::new));
    let mut tree = input.map(Path::new);
    tree.sort_by(|left, right| compare_tree_entries((left, false), (right, false)));
    assert_eq!(tree, expected.map(Path::new));
}

#[test]
fn equivalent_components_do_not_override_later_name_or_number_order() {
    for (left, right) in [
        ("File2", "file10"),
        ("file02a", "file2b"),
        ("SRC/波2.txt", "src/波10.txt"),
        ("波/啊.txt", "波/中.txt"),
    ] {
        assert_eq!(
            compare_natural_paths(Path::new(left), Path::new(right)),
            Ordering::Less
        );
        assert_eq!(
            compare_tree_entries((Path::new(left), false), (Path::new(right), false)),
            Ordering::Less
        );
    }
}

#[test]
fn path_orders_preserve_identity_antisymmetry_and_transitivity() {
    let entries = [
        (Path::new(""), false),
        (Path::new("A"), false),
        (Path::new("a"), true),
        (Path::new("a/波2"), false),
        (Path::new("A/波02"), false),
        (Path::new("a/波10"), false),
        (Path::new("啊"), true),
        (Path::new("中"), false),
        (Path::new("é"), false),
        (Path::new("e\u{301}"), false),
    ];
    for tree in [false, true] {
        let compare = |left: (&Path, bool), right: (&Path, bool)| {
            if tree {
                compare_tree_entries(left, right)
            } else {
                compare_natural_paths(left.0, right.0)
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
fn tree_order_groups_directories_and_sorts_names_naturally() {
    let mut entries = [
        (Path::new("src/file10.rs"), false),
        (Path::new("src/a.rs"), false),
        (Path::new("src/Zip"), true),
        (Path::new("src/file2.rs"), false),
        (Path::new("src/apple"), true),
        (Path::new("src/File2.rs"), false),
    ];
    entries.sort_by(|&left, &right| compare_tree_entries(left, right));
    assert_eq!(
        entries.map(|(path, _)| path),
        [
            Path::new("src/apple"),
            Path::new("src/Zip"),
            Path::new("src/a.rs"),
            Path::new("src/File2.rs"),
            Path::new("src/file2.rs"),
            Path::new("src/file10.rs"),
        ]
    );

    let mut files = [
        Path::new("a.rs"),
        Path::new("src/z.rs"),
        Path::new("src/B.rs"),
    ];
    files.sort_by(|&left, &right| compare_tree_entries((left, false), (right, false)));
    assert_eq!(
        files,
        [
            Path::new("src/B.rs"),
            Path::new("src/z.rs"),
            Path::new("a.rs")
        ]
    );
}

#[test]
fn natural_path_order_does_not_group_directories_before_files() {
    let mut paths = [
        Path::new("src/sub/b.rs"),
        Path::new("a.rs"),
        Path::new("src/file10.rs"),
        Path::new("src/file2.rs"),
    ];
    paths.sort_by(|&left, &right| compare_natural_paths(left, right));
    assert_eq!(
        paths,
        [
            Path::new("a.rs"),
            Path::new("src/file2.rs"),
            Path::new("src/file10.rs"),
            Path::new("src/sub/b.rs"),
        ]
    );
}

#[test]
fn relative_paths_use_unix_separators() {
    assert_eq!(
        RelativePathBuf::from_path_with_style(
            Path::new(r"src\\./editor/../main.rs"),
            PathStyle::Windows,
        )
        .unwrap()
        .as_str(),
        "src/main.rs"
    );
}

#[test]
fn relative_paths_reject_absolute_paths() {
    assert!(RelativePathBuf::from_path(Path::new("/tmp/file")).is_err());
    assert!(
        RelativePathBuf::from_path_with_style(Path::new(r"C:\\tmp\\file"), PathStyle::Windows,)
            .is_err()
    );
}

#[test]
fn canonicalize_returns_an_absolute_path_without_verbatim_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let path = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    assert!(path.as_path().is_absolute());
    assert!(!path.to_string().starts_with(r"\\?\"));
}

#[test]
fn absolute_path_relativizes_against_a_known_root() {
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    let file = root.as_path().join("src/main.rs");
    assert_eq!(
        root.relative_path(&file),
        Some(RelativePathBuf::from_path(Path::new("src/main.rs")).unwrap())
    );
    let outside = root.as_path().parent().unwrap().join("other/file.rs");
    assert_eq!(root.relative_path(&outside), None);
}

#[test]
fn stable_identity_preserves_unix_path_semantics() {
    assert_eq!(stable_identity(Path::new("/tmp/project")), "/tmp/project");
}

#[test]
fn normalize_for_comparison_keeps_missing_leaf_under_canonical_parent() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("missing").join("file.rs");
    let normalized = normalize_for_comparison(&path).unwrap();
    assert_eq!(
        normalized.file_name().and_then(|name| name.to_str()),
        Some("file.rs")
    );
    assert!(normalized.starts_with(dunce::canonicalize(directory.path()).unwrap()));
}

#[test]
fn project_paths_keep_root_identity_and_display_paths_are_derived() {
    let first_root = ProjectRootId::new(1);
    let second_root = ProjectRootId::new(2);
    let relative = RelativePathBuf::from_path(Path::new("src/main.rs")).expect("相对路径应有效");

    let first = ProjectPath::new(first_root, relative.clone());
    let second = ProjectPath::new(second_root, relative.clone());
    assert_eq!(first.root(), first_root);
    assert_eq!(first.relative().as_str(), "src/main.rs");
    assert_ne!(first, second, "相同相对路径在不同根下必须是不同身份");

    let directory = tempfile::tempdir().expect("应创建临时项目根目录");
    let full_path = AbsolutePathBuf::canonicalize(directory.path()).expect("项目根应可规范化");
    let root_display = ProjectRootDisplay {
        id: first_root,
        label: std::sync::Arc::from("apps/frontend"),
        full_path,
    };
    let display = DisplayPath::new(root_display.clone(), relative);
    // 显示文本与复制文本统一使用 `/` 分隔符。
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

    let root_only = DisplayPath::new(
        root_display,
        RelativePathBuf::from_path(Path::new("")).expect("空相对路径应表示项目根"),
    );
    assert_eq!(root_only.to_display_string(), "apps/frontend");
    assert_eq!(root_only.project_relative_path(false), None);
    assert_eq!(
        root_only.project_relative_path(true).as_deref(),
        Some("apps/frontend")
    );
}

#[test]
fn display_path_joins_volume_root_without_an_extra_separator() {
    #[cfg(target_os = "windows")]
    let (label, expected) = ("C:\\", "C:/main.rs");
    #[cfg(unix)]
    let (label, expected) = ("/", "/main.rs");
    let root = ProjectRootDisplay {
        id: ProjectRootId::new(1),
        label: Arc::from(label),
        full_path: AbsolutePathBuf::new(PathBuf::from(label)).unwrap(),
    };
    let file = RelativePathBuf::from_path(Path::new("main.rs")).unwrap();
    assert_eq!(DisplayPath::new(root, file).to_display_string(), expected);
}

#[test]
fn join_relative_and_full_path_use_native_separators() {
    #[cfg(target_os = "windows")]
    let root_path = PathBuf::from(r"C:\Users\demo\Zcv");
    #[cfg(unix)]
    let root_path = PathBuf::from("/tmp/Zcv");
    let root = AbsolutePathBuf::new(root_path).expect("根路径应为绝对路径");
    let nested = RelativePathBuf::from_path(Path::new("scripts/bundle-windows.ps1"))
        .expect("相对路径应有效");
    let joined = root.join_relative(&nested);
    let expected = root.as_path().join("scripts").join("bundle-windows.ps1");
    assert_eq!(joined.as_path(), expected.as_path());
    if cfg!(target_os = "windows") {
        assert!(!joined.to_string().contains('/'));
    }

    let empty = RelativePathBuf::empty();
    assert_eq!(root.join_relative(&empty), root);

    let display = DisplayPath::new(
        ProjectRootDisplay {
            id: ProjectRootId::new(1),
            label: Arc::from("Zcv"),
            full_path: root,
        },
        nested,
    );
    assert_eq!(display.full_path(), joined);
}

#[test]
fn relative_path_structural_helpers_handle_components_parent_and_native_buf() {
    let empty = RelativePathBuf::empty();
    assert_eq!(empty.components().collect::<Vec<_>>(), Vec::<&str>::new());
    assert_eq!(empty.parent(), None);
    assert_eq!(empty.to_native_path_buf(), PathBuf::new());

    let single = RelativePathBuf::from_path(Path::new("Cargo.toml")).unwrap();
    assert_eq!(single.components().collect::<Vec<_>>(), vec!["Cargo.toml"]);
    assert_eq!(single.parent(), Some(RelativePathBuf::empty()));
    assert_eq!(single.to_native_path_buf(), PathBuf::from("Cargo.toml"));

    let nested =
        RelativePathBuf::from_path(Path::new("zcv-workspace/src/file_actions.rs")).unwrap();
    assert_eq!(
        nested.components().collect::<Vec<_>>(),
        vec!["zcv-workspace", "src", "file_actions.rs"]
    );
    assert_eq!(
        nested.parent().as_ref().map(RelativePathBuf::as_str),
        Some("zcv-workspace/src")
    );
    assert_eq!(
        nested.to_native_path_buf(),
        PathBuf::from("zcv-workspace")
            .join("src")
            .join("file_actions.rs")
    );
}

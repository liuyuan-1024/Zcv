use std::path::Path;

use super::*;
use FileStatus::*;

fn is_created(status: FileStatus) -> bool {
    matches!(
        status,
        Tracked {
            index_status: StatusCode::Added,
            ..
        } | Tracked {
            worktree_status: StatusCode::Added,
            ..
        } | Untracked
    )
}

fn tracked(index_status: StatusCode, worktree_status: StatusCode) -> FileStatus {
    Tracked {
        index_status,
        worktree_status,
    }
}

fn parse(records: &[&str]) -> Vec<(String, FileStatus)> {
    GitStatus::from_bytes(records.join("\0").as_bytes())
        .expect("解析应成功")
        .statuses
        .into_iter()
        .map(|(path, status)| (path.as_str().to_owned(), status))
        .collect()
}

#[test]
fn display_tone_and_stage_split_invariants() {
    for (status, expected_tone) in [
        (Untracked, Some(FileStatusTone::Added)),
        (Unmerged, Some(FileStatusTone::Conflict)),
        (Ignored, Some(FileStatusTone::Ignored)),
        (
            tracked(StatusCode::Unmodified, StatusCode::Modified),
            Some(FileStatusTone::Modified),
        ),
        (
            tracked(StatusCode::Unmodified, StatusCode::TypeChanged),
            Some(FileStatusTone::Modified),
        ),
        (
            tracked(StatusCode::Added, StatusCode::Modified),
            Some(FileStatusTone::Modified),
        ),
        (
            tracked(StatusCode::Unmodified, StatusCode::Added),
            Some(FileStatusTone::Added),
        ),
        (
            tracked(StatusCode::Unmodified, StatusCode::Deleted),
            Some(FileStatusTone::Deleted),
        ),
        (
            tracked(StatusCode::Unmodified, StatusCode::Unmodified),
            None,
        ),
    ] {
        assert_eq!(status.display_tone(), expected_tone);
    }

    for (status, staged, unstaged) in [
        (
            tracked(StatusCode::Unmodified, StatusCode::Modified),
            false,
            true,
        ),
        (
            tracked(StatusCode::Modified, StatusCode::Unmodified),
            true,
            false,
        ),
        (tracked(StatusCode::Added, StatusCode::Deleted), true, true),
        (Untracked, false, true),
        (Ignored, false, false),
        (Unmerged, false, false),
    ] {
        assert_eq!(
            (status.has_staged(), status.has_unstaged()),
            (staged, unstaged)
        );
    }
}

#[test]
fn rejects_invalid_status_inputs() {
    for output in [
        b"?? /tmp/outside\0".as_slice(),
        b"?? ../outside\0",
        b"M  file.txt\0?? file.txt\0",
        b"Z  invalid.txt",
    ] {
        assert!(GitStatus::from_bytes(output).is_err(), "{output:?} 应报错");
    }
    #[cfg(unix)]
    assert!(GitStatus::from_bytes(b"?? invalid-\xff\0").is_err());
}

#[test]
fn parses_status_codes_directories_sorting_and_unicode() {
    let statuses = parse(&[
        " M src/main.rs",
        "M  staged.rs",
        "MM both.rs",
        "A  added.txt",
        " D deleted.txt",
        "D  index_deleted.txt",
        "?? untracked.txt",
        "!! ignored.log",
        "UU conflicted.txt",
    ]);
    assert_eq!(statuses.len(), 9);
    let by_path: HashMap<&str, FileStatus> = statuses
        .iter()
        .map(|(path, status)| (path.as_str(), *status))
        .collect();
    assert_eq!(
        by_path["src/main.rs"],
        tracked(StatusCode::Unmodified, StatusCode::Modified)
    );
    assert_eq!(
        by_path["staged.rs"],
        tracked(StatusCode::Modified, StatusCode::Unmodified)
    );
    assert_eq!(
        by_path["both.rs"],
        tracked(StatusCode::Modified, StatusCode::Modified)
    );
    assert!(is_created(by_path["added.txt"]));
    assert!(by_path["deleted.txt"].is_deleted());
    assert!(by_path["index_deleted.txt"].is_deleted());
    assert_eq!(by_path["untracked.txt"], Untracked);
    assert!(by_path["ignored.log"].is_ignored());

    // 跳过未跟踪目录；保留被忽略目录并去掉尾部斜杠；保留含空格和 Unicode 路径并按路径排序。
    assert_eq!(
        parse(&["?? new-dir/", "?? dir/file.txt"]),
        vec![("dir/file.txt".into(), Untracked)]
    );
    assert_eq!(
        parse(&["!! node_modules/", "!! ignored.log", "?? src/new.rs"]),
        vec![
            ("ignored.log".into(), Ignored),
            ("node_modules".into(), Ignored),
            ("src/new.rs".into(), Untracked),
        ]
    );
    assert_eq!(
        parse(&["?? b.txt", "?? a.txt", "?? 带 空格 的文件.txt"]),
        vec![
            ("a.txt".into(), Untracked),
            ("b.txt".into(), Untracked),
            ("带 空格 的文件.txt".into(), Untracked),
        ]
    );
}

#[test]
fn index_deletion_and_untracked_path_form_one_two_sided_status() {
    for records in [
        ["D  同一路径.txt", "?? 同一路径.txt"],
        ["?? 同一路径.txt", "D  同一路径.txt"],
    ] {
        let statuses = parse(&records);
        assert_eq!(statuses.len(), 1, "同一路径必须只有一份完整状态");
        let status = statuses[0].1;
        assert_eq!(status, tracked(StatusCode::Deleted, StatusCode::Added));
        assert!(status.has_staged());
        assert!(status.has_unstaged());
        assert!(is_created(status));
        assert!(!status.is_deleted(), "磁盘文件仍存在，不能归类为整体删除");
        assert_eq!(status.priority(), 2, "目录按工作区仍存在的新增文件聚合");
    }
}

#[test]
fn parses_numstat_including_binary_and_unicode() {
    let output = concat!(
        "5\t2\tsrc/main.rs\0",
        "-\t-\timage.png\0",
        "1\t0\t中文 路径.rs\0",
    );
    let entries = parse_numstat(output.as_bytes());
    assert_eq!(entries.len(), 3);
    for (path, added, deleted) in [
        ("src/main.rs", 5, 2),
        ("image.png", 0, 0),
        ("中文 路径.rs", 1, 0),
    ] {
        assert_eq!(
            entries.get(&PathBuf::from(path)),
            Some(&DiffStat { added, deleted })
        );
    }
}

#[test]
fn parses_branch_headers_and_mixed_entries() {
    for (header, expected_branch, expected_upstream, ahead, behind) in [
        (
            "## master...origin/master [ahead 1, behind 2]",
            Some("master"),
            Some("origin/master"),
            1,
            2,
        ),
        ("## main", Some("main"), None, 0, 0),
        ("## HEAD (no branch)", None, None, 0, 0),
        ("## No commits yet on main", None, None, 0, 0),
        (
            "## main...origin/main [gone]",
            Some("main"),
            Some("origin/main"),
            0,
            0,
        ),
    ] {
        let status = GitStatus::from_bytes(format!("{header}\0").as_bytes()).expect("应解析成功");
        let branch = status.branch.expect("应有分支头行");
        assert_eq!(branch.branch.as_deref(), expected_branch, "{header}");
        assert_eq!(branch.upstream.as_deref(), expected_upstream, "{header}");
        assert_eq!((branch.ahead, branch.behind), (ahead, behind), "{header}");
        assert!(status.statuses.is_empty(), "头行不应进入状态表");
    }

    // 病理头行不失败也不产生状态条目
    for output in ["## \0", "## main...origin/main [ahead x]\0"] {
        let status = GitStatus::from_bytes(output.as_bytes()).expect("应解析成功");
        assert!(status.statuses.is_empty());
    }

    // 分支头与文件条目混合
    let mixed = "## main...origin/main [ahead 1]\0?? a.txt\0 M b.txt\0";
    let status = GitStatus::from_bytes(mixed.as_bytes()).expect("应解析成功");
    let branch = status.branch.expect("应有分支头行");
    assert_eq!((branch.ahead, branch.behind), (1, 0));
    let paths: Vec<_> = status.statuses.iter().map(|(path, _)| path).collect();
    assert_eq!(
        paths,
        [
            &RelativePathBuf::from_path(Path::new("a.txt")).unwrap(),
            &RelativePathBuf::from_path(Path::new("b.txt")).unwrap(),
        ]
    );
}

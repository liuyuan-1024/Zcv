use std::{path::PathBuf, slice::from_ref};

use super::*;

fn abs(path: impl Into<PathBuf>) -> AbsolutePathBuf {
    let path = path.into();
    let path = if path.is_absolute() {
        path
    } else {
        let rel = path
            .to_string_lossy()
            .trim_start_matches(&['/', '\\'][..])
            .to_owned();
        std::env::current_dir().unwrap().join(rel)
    };
    AbsolutePathBuf::new(path).expect("测试树路径必须是绝对路径")
}

#[test]
fn selection_sanitization_and_copyable_paths() {
    let (root, root_b) = (abs("/proj"), abs("/proj-b"));
    let dir = abs(root.join("src"));
    let file = abs(dir.join("main.rs"));
    let sibling = abs(root.join("a.txt"));
    let outside = abs("/other/file.txt");

    // 剔除根与后代、排序
    assert_eq!(
        sanitize_selection(
            [file.clone(), sibling.clone(), dir.clone(), root.clone()],
            from_ref(&root)
        ),
        vec![sibling.clone(), dir.clone()]
    );
    // 剔除项目外路径
    assert_eq!(
        sanitize_selection(
            [root.clone(), outside.clone(), sibling.clone()],
            from_ref(&root)
        ),
        vec![sibling.clone()]
    );
    // 组件级比较：a 与 ab 互不为祖先
    let (a, ab) = (abs(root.join("a")), abs(root.join("ab")));
    assert_eq!(
        sanitize_selection([ab.clone(), a.clone()], from_ref(&root)),
        vec![a, ab]
    );
    // 多根保留任一根下路径、剔除根自身
    let inside_b = abs(root_b.join("b.txt"));
    assert_eq!(
        sanitize_selection(
            [sibling.clone(), inside_b.clone(), root_b.clone()],
            &[root.clone(), root_b.clone()]
        ),
        vec![sibling, inside_b]
    );
    // 路径文本复制保留根与祖先，仅剔除外部路径并去重排序
    assert_eq!(
        copyable_path_selection(
            [
                file.clone(),
                root_b.clone(),
                outside,
                root.clone(),
                dir.clone(),
                root.clone()
            ],
            &[root.clone(), root_b.clone()]
        ),
        vec![root, dir, file, root_b]
    );
}

#[test]
fn clipboard_variants_degradation_and_paste_target() {
    let paths = vec![abs("/proj/a.txt")];
    assert_eq!(
        TreeClipboard::Copied(paths.clone()).paths(),
        paths.as_slice()
    );
    assert_eq!(TreeClipboard::Cut(paths.clone()).paths(), paths.as_slice());
    assert!(matches!(
        TreeClipboard::Cut(paths.clone()).into_copied(),
        TreeClipboard::Copied(ref p) if p == &paths
    ));
    assert!(matches!(
        TreeClipboard::Copied(paths.clone()).into_copied(),
        TreeClipboard::Copied(ref p) if p == &paths
    ));

    let root = abs("/proj");
    let src = abs(root.join("src"));
    assert_eq!(paste_target_dir(Some(&src), true), Some(src.clone()));
    assert_eq!(
        paste_target_dir(Some(&abs(src.join("main.rs"))), false),
        Some(src)
    );
    assert_eq!(
        paste_target_dir(Some(&abs(root.join("a.txt"))), false),
        Some(root)
    );
    assert_eq!(paste_target_dir(None, true), None);
}

#[test]
fn conflict_session_decision_sequences_and_empty_state() {
    let make_session = |mode| {
        ConflictSession::new(
            mode,
            TransferOrigin::Paste,
            Vec::new(),
            vec![
                (abs("/proj/a.txt"), abs("/proj/dst/a.txt")),
                (abs("/proj/b.txt"), abs("/proj/dst/b.txt")),
                (abs("/proj/c.txt"), abs("/proj/dst/c.txt")),
            ],
        )
    };

    let empty = ConflictSession::new(
        TransferMode::Copy,
        TransferOrigin::Paste,
        Vec::new(),
        Vec::new(),
    );
    assert!(empty.is_empty() && empty.is_resolved() && empty.current_conflict().is_none());
    assert_eq!(empty.len(), 0);

    let cases = [
        (TransferMode::Copy, [ConflictDecision::Overwrite; 3]),
        (TransferMode::Move, [ConflictDecision::Skip; 3]),
        (
            TransferMode::Copy,
            [
                ConflictDecision::Overwrite,
                ConflictDecision::Skip,
                ConflictDecision::Overwrite,
            ],
        ),
    ];
    for (mode, decisions) in cases {
        let mut s = make_session(mode);
        assert_eq!(s.len(), 3);
        assert!(!s.is_empty());
        assert_eq!(
            s.current_conflict().map(|(src, _)| src),
            Some(&abs("/proj/a.txt"))
        );
        s.record_decision(decisions[0]);
        assert_eq!(
            s.current_conflict().map(|(src, _)| src),
            Some(&abs("/proj/b.txt"))
        );
        assert!(!s.is_resolved());
        s.record_decision(decisions[1]);
        s.record_decision(decisions[2]);
        assert!(s.is_resolved() && s.current_conflict().is_none());
        assert_eq!(s.decisions(), &decisions);
    }
}

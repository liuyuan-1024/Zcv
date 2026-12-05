use super::*;

#[test]
fn includes_matches_section_membership_for_every_status() {
    // 冲突条目只属于冲突组，不进入暂存/未暂存组。
    assert!(!ProjectDiffKind::Staged.includes(FileStatus::Unmerged));
    assert!(!ProjectDiffKind::Unstaged.includes(FileStatus::Unmerged));
    assert!(ProjectDiffKind::Conflict.includes(FileStatus::Unmerged));

    assert!(!ProjectDiffKind::Staged.includes(FileStatus::Untracked));
    assert!(ProjectDiffKind::Unstaged.includes(FileStatus::Untracked));

    assert!(!ProjectDiffKind::Staged.includes(FileStatus::Ignored));
    assert!(!ProjectDiffKind::Unstaged.includes(FileStatus::Ignored));
    assert!(!ProjectDiffKind::Conflict.includes(FileStatus::Ignored));

    let staged = FileStatus::Tracked {
        index_status: StatusCode::Modified,
        worktree_status: StatusCode::Unmodified,
    };
    assert!(ProjectDiffKind::Staged.includes(staged));
    assert!(!ProjectDiffKind::Unstaged.includes(staged));

    let unstaged = FileStatus::Tracked {
        index_status: StatusCode::Unmodified,
        worktree_status: StatusCode::Modified,
    };
    assert!(!ProjectDiffKind::Staged.includes(unstaged));
    assert!(ProjectDiffKind::Unstaged.includes(unstaged));

    // 部分暂存：两组同时出现。
    let partial = FileStatus::Tracked {
        index_status: StatusCode::Added,
        worktree_status: StatusCode::Deleted,
    };
    assert!(ProjectDiffKind::Staged.includes(partial));
    assert!(ProjectDiffKind::Unstaged.includes(partial));
}

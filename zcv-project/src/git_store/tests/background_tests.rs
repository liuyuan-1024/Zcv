use std::collections::{BTreeMap, HashMap};

use zcv_git::{DiffStat, FileStatus, RealGitRepository};

use super::*;
use crate::{
    git_store::{RepositorySnapshot, StatusEntry},
    test_support::{run_git, test_git_repo},
};

fn relative(path: &str) -> RelativePathBuf {
    RelativePathBuf::from_path(std::path::Path::new(path)).unwrap()
}

fn untracked_entry() -> StatusEntry {
    StatusEntry {
        status: FileStatus::Untracked,
        diff_stat: DiffStat::default(),
        staged_diff_stat: DiffStat::default(),
        unstaged_diff_stat: DiffStat::default(),
    }
}

fn base_snapshot() -> RepositorySnapshot {
    RepositorySnapshot {
        branch: Some("master".into()),
        head: Some("old".into()),
        last_commit_message: None,
        has_remote: false,
        ahead: 0,
        behind: 0,
        branch_list: Vec::new(),
        statuses_by_path: BTreeMap::new(),
    }
}

fn base_refresh(paths: Vec<RelativePathBuf>, head_queried: bool) -> RefreshData {
    RefreshData {
        paths,
        head_queried,
        branch: head_queried.then(|| "master".into()),
        head: head_queried.then(|| "old".into()),
        last_commit_message: None,
        has_remote: false,
        ahead: 0,
        behind: 0,
        branches: Vec::new(),
        statuses: GitStatus::default(),
        staged: HashMap::new(),
        unstaged: HashMap::new(),
        clean_conflicts: Vec::new(),
    }
}

#[test]
fn merge_refresh_replaces_changed_paths_and_tracks_head_and_branches() {
    // 1. 仅更新受影响路径，清理已干净项并合入新增项。
    let mut snap = RepositorySnapshot {
        has_remote: true,
        ahead: 1,
        statuses_by_path: BTreeMap::from([
            (relative("a.txt"), untracked_entry()),
            (relative("sub/b.txt"), untracked_entry()),
        ]),
        ..base_snapshot()
    };
    let mut data = base_refresh(vec![relative("a.txt"), relative("sub")], true);
    data.has_remote = true;
    data.ahead = 1;
    data.statuses = GitStatus {
        statuses: vec![(relative("sub/c.txt"), FileStatus::Untracked)],
        branch: None,
    };
    assert_eq!(merge_refresh(&mut snap, data), (true, false));
    assert!(!snap.statuses_by_path.contains_key(&relative("a.txt")));
    assert!(!snap.statuses_by_path.contains_key(&relative("sub/b.txt")));
    assert!(snap.statuses_by_path.contains_key(&relative("sub/c.txt")));

    // 2. head_queried=false 的快路径必须保留旧 head/remote/branches 且不触发 Head 变化。
    let mut fast = RepositorySnapshot {
        last_commit_message: Some("旧提交".into()),
        has_remote: true,
        ahead: 2,
        behind: 1,
        branch_list: vec![Branch {
            name: "master".into(),
            is_head: true,
        }],
        ..base_snapshot()
    };
    assert_eq!(
        merge_refresh(&mut fast, base_refresh(vec![relative("a.txt")], false)),
        (false, false)
    );
    assert_eq!(fast.head.as_deref(), Some("old"));
    assert_eq!(fast.branch.as_deref(), Some("master"));
    assert_eq!(fast.last_commit_message.as_deref(), Some("旧提交"));
    assert!(
        (
            fast.has_remote,
            fast.ahead,
            fast.behind,
            fast.branch_list.len()
        ) == (true, 2, 1, 1)
    );

    // 3. head 变更与分支列表变更均触发 head_changed。
    let mut head_snap = base_snapshot();
    let mut head_data = base_refresh(vec![relative("a.txt")], true);
    head_data.head = Some("new".into());
    assert_eq!(merge_refresh(&mut head_snap, head_data), (false, true));
    assert_eq!(head_snap.head.as_deref(), Some("new"));

    let mut br_snap = RepositorySnapshot {
        branch_list: vec![Branch {
            name: "master".into(),
            is_head: true,
        }],
        ..base_snapshot()
    };
    let mut br_data = base_refresh(vec![relative(".git/HEAD")], true);
    br_data.branch = Some("feature".into());
    br_data.head = Some("new".into());
    br_data.branches = vec![
        Branch {
            name: "master".into(),
            is_head: false,
        },
        Branch {
            name: "feature".into(),
            is_head: true,
        },
    ];
    assert_eq!(merge_refresh(&mut br_snap, br_data), (false, true));
    assert_eq!(br_snap.branch_list.len(), 2);
    assert!(br_snap.branch_list[1].is_head);
}

#[test]
fn cancelled_push_reconciliation_distinguishes_completed_and_not_pushed() {
    let (root, _worktree_temp) = test_git_repo();
    let remote_temp = tempfile::tempdir().unwrap();
    let remote = remote_temp.path().join("remote.git");
    run_git(
        remote_temp.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    run_git(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&root, &["push", "-q", "-u", "origin", "master"]);

    let repo: Arc<dyn GitRepository> =
        Arc::new(RealGitRepository::open(&root.join(".git")).unwrap());
    assert_eq!(
        reconcile_cancelled_operation(GitOperationKind::Push, Some(repo.clone())),
        GitOperationOutcome::CompletedBeforeCancellation
    );

    std::fs::write(root.join("not-pushed.txt"), "尚未推送\n").unwrap();
    run_git(&root, &["add", "not-pushed.txt"]);
    run_git(&root, &["commit", "-q", "-m", "尚未推送"]);
    assert_eq!(
        reconcile_cancelled_operation(GitOperationKind::Push, Some(repo)),
        GitOperationOutcome::Cancelled
    );
}

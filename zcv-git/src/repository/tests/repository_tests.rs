#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    fs,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use super::*;
use crate::{FileStatus, status::StatusCode};

fn is_created(status: FileStatus) -> bool {
    matches!(
        status,
        FileStatus::Tracked {
            index_status: StatusCode::Added,
            ..
        } | FileStatus::Tracked {
            worktree_status: StatusCode::Added,
            ..
        } | FileStatus::Untracked
    )
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("命令 {:?} 在 {:?} 执行失败：{e}", args, dir));
    assert!(
        output.status.success(),
        "命令 {:?} 失败：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&run_in(dir, args).stdout)
        .trim()
        .to_owned()
}

fn init_repo_at(root: &Path, branch: &str) {
    run_in(root, &["git", "init", "-q", "-b", branch]);
    run_in(root, &["git", "config", "user.email", "test@example.com"]);
    run_in(root, &["git", "config", "user.name", "Test User"]);
}

fn test_repo() -> (PathBuf, TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    init_repo_at(&root, "master");
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    (root, temp)
}

fn test_repo_with_remote() -> (PathBuf, PathBuf, TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let remote = temp.path().join("remote.git");
    run_in(
        temp.path(),
        &["git", "init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp.path().join("work");
    fs::create_dir(&root).unwrap();
    init_repo_at(&root, "master");
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    run_in(
        &root,
        &["git", "remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_in(&root, &["git", "push", "-q", "-u", "origin", "master"]);
    (root, remote, temp)
}

fn open_repo(root: &Path) -> RealGitRepository {
    RealGitRepository::open(&root.join(".git")).unwrap()
}

fn status_by_str(repo: &RealGitRepository, prefixes: &[PathBuf]) -> HashMap<String, FileStatus> {
    repo.status(prefixes)
        .unwrap()
        .statuses
        .into_iter()
        .map(|(p, s)| (p.as_str().to_owned(), s))
        .collect()
}

fn index_status(status: FileStatus) -> StatusCode {
    match status {
        FileStatus::Tracked { index_status, .. } => index_status,
        _ => StatusCode::Unmodified,
    }
}

#[test]
fn status_states_prefixes_ignored_and_no_index_mtime_touch() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    assert_eq!(configured_user_name(&root).as_deref(), Some("Test User"));

    // 取消的命令不报成功
    let cancel = GitCancellation::new();
    cancel.cancel();
    assert!(
        repo.run_cancellable_command(
            &mut repo.build_command(&["--version"]),
            "git version",
            &cancel
        )
        .is_err()
    );

    // 修改、未跟踪、忽略目录/文件、.git/info/exclude 以及不回写 index mtime
    fs::write(root.join(".gitignore"), "node_modules/\nignored.log\n").unwrap();
    fs::write(root.join(".git/info/exclude"), "secret.log\n").unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), "x\n").unwrap();
    fs::write(root.join("ignored.log"), "y\n").unwrap();
    fs::write(root.join("secret.log"), "s\n").unwrap();
    fs::write(root.join("new.txt"), "z\n").unwrap();
    fs::write(root.join("src/one.rs"), "1\n").unwrap();
    fs::write(root.join("tracked.txt"), "已修改\n").unwrap();

    let index_path = root.join(".git/index");
    let before_mtime = fs::metadata(&index_path).unwrap().modified().unwrap();
    let by_path = status_by_str(&repo, &[]);
    let after_mtime = fs::metadata(&index_path).unwrap().modified().unwrap();
    assert_eq!(before_mtime, after_mtime);

    assert!(by_path["tracked.txt"].is_modified());
    assert!(matches!(by_path["new.txt"], FileStatus::Untracked));
    assert!(by_path["node_modules"].is_ignored());
    assert!(!by_path.contains_key("node_modules/pkg/index.js"));
    assert!(by_path["ignored.log"].is_ignored());
    assert!(by_path["secret.log"].is_ignored());

    // 路径前缀过滤与文件级忽略
    let src_paths: Vec<_> = repo
        .status(&[PathBuf::from("src")])
        .unwrap()
        .statuses
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert_eq!(
        src_paths,
        vec![zcv_path::RelativePathBuf::from_path(Path::new("src/one.rs")).unwrap()]
    );
    assert!(status_by_str(&repo, &[PathBuf::from("ignored.log")])["ignored.log"].is_ignored());

    // list_worktree_files 包含已跟踪和未跟踪，排除被忽略文件
    let files = repo.list_worktree_files().unwrap();
    assert!(
        files.contains(&PathBuf::from("tracked.txt")) && files.contains(&PathBuf::from("new.txt"))
    );
    assert!(!files.iter().any(|p| p.starts_with("node_modules")));
}

#[test]
fn long_path_batches_preserve_status_and_diff_stats() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    let paths: Vec<_> = (0..240)
        .map(|i| PathBuf::from(format!("{}_{i:03}.txt", "x".repeat(135))))
        .collect();
    for p in &paths {
        fs::write(root.join(p), "第一行\n").unwrap();
    }
    run_in(&root, &["git", "add", "-A"]);
    for p in [paths.first().unwrap(), paths.last().unwrap()] {
        fs::write(root.join(p), "第一行\n第二行\n").unwrap();
    }

    let status = repo.status(&paths).unwrap();
    assert_eq!(status.statuses.len(), paths.len());
    assert_eq!(status.branch.unwrap().branch.as_deref(), Some("master"));

    let staged = repo.diff_stat(true, &paths).unwrap();
    let unstaged = repo.diff_stat(false, &paths).unwrap();
    assert_eq!((staged.len(), unstaged.len()), (paths.len(), 2));
    for p in [paths.first().unwrap(), paths.last().unwrap()] {
        assert_eq!((staged[p].added, unstaged[p].added), (1, 1));
    }
}

#[test]
fn diff_stat_revisions_index_text_and_worktree_restore() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    // load_revisions 读取 HEAD / index / oid / 缺失文件
    let head_oid = repo.head_commit().unwrap().0.unwrap();
    let contents = repo
        .load_revisions(&[
            "HEAD:tracked.txt",
            ":tracked.txt",
            &format!("{head_oid}:tracked.txt"),
            "HEAD:missing.txt",
        ])
        .unwrap();
    let expected = "第一行\n第二行\n".as_bytes();
    assert_eq!(
        (
            contents[0].as_deref(),
            contents[1].as_deref(),
            contents[2].as_deref(),
            contents[3].as_deref()
        ),
        (Some(expected), Some(expected), Some(expected), None)
    );

    // diff_stat 暂存/未暂存/空路径/前缀过滤
    fs::write(root.join("a.txt"), "x\n").unwrap();
    fs::write(root.join("b.txt"), "y\n").unwrap();
    run_in(&root, &["git", "add", "a.txt", "b.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n第三行\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n改动\n").unwrap();
    fs::write(root.join("a.txt"), "x\nx\n").unwrap();

    assert_eq!(
        repo.diff_stat(true, &[])
            .unwrap()
            .get(Path::new("tracked.txt")),
        Some(&DiffStat {
            added: 1,
            deleted: 0
        })
    );
    assert_eq!(
        repo.diff_stat(false, &[])
            .unwrap()
            .get(Path::new("tracked.txt")),
        Some(&DiffStat {
            added: 1,
            deleted: 2
        })
    );
    assert!(
        repo.diff_stat(false, &[PathBuf::new()])
            .unwrap()
            .contains_key(Path::new("tracked.txt"))
    );
    let a_only = repo.diff_stat(false, &[PathBuf::from("a.txt")]).unwrap();
    assert!(a_only.contains_key(Path::new("a.txt")) && !a_only.contains_key(Path::new("b.txt")));

    // set_index_text、restore_worktree 与无序 hunk 编辑应用
    let tracked = PathBuf::from("tracked.txt");
    repo.set_index_text(&tracked, "第一行\n只暂存这一行\n")
        .unwrap();
    let idx = repo
        .load_revisions(&[":tracked.txt"])
        .unwrap()
        .pop()
        .flatten()
        .unwrap();
    assert_eq!(String::from_utf8(idx).unwrap(), "第一行\n只暂存这一行\n");

    let working = "改了\n第二行\n";
    fs::write(root.join("tracked.txt"), working).unwrap();
    repo.restore_worktree(
        &tracked,
        &[HunkEdit::new(0..6, std::sync::Arc::from("第一行"))],
        &WorkingCopySnapshot::from_editor_text(working.as_bytes().to_vec()),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "第一行\n第二行\n"
    );

    assert_eq!(
        apply_hunk_edits_to_text(
            "abcdef",
            &[
                HunkEdit::new(4..6, std::sync::Arc::from("EF")),
                HunkEdit::new(0..2, std::sync::Arc::from("AB"))
            ]
        ),
        "ABcdEF"
    );
}

#[test]
fn remote_fetch_pull_push_and_branch_tracking() {
    let (local_only, _t) = test_repo();
    assert!(!open_repo(&local_only).has_remote().unwrap());

    let (root, remote, _temp) = test_repo_with_remote();
    let repo = open_repo(&root);
    assert!(repo.has_remote().unwrap());

    let b = repo.status(&[]).unwrap().branch.unwrap();
    assert_eq!(
        (b.upstream.as_deref(), b.ahead, b.behind),
        (Some("origin/master"), 0, 0)
    );

    // 本地领先后 push 再回退，验证 fetch / pull / push 与 ahead/behind
    fs::write(root.join("pushed.txt"), "推送内容\n").unwrap();
    run_in(&root, &["git", "add", "pushed.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "待推送提交"]);
    let b = repo.status(&[]).unwrap().branch.unwrap();
    assert_eq!((b.ahead, b.behind), (1, 0));

    repo.push_cancellable(&GitCancellation::new()).unwrap();
    let b = repo.status(&[]).unwrap().branch.unwrap();
    assert_eq!((b.ahead, b.behind), (0, 0));

    run_in(&root, &["git", "reset", "-q", "--hard", "HEAD~1"]);
    repo.fetch_cancellable(&GitCancellation::new()).unwrap();
    assert_eq!(
        git_stdout(
            &root,
            &["git", "rev-list", "--count", "HEAD..origin/master"]
        ),
        "1"
    );

    repo.pull_cancellable(&GitCancellation::new()).unwrap();
    assert_eq!(
        git_stdout(
            &root,
            &["git", "rev-list", "--count", "HEAD..origin/master"]
        ),
        "0"
    );
    assert!(root.join("pushed.txt").exists());

    fs::write(root.join("again.txt"), "再推一次\n").unwrap();
    run_in(&root, &["git", "add", "again.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "再推一次"]);
    repo.push_cancellable(&GitCancellation::new()).unwrap();
    assert_eq!(
        git_stdout(&remote, &["git", "rev-parse", "master"]),
        git_stdout(&root, &["git", "rev-parse", "HEAD"])
    );
}

#[cfg(unix)]
#[test]
fn cancelling_push_terminates_git_and_hook_process_tree() {
    let (root, _remote, _temp) = test_repo_with_remote();
    fs::write(root.join("cancel.txt"), "等待取消\n").unwrap();
    run_in(&root, &["git", "add", "cancel.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "测试取消推送"]);

    let pid_path = root.join("hook-child.pid");
    let hook_path = root.join(".git/hooks/pre-push");
    fs::write(
        &hook_path,
        format!("#!/bin/sh\necho '正在等待测试钩子' >&2\nsleep 30 &\nchild=$!\necho $child > '{}'\nwait $child\n", pid_path.display()),
    )
    .unwrap();
    let mut perm = fs::metadata(&hook_path).unwrap().permissions();
    perm.set_mode(0o755);
    fs::set_permissions(&hook_path, perm).unwrap();
    run_in(
        &root,
        &[
            "git",
            "config",
            "core.hooksPath",
            hook_path.parent().unwrap().to_str().unwrap(),
        ],
    );

    let cancellation = GitCancellation::new();
    let (c2, r2) = (cancellation.clone(), root.clone());
    let thread = std::thread::spawn(move || open_repo(&r2).push_cancellable(&c2));

    let pid = loop {
        if let Ok(pid) = fs::read_to_string(&pid_path)
            && let Ok(pid) = pid.trim().parse::<u32>()
        {
            break pid;
        }
        assert!(!thread.is_finished(), "pre-push 尚未启动即结束");
        std::thread::sleep(Duration::from_millis(10));
    };

    let started = Instant::now();
    cancellation.cancel();
    assert!(thread.join().unwrap().is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        cancellation
            .progress()
            .is_some_and(|p| p.contains("正在等待测试钩子"))
    );

    for _ in 0..100 {
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("取消 push 后钩子子进程仍然存活");
}

#[cfg(windows)]
#[test]
fn cancelling_push_terminates_git_and_hook_process() {
    let (root, _remote, _temp) = test_repo_with_remote();
    fs::write(root.join("cancel.txt"), "等待取消\n").unwrap();
    run_in(&root, &["git", "add", "cancel.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "测试取消推送"]);

    let hook_path = root.join(".git/hooks/pre-push");
    let hook_started = root.join("hook-started");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho started > hook-started\nping 127.0.0.1 -n 31 > /dev/null\n",
    )
    .unwrap();
    run_in(
        &root,
        &[
            "git",
            "config",
            "core.hooksPath",
            hook_path.parent().unwrap().to_str().unwrap(),
        ],
    );

    let cancellation = GitCancellation::new();
    let (c2, r2) = (cancellation.clone(), root.clone());
    let thread = std::thread::spawn(move || open_repo(&r2).push_cancellable(&c2));
    while !hook_started.exists() {
        assert!(!thread.is_finished());
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    cancellation.cancel();
    assert!(thread.join().unwrap().is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn stage_unstage_commit_uncommit_and_init_branch() {
    // init 与 resolve_branch
    assert_eq!(resolve_branch(None, "main"), "main");
    assert_eq!(resolve_branch(Some("dev"), "main"), "dev");
    assert_eq!(resolve_branch(Some("  "), "main"), "main");
    let empty_dir = tempfile::tempdir().unwrap();
    init(empty_dir.path(), "main").unwrap();
    assert!(empty_dir.path().join(".git").is_dir());
    let expected_branch = resolve_branch(configured_default_branch().unwrap().as_deref(), "main");
    assert_eq!(
        git_stdout(
            empty_dir.path(),
            &["git", "symbolic-ref", "--short", "HEAD"]
        ),
        expected_branch
    );
    let empty_repo = open_repo(empty_dir.path());
    assert_eq!(empty_repo.head_commit().unwrap(), (None, None));
    assert!(empty_repo.branches().unwrap().is_empty());

    // stage / unstage / commit / uncommit
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    assert!(repo.commit("无改动提交").is_err());

    fs::write(root.join("tracked.txt"), "修改后的内容\n").unwrap();
    fs::write(root.join("new.txt"), "新文件\n").unwrap();
    let s = status_by_str(&repo, &[]);
    assert_eq!(index_status(s["tracked.txt"]), StatusCode::Unmodified);
    assert!(matches!(s["new.txt"], FileStatus::Untracked));

    repo.stage_paths(&["tracked.txt".into(), "new.txt".into()])
        .unwrap();
    let s = status_by_str(&repo, &[]);
    assert_eq!(
        (index_status(s["tracked.txt"]), index_status(s["new.txt"])),
        (StatusCode::Modified, StatusCode::Added)
    );

    repo.unstage_paths(&["tracked.txt".into(), "new.txt".into()])
        .unwrap();
    let s = status_by_str(&repo, &[]);
    assert_eq!(index_status(s["tracked.txt"]), StatusCode::Unmodified);
    assert!(matches!(s["new.txt"], FileStatus::Untracked));

    repo.stage_paths(&["tracked.txt".into()]).unwrap();
    repo.commit("首行提交\n\n第二行详细说明").unwrap();
    let (oid, subject) = repo.head_commit().unwrap();
    assert_eq!(subject.as_deref(), Some("首行提交"));
    assert_eq!(
        oid.as_deref(),
        Some(git_stdout(&root, &["git", "rev-parse", "HEAD"]).as_str())
    );

    assert_eq!(
        repo.uncommit().unwrap().as_deref(),
        Some("首行提交\n\n第二行详细说明")
    );
    assert_eq!(
        git_stdout(&root, &["git", "log", "-1", "--pretty=format:%s"]),
        "initial"
    );
    assert_eq!(
        index_status(status_by_str(&repo, &[])["tracked.txt"]),
        StatusCode::Modified
    );

    // 撤销根提交保留暂存改动与未诞生分支
    let root_dir = tempfile::tempdir().unwrap();
    init_repo_at(root_dir.path(), "main");
    fs::write(root_dir.path().join("tracked.txt"), "第一次\n").unwrap();
    run_in(root_dir.path(), &["git", "add", "tracked.txt"]);
    run_in(
        root_dir.path(),
        &["git", "commit", "-q", "-m", "第一次提交", "-m", "详细说明"],
    );
    let r = open_repo(root_dir.path());
    assert_eq!(
        r.uncommit().unwrap().as_deref(),
        Some("第一次提交\n\n详细说明")
    );
    assert!(r.head_commit().unwrap().0.is_none() && r.branches().unwrap().is_empty());
    let entry = status_by_str(&r, &[])["tracked.txt"];
    assert!(is_created(entry) && !matches!(entry, FileStatus::Untracked));
    assert_eq!(
        git_stdout(root_dir.path(), &["git", "symbolic-ref", "--short", "HEAD"]),
        "main"
    );
}

#[test]
fn branches_checkout_delete_and_commit_graph() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    repo.create_branch("feature", None).unwrap();
    let by_name: HashMap<_, _> = repo
        .branches()
        .unwrap()
        .into_iter()
        .map(|b| (b.name, b.is_head))
        .collect();
    assert!(!by_name["master"] && by_name["feature"]);

    fs::write(root.join("tracked.txt"), "feature\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "feature commit"]);
    let feature_oid = git_stdout(&root, &["git", "rev-parse", "HEAD"]);

    repo.checkout("master").unwrap();
    assert_eq!(
        repo.branches().unwrap().into_iter().find(|b| b.is_head),
        Some(Branch {
            name: "master".into(),
            is_head: true
        })
    );
    assert!(repo.checkout("nope").is_err());

    fs::write(root.join("tracked.txt"), "master\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "master commit"]);
    let master_oid = git_stdout(&root, &["git", "rev-parse", "HEAD"]);

    let commits = repo.commit_graph(None, 100).unwrap();
    let by_oid: HashMap<_, _> = commits.iter().map(|c| (&c.oid, c)).collect();
    assert_eq!(
        (
            by_oid[&feature_oid].subject.as_str(),
            by_oid[&master_oid].subject.as_str()
        ),
        ("feature commit", "master commit")
    );
    assert!(by_oid[&feature_oid].refs.iter().any(|r| r == "feature"));
    assert!(
        by_oid[&master_oid]
            .refs
            .iter()
            .any(|r| r == "HEAD -> master")
    );

    let first_batch = repo.commit_graph(None, 1).unwrap();
    let second_batch = repo.commit_graph(Some(first_batch.len()), 100).unwrap();
    assert!(second_batch.iter().all(|c| c.oid != first_batch[0].oid));

    // 从指定 base 创建分支、删除分支、detached HEAD 无标记
    repo.create_branch("from_master", Some("master")).unwrap();
    assert_eq!(
        repo.branches()
            .unwrap()
            .into_iter()
            .find(|b| b.is_head)
            .unwrap()
            .name,
        "from_master"
    );
    repo.checkout("master").unwrap();
    repo.delete_branch("from_master").unwrap();
    assert!(
        repo.branches()
            .unwrap()
            .iter()
            .all(|b| b.name != "from_master")
    );

    run_in(&root, &["git", "checkout", "-q", "--detach"]);
    assert!(repo.branches().unwrap().iter().all(|b| !b.is_head));
}

#[test]
fn discard_paths_handles_staged_deleted_literal_untracked_and_binary() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    // 保留暂存版本并恢复已删除文件
    fs::write(root.join("tracked.txt"), "已暂存版本\n").unwrap();
    repo.stage_paths(&["tracked.txt".into()]).unwrap();
    fs::write(root.join("tracked.txt"), "未暂存版本\n").unwrap();
    repo.discard_worktree_paths(&["tracked.txt".into()])
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "已暂存版本\n"
    );
    assert_eq!(
        repo.load_revisions(&[":tracked.txt"]).unwrap()[0].as_deref(),
        Some("已暂存版本\n".as_bytes())
    );
    assert!(repo.status(&[]).unwrap().statuses[0].1.has_staged());
    fs::remove_file(root.join("tracked.txt")).unwrap();
    repo.discard_worktree_paths(&["tracked.txt".into()])
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "已暂存版本\n"
    );

    // 字面量路径、保护未跟踪文件、拒绝越界路径
    for name in ["file[1].txt", "file1.txt"] {
        fs::write(root.join(name), "原版").unwrap();
    }
    repo.stage_paths(&["file[1].txt".into(), "file1.txt".into()])
        .unwrap();
    for name in ["file[1].txt", "file1.txt"] {
        fs::write(root.join(name), "修改").unwrap();
    }
    fs::write(root.join("new.txt"), "新增").unwrap();
    repo.discard_worktree_paths(&["file[1].txt".into()])
        .unwrap();
    assert_eq!(
        (
            fs::read_to_string(root.join("file[1].txt")).unwrap(),
            fs::read_to_string(root.join("file1.txt")).unwrap()
        ),
        ("原版".into(), "修改".into())
    );
    assert!(repo.discard_worktree_paths(&["new.txt".into()]).is_err());
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "新增");
    assert!(
        repo.discard_worktree_paths(&["../tracked.txt".into()])
            .is_err()
    );

    // 二进制文件无损还原
    fs::write(root.join("binary.dat"), [0, 255, 1]).unwrap();
    repo.stage_paths(&["binary.dat".into()]).unwrap();
    fs::write(root.join("binary.dat"), [0, 3, 4]).unwrap();
    repo.discard_worktree_paths(&["binary.dat".into()]).unwrap();
    assert_eq!(fs::read(root.join("binary.dat")).unwrap(), [0, 255, 1]);
}

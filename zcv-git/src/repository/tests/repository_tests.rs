use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    fs,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::{FileStatus, status::StatusCode};

/// 创建带一个初始提交的临时 git 仓库，返回 (仓库根, 目录句柄)。
///
/// `-b master` 固定初始分支名，避免依赖本机 git 的 `init.defaultBranch` 配置。
fn test_repo() -> (PathBuf, TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path().to_path_buf();
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").expect("应写入初始文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    (root, temp_dir)
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .unwrap_or_else(|error| {
            panic!("命令 {:?} 在 {:?} 执行失败：{error}", args, dir);
        });
    assert!(
        output.status.success(),
        "命令 {:?} 失败：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn open_repo(root: &Path) -> RealGitRepository {
    RealGitRepository::open(&root.join(".git")).expect("open 应成功")
}

#[test]
fn cancelled_command_is_not_reported_as_success() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    let cancellation = GitCancellation::new();
    cancellation.cancel();

    let result = repo.run_cancellable_command(
        &mut repo.build_command(&["--version"]),
        "git version",
        &cancellation,
    );
    assert!(result.is_err(), "已取消的命令不能报告为成功");
}

#[test]
fn status_reports_all_states() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    fs::write(root.join("tracked.txt"), "已修改\n").expect("应修改文件");
    fs::write(root.join("new.txt"), "新文件\n").expect("应新建文件");
    fs::remove_file(root.join("tracked.txt")).ok();
    fs::write(root.join("tracked.txt"), "已修改\n").expect("应重新写入");

    let status = repo.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(p, s)| (p.as_path(), s))
        .collect();

    assert!(
        by_path
            .get(Path::new("tracked.txt"))
            .expect("应有 tracked.txt")
            .is_modified()
    );
    assert!(matches!(
        by_path.get(Path::new("new.txt")).expect("应有 new.txt"),
        FileStatus::Untracked
    ));
}

#[test]
fn status_accepts_path_prefixes() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/one.rs"), "1\n").expect("应创建文件");
    fs::write(root.join("two.rs"), "2\n").expect("应创建文件");

    let status = repo.status(&[PathBuf::from("src")]).expect("status 应成功");
    let paths: Vec<_> = status.statuses.iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(
        paths,
        vec![zcv_path::RelativePathBuf::from_path(Path::new("src/one.rs")).unwrap()]
    );
}

#[test]
fn long_path_batches_preserve_status_and_diff_stats() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    let paths = (0..240)
        .map(|index| PathBuf::from(format!("{}_{index:03}.txt", "x".repeat(135))))
        .collect::<Vec<_>>();
    for path in &paths {
        fs::write(root.join(path), "第一行\n").expect("应创建文件");
    }
    run_in(&root, &["git", "add", "-A"]);
    for path in [paths.first().unwrap(), paths.last().unwrap()] {
        fs::write(root.join(path), "第一行\n第二行\n").expect("应修改文件");
    }

    let status = repo.status(&paths).expect("长路径批次应查询成功");
    assert_eq!(status.statuses.len(), paths.len());
    assert_eq!(status.branch.unwrap().branch.as_deref(), Some("master"));

    let staged = repo.diff_stat(true, &paths).expect("暂存行数应查询成功");
    let unstaged = repo.diff_stat(false, &paths).expect("未暂存行数应查询成功");
    assert_eq!(staged.len(), paths.len());
    assert_eq!(unstaged.len(), 2);
    for path in [paths.first().unwrap(), paths.last().unwrap()] {
        assert_eq!(staged.get(path).map(|stat| stat.added), Some(1));
        assert_eq!(unstaged.get(path).map(|stat| stat.added), Some(1));
    }
}

#[test]
fn list_worktree_files_includes_tracked_and_untracked_but_not_ignored() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    fs::write(root.join(".gitignore"), "target/\n").expect("应写入 .gitignore");
    fs::write(root.join("new.txt"), "新文件\n").expect("应新建文件");
    fs::create_dir_all(root.join("target")).expect("应创建被忽略目录");
    fs::write(root.join("target/generated.txt"), "生成\n").expect("应创建被忽略文件");

    let files = repo
        .list_worktree_files()
        .expect("list_worktree_files 应成功");
    assert!(
        files.contains(&PathBuf::from("tracked.txt")),
        "应包含已跟踪文件"
    );
    assert!(
        files.contains(&PathBuf::from("new.txt")),
        "应包含未跟踪文件"
    );
    assert!(
        !files.iter().any(|path| path.starts_with("target")),
        "不应包含被 .gitignore 忽略的文件：{files:?}"
    );
}

#[test]
fn diff_stat_reports_staged_and_unstaged() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    fs::write(root.join("tracked.txt"), "第一行\n第二行\n第三行\n").expect("应修改文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第一行\n改动\n").expect("应再次修改");

    let staged = repo.diff_stat(true, &[]).expect("diff_stat 应成功");
    assert_eq!(
        staged.get(Path::new("tracked.txt")),
        Some(&DiffStat {
            added: 1,
            deleted: 0
        })
    );
    // 工作区相对 index："第二行"→"改动"（+1/-1）且"第三行"被删（-1）。
    let unstaged = repo.diff_stat(false, &[]).expect("diff_stat 应成功");
    assert_eq!(
        unstaged.get(Path::new("tracked.txt")),
        Some(&DiffStat {
            added: 1,
            deleted: 2
        })
    );
}

#[test]
fn diff_stat_with_empty_path_reports_the_whole_worktree() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    fs::write(root.join("tracked.txt"), "第一行\n改动\n").expect("应修改文件");

    let stats = repo
        .diff_stat(false, &[PathBuf::new()])
        .expect("空路径应查询整棵工作树");
    assert!(stats.contains_key(&PathBuf::from("tracked.txt")));
}

#[test]
fn diff_stat_with_path_prefix() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    // diff 只覆盖已跟踪文件，未跟踪文件先 add。
    fs::write(root.join("a.txt"), "x\n").expect("应创建文件");
    fs::write(root.join("b.txt"), "y\n").expect("应创建文件");
    run_in(&root, &["git", "add", "a.txt", "b.txt"]);
    fs::write(root.join("a.txt"), "x\nx\n").expect("应修改文件");

    let stats = repo
        .diff_stat(false, &[PathBuf::from("a.txt")])
        .expect("diff_stat 应成功");
    assert!(stats.contains_key(Path::new("a.txt")));
    assert!(!stats.contains_key(Path::new("b.txt")));
}

#[test]
fn load_revisions_reads_head_and_index_contents() {
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    let (head_oid, _) = repo.head_commit().expect("head_commit 应成功");
    let head_oid = head_oid.expect("应有 HEAD");

    let contents = repo
        .load_revisions(&[
            "HEAD:tracked.txt",
            ":tracked.txt",
            &format!("{head_oid}:tracked.txt"),
            "HEAD:missing.txt",
        ])
        .expect("load_revisions 应成功");

    let expected = "第一行\n第二行\n".as_bytes();
    assert_eq!(contents[0].as_deref(), Some(expected));
    assert_eq!(contents[1].as_deref(), Some(expected));
    assert_eq!(contents[2].as_deref(), Some(expected));
    assert_eq!(contents[3], None);
}

#[test]
fn status_does_not_touch_index_mtime() {
    // --no-optional-locks 生效：扫描不应回写 index（racy-git 写回），
    // 否则会产生"扫描 → fs 事件 → 再扫描"的自触发循环。
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    let index_path = root.join(".git/index");
    fs::write(root.join("tracked.txt"), "修改\n").expect("应修改文件");

    let before = fs::metadata(&index_path)
        .expect("index 应存在")
        .modified()
        .expect("mtime");
    repo.status(&[]).expect("status 应成功");
    let after = fs::metadata(&index_path)
        .expect("index 应存在")
        .modified()
        .expect("mtime");

    assert_eq!(before, after, "status 不应回写 index");
}

#[test]
fn status_reports_ignored_entries_with_ignored_matching() {
    // --ignored=matching 语义：被忽略目录目录级输出（`!! dir/`），
    // 未被目录覆盖的忽略文件逐条输出（含 .git/info/exclude 命中），
    // 未跟踪文件仍逐条输出。
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);

    fs::write(root.join(".gitignore"), "node_modules/\nignored.log\n").expect("应写入 .gitignore");
    fs::create_dir_all(root.join("node_modules/pkg")).expect("应创建目录");
    fs::write(root.join("node_modules/pkg/index.js"), "x\n").expect("应创建文件");
    fs::write(root.join("ignored.log"), "y\n").expect("应创建文件");
    fs::write(root.join("new.txt"), "z\n").expect("应创建文件");
    fs::write(root.join("tracked.txt"), "修改\n").expect("应修改文件");

    let status = repo.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(p, s)| (p.as_path(), s))
        .collect();

    assert!(
        by_path
            .get(Path::new("node_modules"))
            .expect("忽略目录应有条目")
            .is_ignored()
    );
    assert!(
        by_path
            .get(Path::new("ignored.log"))
            .expect("忽略文件应有条目")
            .is_ignored()
    );
    assert!(matches!(
        by_path
            .get(Path::new("new.txt"))
            .expect("未跟踪文件应有条目"),
        FileStatus::Untracked
    ));
    assert!(
        by_path
            .get(Path::new("tracked.txt"))
            .expect("已跟踪修改应有条目")
            .is_modified()
    );
    // 忽略目录内部不逐文件展开。
    assert!(!by_path.contains_key(Path::new("node_modules/pkg/index.js")));
}

#[test]
fn status_reports_info_exclude_ignores() {
    // .git/info/exclude 是仓库级忽略，自解析 .gitignore 覆盖不到。
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    fs::write(root.join(".git/info/exclude"), "secret.log\n").expect("应写入 exclude");
    fs::write(root.join("secret.log"), "x\n").expect("应创建文件");

    let status = repo.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(p, s)| (p.as_path(), s))
        .collect();
    assert!(
        by_path
            .get(Path::new("secret.log"))
            .expect("info/exclude 命中应有条目")
            .is_ignored()
    );
}

#[test]
fn status_with_path_prefix_reports_file_level_ignored() {
    // 增量刷新传具体文件路径时，ignored 按文件级输出。
    let (root, _temp) = test_repo();
    let repo = open_repo(&root);
    fs::write(root.join(".gitignore"), "ignored.log\n").expect("应写入 .gitignore");
    fs::write(root.join("ignored.log"), "y\n").expect("应创建文件");

    let status = repo
        .status(&[PathBuf::from("ignored.log")])
        .expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(p, s)| (p.as_path(), s))
        .collect();
    assert!(
        by_path
            .get(Path::new("ignored.log"))
            .expect("路径参数下忽略文件应有条目")
            .is_ignored()
    );
}

/// 创建「本地裸远程 + 已推送初始提交的工作仓库」对，返回 (工作仓库根, 裸远程根, 临时目录句柄)。
///
/// 工作仓库与裸远程共用同一个 temp_dir，保证返回后目录仍存活。
fn test_repo_with_remote() -> (PathBuf, PathBuf, TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let remote = temp_dir.path().join("remote.git");
    run_in(
        temp_dir.path(),
        &["git", "init", "-q", "--bare", remote.to_str().unwrap()],
    );
    let root = temp_dir.path().join("work");
    fs::create_dir(&root).expect("应创建工作仓库目录");
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").expect("应写入初始文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    run_in(
        &root,
        &["git", "remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_in(&root, &["git", "push", "-q", "-u", "origin", "master"]);
    (root, remote, temp_dir)
}

#[test]
fn fetch_pull_push_work_against_remote() {
    let (root, remote, _temp) = test_repo_with_remote();
    let repo = open_repo(&root);

    // 制造"本地领先远程一个提交"：提交后 push，再回退本地 HEAD。
    fs::write(root.join("pushed.txt"), "推送内容\n").expect("应写入文件");
    run_in(&root, &["git", "add", "pushed.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "待推送提交"]);
    run_in(&root, &["git", "push", "-q", "origin", "master"]);
    run_in(&root, &["git", "reset", "-q", "--hard", "HEAD~1"]);

    // fetch：本地引用更新为远程状态，工作树不动。
    repo.fetch_cancellable(&GitCancellation::new())
        .expect("fetch 应成功");
    let ahead = run_in(
        &root,
        &["git", "rev-list", "--count", "HEAD..origin/master"],
    );
    assert_eq!(
        String::from_utf8_lossy(&ahead.stdout).trim(),
        "1",
        "fetch 后本地应落后远程一个提交"
    );

    // pull：合并远程提交，本地追上远程。
    repo.pull_cancellable(&GitCancellation::new())
        .expect("pull 应成功");
    let behind = run_in(
        &root,
        &["git", "rev-list", "--count", "HEAD..origin/master"],
    );
    assert_eq!(
        String::from_utf8_lossy(&behind.stdout).trim(),
        "0",
        "pull 后本地应追上远程"
    );
    assert!(
        root.join("pushed.txt").exists(),
        "pull 应带下远程提交的文件"
    );

    // push：把新提交推送到远程。
    fs::write(root.join("again.txt"), "再推一次\n").expect("应写入文件");
    run_in(&root, &["git", "add", "again.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "再推一次"]);
    repo.push_cancellable(&GitCancellation::new())
        .expect("push 应成功");
    // 从远程裸仓库验证提交已到达（bare 仓库 HEAD 指向 master）。
    let remote_head = run_in(&remote, &["git", "rev-parse", "master"]);
    let local_head = run_in(&root, &["git", "rev-parse", "HEAD"]);
    assert_eq!(
        String::from_utf8_lossy(&remote_head.stdout).trim(),
        String::from_utf8_lossy(&local_head.stdout).trim(),
        "push 后远程应指向本地 HEAD"
    );
}

#[cfg(unix)]
#[test]
fn cancelling_push_terminates_git_and_hook_process_tree() {
    let (root, _remote, _temp) = test_repo_with_remote();
    fs::write(root.join("cancel.txt"), "等待取消\n").expect("应写入待推送文件");
    run_in(&root, &["git", "add", "cancel.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "测试取消推送"]);

    let pid_path = root.join("hook-child.pid");
    let hook_path = root.join(".git/hooks/pre-push");
    // 进度行必须先于 PID 文件写入：见到 PID 文件即触发 SIGINT，若进度行在其后书写，高负载下钩子可能在两行之间被抢占，导致进度丢失。
    fs::write(
        &hook_path,
        format!(
            "#!/bin/sh\necho '正在等待测试钩子' >&2\nsleep 30 &\nchild=$!\necho $child > '{}'\nwait $child\n",
            pid_path.display()
        ),
    )
    .expect("应写入 pre-push 钩子");
    let mut permissions = fs::metadata(&hook_path)
        .expect("应读取钩子权限")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("应设置钩子可执行权限");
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
    let push_cancellation = cancellation.clone();
    let push_root = root.clone();
    let push_thread =
        std::thread::spawn(move || open_repo(&push_root).push_cancellable(&push_cancellation));

    let pid = loop {
        if let Ok(pid) = fs::read_to_string(&pid_path)
            && let Ok(pid) = pid.trim().parse::<u32>()
        {
            break pid;
        }
        if push_thread.is_finished() {
            let result = push_thread.join().expect("推送线程不应异常");
            panic!("pre-push 子进程尚未启动，push 已结束：{result:#?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    // 只计量取消阶段；hook 启动耗时不属于进程树终止契约。
    let started = Instant::now();
    cancellation.cancel();
    let result = push_thread.join().expect("推送线程不应异常");
    assert!(result.is_err(), "取消后的 push 应返回错误");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "取消不应长时间阻塞"
    );
    assert!(
        cancellation
            .progress()
            .is_some_and(|progress| progress.contains("正在等待测试钩子")),
        "应保留 git 最近一行进度"
    );

    for _ in 0..100 {
        let alive = unsafe { libc::kill(pid as i32, 0) } == 0;
        if !alive {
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
    fs::write(root.join("cancel.txt"), "等待取消\n").expect("应写入待推送文件");
    run_in(&root, &["git", "add", "cancel.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "测试取消推送"]);

    let hook_path = root.join(".git/hooks/pre-push");
    let hook_started_path = root.join("hook-started");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho started > hook-started\nping 127.0.0.1 -n 31 > /dev/null\n",
    )
    .expect("应写入 Windows pre-push 钩子");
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
    let push_cancellation = cancellation.clone();
    let push_root = root.clone();
    let push_thread =
        std::thread::spawn(move || open_repo(&push_root).push_cancellable(&push_cancellation));

    while !hook_started_path.exists() {
        if push_thread.is_finished() {
            let result = push_thread.join().expect("推送线程不应异常");
            panic!("Windows pre-push 钩子尚未启动，push 已结束：{result:#?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // 只计量取消阶段；hook 启动耗时不属于进程树终止契约。
    let started = Instant::now();
    cancellation.cancel();
    let result = push_thread.join().expect("推送线程不应异常");
    assert!(result.is_err(), "取消后的 push 应返回错误");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "取消不应等待 Windows hook 自然结束"
    );
}

#[test]
fn has_remote_reports_true_and_false() {
    let (root, _temp) = test_repo();
    assert!(!open_repo(&root).has_remote().expect("has_remote 应成功"));

    let (root, _remote, _temp) = test_repo_with_remote();
    assert!(open_repo(&root).has_remote().expect("has_remote 应成功"));
}

#[test]
fn status_reports_branch_tracking() {
    let (root, _remote, _temp) = test_repo_with_remote();
    let repo = open_repo(&root);

    // 与远程同步：无 ahead/behind。
    let branch = repo
        .status(&[])
        .expect("status 应成功")
        .branch
        .expect("应有头行");
    assert_eq!(branch.upstream.as_deref(), Some("origin/master"));
    assert_eq!((branch.ahead, branch.behind), (0, 0));

    // 本地新提交 → ahead 1（可推送）。
    fs::write(root.join("new.txt"), "新提交\n").expect("应写入文件");
    run_in(&root, &["git", "add", "new.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "本地提交"]);
    let branch = repo
        .status(&[])
        .expect("status 应成功")
        .branch
        .expect("应有头行");
    assert_eq!((branch.ahead, branch.behind), (1, 0));

    // push 后回到同步（徽标消失的依据）。
    repo.push_cancellable(&GitCancellation::new())
        .expect("push 应成功");
    let branch = repo
        .status(&[])
        .expect("status 应成功")
        .branch
        .expect("应有头行");
    assert_eq!((branch.ahead, branch.behind), (0, 0));
}

/// set_index_text 原样写入调用方已经确定的完整 index 文本。
#[test]
fn set_index_text_writes_exact_content() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    let tracked = PathBuf::from("tracked.txt");
    repository
        .set_index_text(&tracked, "第一行\n只暂存这一行\n")
        .expect("应写入 index 文本");
    let index_text = repository
        .load_revisions(&[":tracked.txt"])
        .expect("应读取 index 文本")
        .pop()
        .flatten()
        .expect("index 应包含文件");
    assert_eq!(
        String::from_utf8(index_text).expect("index 应为 UTF-8"),
        "第一行\n只暂存这一行\n"
    );
}

/// 还原用捕获的工作区文本应用确定的编辑并写回工作区文件。
#[test]
fn restore_worktree_writes_edited_captured_text() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    let tracked = PathBuf::from("tracked.txt");
    let working = "改了\n第二行\n";
    fs::write(root.join("tracked.txt"), working).expect("应写入工作区");
    repository
        .restore_worktree(
            &tracked,
            &[HunkEdit::new(0..6, std::sync::Arc::from("第一行"))],
            &WorkingCopySnapshot::from_editor_text(working.as_bytes().to_vec()),
        )
        .expect("应还原工作区文本");
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).expect("应读取工作区文件"),
        "第一行\n第二行\n"
    );
}

/// 纯函数：编辑与传入顺序无关。
#[test]
fn hunk_edit_application_is_order_independent() {
    let target = "abcdef";
    let edits = vec![
        HunkEdit::new(4..6, std::sync::Arc::from("EF")),
        HunkEdit::new(0..2, std::sync::Arc::from("AB")),
    ];
    assert_eq!(apply_hunk_edits_to_text(target, &edits), "ABcdEF");
}

/// 提取 FileStatus 的 index 状态（非 Tracked 视为 Unmodified）。
fn index_status(status: &FileStatus) -> StatusCode {
    match status {
        FileStatus::Tracked { index_status, .. } => *index_status,
        _ => StatusCode::Unmodified,
    }
}

#[test]
fn stage_and_unstage_paths_move_index_state() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    let tracked = Path::new("tracked.txt");
    let new_file = Path::new("new.txt");

    // 修改已跟踪文件 + 新建文件。
    fs::write(root.join("tracked.txt"), "修改后的内容\n").expect("应修改文件");
    fs::write(root.join("new.txt"), "新文件\n").expect("应新建文件");

    // 初始：均已未暂存（index 未动）。
    let status = repository.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(path, status)| (path.as_path(), status))
        .collect();
    assert_eq!(index_status(by_path[tracked]), StatusCode::Unmodified);
    assert!(by_path[tracked].is_modified());
    assert!(matches!(by_path[new_file], FileStatus::Untracked));

    // 暂存两个路径 → index 出现对应状态（修改 + 新增）。
    repository
        .stage_paths(&[tracked.to_path_buf(), new_file.to_path_buf()])
        .expect("stage 应成功");
    let status = repository.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(path, status)| (path.as_path(), status))
        .collect();
    assert_eq!(index_status(by_path[tracked]), StatusCode::Modified);
    assert_eq!(index_status(by_path[new_file]), StatusCode::Added);

    // 取消暂存 → 回到未暂存/未跟踪（新建文件移出 index）。
    repository
        .unstage_paths(&[tracked.to_path_buf(), new_file.to_path_buf()])
        .expect("unstage 应成功");
    let status = repository.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(path, status)| (path.as_path(), status))
        .collect();
    assert_eq!(index_status(by_path[tracked]), StatusCode::Unmodified);
    assert!(matches!(by_path[new_file], FileStatus::Untracked));
}

#[test]
fn init_creates_repository_with_configured_branch() {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path().to_path_buf();

    init(&root, "main").expect("init 应成功");
    assert!(root.join(".git").is_dir(), "应创建 .git 目录");

    // 期望分支由本机全局 init.defaultBranch 决定（未配置则用 fallback），
    // 与实现同路径计算，避免测试依赖具体机器配置。
    let expected = resolve_branch(
        configured_default_branch()
            .expect("读取配置应成功")
            .as_deref(),
        "main",
    );
    let head = run_in(&root, &["git", "symbolic-ref", "--short", "HEAD"]);
    assert_eq!(
        String::from_utf8_lossy(&head.stdout).trim(),
        expected,
        "初始分支应使用 init.defaultBranch 或 fallback"
    );
}

#[test]
fn resolve_branch_uses_configured_or_fallback() {
    assert_eq!(resolve_branch(None, "main"), "main");
    assert_eq!(resolve_branch(Some("dev"), "main"), "dev");
    assert_eq!(resolve_branch(Some("  "), "main"), "main");
}

#[test]
fn commit_creates_commit_and_reports_subject() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);

    fs::write(root.join("tracked.txt"), "修改后的内容\n").expect("应修改文件");
    repository
        .stage_paths(&[PathBuf::from("tracked.txt")])
        .expect("stage 应成功");
    // 标准提交消息：subject + 空行 + body；%s 只取首行。
    repository
        .commit("首行提交\n\n第二行详细说明")
        .expect("commit 应成功");

    // subject 只取首行（%(contents:subject)）。
    let (_, subject) = repository.head_commit().expect("查询应成功");
    assert_eq!(subject.as_deref(), Some("首行提交"));
    // oid 与直接执行 git 对照。
    let oid = run_in(&root, &["git", "rev-parse", "HEAD"]);
    let (queried_oid, _) = repository.head_commit().expect("查询应成功");
    assert_eq!(
        queried_oid.as_deref(),
        Some(String::from_utf8_lossy(&oid.stdout).trim())
    );
}

#[test]
fn head_commit_none_without_head() {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    run_in(temp_dir.path(), &["git", "init", "-q", "-b", "master"]);
    let repository = open_repo(temp_dir.path());

    let (oid, subject) = repository.head_commit().expect("查询应成功");
    assert_eq!(oid, None);
    assert_eq!(subject, None);
}

#[test]
fn commit_fails_without_changes() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);

    // 干净工作树：git 报 nothing to commit，run_command 带 stderr 返回错误。
    assert!(repository.commit("无改动提交").is_err());
}

#[test]
fn uncommit_returns_full_message_and_rewinds_head() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);

    fs::write(root.join("tracked.txt"), "第二次修改\n").expect("应修改文件");
    repository
        .stage_paths(&[PathBuf::from("tracked.txt")])
        .expect("stage 应成功");
    repository
        .commit("第二次提交\n\n详细说明")
        .expect("commit 应成功");

    // uncommit 返回被撤销提交的完整消息（含 body，%B 保留空行），HEAD 回退到 initial。
    let message = repository
        .uncommit()
        .expect("uncommit 应成功")
        .expect("应返回被撤销提交的消息");
    assert_eq!(message, "第二次提交\n\n详细说明");
    let log = run_in(&root, &["git", "log", "-1", "--pretty=format:%s"]);
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "initial");

    // --soft：改动保留在 index（staged）。
    let status = repository.status(&[]).expect("status 应成功");
    let by_path: HashMap<_, _> = status
        .statuses
        .iter()
        .map(|(path, status)| (path.as_path(), status))
        .collect();
    assert_eq!(
        index_status(by_path[Path::new("tracked.txt")]),
        StatusCode::Modified
    );
}

#[test]
fn uncommit_root_commit_preserves_staged_work_and_unborn_branch() {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path();
    run_in(root, &["git", "init", "-q", "-b", "main"]);
    run_in(root, &["git", "config", "user.email", "test@example.com"]);
    run_in(root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一次提交的内容\n").expect("应写入文件");
    run_in(root, &["git", "add", "tracked.txt"]);
    run_in(
        root,
        &["git", "commit", "-q", "-m", "第一次提交", "-m", "详细说明"],
    );

    let repository = open_repo(root);
    let message = repository
        .uncommit()
        .expect("根提交应可撤销")
        .expect("应返回被撤销提交的消息");
    assert_eq!(message, "第一次提交\n\n详细说明");

    assert!(
        repository
            .head_commit()
            .expect("head_commit 应成功")
            .0
            .is_none()
    );
    assert!(repository.branches().expect("branches 应成功").is_empty());
    let status = repository.status(&[]).expect("status 应成功");
    let entry = status
        .statuses
        .iter()
        .find(|(path, _)| path.as_path() == Path::new("tracked.txt"))
        .map(|(_, status)| *status)
        .expect("撤销后应保留文件状态");
    assert!(entry.is_created(), "撤销根提交后文件应继续处于新增状态");
    assert!(
        !matches!(entry, FileStatus::Untracked),
        "撤销根提交后文件应继续保留在暂存区"
    );

    let head = run_in(root, &["git", "symbolic-ref", "--short", "HEAD"]);
    assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "main");
}

#[test]
fn branches_lists_local_branches_with_head_marker() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    // for-each-ref 按 refname 字典序输出，断言按名字查找不依赖顺序。
    // 切到新分支后 HEAD 标记应跟随。
    run_in(&root, &["git", "checkout", "-q", "-b", "feature"]);
    let branches = repository.branches().expect("branches 应成功");
    let by_name: HashMap<_, _> = branches
        .iter()
        .map(|branch| (branch.name.as_str(), branch.is_head))
        .collect();
    assert!(!by_name["master"]);
    assert!(by_name["feature"]);

    run_in(&root, &["git", "checkout", "-q", "master"]);
    let branches = repository.branches().expect("branches 应成功");
    assert_eq!(
        branches
            .iter()
            .find(|branch| branch.is_head)
            .expect("应有当前分支"),
        &Branch {
            name: "master".into(),
            is_head: true,
        }
    );
}

#[test]
fn branches_empty_in_empty_repository() {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    run_in(temp_dir.path(), &["git", "init", "-q", "-b", "master"]);
    let repository = open_repo(temp_dir.path());
    assert_eq!(repository.branches().expect("branches 应成功"), vec![]);
}

#[test]
fn branches_has_no_head_marker_when_detached() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    run_in(&root, &["git", "checkout", "-q", "--detach"]);
    assert!(
        repository
            .branches()
            .expect("branches 应成功")
            .iter()
            .all(|branch| !branch.is_head)
    );
}

#[test]
fn checkout_switches_branch() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    run_in(&root, &["git", "checkout", "-q", "-b", "feature"]);

    repository.checkout("master").expect("checkout 应成功");
    let current = repository
        .branches()
        .expect("branches 应成功")
        .into_iter()
        .find(|branch| branch.is_head)
        .expect("应有当前分支");
    assert_eq!(current.name, "master");
}

#[test]
fn checkout_fails_for_unknown_branch() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    assert!(repository.checkout("nope").is_err());
}

#[test]
fn commit_graph_includes_all_branch_refs() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);

    repository
        .create_branch("feature", None)
        .expect("应创建并切换 feature 分支");
    fs::write(root.join("tracked.txt"), "feature\n").expect("应修改 feature 文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "feature commit"]);
    let feature_oid = String::from_utf8_lossy(&run_in(&root, &["git", "rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();

    repository.checkout("master").expect("应切回 master 分支");
    fs::write(root.join("tracked.txt"), "master\n").expect("应修改 master 文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "master commit"]);
    let master_oid = String::from_utf8_lossy(&run_in(&root, &["git", "rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();

    let commits = repository
        .commit_graph(None, 100)
        .expect("提交图查询应成功");
    let by_oid: HashMap<_, _> = commits.iter().map(|commit| (&commit.oid, commit)).collect();
    assert_eq!(by_oid[&feature_oid].subject, "feature commit");
    assert_eq!(by_oid[&master_oid].subject, "master commit");
    assert!(
        by_oid[&feature_oid]
            .refs
            .iter()
            .any(|reference| reference == "feature")
    );
    assert!(
        by_oid[&master_oid]
            .refs
            .iter()
            .any(|reference| reference == "HEAD -> master")
    );

    let first_batch = repository
        .commit_graph(None, 1)
        .expect("首批提交图查询应成功");
    let second_batch = repository
        .commit_graph(Some(first_batch.len()), 100)
        .expect("后续提交图查询应成功");
    assert!(
        second_batch
            .iter()
            .all(|commit| commit.oid != first_batch[0].oid)
    );
}

#[test]
fn create_branch_creates_and_switches() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);

    // base 省略：从当前 HEAD 创建并切换。
    repository
        .create_branch("feature", None)
        .expect("create_branch 应成功");
    let current = repository
        .branches()
        .expect("branches 应成功")
        .into_iter()
        .find(|branch| branch.is_head)
        .expect("应有当前分支");
    assert_eq!(current.name, "feature");

    // 显式 base：从 master 创建并切换。
    repository
        .create_branch("from_master", Some("master"))
        .expect("create_branch 应成功");
    let current = repository
        .branches()
        .expect("branches 应成功")
        .into_iter()
        .find(|branch| branch.is_head)
        .expect("应有当前分支");
    assert_eq!(current.name, "from_master");
}

#[test]
fn delete_branch_removes_local_branch() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    repository
        .create_branch("feature", None)
        .expect("create_branch 应成功");
    repository.checkout("master").expect("checkout 应成功");

    repository
        .delete_branch("feature")
        .expect("delete_branch 应成功");
    assert!(
        repository
            .branches()
            .expect("branches 应成功")
            .iter()
            .all(|branch| branch.name != "feature")
    );
}

#[test]
fn discard_paths_keeps_staged_content_and_restores_deleted_files() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    fs::write(root.join("tracked.txt"), "已暂存版本\n").unwrap();
    repository.stage_paths(&["tracked.txt".into()]).unwrap();
    fs::write(root.join("tracked.txt"), "未暂存版本\n").unwrap();
    repository
        .discard_worktree_paths(&["tracked.txt".into()])
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "已暂存版本\n"
    );
    assert_eq!(
        repository.load_revisions(&[":tracked.txt"]).unwrap()[0].as_deref(),
        Some("已暂存版本\n".as_bytes())
    );
    assert!(repository.status(&[]).unwrap().statuses[0].1.has_staged());
    fs::remove_file(root.join("tracked.txt")).unwrap();
    repository
        .discard_worktree_paths(&["tracked.txt".into()])
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "已暂存版本\n"
    );
}
#[test]
fn discard_paths_are_literal_and_preserve_untracked_files() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    for name in ["file[1].txt", "file1.txt"] {
        fs::write(root.join(name), "原版").unwrap();
    }
    repository
        .stage_paths(&["file[1].txt".into(), "file1.txt".into()])
        .unwrap();
    for name in ["file[1].txt", "file1.txt"] {
        fs::write(root.join(name), "修改").unwrap();
    }
    fs::write(root.join("new.txt"), "新增").unwrap();
    repository
        .discard_worktree_paths(&["file[1].txt".into()])
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("file[1].txt")).unwrap(),
        "原版"
    );
    assert_eq!(fs::read_to_string(root.join("file1.txt")).unwrap(), "修改");
    assert!(
        repository
            .discard_worktree_paths(&["new.txt".into()])
            .is_err()
    );
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "新增");
    assert!(
        repository
            .discard_worktree_paths(&["../tracked.txt".into()])
            .is_err()
    );
}
#[test]
fn discard_paths_restores_binary_files_without_text_decoding() {
    let (root, _temp) = test_repo();
    let repository = open_repo(&root);
    fs::write(root.join("binary.dat"), [0, 255, 1]).unwrap();
    repository.stage_paths(&["binary.dat".into()]).unwrap();
    fs::write(root.join("binary.dat"), [0, 3, 4]).unwrap();
    repository
        .discard_worktree_paths(&["binary.dat".into()])
        .unwrap();
    assert_eq!(fs::read(root.join("binary.dat")).unwrap(), [0, 255, 1]);
}

#[test]
fn configured_user_name_reads_local_repo_value() {
    let (root, _temp) = test_repo();
    assert_eq!(configured_user_name(&root).as_deref(), Some("Test User"));
}

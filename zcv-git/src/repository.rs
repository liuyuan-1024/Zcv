//! git 命令行的同步封装：`.git` 目录解析与命令执行。
//!
//! 仓库发现（沿祖先查找 / 项目树内遍历）是项目管理层的决策，由 worktree 快照层负责（发现逻辑在 worktree crate，git crate 只做命令封装与输出解析）。
//! 所有方法同步阻塞执行，由调用方负责移入后台线程。

use std::{
    collections::HashMap,
    fs,
    io::{BufRead as _, BufReader, ErrorKind, Read, Write as _},
    ops::Range,
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use crate::{
    FileStatus,
    paths::{self, revision_path},
    status::{DiffStat, GitStatus, parse_numstat},
};
use anyhow::{Context as _, Result, bail, ensure};
use gpui_util::new_std_command;
use zcv_path::{AbsolutePathBuf, RelativePathBuf};

mod platform;

/// 可作为差异文本来源的 Git 修订。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GitRevision {
    Head,
    Index,
}

/// 对单个 diff hunk 执行的 Git 写操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitHunkOperation {
    /// 把工作区相对 index 的 hunk 写入 index。
    Stage,
    /// 把 index 相对 HEAD 的 hunk 从 index 中移除。
    Unstage,
    /// 用 index 内容还原工作区 hunk。
    Restore,
}

/// 一次已经确定的字节替换。
///
/// 范围与 `replacement` 都属于目标文本坐标系（暂存/取消暂存为 index 文本，还原为工作区文本）。
/// 调用方保证编辑相对同一基准文本、范围互不重叠且落在文本边界内；本类型只表达结果，不携带旧文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunkEdit {
    pub range: Range<usize>,
    pub replacement: Arc<str>,
}

impl HunkEdit {
    pub fn new(range: Range<usize>, replacement: Arc<str>) -> Self {
        Self { range, replacement }
    }
}

/// 一次 hunk 操作绑定的工作区文本快照。
///
/// 编辑器操作必须携带已捕获的文本，避免后台重新读取磁盘而与 anchor 范围脱节。
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WorkingCopySnapshot(Arc<[u8]>);

impl WorkingCopySnapshot {
    pub fn from_editor_text(text: Vec<u8>) -> Self {
        Self(Arc::from(text))
    }

    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// 单个具体 git 进程的取消句柄。
///
/// 每次远程操作都持有全新句柄。进程编号与操作类型刻意分离，确保取消旧推送永远不会影响后续推送。
#[derive(Clone, Default)]
pub struct GitCancellation {
    inner: Arc<GitCancellationInner>,
}

#[derive(Default)]
struct GitCancellationInner {
    requested: AtomicBool,
    process_id: AtomicU32,
    progress: Mutex<Option<String>>,
}

impl GitCancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.requested.load(Ordering::Acquire)
    }

    /// 中断整个 git 进程树；若未及时退出则强制终止。本方法不会阻塞界面线程。
    pub fn cancel(&self) {
        if self.inner.requested.swap(true, Ordering::AcqRel) {
            return;
        }
        let process_id = self.inner.process_id.load(Ordering::Acquire);
        if process_id == 0 {
            return;
        }
        self.begin_termination(process_id);
    }

    pub fn progress(&self) -> Option<String> {
        self.inner.progress.lock().ok()?.clone()
    }

    fn attach(&self, process_id: u32) {
        self.inner.process_id.store(process_id, Ordering::Release);
        if self.is_cancelled() {
            self.begin_termination(process_id);
        }
    }

    fn detach(&self, process_id: u32) {
        let _ = self.inner.process_id.compare_exchange(
            process_id,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    fn set_progress(&self, progress: String) {
        if let Ok(mut current) = self.inner.progress.lock() {
            *current = Some(progress);
        }
    }

    fn begin_termination(&self, process_id: u32) {
        platform::interrupt(process_id);
        let inner = Arc::clone(&self.inner);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(1500));
            if inner.process_id.load(Ordering::Acquire) == process_id {
                platform::kill(process_id);
            }
        });
    }
}

fn read_stream<R: Read>(mut stream: R, progress: Option<GitCancellation>) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut pending_line = Vec::new();
    loop {
        let read = stream.read(&mut chunk).context("读取 git 输出失败")?;
        if read == 0 {
            break;
        }
        output.extend_from_slice(&chunk[..read]);
        if let Some(progress) = &progress {
            for byte in &chunk[..read] {
                if matches!(*byte, b'\r' | b'\n') {
                    publish_progress(progress, &pending_line);
                    pending_line.clear();
                } else {
                    pending_line.push(*byte);
                }
            }
        }
    }
    if let Some(progress) = &progress {
        publish_progress(progress, &pending_line);
    }
    Ok(output)
}

fn publish_progress(cancellation: &GitCancellation, line: &[u8]) {
    let line = String::from_utf8_lossy(line);
    let line = line.trim();
    if !line.is_empty() {
        cancellation.set_progress(line.to_string());
    }
}

/// 对单个 git 仓库的命令行封装。
///
/// 全部方法同步阻塞，调用方需移到后台线程执行；失败统一返回带 stderr 的 anyhow 错误。
pub trait GitRepository: Send + Sync {
    /// 仓库工作目录（status 路径参数的基准）。
    fn working_directory(&self) -> &Path;

    /// 列出工作目录下 Git 工作树中的文件（已跟踪 + 未跟踪且未被忽略）。
    ///
    /// 返回相对仓库工作目录的路径；`-z` 保证含空格与换行的路径不被截断。
    /// 输出顺序与 git ls-files 一致（路径字典序）。
    fn list_worktree_files(&self) -> Result<Vec<PathBuf>>;

    /// 查询指定路径的 git 状态（`git status --porcelain=v1 -z`）。
    ///
    /// `paths` 为空时查询全仓库；路径相对仓库根（unix 分隔符），空字符串表示整棵工作树。
    fn status(&self, paths: &[PathBuf]) -> Result<GitStatus>;

    /// 是否配置了至少一个 remote（`git remote` 输出非空）。
    fn has_remote(&self) -> Result<bool>;

    /// 查询 diff 行数统计：`staged` 为 index↔HEAD（`--cached`），否则为 worktree↔index。
    fn diff_stat(&self, staged: bool, paths: &[PathBuf]) -> Result<HashMap<PathBuf, DiffStat>>;

    /// 用捕获的工作区文本应用确定的字节替换并写回工作区文件（还原变更块）。
    ///
    /// 后台执行阶段不再重新执行磁盘 diff 定位变更块；暂存/取消暂存走 set_index_text。
    fn restore_worktree(
        &self,
        path: &Path,
        edits: &[HunkEdit],
        working_snapshot: &WorkingCopySnapshot,
    ) -> Result<()>;

    /// 按暂存区恢复明确的已跟踪文件，不修改 index，不接受目录或未跟踪文件。
    fn discard_worktree_paths(&self, paths: &[PathBuf]) -> Result<()>;

    /// 写入调用方已确定的完整 index 文本。
    fn set_index_text(&self, path: &Path, content: &str) -> Result<()>;

    /// 清除路径上的冲突 stage，并以当前分支（stage 2）作为未暂存基线。
    ///
    /// 工作区内容由调用方另行写入；
    /// 这里只负责让 Git 不再把路径报告为未合并。
    fn clear_conflict(&self, path: &Path) -> Result<()>;

    /// 批量读取 revision（如 `HEAD:path`、`:path`）的 blob 内容，缺失的 revision 为 `None`。
    fn load_revisions(&self, revs: &[&str]) -> Result<Vec<Option<Vec<u8>>>>;

    /// 可取消的远端同步（`git fetch`，默认 remote/upstream）。
    /// 实现负责在取消时终止底层进程树。
    fn fetch_cancellable(&self, cancellation: &GitCancellation) -> Result<()>;

    /// 可取消的拉取并合并（`git pull`，默认 upstream）。
    fn pull_cancellable(&self, cancellation: &GitCancellation) -> Result<()>;

    /// 可取消的推送（`git push`，默认 upstream）。
    fn push_cancellable(&self, cancellation: &GitCancellation) -> Result<()>;

    /// 暂存路径（`git update-index --add --remove -- <paths>`）。
    ///
    /// 路径相对仓库根；空列表为无操作。`--remove` 让已删除文件的删除进入 index。
    fn stage_paths(&self, paths: &[PathBuf]) -> Result<()>;

    /// 取消暂存路径（`git reset --quiet -- <paths>`）。
    ///
    /// 重置 index 到 HEAD；此前已暂存但 HEAD 中不存在的路径（新建后暂存）会移出 index。
    fn unstage_paths(&self, paths: &[PathBuf]) -> Result<()>;

    /// 提交暂存内容（`git commit --quiet -m <msg> --cleanup=strip`）。
    ///
    /// 消息经 `-m` 单参数原样传入（多行消息允许）；空消息 git 会报错，由调用方先校验。
    /// `--cleanup=strip` 丢弃消息注释行与行尾空白。
    fn commit(&self, message: &str) -> Result<()>;

    /// HEAD 提交的 oid 与 subject（首行）一次查询（`git log -1 --pretty=format:%H%x00%s`）。
    ///
    /// 无提交（空仓库）时两项均为 `None`；oid 异常缺失时 subject 一并置 None（空仓库语义）。
    fn head_commit(&self) -> Result<(Option<String>, Option<String>)>;

    /// 撤销最近一次提交。
    ///
    /// 返回被撤销提交的完整消息（含 body，`%B`），供调用方填回提交信息编辑器；
    /// 普通提交回退到第一个父提交，根提交则删除当前本地分支引用并保留 index 与工作区。
    /// 无提交或当前 HEAD 没有可删除的本地分支引用时返回错误。
    fn uncommit(&self) -> Result<Option<String>>;

    /// 列出全部本地分支（`git for-each-ref --format=%(HEAD)%00%(refname:short) refs/heads`）。
    ///
    /// `%(HEAD)` 为 `*` 表示当前分支；空仓库返回空列表。
    fn branches(&self) -> Result<Vec<Branch>>;

    /// 切换到本地分支（`git checkout <name>`）。
    ///
    /// 先 `git show-ref --verify --quiet refs/heads/{name}` 验证：
    /// 防止列表生成到确认的窗口期分支被外部删除后，checkout 的 DWIM 意外创建远端跟踪分支。
    fn checkout(&self, name: &str) -> Result<()>;

    /// 创建并切换到分支（`git switch -c <name> [base]`）。
    ///
    /// base 省略时从当前 HEAD 创建；空仓库（unborn HEAD）与 detached HEAD 均可用。
    fn create_branch(&self, name: &str, base: Option<&str>) -> Result<()>;

    /// 删除本地分支（`git branch -d <name>`）。
    fn delete_branch(&self, name: &str) -> Result<()>;

    /// 读取全部本地与远程分支的提交历史用于图形化展示
    /// （`git log --branches --remotes --tags HEAD -n {limit} [--skip={after}]`）。
    ///
    /// `offset` 为已跳过的提交数量：`None` 从历史开头开始，`Some(offset)` 从该位置继续。
    /// 调用方在 HEAD 或 refs 变化后应重新从 `None` 开始加载。
    /// 空仓库（无提交）返回空列表。
    fn commit_graph(&self, offset: Option<usize>, limit: usize) -> Result<Vec<GraphCommit>>;
}

/// 单个本地分支（`git for-each-ref refs/heads` 的一行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub is_head: bool,
}

/// git graph 一行所需的 commit 数据（由 `commit_graph` 从 `git log` 输出解析）。
///
/// `refs` 保留 `%D` 分段原样（如 `HEAD -> main`、`origin/main`、`tag: v1.0`），由视图侧解析类型并高亮当前分支，避免在此丢失 branch/tag/HEAD 语义。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCommit {
    /// 完整 oid（`%H`）。
    pub oid: String,
    /// 父提交 oid（`%P`，空格分隔）；根提交为空。
    pub parents: Vec<String>,
    /// 作者名（`%an`）。
    pub author_name: String,
    /// committer unix 时间戳（`%ct`）；解析失败为 0。
    pub timestamp: i64,
    /// 提交标题（`%s`，首行）。
    pub subject: String,
    /// 引用分段（`%D`，逗号分割并 trim）；空表示无分支/tag 指向此提交。
    pub refs: Vec<String>,
}

pub struct RealGitRepository {
    working_directory: PathBuf,
}

/// 为 Git 固定参数与 Windows 命令行转义预留空间。
const MAX_PATHSPEC_ARGUMENT_BYTES: usize = 16 * 1024;

fn pathspec_batches(paths: &[PathBuf]) -> Vec<&[PathBuf]> {
    if paths.is_empty() {
        return vec![paths];
    }

    let mut batches = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (index, path) in paths.iter().enumerate() {
        let path_bytes = path.as_os_str().as_encoded_bytes().len().max(1) + 1;
        if index > start && bytes + path_bytes > MAX_PATHSPEC_ARGUMENT_BYTES {
            batches.push(&paths[start..index]);
            start = index;
            bytes = 0;
        }
        bytes += path_bytes;
    }
    batches.push(&paths[start..]);
    batches
}

impl RealGitRepository {
    /// 打开 `.git` 目录指向的仓库。
    ///
    /// `dot_git` 由调用方保证是目录（调用前已 `is_dir()` 检查）。
    /// v1 只支持普通仓库布局：worktree/子模块的 `.git` 文件指针、分仓库（separate git dir，commondir 文件）均不支持。
    pub fn open(dot_git: &Path) -> Result<Self> {
        let git_dir = AbsolutePathBuf::canonicalize(dot_git)
            .map(AbsolutePathBuf::into_path_buf)
            .with_context(|| format!("无法解析 .git 路径 {}", dot_git.display()))?;
        let working_directory = git_dir
            .parent()
            .context(".git 目录没有父目录")?
            .to_path_buf();
        Ok(Self { working_directory })
    }

    /// 构造 git 命令。
    ///
    /// 固定参数：
    /// `--no-optional-locks` 防止 `git status` 回写 index（racy-git），避免"扫描 → fs 事件 → 再扫描"的自触发循环；`--no-pager` 防止交互式分页。
    fn build_command(&self, args: &[&str]) -> Command {
        let mut command = new_std_command("git");
        command
            .current_dir(&self.working_directory)
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("log.showSignature=false")
            .arg("--no-optional-locks")
            .arg("--no-pager")
            .args(args);
        command
    }

    /// 执行命令并断言成功；失败返回带 stderr 的错误。
    fn run_command(&self, command: &mut Command, description: &str) -> Result<Output> {
        let output = command
            .stdin(Stdio::null())
            .output()
            .context("执行 git 命令失败")?;
        if !output.status.success() {
            bail!(
                "{description} 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(output)
    }

    /// 执行远程命令并保留进程身份，使界面线程发出的取消请求能够中断整个进程树。
    fn run_cancellable_command(
        &self,
        command: &mut Command,
        description: &str,
        cancellation: &GitCancellation,
    ) -> Result<Output> {
        platform::configure_for_tree(command);

        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("执行 git 命令失败")?;
        let process_id = child.id();
        cancellation.attach(process_id);

        let stdout = child.stdout.take().context("无法读取 git 标准输出")?;
        let stderr = child.stderr.take().context("无法读取 git 错误输出")?;
        let stdout_reader = thread::spawn(move || read_stream(stdout, None));
        let progress = cancellation.clone();
        let stderr_reader = thread::spawn(move || read_stream(stderr, Some(progress)));

        let status = child.wait().context("等待 git 命令结束失败")?;
        let stdout = stdout_reader
            .join()
            .map_err(|_| anyhow::anyhow!("读取 git 标准输出的线程异常退出"))??;
        let stderr = stderr_reader
            .join()
            .map_err(|_| anyhow::anyhow!("读取 git 错误输出的线程异常退出"))??;
        // 读取线程结束意味着所有继承管道的子进程也已退出，此时才解除进程组绑定；
        // 否则 git 主进程先退出时会导致强制终止阶段漏掉仍存活的钩子子进程。
        cancellation.detach(process_id);
        let output = Output {
            status,
            stdout,
            stderr,
        };
        if cancellation.is_cancelled() {
            bail!("{description} 已取消");
        }
        if !output.status.success() {
            bail!(
                "{description} 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(output)
    }

    /// 执行命令，非零退出码视为"无结果"返回 `None`（不报错）。
    fn run_optional(&self, args: &[&str]) -> Result<Option<Output>> {
        let output = self
            .build_command(args)
            .stdin(Stdio::null())
            .output()
            .context("执行 git 命令失败")?;
        Ok(output.status.success().then_some(output))
    }

    fn write_index_text(&self, path: &Path, content: Option<&[u8]>) -> Result<()> {
        let Some(content) = content else {
            let mut command = self.build_command(&["update-index", "--force-remove", "--"]);
            command.arg(path);
            self.run_command(&mut command, "git update-index --force-remove")?;
            return Ok(());
        };

        let mode = self
            .index_entry_mode(path)?
            .or(self.head_entry_mode(path)?)
            .unwrap_or_else(|| "100644".into());
        let mut hash = self.build_command(&["hash-object", "-w", "--stdin", "--path"]);
        hash.arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = hash.spawn().context("启动 git hash-object 失败")?;
        child
            .stdin
            .take()
            .context("git hash-object stdin 不可用")?
            .write_all(content)
            .context("写入 index blob 失败")?;
        let output = child
            .wait_with_output()
            .context("等待 git hash-object 失败")?;
        if !output.status.success() {
            bail!(
                "git hash-object 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let oid = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if oid.is_empty() || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            bail!("git hash-object 返回了无效对象 ID");
        }

        let mut update = self.build_command(&["update-index", "-z", "--index-info"]);
        update
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = update.spawn().context("启动 git update-index 失败")?;
        {
            let mut stdin = child
                .stdin
                .take()
                .context("git update-index stdin 不可用")?;
            stdin.write_all(mode.as_bytes())?;
            stdin.write_all(b" ")?;
            stdin.write_all(oid.as_bytes())?;
            stdin.write_all(b"\t")?;
            stdin.write_all(path.as_os_str().as_encoded_bytes())?;
            stdin.write_all(b"\0")?;
        }
        let output = child
            .wait_with_output()
            .context("等待 git update-index 失败")?;
        if !output.status.success() {
            bail!(
                "git update-index 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    fn index_entry_mode(&self, path: &Path) -> Result<Option<String>> {
        let mut command = self.build_command(&["ls-files", "--stage", "--"]);
        command.arg(path);
        let output = self.run_command(&mut command, "git ls-files --stage")?;
        Ok(parse_entry_mode(&output.stdout))
    }

    fn head_entry_mode(&self, path: &Path) -> Result<Option<String>> {
        let mut command = self.build_command(&["ls-tree", "HEAD", "--"]);
        command.arg(path);
        let output = command
            .stdin(Stdio::null())
            .output()
            .context("执行 git ls-tree 失败")?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(parse_entry_mode(&output.stdout))
    }
}

fn parse_entry_mode(output: &[u8]) -> Option<String> {
    let mode = output
        .split(|byte| byte.is_ascii_whitespace())
        .next()
        .filter(|mode| !mode.is_empty())?;
    (mode.iter().all(|byte| matches!(*byte, b'0'..=b'7')))
        .then(|| String::from_utf8_lossy(mode).into_owned())
}

/// 把一组确定的字节替换应用到目标文本。
///
/// 编辑相对同一基准文本，按范围起点排序后互不重叠（相邻允许）；结果与传入顺序无关。
pub fn apply_hunk_edits_to_text(target: &str, edits: &[HunkEdit]) -> String {
    let mut ordered = edits.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|edit| edit.range.start);
    debug_assert!(
        ordered
            .windows(2)
            .all(|pair| pair[0].range.end <= pair[1].range.start),
        "hunk 编辑范围不得重叠"
    );
    let mut result = target.to_owned();
    for edit in ordered.into_iter().rev() {
        result.replace_range(edit.range.clone(), &edit.replacement);
    }
    result
}

impl GitRepository for RealGitRepository {
    fn working_directory(&self) -> &Path {
        &self.working_directory
    }

    fn list_worktree_files(&self) -> Result<Vec<PathBuf>> {
        let mut command = self.build_command(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ]);
        let output = self.run_command(&mut command, "git ls-files")?;
        Ok(output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(paths::path_from_git_bytes)
            .collect())
    }

    fn has_remote(&self) -> Result<bool> {
        // `git remote` 无 remote 时退出码仍为 0（输出为空），须按输出内容判定。
        Ok(self
            .run_optional(&["remote"])?
            .is_some_and(|output| output.stdout.iter().any(|byte| !byte.is_ascii_whitespace())))
    }

    fn status(&self, paths: &[PathBuf]) -> Result<GitStatus> {
        // 另加 `--ignored=matching`：
        // `--untracked-files=all` 让未跟踪文件逐条输出（非目录汇总）；
        // `--ignored=matching` 让被忽略的目录以 `!! dir/` 输出（不逐文件展开，避免 node_modules 这类目录撑爆输出），未被目录覆盖的忽略文件逐条输出；
        // `--no-renames` 保证每项恰两位状态码，`-z` 用 NUL 分隔原始字节路径。
        let mut stdout = Vec::new();
        for batch in pathspec_batches(paths) {
            let mut command = self.build_command(&[
                "status",
                "--porcelain=v1",
                "-b",
                "--ignored=matching",
                "--untracked-files=all",
                "--no-renames",
                "-z",
                "--",
            ]);
            for path in batch {
                // 空路径表示整棵工作树，git 的约定是 `.`。
                command.arg(if path.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    path
                });
            }
            stdout.extend(self.run_command(&mut command, "git status")?.stdout);
        }
        GitStatus::from_bytes(&stdout)
    }

    fn diff_stat(&self, staged: bool, paths: &[PathBuf]) -> Result<HashMap<PathBuf, DiffStat>> {
        // `--cached HEAD` 为 index↔HEAD，无额外参数为 worktree↔index；
        // `-z` 输出原始字节路径。
        let mut args = vec!["diff", "--numstat", "--no-renames", "-z"];
        if staged {
            args.push("--cached");
            args.push("HEAD");
        }
        let mut stats = HashMap::new();
        for batch in pathspec_batches(paths) {
            let mut command = self.build_command(&args);
            if !batch.is_empty() {
                command.arg("--");
                for path in batch {
                    // 空路径表示整棵工作树，与 status 的路径参数语义保持一致。
                    command.arg(if path.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        path
                    });
                }
            }
            let output = self.run_command(&mut command, "git diff --numstat")?;
            stats.extend(parse_numstat(&output.stdout));
        }
        Ok(stats)
    }

    fn restore_worktree(
        &self,
        path: &Path,
        edits: &[HunkEdit],
        working_snapshot: &WorkingCopySnapshot,
    ) -> Result<()> {
        let relative_path = revision_path(&self.working_directory, path)?;
        let current = working_snapshot.bytes().to_vec();
        let current = String::from_utf8_lossy(&current);
        let restored = apply_hunk_edits_to_text(&current, edits);
        fs::write(
            self.working_directory
                .join(relative_path.to_native_path_buf()),
            restored,
        )
        .with_context(|| format!("写入还原后的工作区文件失败：{relative_path}"))
    }

    fn set_index_text(&self, path: &Path, content: &str) -> Result<()> {
        self.write_index_text(path, Some(content.as_bytes()))
    }

    fn clear_conflict(&self, path: &Path) -> Result<()> {
        let relative_path = revision_path(&self.working_directory, path)?;
        let revision = format!(":2:{relative_path}");
        let ours = self
            .load_revisions(&[&revision])?
            .into_iter()
            .next()
            .flatten();
        match ours {
            Some(content) => self.write_index_text(path, Some(&content)),
            None => self.write_index_text(path, None),
        }
    }

    fn fetch_cancellable(&self, cancellation: &GitCancellation) -> Result<()> {
        self.run_cancellable_command(
            &mut self.build_command(&["fetch", "--progress"]),
            "git fetch",
            cancellation,
        )?;
        Ok(())
    }

    fn pull_cancellable(&self, cancellation: &GitCancellation) -> Result<()> {
        self.run_cancellable_command(
            &mut self.build_command(&["pull", "--progress"]),
            "git pull",
            cancellation,
        )?;
        Ok(())
    }

    fn push_cancellable(&self, cancellation: &GitCancellation) -> Result<()> {
        self.run_cancellable_command(
            &mut self.build_command(&["push", "--progress"]),
            "git push",
            cancellation,
        )?;
        Ok(())
    }

    fn stage_paths(&self, paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut command = self.build_command(&["update-index", "--add", "--remove", "--"]);
        for path in paths {
            command.arg(path);
        }
        self.run_command(&mut command, "git update-index")?;
        Ok(())
    }

    fn discard_worktree_paths(&self, paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        for path in paths {
            ensure!(
                path.components()
                    .all(|component| matches!(component, Component::Normal(_))),
                "放弃更改需要明确的仓库相对文件路径"
            );
            match fs::symlink_metadata(self.working_directory().join(path)) {
                Ok(metadata) => ensure!(!metadata.file_type().is_dir(), "放弃更改不接受目录路径"),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("无法核对放弃更改的文件类型"),
            }
        }
        let status = self.status(&[])?;
        ensure!(
            !status.statuses.iter().any(|(path, status)| paths
                .iter()
                .any(|target| RelativePathBuf::from_path(target).ok().as_ref() == Some(path))
                && matches!(status, FileStatus::Untracked | FileStatus::Unmerged)),
            "目标包含未跟踪或冲突文件，请刷新后重试"
        );
        let mut verify =
            self.build_command(&["--literal-pathspecs", "ls-files", "--error-unmatch", "--"]);
        verify.args(paths);
        self.run_command(&mut verify, "检查暂存区文件")?;
        let mut command =
            self.build_command(&["--literal-pathspecs", "restore", "--worktree", "--"]);
        command.args(paths);
        self.run_command(&mut command, "放弃未暂存更改")?;
        Ok(())
    }

    fn unstage_paths(&self, paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut command = self.build_command(&["reset", "--quiet", "--"]);
        for path in paths {
            command.arg(path);
        }
        self.run_command(&mut command, "git reset")?;
        Ok(())
    }

    fn commit(&self, message: &str) -> Result<()> {
        // `-m` 单参数：多行消息整体作为一个参数传给 git。
        self.run_command(
            &mut self.build_command(&["commit", "--quiet", "-m", message, "--cleanup=strip"]),
            "git commit",
        )?;
        Ok(())
    }

    fn head_commit(&self) -> Result<(Option<String>, Option<String>)> {
        // 空仓库（无提交）时 git log 非零退出，run_optional 置 None，不报错。
        let Some(output) = self.run_optional(&["log", "-1", "--pretty=format:%H%x00%s"])? else {
            return Ok((None, None));
        };
        let mut parts = output.stdout.splitn(2, |byte| *byte == 0);
        let oid = parts
            .next()
            .map(|oid| String::from_utf8_lossy(oid).trim().to_string())
            .filter(|oid| !oid.is_empty());
        let subject = parts
            .next()
            .map(|subject| String::from_utf8_lossy(subject).trim().to_string())
            .filter(|subject| !subject.is_empty());
        // oid 异常缺失时 subject 一并置 None。
        Ok(if oid.is_some() {
            (oid, subject)
        } else {
            (None, None)
        })
    }

    fn uncommit(&self) -> Result<Option<String>> {
        // 先取完整消息和当前 HEAD；引用移动后旧提交可能只剩下不可见的对象，消息须先落袋。
        let Some(output) = self.run_optional(&["log", "-1", "--pretty=format:%H%x00%B"])? else {
            bail!("当前仓库没有提交，无法撤销");
        };
        let mut parts = output.stdout.splitn(2, |byte| *byte == 0);
        let head_oid = String::from_utf8_lossy(parts.next().unwrap_or_default())
            .trim()
            .to_string();
        anyhow::ensure!(!head_oid.is_empty(), "无法读取当前提交的 oid");
        let message = parts
            .next()
            .map(|message| String::from_utf8_lossy(message).trim().to_string())
            .unwrap_or_default();

        let parents = self.run_command(
            &mut self.build_command(&["rev-list", "--parents", "-n", "1", "HEAD"]),
            "git rev-list",
        )?;
        let parents = String::from_utf8_lossy(&parents.stdout);
        let mut commits = parents.split_whitespace();
        let reported_head = commits.next().unwrap_or_default();
        anyhow::ensure!(reported_head == head_oid, "当前提交状态在撤销期间发生变化");
        if let Some(parent) = commits.next() {
            // `--soft` 只回退 HEAD 指针，index 与工作树保留；多父提交沿用 HEAD^ 的第一个父提交语义。
            self.run_command(
                &mut self.build_command(&["reset", "--soft", parent]),
                "git reset --soft",
            )?;
        } else {
            let head_ref = self.run_command(
                &mut self.build_command(&["symbolic-ref", "--quiet", "HEAD"]),
                "git symbolic-ref HEAD",
            )?;
            let head_ref = String::from_utf8_lossy(&head_ref.stdout).trim().to_string();
            anyhow::ensure!(
                head_ref.starts_with("refs/heads/"),
                "当前 HEAD 没有可删除的本地分支引用，无法撤销根提交"
            );
            // 删除分支引用不会改写 index 或工作树，仓库回到当前分支尚无提交的状态。
            self.run_command(
                &mut self.build_command(&["update-ref", "-d", &head_ref, &head_oid]),
                "git update-ref",
            )?;
        }
        Ok(Some(message))
    }

    fn branches(&self) -> Result<Vec<Branch>> {
        // `refs/heads` 前缀匹配含嵌套分支（refs/heads/feature/x）；`refname:short` 直接给短名。
        let output = self.run_command(
            &mut self.build_command(&[
                "for-each-ref",
                "--format=%(HEAD)%00%(refname:short)",
                "refs/heads",
            ]),
            "git for-each-ref",
        )?;
        let mut branches = Vec::new();
        for line in output.stdout.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            let mut parts = line.splitn(2, |byte| *byte == 0);
            let is_head = parts.next().is_some_and(|head| head == b"*");
            if let Some(name) = parts.next() {
                let name = String::from_utf8_lossy(name);
                if !name.is_empty() {
                    branches.push(Branch {
                        name: name.into_owned(),
                        is_head,
                    });
                }
            }
        }
        Ok(branches)
    }

    fn delete_branch(&self, name: &str) -> Result<()> {
        self.run_command(
            &mut self.build_command(&["branch", "-d", name]),
            "git branch -d",
        )?;
        Ok(())
    }

    fn checkout(&self, name: &str) -> Result<()> {
        let local_ref = format!("refs/heads/{name}");
        if self
            .run_optional(&["show-ref", "--verify", "--quiet", &local_ref])?
            .is_none()
        {
            bail!("本地分支 {name} 不存在");
        }
        self.run_command(&mut self.build_command(&["checkout", name]), "git checkout")?;
        Ok(())
    }

    fn create_branch(&self, name: &str, base: Option<&str>) -> Result<()> {
        let mut args = vec!["switch", "-c", name];
        if let Some(base) = base {
            args.push(base);
        }
        self.run_command(&mut self.build_command(&args), "git switch -c")?;
        Ok(())
    }

    fn commit_graph(&self, offset: Option<usize>, limit: usize) -> Result<Vec<GraphCommit>> {
        // 字段以 NUL（%x00）分隔、记录以 RS（%x1e）分隔，规避 subject/refs 中的空格与逗号歧义。
        const PRETTY: &str = "--pretty=format:%H%x00%P%x00%an%x00%ct%x00%s%x00%D%x1e";
        let limit_arg = format!("-n{limit}");
        let mut args: Vec<&str> = vec!["log", &limit_arg];
        let skip_arg = offset.map(|offset| format!("--skip={offset}"));
        if let Some(skip_arg) = skip_arg.as_deref() {
            args.push(skip_arg);
        }
        // 显式列出 refs，避免 `--all` 把 stash 等非分支引用也混入提交图。
        args.extend(["--branches", "--remotes", "--tags", "HEAD", "--date-order"]);
        args.push(PRETTY);
        args.push("--");
        // 空仓库（无提交）时 git log 非零退出，run_optional 置 None。
        let Some(output) = self.run_optional(&args)? else {
            return Ok(Vec::new());
        };
        Ok(parse_commit_graph(&output.stdout))
    }

    fn load_revisions(&self, revs: &[&str]) -> Result<Vec<Option<Vec<u8>>>> {
        // 单进程批量读取（`cat-file --batch`）：
        // stdin 逐行写 revision，按 header（`<oid> <type> <size>` 或 `<oid> missing`）读取对应大小的 blob。
        // 函数尾部显式 kill+wait，防止大对象读一半时进程残留阻塞管道。
        let mut child = self
            .build_command(&["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("启动 git cat-file --batch 失败")?;
        let mut stdin = child.stdin.take().context("无法获取 cat-file stdin")?;
        // ChildStdout 只实现 Read，read_until 需要 BufRead。
        let mut stdout = BufReader::new(child.stdout.take().context("无法获取 cat-file stdout")?);

        let mut result = Vec::with_capacity(revs.len());
        for rev in revs {
            stdin
                .write_all(rev.as_bytes())
                .context("写入 revision 失败")?;
            stdin.write_all(b"\n").context("写入 revision 失败")?;
            stdin.flush().context("刷新 stdin 失败")?;

            let mut header_line = Vec::new();
            stdout
                .read_until(b'\n', &mut header_line)
                .context("读取 cat-file header 失败")?;
            let header = String::from_utf8_lossy(&header_line);
            let header = header.trim();
            if header.is_empty() {
                bail!("cat-file 返回空 header");
            }
            if header.ends_with(" missing") {
                result.push(None);
                continue;
            }
            let mut parts = header.split_whitespace();
            parts.next();
            let object_type = parts.next().context("cat-file header 缺 object type")?;
            let size: usize = parts
                .next()
                .context("cat-file header 缺 object size")?
                .parse()
                .context("cat-file object size 非法")?;
            let mut content = vec![0u8; size];
            stdout
                .read_exact(&mut content)
                .context("读取 blob 内容失败")?;
            // 每个对象后跟一个换行。
            let mut newline = [0u8; 1];
            stdout
                .read_exact(&mut newline)
                .context("读取对象尾换行失败")?;
            // 只接受 blob（tree/commit 等没有可显示的文本内容）。
            result.push((object_type == "blob").then_some(content));
        }

        drop(stdin);
        // kill_on_drop 的同步等价：无论如何回收子进程。
        let _ = child.kill();
        let _ = child.wait();
        Ok(result)
    }
}

/// 解析 `git log --pretty=format:%H%x00%P%x00%an%x00%ct%x00%s%x00%D%x1e` 输出。
///
/// 记录以 RS（`\u{1e}`）分隔、字段以 NUL 分隔；oid 为空的记录跳过，时间戳解析失败记为 0，refs 按逗号分割并丢弃空项。
fn parse_commit_graph(stdout: &[u8]) -> Vec<GraphCommit> {
    let text = String::from_utf8_lossy(stdout);
    let mut commits = Vec::new();
    for record in text.split('\u{1e}') {
        let record = record.trim_matches('\n');
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\0');
        let oid = fields.next().unwrap_or_default().trim();
        if oid.is_empty() {
            continue;
        }
        let parents = fields
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let author_name = fields.next().unwrap_or_default().to_string();
        let timestamp = fields
            .next()
            .unwrap_or_default()
            .trim()
            .parse()
            .unwrap_or(0);
        let subject = fields.next().unwrap_or_default().to_string();
        let refs = fields
            .next()
            .unwrap_or_default()
            .split(',')
            .map(|reference| reference.trim().to_string())
            .filter(|reference| !reference.is_empty())
            .collect();
        commits.push(GraphCommit {
            oid: oid.to_string(),
            parents,
            author_name,
            timestamp,
            subject,
            refs,
        });
    }
    commits
}

/// 在 `working_directory` 初始化 git 仓库（`git init -b <branch>`）。
///
/// 分支名先读 `git config --global init.defaultBranch`，未配置则用 `fallback_branch`。
/// `-b` 参数会覆盖 init.defaultBranch 的默认分支选择，因此必须显式传入。
/// init 前不存在仓库对象，故为自由函数而非 trait 方法；
/// 同步阻塞，由调用方负责移入后台线程。
pub fn init(working_directory: &Path, fallback_branch: &str) -> Result<()> {
    fs::create_dir_all(working_directory)?;
    let branch = resolve_branch(configured_default_branch()?.as_deref(), fallback_branch);
    let output = new_std_command("git")
        .current_dir(working_directory)
        .args(["init", "-b", &branch])
        .stdin(Stdio::null())
        .output()
        .context("执行 git init 失败")?;
    if !output.status.success() {
        bail!(
            "git init 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// 读取 `working_directory` 下生效的 `git config user.name`（本地优先，回退全局/系统）。
/// 未配置、输出为空白或 git 不可用时返回 `None`。
pub fn configured_user_name(working_directory: &Path) -> Option<String> {
    let output = new_std_command("git")
        .current_dir(working_directory)
        .args(["config", "--get", "user.name"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// 读取全局 `init.defaultBranch`；未配置（非零退出）或输出空白视为无配置。
fn configured_default_branch() -> Result<Option<String>> {
    let output = new_std_command("git")
        .args(["config", "--global", "--get", "init.defaultBranch"])
        .stdin(Stdio::null())
        .output()
        .context("读取 init.defaultBranch 失败")?;
    if !output.status.success() {
        return Ok(None);
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!branch.is_empty()).then_some(branch))
}

/// 纯函数：配置的分支名（空白视为无）→ 实际使用的分支名。
fn resolve_branch(configured: Option<&str>, fallback: &str) -> String {
    configured
        .filter(|branch| !branch.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
#[path = "repository/tests/repository_tests.rs"]
mod repository_tests;

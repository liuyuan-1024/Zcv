//! 文件系统监听。
//!
//! 架构分层（自底向上）：
//!
//! 1. `notify` crate —— 底层 OS 文件系统事件（FSEvents / inotify / ReadDirectoryChanges）
//! 2. `GlobalWatcher` 单例 —— 管理原生和轮询两个后端，专用线程批量调度事件
//! 3. `FsWatcher` 实例 —— 每个 Project 一个实例，包装 GlobalWatcher，提供 `Watcher` trait
//! 4. Watcher::watch 返回按 latency 合并的事件批次流，调用方 await 并触发界面刷新

use std::{
    cmp::Ordering,
    collections::HashMap,
    iter, mem,
    path::{Component, Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};

use crossbeam_channel::Sender as CbSender;
use futures::{StreamExt as _, stream::Stream};
use notify::{Event, EventKind, RecursiveMode, Watcher as NotifyWatcher};
use zcv_path::AbsolutePathBuf;

mod platform;

// ═══════════════════════════════════════════════════════════════════
// 公共类型
// ═══════════════════════════════════════════════════════════════════

/// 路径事件的类型。
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum PathEventKind {
    Removed,
    Created,
    Changed,
    /// 监听丢失了同步，消费方应全量重新扫描该路径。
    Rescan,
}

/// 文件系统路径事件。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct PathEvent {
    pub path: AbsolutePathBuf,
    pub kind: Option<PathEventKind>,
}

impl PathEvent {
    pub fn new(path: PathBuf, kind: Option<PathEventKind>) -> std::io::Result<Self> {
        Ok(Self {
            path: AbsolutePathBuf::new(path)?,
            kind,
        })
    }
}

fn absolute_event_path(path: PathBuf) -> AbsolutePathBuf {
    AbsolutePathBuf::new(path).expect("文件监听事件路径必须是绝对路径")
}

/// 监听器的事件批次流：每个元素是一批已按 latency 合并的路径事件。
/// 仅由防抖计时触发、但没有实际事件的空唤醒不会产生元素。
///
/// 对齐 Fs::watch 的返回流；Zcv 没有 Fs 门面，因此订阅入口挂在 Watcher 上。
pub type FsEventStream = Pin<Box<dyn Stream<Item = Vec<PathEvent>> + Send>>;

/// 文件监听器：路径注册与事件订阅属于同一个来源，避免注册和消费落在不同实例。
///
/// 注册（add/remove）与订阅（watch）分离：
/// 路径注册的错误由调用方负责上报，事件流只负责在延迟窗口内合并事件并交付批次。
pub trait Watcher: Send + Sync {
    /// 注册路径；目录注册覆盖其全部后代，包括以后创建的子目录。
    fn add(&self, path: &Path) -> anyhow::Result<()>;
    fn remove(&self, path: &Path) -> anyhow::Result<()>;
    /// 订阅防抖事件批次流；latency 是事件合并窗口，Duration::ZERO 表示不合并。
    ///
    /// 同一 Watcher 上应只建立一个订阅：所有注册路径共享同一事件缓冲与信号。
    fn watch(&self, latency: Duration) -> FsEventStream;
}

// ═══════════════════════════════════════════════════════════════════
// 内部类型
// ═══════════════════════════════════════════════════════════════════

/// 监听模式：原生 OS 监听 或 轮询。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum WatcherMode {
    #[default]
    Native,
    Poll,
}

/// 路径查找键。
///
/// 区分大小写的卷使用 `Exact`，不区分大小写的卷使用按组件折叠的 `Folded`。
/// 两个变体是不同的键空间，Exact 查询不会误中 Folded 条目，反之亦然。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WatchKey {
    Exact(Arc<Path>),
    Folded(FoldedPath),
}

/// 不区分大小写文件系统上的路径身份。
///
/// 路径分隔符和组件类型保留在结构中，避免把路径当作一个字符串折叠后丢失组件边界。
/// 大小写折叠只发生在 Prefix 和 Normal 组件上。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FoldedPath(Arc<[FoldedPathComponent]>);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FoldedPathComponent {
    Prefix(Arc<str>),
    RootDir,
    CurDir,
    ParentDir,
    Normal(Arc<str>),
}

impl FoldedPath {
    fn from_path(path: &Path) -> Self {
        let components = path
            .components()
            .map(|component| match component {
                Component::Prefix(prefix) => {
                    FoldedPathComponent::Prefix(folded_component(prefix.as_os_str()))
                }
                Component::RootDir => FoldedPathComponent::RootDir,
                Component::CurDir => FoldedPathComponent::CurDir,
                Component::ParentDir => FoldedPathComponent::ParentDir,
                Component::Normal(name) => FoldedPathComponent::Normal(folded_component(name)),
            })
            .collect::<Vec<_>>();
        Self(Arc::from(components.into_boxed_slice()))
    }

    fn starts_with(&self, prefix: &Self) -> bool {
        self.0.starts_with(&prefix.0)
    }
}

fn folded_component(component: &std::ffi::OsStr) -> Arc<str> {
    let folded = component
        .to_string_lossy()
        .chars()
        .flat_map(|character| character.to_lowercase())
        .collect::<String>();
    Arc::from(folded)
}

impl WatchKey {
    fn for_path(path: &Path, case_insensitive: bool) -> Self {
        if case_insensitive {
            Self::folded(path)
        } else {
            Self::exact(path)
        }
    }

    fn exact(path: &Path) -> Self {
        Self::Exact(Arc::from(path))
    }

    fn folded(path: &Path) -> Self {
        Self::Folded(FoldedPath::from_path(path))
    }
}

/// 每次注册的唯一 ID。
#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub(crate) struct WatcherRegistrationId(u32);

/// 对 `notify::Watcher` 的抽象，使原生和轮询两种后端可统一存储。
trait WatchBackend: Send {
    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()>;
    fn unwatch(&mut self, path: &Path) -> notify::Result<()>;
}

impl<T: NotifyWatcher + Send> WatchBackend for T {
    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
        NotifyWatcher::watch(self, path, mode)
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        NotifyWatcher::unwatch(self, path)
    }
}

/// 调度线程上传递的事件：携带模式，用于区分来自哪个后端。
type DispatchEvent = (WatcherMode, notify::Result<notify::Event>);

/// 一次注册的状态。
struct WatcherRegistrationState {
    callback: Arc<dyn Fn(&notify::Event) + Send + Sync>,
    key: WatchKey,
    mode: WatcherMode,
}

/// 同一路径上的多个注册（多个 `FsWatcher` 实例可监听同一路径）。
struct PathRegistrationState {
    watcher_ids: Vec<WatcherRegistrationId>,
    path: Arc<Path>,
    /// 实际 OS 监听所在的注册路径；后代注册借用祖先的递归监听。
    os_watch_owner: WatchKey,
    /// 只在 OS 监听拥有者上计数，覆盖自身及所有借用该监听的后代注册。
    os_watch_users: usize,
}

/// 按 WatchKey 索引的路径注册表。
#[derive(Default)]
struct WatchPaths(HashMap<WatchKey, PathRegistrationState>);

impl WatchPaths {
    fn contains(&self, key: &WatchKey) -> bool {
        self.0.contains_key(key)
    }

    fn get_mut(&mut self, key: &WatchKey) -> Option<&mut PathRegistrationState> {
        self.0.get_mut(key)
    }

    fn entry(
        &mut self,
        key: WatchKey,
    ) -> std::collections::hash_map::Entry<'_, WatchKey, PathRegistrationState> {
        self.0.entry(key)
    }

    fn remove(&mut self, key: &WatchKey) {
        self.0.remove(key);
    }

    /// 查找覆盖路径的祖先 OS 监听。两种后端都递归监听目录。
    fn os_watch_owner_of_ancestor(&self, path: &Path) -> Option<WatchKey> {
        for ancestor in path.ancestors().skip(1) {
            for key in [WatchKey::exact(ancestor), WatchKey::folded(ancestor)] {
                if let Some(registration) = self.0.get(&key) {
                    return Some(registration.os_watch_owner.clone());
                }
            }
        }
        None
    }

    /// 收集覆盖给定路径的所有注册的 watcher ID。
    /// 同时检查 Exact 和 Folded 两种键。
    fn watcher_ids_covering(&self, path: &Path, ids: &mut Vec<WatcherRegistrationId>) {
        for ancestor in path.ancestors() {
            if let Some(reg) = self.0.get(&WatchKey::exact(ancestor)) {
                ids.extend_from_slice(&reg.watcher_ids);
            }
            if let Some(reg) = self.0.get(&WatchKey::folded(ancestor)) {
                ids.extend_from_slice(&reg.watcher_ids);
            }
        }
    }
}

/// `GlobalWatcher` 的内部状态。
struct WatcherState {
    watchers: HashMap<WatcherRegistrationId, WatcherRegistrationState>,
    native_path_registrations: WatchPaths,
    poll_path_registrations: WatchPaths,
    last_registration: WatcherRegistrationId,
}

impl WatcherState {
    fn path_registrations(&mut self, mode: WatcherMode) -> &mut WatchPaths {
        match mode {
            WatcherMode::Native => &mut self.native_path_registrations,
            WatcherMode::Poll => &mut self.poll_path_registrations,
        }
    }

    /// 移除一次注册；最后一个借用者退出时才撤销实际 OS 监听。
    fn remove_registration(
        &mut self,
        id: WatcherRegistrationId,
    ) -> Option<(Arc<Path>, WatcherMode)> {
        let registration = self.watchers.remove(&id)?;
        let path_registrations = self.path_registrations(registration.mode);
        let path_state = path_registrations
            .get_mut(&registration.key)
            .expect("活跃监听注册必须有路径状态");
        path_state.watcher_ids.retain(|&existing| existing != id);
        let owner = path_state.os_watch_owner.clone();
        if path_state.watcher_ids.is_empty() && registration.key != owner {
            path_registrations.remove(&registration.key);
        }
        let owner_state = path_registrations
            .get_mut(&owner)
            .expect("递归监听借用者必须有 OS 监听拥有者");
        owner_state.os_watch_users -= 1;
        if owner_state.os_watch_users == 0 {
            let path = owner_state.path.clone();
            path_registrations.remove(&owner);
            Some((path, registration.mode))
        } else {
            None
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// GlobalWatcher —— 全局单例
// ═══════════════════════════════════════════════════════════════════

/// 全局文件系统监听器单例。
///
/// - 管理原生 `notify::RecommendedWatcher` 和轮询 `notify::PollWatcher` 两个后端
/// - 提供专用调度线程，批量处理事件并对同类 Rescan 去重
/// - 所有 `FsWatcher` 实例共享此单例
pub(crate) struct GlobalWatcher {
    state: Mutex<WatcherState>,
    native_watcher: Mutex<Option<Box<dyn WatchBackend>>>,
    poll_watcher: Mutex<Option<Box<dyn WatchBackend>>>,
    event_tx: CbSender<DispatchEvent>,
}

impl GlobalWatcher {
    /// 注册一条新监听。
    fn add(
        &self,
        path: Arc<Path>,
        mode: WatcherMode,
        case_insensitive: bool,
        cb: impl Fn(&notify::Event) + Send + Sync + 'static,
    ) -> anyhow::Result<WatcherRegistrationId> {
        let key = WatchKey::for_path(&path, case_insensitive);
        let mut state = self.state.lock().unwrap();

        let (os_watch_owner, path_already_registered) = {
            let regs = state.path_registrations(mode);
            (
                regs.0
                    .get(&key)
                    .map(|registration| registration.os_watch_owner.clone())
                    .or_else(|| regs.os_watch_owner_of_ancestor(&path))
                    .unwrap_or_else(|| key.clone()),
                regs.contains(&key),
            )
        };

        if os_watch_owner == key && !path_already_registered {
            // 注册表与后端监听必须在同一临界区提交；并发项目不能同时
            // 为同一路径创建两个 OS 监听，再让后一个覆盖前一个。
            self.watch_inner(&path, mode)?;
        }

        let id = state.last_registration;
        state.last_registration = WatcherRegistrationId(id.0.wrapping_add(1));

        state.watchers.insert(
            id,
            WatcherRegistrationState {
                callback: Arc::new(cb),
                key: key.clone(),
                mode,
            },
        );

        let registrations = state.path_registrations(mode);
        registrations
            .entry(key)
            .or_insert_with(|| PathRegistrationState {
                watcher_ids: Vec::new(),
                path,
                os_watch_owner: os_watch_owner.clone(),
                os_watch_users: 0,
            })
            .watcher_ids
            .push(id);
        registrations
            .get_mut(&os_watch_owner)
            .expect("OS 监听拥有者必须已注册")
            .os_watch_users += 1;

        Ok(id)
    }

    /// 移除一条监听注册。
    pub(crate) fn remove(&self, id: WatcherRegistrationId) {
        let mut state = self.state.lock().unwrap();
        if let Some((path, mode)) = state.remove_registration(id) {
            // 与 add 的 OS 注册共用临界区，避免移除旧监听时撤销刚注册的新监听。
            self.unwatch_inner(&path, mode).ok();
        }
    }

    /// 从 notify 回调调用：将事件入队到调度线程。
    fn enqueue(&self, mode: WatcherMode, event: notify::Result<notify::Event>) {
        // 过滤 Access 事件：避免 inotify 队列溢出
        if matches!(
            &event,
            Ok(Event {
                kind: EventKind::Access(_),
                ..
            })
        ) {
            return;
        }
        // 调度线程持有的 recv 端若已关闭则忽略
        self.event_tx.send((mode, event)).ok();
    }

    /// 批量调度一批事件。
    fn dispatch_batch(
        &self,
        first: DispatchEvent,
        rx: &crossbeam_channel::Receiver<DispatchEvent>,
    ) {
        // 同一后端的无路径 Rescan 覆盖全部注册，批次内只需调度一次；
        // 指向具体子树的 Rescan 各自保留。
        let mut native_rescan = false;
        let mut poll_rescan = false;

        for (mode, event) in iter::once(first).chain(iter::from_fn(|| rx.try_recv().ok())) {
            let rescan_flag = match mode {
                WatcherMode::Native => &mut native_rescan,
                WatcherMode::Poll => &mut poll_rescan,
            };

            let is_rescan = event
                .as_ref()
                .is_ok_and(|e| e.need_rescan() && e.paths.is_empty());
            if is_rescan {
                if *rescan_flag {
                    continue;
                }
                *rescan_flag = true;
            }

            self.dispatch(mode, event);
        }
    }

    /// 将一条事件分发给匹配的所有注册回调。
    fn dispatch(&self, mode: WatcherMode, event: notify::Result<notify::Event>) {
        let event = match event {
            Ok(e) => e,
            Err(_) => {
                log::warn!("event=文件监听后端失败");
                return;
            }
        };

        let callbacks = {
            let state = self.state.lock().unwrap();

            if event.need_rescan() {
                // Rescan 事件：向该模式下的所有注册广播
                state
                    .watchers
                    .values()
                    .filter(|r| r.mode == mode)
                    .map(|r| r.callback.clone())
                    .collect::<Vec<_>>()
            } else {
                let registrations = match mode {
                    WatcherMode::Native => &state.native_path_registrations,
                    WatcherMode::Poll => &state.poll_path_registrations,
                };
                let mut ids = Vec::new();
                for p in &event.paths {
                    registrations.watcher_ids_covering(p, &mut ids);
                }
                ids.sort_by_key(|id| id.0);
                ids.dedup();
                ids.into_iter()
                    .filter_map(|id| state.watchers.get(&id))
                    .map(|r| r.callback.clone())
                    .collect::<Vec<_>>()
            }
        };

        for cb in callbacks {
            cb(&event);
        }
    }

    /// 向指定后端注册一条 OS 级别监听。
    fn watch_inner(&self, path: &Path, mode: WatcherMode) -> anyhow::Result<()> {
        match mode {
            WatcherMode::Native => {
                ensure_native_watcher(&self.native_watcher)?;
                self.native_watcher
                    .lock()
                    .unwrap()
                    .as_mut()
                    .expect("native watcher 已初始化")
                    .watch(path, RecursiveMode::Recursive)?;
            }
            WatcherMode::Poll => {
                ensure_poll_watcher(&self.poll_watcher)?;
                self.poll_watcher
                    .lock()
                    .unwrap()
                    .as_mut()
                    .expect("poll watcher 已初始化")
                    .watch(path, RecursiveMode::Recursive)?;
            }
        }
        Ok(())
    }

    /// 从指定后端移除一条 OS 级别监听。
    fn unwatch_inner(&self, path: &Path, mode: WatcherMode) -> anyhow::Result<()> {
        let result = match mode {
            WatcherMode::Native => self
                .native_watcher
                .lock()
                .unwrap()
                .as_mut()
                .map(|w| w.unwatch(path)),
            WatcherMode::Poll => self
                .poll_watcher
                .lock()
                .unwrap()
                .as_mut()
                .map(|w| w.unwatch(path)),
        };
        match result {
            // inotify 在目录被删除时自动移除监听，后续 unwatch 返回 WatchNotFound 是良性的
            Some(Err(e)) if !matches!(e.kind, notify::ErrorKind::WatchNotFound) => Err(e.into()),
            _ => Ok(()),
        }
    }
}

// 初始化原生和轮询后端的工厂函数（在 GlobalWatcher 外部以解决循环引用）。

fn ensure_native_watcher(lock: &Mutex<Option<Box<dyn WatchBackend>>>) -> anyhow::Result<()> {
    let mut guard = lock.lock().unwrap();
    if guard.is_none() {
        // recommended_watcher 按平台选择后端；
        // Access 事件不在此处过滤，统一在 enqueue() 中按事件类型过滤。
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            global_watcher().enqueue(WatcherMode::Native, event);
        })?;
        *guard = Some(Box::new(watcher));
    }
    Ok(())
}

fn ensure_poll_watcher(lock: &Mutex<Option<Box<dyn WatchBackend>>>) -> anyhow::Result<()> {
    let mut guard = lock.lock().unwrap();
    if guard.is_none() {
        let config = notify::Config::default().with_poll_interval(Duration::from_millis(2000));
        let watcher = notify::PollWatcher::new(
            move |event: notify::Result<notify::Event>| {
                global_watcher().enqueue(WatcherMode::Poll, event);
            },
            config,
        )?;
        *guard = Some(Box::new(watcher));
    }
    Ok(())
}

// ═══════════════════════════════════════════════════════════════════
// 全局单例
// ═══════════════════════════════════════════════════════════════════

static GLOBAL_WATCHER: OnceLock<GlobalWatcher> = OnceLock::new();

fn global_watcher() -> &'static GlobalWatcher {
    GLOBAL_WATCHER.get_or_init(|| {
        let (event_tx, event_rx) = crossbeam_channel::unbounded::<DispatchEvent>();

        // 专用调度线程：接收来自 notify 后端的原始事件，批量分发给各注册回调
        thread::Builder::new()
            .name("fs-watcher-dispatch".into())
            .spawn(move || {
                while let Ok(first) = event_rx.recv() {
                    global_watcher().dispatch_batch(first, &event_rx);
                }
            })
            .expect("无法创建文件监听调度线程");

        GlobalWatcher {
            state: Mutex::new(WatcherState {
                watchers: HashMap::new(),
                native_path_registrations: WatchPaths::default(),
                poll_path_registrations: WatchPaths::default(),
                last_registration: WatcherRegistrationId::default(),
            }),
            native_watcher: Mutex::new(None),
            poll_watcher: Mutex::new(None),
            event_tx,
        }
    })
}

// ═══════════════════════════════════════════════════════════════════
// FsWatcher —— 每实例 watcher
// ═══════════════════════════════════════════════════════════════════

/// 调用方实例的文件系统监听器。
///
/// 包装 GlobalWatcher 单例，提供路径级 add/remove 与 watch 订阅。
/// 事件通道与缓冲由实例自管：事件入队时发送信号，watch 返回的流负责在 latency 窗口内合并并交付批次。
pub struct FsWatcher {
    /// 信号通道：事件入队时发送 `()`，watch 返回的订阅流等待此信号。
    signal_tx: async_channel::Sender<()>,
    /// 信号接收端（订阅对象经它等待批次）。
    signal_rx: async_channel::Receiver<()>,
    /// 待处理事件的共享缓冲区。
    pending_path_events: Arc<Mutex<Vec<PathEvent>>>,
    /// 已向 GlobalWatcher 注册的路径。
    registrations: Arc<Mutex<HashMap<WatchKey, FsWatcherRegistration>>>,
    /// 等待创建的路径及其查询失败通知状态。
    pending_registrations: Arc<Mutex<HashMap<Arc<Path>, PendingRegistrationState>>>,
    /// 通知 pending 轮询线程停止，并在析构时等待它退出。
    pending_poller_stop: Option<mpsc::Sender<()>>,
    pending_poller: Option<thread::JoinHandle<()>>,
}

#[derive(Clone, Copy)]
struct FsWatcherRegistration {
    id: WatcherRegistrationId,
}

#[derive(Default)]
struct PendingRegistrationState {
    query_error_notified: bool,
}

impl Default for FsWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl FsWatcher {
    pub fn new() -> Self {
        let (signal_tx, signal_rx) = async_channel::unbounded();
        let (pending_poller_stop, pending_poller_stop_rx) = mpsc::channel();
        let mut watcher = Self {
            signal_tx,
            signal_rx,
            pending_path_events: Arc::new(Mutex::new(Vec::new())),
            registrations: Arc::new(Mutex::new(HashMap::new())),
            pending_registrations: Arc::new(Mutex::new(HashMap::new())),
            pending_poller_stop: Some(pending_poller_stop),
            pending_poller: None,
        };
        watcher.pending_poller = Some(watcher.spawn_pending_poller(pending_poller_stop_rx));
        watcher
    }

    /// 订阅防抖事件批次流。同一 Watcher 只应建立一个订阅：各订阅共享同一信号通道与
    /// 事件缓冲，重复订阅会互相抢夺批次。
    ///
    /// 每个唤醒等待一个 latency 窗口再取走全部缓冲：窗口内到达的事件因为缓冲非空
    /// 不会再发信号，因此自然合并进同一批次；空批次不产生元素。
    pub fn watch(&self, latency: Duration) -> FsEventStream {
        let rx = self.signal_rx.clone();
        let pending = self.pending_path_events.clone();
        Box::pin(rx.filter_map(move |_| {
            let pending = pending.clone();
            async move {
                if !latency.is_zero() {
                    smol::Timer::after(latency).await;
                }
                let events = mem::take(&mut *pending.lock().unwrap());
                (!events.is_empty()).then_some(events)
            }
        }))
    }

    /// 共享轮询线程：统一等待所有 pending 路径出现后注册。
    ///
    /// 每路径一个独立线程会随打开路径数线性增长（这里保持纯 std 架构，用单个线程轮询全部 pending 路径）。
    fn spawn_pending_poller(&self, stop_rx: mpsc::Receiver<()>) -> thread::JoinHandle<()> {
        let registrations = self.registrations.clone();
        let pending_regs = self.pending_registrations.clone();
        let signal_tx = self.signal_tx.clone();
        let pending_events = self.pending_path_events.clone();

        thread::Builder::new()
            .name("fs-watcher-pending".into())
            .spawn(move || {
                let interval = Duration::from_millis(2000);
                loop {
                    match stop_rx.recv_timeout(interval) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }

                    let paths: Vec<Arc<Path>> =
                        pending_regs.lock().unwrap().keys().cloned().collect();
                    for poll_path in paths {
                        // 已被取消（add 后 remove/clear）：跳过，不再处理
                        if !pending_regs.lock().unwrap().contains_key(&poll_path) {
                            continue;
                        }

                        // 路径尚未出现则继续轮询
                        if !poll_path.exists() {
                            continue;
                        }

                        let semantics = match platform::path_semantics(&poll_path) {
                            Ok(semantics) => semantics,
                            Err(_) => {
                                let should_notify = {
                                    let mut pending = pending_regs.lock().unwrap();
                                    let Some(notified) = pending.get_mut(&poll_path) else {
                                        continue;
                                    };
                                    if notified.query_error_notified {
                                        false
                                    } else {
                                        notified.query_error_notified = true;
                                        true
                                    }
                                };
                                if should_notify {
                                    enqueue_path_events(
                                        &signal_tx,
                                        &pending_events,
                                        vec![PathEvent {
                                            path: absolute_event_path(poll_path.to_path_buf()),
                                            kind: Some(PathEventKind::Rescan),
                                        }],
                                    );
                                }
                                continue;
                            }
                        };
                        let key = WatchKey::for_path(&poll_path, !semantics.case_sensitive);

                        let mut regs = registrations.lock().unwrap();
                        if regs.contains_key(&key) {
                            pending_regs.lock().unwrap().remove(&poll_path);
                            continue;
                        }

                        // 与前台 add 共用注册表锁，避免两边同时注册后遗失其中一份句柄。
                        if let Ok(reg) = register_existing_path(
                            poll_path.clone(),
                            semantics,
                            signal_tx.clone(),
                            pending_events.clone(),
                        ) {
                            if pending_regs.lock().unwrap().remove(&poll_path).is_none() {
                                global_watcher().remove(reg.id);
                                continue;
                            }
                            regs.insert(key, reg);
                            // 发送 Created + Rescan 事件通知消费方
                            enqueue_path_events(
                                &signal_tx,
                                &pending_events,
                                vec![
                                    PathEvent {
                                        path: absolute_event_path(poll_path.to_path_buf()),
                                        kind: Some(PathEventKind::Created),
                                    },
                                    PathEvent {
                                        path: absolute_event_path(poll_path.to_path_buf()),
                                        kind: Some(PathEventKind::Rescan),
                                    },
                                ],
                            );
                        }
                    }
                }
            })
            .expect("无法创建 pending 路径轮询线程")
    }

    /// 注册一个尚不存在的路径——由共享轮询线程等待其出现。
    fn add_pending_path(&self, path: Arc<Path>) {
        let mut pending = self.pending_registrations.lock().unwrap();
        if pending.contains_key(&path) {
            return;
        }
        pending.insert(path, PendingRegistrationState::default());
    }
}

impl Watcher for FsWatcher {
    fn add(&self, path: &Path) -> anyhow::Result<()> {
        let path: Arc<Path> = canonical_watch_path(path).into();

        // 路径尚不存在——交给后台轮询
        if !path.exists() {
            self.add_pending_path(path);
            return Ok(());
        }

        let semantics = platform::path_semantics(&path)?;
        let key = WatchKey::for_path(&path, !semantics.case_sensitive);

        let mut regs = self.registrations.lock().unwrap();
        if regs.contains_key(&key) {
            return Ok(());
        }

        let reg = register_existing_path(
            path,
            semantics,
            self.signal_tx.clone(),
            self.pending_path_events.clone(),
        )?;
        regs.insert(key, reg);

        Ok(())
    }

    fn remove(&self, path: &Path) -> anyhow::Result<()> {
        let canonical = canonical_watch_path(path);
        {
            let mut pending = self.pending_registrations.lock().unwrap();
            // add 只在路径存在时规范化；两条键都尝试，覆盖“先 pending 后创建”的注册。
            pending.remove(canonical.as_path());
            pending.remove(path);
        }

        let registration = {
            let mut registrations = self.registrations.lock().unwrap();
            [WatchKey::exact(&canonical), WatchKey::folded(&canonical)]
                .into_iter()
                .find_map(|key| registrations.remove(&key))
                .or_else(|| {
                    [WatchKey::exact(path), WatchKey::folded(path)]
                        .into_iter()
                        .find_map(|key| registrations.remove(&key))
                })
        };
        if let Some(reg) = registration {
            global_watcher().remove(reg.id);
        }
        Ok(())
    }

    fn watch(&self, latency: Duration) -> FsEventStream {
        FsWatcher::watch(self, latency)
    }
}

impl Drop for FsWatcher {
    fn drop(&mut self) {
        // 先停止并等待轮询线程，避免它在注销监听后又注册新的路径。
        if let Some(stop) = self.pending_poller_stop.take() {
            let _ = stop.send(());
        }
        if let Some(poller) = self.pending_poller.take() {
            let _ = poller.join();
        }

        // 取消所有 pending 注册
        self.pending_registrations.lock().unwrap().clear();
        // 从 GlobalWatcher 注销所有注册
        let registrations = mem::take(&mut *self.registrations.lock().unwrap());
        for (_, reg) in registrations {
            global_watcher().remove(reg.id);
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// 辅助函数
// ═══════════════════════════════════════════════════════════════════

/// 监听注册使用的规范化路径。
///
/// notify 后端（macOS FSEvents 等）返回的是规范化事件路径；只有注册根同样规范化，
/// 事件前缀过滤（path_relative_to_root）才能命中，符号链接和相对路径才不会丢事件。
/// 路径尚不存在时保留原路径，由 pending 轮询等待其出现。
fn canonical_watch_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 向 GlobalWatcher 注册一条已存在的路径。
fn register_existing_path(
    path: Arc<Path>,
    semantics: platform::FileSystemSemantics,
    signal_tx: async_channel::Sender<()>,
    pending_events: Arc<Mutex<Vec<PathEvent>>>,
) -> anyhow::Result<FsWatcherRegistration> {
    let mode = if semantics.requires_poll_watcher {
        WatcherMode::Poll
    } else {
        WatcherMode::Native
    };

    let path_for_cb = path.clone();

    let id = global_watcher().add(
        path,
        mode,
        !semantics.case_sensitive,
        move |event: &notify::Event| {
            push_notify_event(
                &signal_tx,
                &pending_events,
                &path_for_cb,
                !semantics.case_sensitive,
                event,
            );
        },
    )?;

    Ok(FsWatcherRegistration { id })
}

/// 将 notify 事件转换为 PathEvent 并入队。
fn push_notify_event(
    signal_tx: &async_channel::Sender<()>,
    pending_path_events: &Arc<Mutex<Vec<PathEvent>>>,
    watched_root: &Path,
    case_insensitive: bool,
    event: &notify::Event,
) {
    let kind = match event.kind {
        EventKind::Create(_) => Some(PathEventKind::Created),
        EventKind::Modify(_) => Some(PathEventKind::Changed),
        EventKind::Remove(_) => Some(PathEventKind::Removed),
        _ => None,
    };

    let mut path_events: Vec<PathEvent> = event
        .paths
        .iter()
        .filter_map(|event_path| {
            // 只保留在 watched_root 下的事件；不区分大小写的文件系统还要
            // 按注册根目录的拼写重建路径，避免消费方再次用区分大小写的
            // 前缀判断丢弃合法事件。
            path_relative_to_root(event_path, watched_root, case_insensitive).map(|path| {
                PathEvent {
                    path: absolute_event_path(path),
                    kind,
                }
            })
        })
        .collect();

    // 有路径的 Rescan 只覆盖相应子树；无路径才表示整条注册根失步。
    if event.need_rescan() {
        if path_events.is_empty() {
            path_events.push(PathEvent {
                path: absolute_event_path(watched_root.to_path_buf()),
                kind: Some(PathEventKind::Rescan),
            });
        } else {
            for event in &mut path_events {
                event.kind = Some(PathEventKind::Rescan);
            }
        }
    }

    if !path_events.is_empty() {
        enqueue_path_events(signal_tx, pending_path_events, path_events);
    }
}

/// 判断事件路径是否位于监听根目录下，并返回供消费方使用的稳定路径。
fn path_relative_to_root(
    event_path: &Path,
    watched_root: &Path,
    case_insensitive: bool,
) -> Option<PathBuf> {
    if !case_insensitive {
        return event_path
            .strip_prefix(watched_root)
            .ok()
            .map(|_| event_path.to_path_buf());
    }

    let event_components = event_path.components().collect::<Vec<_>>();
    let root_components = watched_root.components().collect::<Vec<_>>();
    let event_identity = FoldedPath::from_path(event_path);
    let root_identity = FoldedPath::from_path(watched_root);
    if event_components.len() < root_components.len() || !event_identity.starts_with(&root_identity)
    {
        return None;
    }

    let mut normalized_path = watched_root.to_path_buf();
    for component in event_components.iter().skip(root_components.len()) {
        normalized_path.push(component.as_os_str());
    }
    Some(normalized_path)
}

/// 将路径事件排序去重后入队到 pending 缓冲区，并发送信号通知消费方。
fn enqueue_path_events(
    signal_tx: &async_channel::Sender<()>,
    pending_path_events: &Arc<Mutex<Vec<PathEvent>>>,
    mut path_events: Vec<PathEvent>,
) {
    if path_events.is_empty() {
        return;
    }

    path_events.sort();
    let mut pending = pending_path_events.lock().unwrap();
    if pending.is_empty() {
        // 首次入队时发送信号，后续事件通过 coalesce 合并，不需重复信号
        let _ = signal_tx.try_send(());
    }
    coalesce_pending_rescans(&mut pending, &mut path_events);
    extend_sorted(&mut pending, path_events);
}

/// 合并 Rescan 事件。
///
/// - 如果 pending 中已有祖先的 Rescan，则子路径的 Rescan 被覆盖
/// - 如果新事件中祖先的 Rescan 替换了 pending 中的子 Rescan
fn coalesce_pending_rescans(pending: &mut Vec<PathEvent>, events: &mut Vec<PathEvent>) {
    let has_rescan = events.iter().any(|e| e.kind == Some(PathEventKind::Rescan));
    if !has_rescan {
        return;
    }

    // 提取新事件中的 Rescan 路径，排序
    let mut new_rescan: Vec<AbsolutePathBuf> = events
        .iter()
        .filter(|e| e.kind == Some(PathEventKind::Rescan))
        .map(|e| e.path.clone())
        .collect();
    new_rescan.sort();

    // 去重：如果 A 是 B 的祖先，保留 A 移除 B。
    // 字典序排序后祖先与后代相邻，dedup_by 链式比较即可；
    // Path::starts_with 按组件前缀匹配（"ab" 不视为 "a" 的后代）。
    // 注意 dedup_by 闭包参数顺序是 (当前元素, 前一个保留项)。
    new_rescan.dedup_by(|current, previous| current.starts_with(previous));

    // 移除 pending 中被新 Rescan 覆盖的条目
    new_rescan.retain(|p| {
        !pending.iter().any(|pe| {
            pe.kind == Some(PathEventKind::Rescan) && p != &pe.path && p.starts_with(&pe.path)
        })
    });

    if !new_rescan.is_empty() {
        pending.retain(|pe| {
            if pe.kind != Some(PathEventKind::Rescan) {
                return true;
            }
            !new_rescan
                .iter()
                .any(|rp| pe.path == *rp || (pe.path != *rp && pe.path.starts_with(rp)))
        });
    }

    events.retain(|e| e.kind != Some(PathEventKind::Rescan) || new_rescan.contains(&e.path));
}

/// 将 `new` 合并到 `dst`（两者均为按 path 排序的列表），按 path 去重。
fn extend_sorted(dst: &mut Vec<PathEvent>, mut new: Vec<PathEvent>) {
    new.sort_by(|a, b| a.path.cmp(&b.path));
    new.dedup_by(|current, previous| {
        if current.path == previous.path {
            previous.kind = merge_event_kinds(previous.kind, current.kind);
            true
        } else {
            false
        }
    });

    if dst.is_empty() {
        *dst = new;
        return;
    }

    let mut result = Vec::with_capacity(dst.len() + new.len());
    let mut i = 0;
    let mut j = 0;
    while i < dst.len() && j < new.len() {
        match dst[i].path.cmp(&new[j].path) {
            Ordering::Less => {
                result.push(dst[i].clone());
                i += 1;
            }
            Ordering::Greater => {
                result.push(new[j].clone());
                j += 1;
            }
            Ordering::Equal => {
                let mut event = new[j].clone();
                event.kind = merge_event_kinds(dst[i].kind, event.kind);
                result.push(event);
                i += 1;
                j += 1;
            }
        }
    }
    result.extend(dst[i..].iter().cloned());
    result.extend(new[j..].iter().cloned());
    *dst = result;
}

/// 合并窗口中的事件只用于提示消费方重新核对磁盘，不能丢掉结构变化或失步信号。
fn merge_event_kinds(
    old: Option<PathEventKind>,
    new: Option<PathEventKind>,
) -> Option<PathEventKind> {
    use PathEventKind::{Changed, Created, Removed, Rescan};
    match (old, new) {
        (Some(Created), Some(Created)) => Some(Created),
        (Some(Removed), Some(Removed)) => Some(Removed),
        (Some(Changed), Some(Changed)) => Some(Changed),
        (Some(Changed), Some(Created)) | (Some(Created), Some(Changed)) => Some(Created),
        (Some(Changed), Some(Removed)) | (Some(Removed), Some(Changed)) => Some(Removed),
        (Some(Rescan), _) | (_, Some(Rescan)) | (None, _) | (_, None) => Some(Rescan),
        (Some(Created), Some(Removed)) | (Some(Removed), Some(Created)) => Some(Rescan),
    }
}

// ═══════════════════════════════════════════════════════════════════
// 测试
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
#[path = "fs_watcher/tests/fs_watcher_tests.rs"]
mod tests;

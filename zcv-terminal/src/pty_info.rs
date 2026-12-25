use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::Result;
use gpui::{BackgroundExecutor, Context, Task};

use crate::{Event, Terminal};

mod platform;

pub(crate) use platform::ProcessIdGetter;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct PtyProcessInfo {
    cwd_reader: Mutex<platform::ProcessCwdReader>,
    pid_getter: ProcessIdGetter,
    shell_pid: Mutex<Option<u32>>,
    current: Mutex<Option<PathBuf>>,
    task: Mutex<Option<Task<()>>>,
}

impl PtyProcessInfo {
    pub(crate) fn new(pid_getter: ProcessIdGetter) -> Self {
        Self {
            cwd_reader: Mutex::new(platform::ProcessCwdReader::new()),
            pid_getter,
            shell_pid: Mutex::new(
                (pid_getter.fallback_pid() > 0).then_some(pid_getter.fallback_pid()),
            ),
            current: Mutex::new(None),
            task: Mutex::new(None),
        }
    }

    fn load(&self) -> Option<PathBuf> {
        let foreground_pid = self.pid_getter.foreground_pid()?;
        lock(&self.cwd_reader).read_cwd(foreground_pid)
    }

    pub(crate) fn refresh(self: &Arc<Self>, cx: &mut Context<Terminal>) {
        if lock(&self.task).is_some() {
            return;
        }
        let process_info = Arc::clone(self);
        let refresh_task = cx.background_executor().spawn(async move {
            let previous = lock(&process_info.current).clone();
            let current = process_info.load();
            if current != previous {
                *lock(&process_info.current) = current.clone();
            }
            current.filter(|current| Some(current) != previous.as_ref())
        });
        let process_info = Arc::downgrade(self);
        *lock(&self.task) = Some(cx.spawn(async move |terminal, cx| {
            if let Some(working_directory) = refresh_task.await {
                terminal
                    .update(cx, |terminal, cx| {
                        terminal.cwd = Some(working_directory);
                        cx.emit(Event::TitleChanged(terminal.title.clone()));
                        cx.notify();
                    })
                    .ok();
            }
            if let Some(process_info) = process_info.upgrade() {
                lock(&process_info.task).take();
            }
        }));
    }

    pub(crate) fn terminate_process_tree(&self, executor: &BackgroundExecutor) -> Result<()> {
        let Some(pid) = lock(&self.shell_pid).as_ref().copied() else {
            return Ok(());
        };
        platform::terminate_process_tree(pid, executor)?;
        lock(&self.shell_pid).take();
        Ok(())
    }

    pub(crate) fn mark_exited(&self) {
        lock(&self.shell_pid).take();
    }
}

#[cfg(test)]
#[path = "pty_info/tests/pty_info_tests.rs"]
mod tests;

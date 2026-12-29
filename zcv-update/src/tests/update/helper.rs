use std::{
    cell::RefCell,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, bail};

use crate::{
    UpdateTransaction,
    helper::{
        backend::{ApplyBackend, StagedUpdate, StartedProcess},
        parse_helper_args, run_apply,
    },
    platform::APP_DIRECTORY_NAME,
    update_result_path,
};

struct FakeProcess {
    exited: bool,
}

impl StartedProcess for FakeProcess {
    fn exit_status(&mut self) -> Result<Option<String>> {
        Ok(self.exited.then(|| "已退出".to_owned()))
    }
    fn kill(&mut self) {
        self.exited = true;
    }
    fn wait(&mut self) {
        self.exited = true;
    }
}

/// 记录状态转移并可控切换失败或确认超时的平台后端替身。
struct FakeBackend {
    switch_fails: bool,
    ack_timeout: bool,
    events: RefCell<Vec<&'static str>>,
    candidate: PathBuf,
}

impl FakeBackend {
    fn new(root: &Path, switch_fails: bool, ack_timeout: bool) -> Self {
        Self {
            switch_fails,
            ack_timeout,
            events: RefCell::new(Vec::new()),
            candidate: root.join("candidate"),
        }
    }

    fn record(&self, event: &'static str) {
        self.events.borrow_mut().push(event);
    }
}

impl ApplyBackend for FakeBackend {
    fn wait_for_process_exit(&self, _pid: u32) -> Result<()> {
        self.record("wait");
        Ok(())
    }

    fn stage(&self, _transaction: &UpdateTransaction) -> Result<StagedUpdate> {
        self.record("stage");
        Ok(StagedUpdate {
            candidate_path: self.candidate.clone(),
            previous_path: self.candidate.clone(),
        })
    }

    fn switch(&self, _transaction: &UpdateTransaction, _staged: &StagedUpdate) -> Result<()> {
        self.record("switch");
        if self.switch_fails {
            bail!("切换失败");
        }
        Ok(())
    }

    fn rollback(&self, _transaction: &UpdateTransaction, _staged: &StagedUpdate) -> Result<()> {
        self.record("rollback");
        Ok(())
    }

    fn cleanup(&self, _transaction: &UpdateTransaction, _staged: &StagedUpdate) {
        self.record("cleanup");
    }

    fn launch(
        &self,
        _app: &Path,
        update: Option<(&str, &Path)>,
    ) -> Result<Box<dyn StartedProcess>> {
        self.record("launch");
        if let Some((_, ack_path)) = update
            && !self.ack_timeout
        {
            fs::write(ack_path, b"{}").unwrap();
        }
        Ok(Box::new(FakeProcess { exited: false }))
    }

    fn startup_timeout(&self) -> Duration {
        Duration::from_millis(20)
    }

    fn poll_interval(&self) -> Duration {
        Duration::from_millis(1)
    }
}

fn transaction(root: &Path) -> UpdateTransaction {
    let updates = root.join("updates");
    let install = root.join(APP_DIRECTORY_NAME);
    let staged = root.join("staged").join(APP_DIRECTORY_NAME);
    for dir in [&updates, &install, &staged] {
        fs::create_dir_all(dir).unwrap();
    }
    UpdateTransaction::new(
        "1.0.0".parse().unwrap(),
        "1.0.1".parse().unwrap(),
        install,
        staged,
        update_result_path(&updates),
    )
    .unwrap()
}

#[test]
fn required_arguments_are_parsed() {
    let args = parse_helper_args(
        ["--transaction", "/tmp/pending.json", "--parent-pid", "42"]
            .into_iter()
            .map(OsString::from),
    )
    .unwrap();
    assert_eq!(args.transaction_path, PathBuf::from("/tmp/pending.json"));
    assert_eq!(args.parent_pid, 42);
}

#[test]
fn apply_transaction_state_transitions() {
    let cases = [
        (
            false,
            false,
            true,
            &["stage", "switch", "launch", "cleanup"][..],
        ),
        (true, false, false, &["stage", "switch", "cleanup"][..]),
        (
            false,
            true,
            false,
            &["stage", "switch", "launch", "rollback", "cleanup"][..],
        ),
    ];
    for (switch_fails, ack_timeout, expected_ok, expected_events) in cases {
        let root = tempfile::tempdir().unwrap();
        let tx = transaction(root.path());
        let backend = FakeBackend::new(root.path(), switch_fails, ack_timeout);

        assert_eq!(run_apply(&tx, &backend).is_ok(), expected_ok);
        assert_eq!(backend.events.borrow().as_slice(), expected_events);
        if expected_ok {
            let ack_path = crate::acknowledgement_path(&root.path().join("updates"), &tx.id);
            assert!(!ack_path.exists(), "启动确认应已被清理");
        }
    }
}

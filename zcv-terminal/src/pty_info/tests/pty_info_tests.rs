use super::platform::{ProcessCwdReader, ProcessIdGetter};

#[test]
fn process_reader_reports_current_process_working_directory() {
    let mut reader = ProcessCwdReader::new();
    let directory = reader
        .read_cwd(std::process::id())
        .expect("当前进程应可查询工作目录");
    assert_eq!(
        zcv_path::AbsolutePathBuf::canonicalize(&directory).unwrap(),
        zcv_path::AbsolutePathBuf::canonicalize(&std::env::current_dir().unwrap()).unwrap()
    );
}
#[test]
fn missing_foreground_group_uses_the_shell_process() {
    let shell_pid = std::process::id();
    #[cfg(unix)]
    let getter = ProcessIdGetter::new(-1, shell_pid);
    #[cfg(windows)]
    let getter = ProcessIdGetter::new(shell_pid);
    assert_eq!(getter.fallback_pid(), shell_pid);
    assert_eq!(getter.foreground_pid(), Some(shell_pid));
}
#[test]
fn missing_shell_process_does_not_produce_a_zero_process_id() {
    #[cfg(unix)]
    let getter = ProcessIdGetter::new(-1, 0);
    #[cfg(windows)]
    let getter = ProcessIdGetter::new(0);
    assert_eq!(getter.foreground_pid(), None);
}

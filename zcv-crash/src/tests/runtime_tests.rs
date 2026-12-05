use super::*;
use std::io::{BufRead as _, BufReader, Read as _};

fn waiting_collector() -> CollectorProcess {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime::tests::collector_waits_for_parent",
            "--nocapture",
        ])
        .env("ZCV_TEST_WAITING_COLLECTOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "替身采集器提前退出"
        );
        if line.trim() == "替身采集器已就绪" {
            break;
        }
    }
    CollectorProcess { child }
}

#[test]
fn collector_waits_for_parent() {
    if std::env::var_os("ZCV_TEST_WAITING_COLLECTOR").is_none() {
        return;
    }
    println!("替身采集器已就绪");
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_exact(&mut [0]).unwrap();
    std::process::exit(0);
}

#[test]
fn blocked_exchange_times_out_and_reaps_collector() {
    let mut process = waiting_collector();
    let (release, blocked) = mpsc::channel::<()>();
    let started = Instant::now();
    let result = process.exchange(
        Instant::now() + Duration::from_millis(30),
        ExitExpectation::Running,
        move || {
            blocked.recv().unwrap();
            Ok(())
        },
    );
    assert!(result.unwrap_err().to_string().contains("超时"));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(process.child.try_wait().unwrap().is_some());
    release.send(()).unwrap();
}

#[test]
fn failed_exchange_reaps_collector() {
    let mut process = waiting_collector();
    let result: Result<()> = process.exchange(
        Instant::now() + Duration::from_secs(1),
        ExitExpectation::Running,
        || bail!("模拟通信错误"),
    );
    assert!(result.unwrap_err().to_string().contains("模拟通信错误"));
    assert!(process.child.try_wait().unwrap().is_some());
}

#[test]
fn successful_exchange_keeps_collector_alive() {
    let mut process = waiting_collector();
    assert_eq!(
        process
            .exchange(
                Instant::now() + Duration::from_secs(1),
                ExitExpectation::Running,
                || Ok(42)
            )
            .unwrap(),
        42
    );
    assert!(process.child.try_wait().unwrap().is_none());
    process.terminate().unwrap();
    assert!(process.child.try_wait().unwrap().is_some());
}

#[test]
fn shutdown_accepts_process_exit_before_connection_release_completes() {
    let mut process = waiting_collector();
    let mut input = process.child.stdin.take().unwrap();
    process
        .exchange(
            Instant::now() + Duration::from_secs(1),
            ExitExpectation::Exiting,
            move || {
                input.write_all(b"x")?;
                thread::sleep(Duration::from_millis(100));
                Ok(())
            },
        )
        .unwrap();
    assert!(process.child.try_wait().unwrap().unwrap().success());
}

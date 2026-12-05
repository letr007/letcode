use super::*;
use anyhow::Result;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::oneshot;

fn root() -> PathBuf {
    std::env::current_dir().expect("workspace root")
}

async fn run(command: &str) -> (ShellResult, String) {
    let (tx, rx) = oneshot::channel();
    let mut emitted = String::new();
    let mut emit = |stream: ToolOutputStream, chunk: String| -> Result<()> {
        if stream == ToolOutputStream::Stdout {
            emitted.push_str(&chunk);
        }
        Ok(())
    };
    let process = ShellProcess::spawn(command, &root()).expect("spawn shell");
    let result = process.run(rx, &mut emit).await.expect("run shell");
    drop(tx);
    (result, emitted)
}

#[tokio::test]
async fn streams_stdout_and_reports_exit_code() {
    let (exited, emitted) = run("echo hi").await;
    assert_eq!(exited.exit_code, Some(0));
    assert!(!exited.cancelled);
    assert_eq!(exited.stdout.text.trim(), "hi");
    assert_eq!(emitted, exited.stdout.text);

    let (failed, _) = run("exit 3").await;
    assert_eq!(failed.exit_code, Some(3));
    assert!(!failed.cancelled);
}

#[cfg(unix)]
async fn cancel_after(command: &str) -> ShellResult {
    let (tx, rx) = oneshot::channel();
    let process = ShellProcess::spawn(command, &root()).expect("spawn shell");
    let mut emit = |_stream: ToolOutputStream, _chunk: String| -> Result<()> { Ok(()) };
    let cancel = async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = tx.send(());
    };
    let started = std::time::Instant::now();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(process.run(rx, &mut emit), cancel)
    })
    .await
    .expect("cancel terminates process tree");
    assert!(started.elapsed() < Duration::from_secs(5));
    result.expect("run result")
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_terminates_tree_while_descendant_holds_output() {
    assert!(cancel_after("sh -c 'sleep 30'").await.cancelled);
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_after_output_pipes_close() {
    assert!(
        cancel_after("exec >/dev/null 2>&1; sleep 60")
            .await
            .cancelled
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_does_not_wait_for_detached_output_writer() {
    const READY_FILE: &str = "LETCODE_TEST_DETACHED_SHELL_WRITER";
    if let Some(path) = std::env::var_os(READY_FILE) {
        assert_ne!(unsafe { libc::setsid() }, -1);
        std::fs::write(path, std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(5));
        return;
    }

    struct WriterGuard(i32);
    impl Drop for WriterGuard {
        fn drop(&mut self) {
            unsafe {
                libc::kill(self.0, libc::SIGKILL);
            }
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let ready = directory.path().join("writer-pid");
    let quote =
        |path: &std::path::Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    let command = format!(
        "{READY_FILE}={} {} --exact tool::command::shell::shell_tests::cancel_does_not_wait_for_detached_output_writer --nocapture & wait",
        quote(&ready),
        quote(&std::env::current_exe().unwrap()),
    );
    let process = ShellProcess::spawn(&command, &root()).unwrap();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let task = tokio::spawn(async move { process.run(cancel_rx, &mut |_, _| Ok(())).await });
    let writer = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&ready)
                && let Ok(pid) = pid.parse()
            {
                break WriterGuard(pid);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("detached writer becomes ready");
    cancel_tx.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), task).await;
    drop(writer);
    assert!(
        result
            .expect("cancel does not wait for pipe EOF")
            .unwrap()
            .unwrap()
            .cancelled
    );
}

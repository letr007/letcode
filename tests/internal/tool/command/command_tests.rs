use super::*;
use anyhow::Context;
use serde_json::json;
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::time::{sleep, timeout};

#[test]
fn windows_shells_prefer_powershell_7_then_fall_back() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().to_owned(), dir.path().join("bin")];
    std::fs::create_dir(&paths[1]).unwrap();
    assert_eq!(windows_shell(&paths, None), None);
    std::fs::write(paths[0].join("cmd.exe"), b"").unwrap();
    assert_eq!(windows_shell(&paths, None), Some("cmd.exe"));
    std::fs::write(paths[0].join("powershell.exe"), b"").unwrap();
    assert_eq!(windows_shell(&paths, None), Some("powershell.exe"));
    std::fs::write(paths[1].join("pwsh.exe"), b"").unwrap();
    assert_eq!(windows_shell(&paths, None), Some("pwsh.exe"));
    assert_eq!(windows_shell(&paths, Some(1)), Some("powershell.exe"));
    std::fs::remove_file(paths[0].join("powershell.exe")).unwrap();
    assert_eq!(windows_shell(&paths, Some(1)), Some("pwsh.exe"));
}

#[test]
fn executable_not_found_only_accepts_direct_spawn_error() {
    let missing = anyhow::Error::new(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "missing executable",
    ));
    assert!(super::executable_not_found(&missing));

    let contextual = anyhow::Error::new(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "other missing resource",
    ))
    .context("shell setup failed");
    assert!(!super::executable_not_found(&contextual));
    assert!(!super::executable_not_found(&anyhow::anyhow!(
        "other error"
    )));
}

#[test]
fn command_timeout_uses_default_and_accepts_explicit_value() {
    assert_eq!(super::command_timeout_secs(&json!({})).unwrap(), 120);
    assert_eq!(
        super::command_timeout_secs(&json!({"timeout_secs": null})).unwrap(),
        120
    );
    assert_eq!(
        super::command_timeout_secs(&json!({"timeout_secs": 900})).unwrap(),
        900
    );
}

#[test]
fn command_timeout_rejects_invalid_boundaries() {
    assert!(
        super::command_timeout_secs(&json!({"timeout_secs": 0}))
            .unwrap_err()
            .to_string()
            .contains("greater than 0")
    );
    assert_eq!(
        super::command_timeout_secs(&json!({"timeout_secs": 3601}))
            .unwrap_err()
            .to_string(),
        "field 'timeout_secs' must be at most 3600"
    );
}

mod integration_tests {
    use super::*;

    #[tokio::test]
    async fn streaming_shell_command_backgrounds_with_a_delivery_session() {
        use crate::tool::ToolHandler;

        let mut emit = |_stream, _chunk| Ok(());
        let (_engine, ingress, _) = crate::session::SessionEngine::new_published("background-test");
        let tasks = ingress.handle().shell_tasks();
        let context = ToolExecutionContext {
            shell_tasks: Some(Arc::new(tasks.clone())),
            session_id: Some("background-test".into()),
            ..ToolExecutionContext::default()
        };
        let registry = ToolRegistry::default_tools();
        let shell = registry.workspace_shell().unwrap();
        let result = RunCommandTool(crate::tool::test_workspace())
            .execute_streaming(
                json!({"command": "echo hi", "background": true}),
                context.clone(),
                &mut emit,
            )
            .await
            .expect("shell tool result");

        assert!(result.ok);
        let data = result.data.expect("shell data");
        assert_eq!(
            data.get("state").and_then(serde_json::Value::as_str),
            Some("background")
        );
        let task_id = data
            .get("task_id")
            .and_then(serde_json::Value::as_str)
            .expect("task id");
        assert_eq!(data["shell"], shell);
        let waited = registry
            .call_with_context(
                "shell__wait",
                json!({"task_id": task_id, "timeout_secs": 10}),
                context.clone(),
            )
            .await;
        assert!(waited.ok, "{waited:?}");
        let output = waited.data.expect("wait data");
        assert_eq!(output["state"], "exited");
        assert_eq!(output["exit_code"], 0);
        assert!(output["text"].as_str().unwrap().contains("hi"));
        let terminal = ShellWaitTool
            .execute_with_context(json!({"task_id": task_id}), context)
            .await
            .expect("completed task remains readable");
        assert_eq!(terminal, output);
        let path = std::path::Path::new(output["output_path"].as_str().unwrap());
        assert!(std::fs::read_to_string(path).unwrap().contains("hi"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        tasks.shutdown().await;
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn streaming_shell_command_rejects_background_in_subagent_session() {
        use crate::tool::ToolHandler;

        let mut emit = |_stream, _chunk| Ok(());
        let context = ToolExecutionContext {
            session_id: Some("child-session".into()),
            ..ToolExecutionContext::default()
        };
        let error = RunCommandTool(crate::tool::test_workspace())
            .execute_streaming(
                json!({"command": "echo hi", "background": true}),
                context.clone(),
                &mut emit,
            )
            .await
            .expect_err("background must require a session that receives completions");

        assert!(error.to_string().contains("background"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_shell_command_moves_to_background_on_timeout() {
        use crate::tool::ToolHandler;

        let mut emit = |_stream, _chunk| Ok(());
        let (_engine, ingress, _) = crate::session::SessionEngine::new_published("background-test");
        let tasks = ingress.handle().shell_tasks();
        let context = ToolExecutionContext {
            shell_tasks: Some(Arc::new(tasks.clone())),
            session_id: Some("background-test".into()),
            ..ToolExecutionContext::default()
        };
        let result = RunCommandTool(crate::tool::test_workspace())
            .execute_streaming(
                json!({"command": "sleep 30", "timeout_secs": 1}),
                context,
                &mut emit,
            )
            .await
            .expect("shell tool result");

        assert!(result.ok);
        let data = result.data.expect("shell data");
        assert_eq!(
            data.get("state").and_then(serde_json::Value::as_str),
            Some("background")
        );
        let task_id = data
            .get("task_id")
            .and_then(serde_json::Value::as_str)
            .expect("task id")
            .to_string();
        assert!(task_id.starts_with("bg-"));
        assert!(tasks.cancel(&task_id));
        tasks.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_shell_command_kills_on_timeout_without_background_capability() {
        use crate::tool::ToolHandler;

        let mut emit = |_stream, _chunk| Ok(());
        let context = ToolExecutionContext {
            session_id: Some("child-session".into()),
            ..ToolExecutionContext::default()
        };
        let result = RunCommandTool(crate::tool::test_workspace())
            .execute_streaming(
                json!({"command": "sleep 30", "timeout_secs": 1}),
                context,
                &mut emit,
            )
            .await
            .expect("shell tool result");

        assert!(result.ok);
        let data = result.data.expect("shell data");
        assert_eq!(
            data.get("state").and_then(serde_json::Value::as_str),
            Some("killed")
        );
        assert_eq!(
            data.get("reason").and_then(serde_json::Value::as_str),
            Some("background_unavailable")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_streaming_shell_command_kills_process_group() {
        let (ready, pids) = tokio::sync::oneshot::channel();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move {
            let mut ready = Some(ready);
            let mut output = String::new();
            let mut emit = |stream, chunk: String| {
                if stream == ToolOutputStream::Stdout {
                    output.push_str(&chunk);
                    if let Some((line, _)) = output.split_once('\n')
                        && let Some(ready) = ready.take()
                    {
                        ready.send(line.to_string()).unwrap();
                    }
                }
                Ok(())
            };
            run_shell(
                crate::tool::test_workspace().root(),
                "sleep 30 & printf '%s %s\\n' \"$$\" \"$!\"; wait",
                30,
                false,
                None,
                None,
                &mut emit,
            )
            .await
        });
        let pids = timeout(Duration::from_secs(5), pids)
            .await
            .expect("shell readiness deadline exceeded")
            .expect("shell reports its process IDs")
            .split_whitespace()
            .map(|pid| pid.parse::<libc::pid_t>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(pids.len(), 2);
        assert!(pids.iter().all(|pid| *pid > 0));
        tasks.abort_all();
        assert!(tasks.join_next().await.unwrap().unwrap_err().is_cancelled());
        timeout(Duration::from_secs(5), async {
            loop {
                let exited = pids.iter().all(|pid| {
                    if unsafe { libc::kill(*pid, 0) } == 0 {
                        return false;
                    }
                    assert_eq!(
                        std::io::Error::last_os_error().raw_os_error(),
                        Some(libc::ESRCH)
                    );
                    true
                });
                if exited {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("shell process group did not exit: {pids:?}"));
    }
}

#[tokio::test]
async fn fold_bytes_output_persists_large_bodies_and_keeps_preview() {
    let big = vec![b'x'; 70 * 1024];
    let output = super::fold_bytes_output(&big, "out").await;
    assert!(output.folded);
    assert!(output.truncated);
    let path = output.local_path.expect("local path");
    assert!(path.ends_with(".out"));
    let on_disk = tokio::fs::read(&path).await.expect("read artifact");
    assert_eq!(on_disk, big);
    assert_eq!(output.text.len(), 8 * 1024);
    let _ = tokio::fs::remove_file(path).await;
}

#[tokio::test]
async fn fold_bytes_output_leaves_small_bodies_inline() {
    let output = super::fold_bytes_output(b"hello world", "out").await;
    assert!(!output.folded);
    assert!(!output.truncated);
    assert!(output.local_path.is_none());
    assert_eq!(output.text, "hello world");
}

#[test]
fn stream_accumulator_folds_after_threshold() {
    let mut acc = super::StreamAccumulator::new();
    let chunk = "x".repeat(16 * 1024);
    for _ in 0..5 {
        acc.push(&chunk);
    }
    assert!(acc.output.folded);
    assert!(acc.output.truncated);
    assert!(acc.output.local_path.is_some());
    assert_eq!(acc.output.text.len(), 8 * 1024);
    acc.push(&"y".repeat(1000));
    assert_eq!(acc.output.text.len(), 8 * 1024, "preview stays capped");
    let path = acc.output.local_path.clone().unwrap();
    let on_disk = std::fs::read(&path).expect("read artifact");
    assert_eq!(on_disk.len(), 5 * 16 * 1024 + 1000);
    assert!(on_disk[..5 * 16 * 1024].iter().all(|&b| b == b'x'));
    assert!(on_disk[5 * 16 * 1024..].iter().all(|&b| b == b'y'));
    let _ = std::fs::remove_file(path);
}

mod output {
    use super::*;

    mod integration_tests {
        use super::*;

        #[cfg(unix)]
        #[tokio::test]
        async fn streaming_shell_command_folds_large_output() {
            use crate::tool::ToolHandler;

            let mut emit = |_stream, _chunk| Ok(());
            let result = RunCommandTool(crate::tool::test_workspace())
                .execute_streaming(
                    json!({"command": "yes x | head -c 70000", "timeout_secs": 30}),
                    ToolExecutionContext::default(),
                    &mut emit,
                )
                .await
                .expect("shell tool result");

            assert!(result.ok);
            let data = result.data.as_ref().expect("data");
            assert_eq!(
                data.get("status").and_then(serde_json::Value::as_i64),
                Some(0)
            );
            assert_eq!(
                data.get("stdout_folded")
                    .and_then(serde_json::Value::as_bool),
                Some(true)
            );
            assert_eq!(
                data.get("stdout_truncated")
                    .and_then(serde_json::Value::as_bool),
                Some(true)
            );
            let path = data
                .get("stdout_local_path")
                .and_then(serde_json::Value::as_str)
                .expect("local path");
            let on_disk = tokio::fs::read(path).await.expect("read artifact");
            assert_eq!(on_disk.len(), 70000);
            assert!(
                on_disk.iter().all(|&b| b == b'x' || b == b'\n'),
                "yes emits x per line"
            );
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

#[test]
fn stream_decode_keeps_multibyte_chars_split_across_reads() {
    let mut pending = Vec::new();
    let bytes = "中文".as_bytes();

    pending.extend_from_slice(&bytes[..4]);
    assert_eq!(super::drain_utf8_prefix(&mut pending), "中");
    assert_eq!(pending, vec![bytes[3]]);

    pending.extend_from_slice(&bytes[4..]);
    assert_eq!(super::drain_utf8_prefix(&mut pending), "文");
    assert!(pending.is_empty());
}

#[test]
fn stream_decode_marks_invalid_bytes_without_stalling() {
    let mut pending = vec![b'a', 0xFF, b'b'];
    assert_eq!(super::drain_utf8_prefix(&mut pending), "a\u{FFFD}b");
    assert!(pending.is_empty());
}

#[test]
fn push_truncating_backs_up_to_utf8_char_boundary() {
    let mut acc = StreamAccumulator::new();
    acc.sink = StreamSink::Truncating;
    let prefix = "a".repeat(MAX_COMMAND_OUTPUT_BYTES - 1);
    acc.push(&prefix);
    acc.push("中tail");

    let output = acc.output;
    assert!(output.truncated);
    assert_eq!(output.text.len(), MAX_COMMAND_OUTPUT_BYTES - 1);
}

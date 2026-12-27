use super::validate_workflow_todos;
use crate::tool::{ToolExecutionContext, ToolRegistry};
use serde_json::json;
use tokio::sync::watch;

#[test]
fn accepts_multiple_statuses_in_one_snapshot() {
    let snapshot = json!({
        "items": [
            {"id": "investigate", "content": "Investigate issue", "status": "completed"},
            {"id": "implement", "content": "Implement fix", "status": "in_progress"},
            {"id": "validate", "content": "Validate fix", "status": "pending"}
        ]
    });

    assert!(validate_workflow_todos(&snapshot).is_ok());
}

#[tokio::test(start_paused = true)]
async fn sleep_validates_duration_and_reason_before_waiting() {
    let tools = ToolRegistry::default_tools();
    for args in [
        json!({"seconds": 0, "reason": "wait"}),
        json!({"seconds": 3601, "reason": "wait"}),
        json!({"seconds": 1.5, "reason": "wait"}),
        json!({"seconds": 1}),
        json!({"seconds": 1, "reason": "  "}),
        json!({"seconds": 1, "reason": "等".repeat(201)}),
    ] {
        assert!(!tools.call("workflow__sleep", args).await.ok);
    }
    let args = json!({"seconds": 1, "reason": "等".repeat(200)});
    let result = tools.call("workflow__sleep", args).await.data.unwrap();
    assert_eq!(result["woken_early"], false);
    assert!(result["elapsed_ms"].as_u64().unwrap() >= 1000);
}

#[tokio::test(start_paused = true)]
async fn sleep_wakes_on_new_and_already_pending_events() {
    let tools = ToolRegistry::default_tools();
    let (wake, receiver) = watch::channel(false);
    let context = ToolExecutionContext {
        sleep_wake: Some(receiver),
        ..Default::default()
    };
    let args = json!({"seconds": 3600, "reason": "wait for an update"});
    let wait = tools.call_with_context("workflow__sleep", args.clone(), context.clone());
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    wake.send(true).unwrap();
    assert_eq!(wait.await.data.unwrap()["woken_early"], true);
    let pending = tools
        .call_with_context("workflow__sleep", args, context)
        .await
        .data
        .unwrap();
    assert_eq!(pending["woken_early"], true);
    assert_eq!(pending["elapsed_ms"], 0);
}

#[tokio::test(start_paused = true)]
async fn cancelling_sleep_releases_the_wake_subscription() {
    let tools = ToolRegistry::default_tools();
    let (wake, receiver) = watch::channel(false);
    let context = ToolExecutionContext {
        sleep_wake: Some(receiver),
        ..Default::default()
    };
    let args = json!({"seconds": 30, "reason": "wait for an update"});
    let mut wait = Box::pin(tools.call_with_context("workflow__sleep", args, context));
    assert!(futures_util::poll!(&mut wait).is_pending());
    drop(wait);
    assert!(wake.is_closed());
}

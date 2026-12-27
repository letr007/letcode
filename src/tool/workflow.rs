use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::time::{Instant, sleep};

use super::{ToolExecutionContext, ToolHandler, ToolRegistry, args::required_string, names};

const MAX_WORKFLOW_TODOS: usize = 100;
const MAX_WORKFLOW_TODO_FIELD_CHARS: usize = 1_000;
const MAX_SLEEP_SECONDS: u64 = 3600;
const MAX_REASON_CHARS: usize = 200;

struct WorkflowTodosTool;
struct WorkflowSleepTool;

pub(super) fn register(registry: &mut ToolRegistry) {
    registry.register(WorkflowTodosTool);
    registry.register(WorkflowSleepTool);
}

#[async_trait]
impl ToolHandler for WorkflowSleepTool {
    fn name(&self) -> &'static str {
        names::TOOL_WORKFLOW_SLEEP
    }

    fn description(&self) -> &'static str {
        "Wait for a bounded time without polling. Pending user input or a background event can wake the wait early. Use shell__wait or agent__wait for a specific task."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "seconds": {"type": "integer", "minimum": 1, "maximum": MAX_SLEEP_SECONDS},
                "reason": {
                    "type": "string", "minLength": 1, "maxLength": MAX_REASON_CHARS,
                    "description": "Briefly explain what you are waiting for."
                }
            },
            "required": ["seconds", "reason"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        self.execute_with_context(args, ToolExecutionContext::default())
            .await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        let seconds = args["seconds"]
            .as_u64()
            .context("seconds must be a positive integer")?;
        ensure!(
            (1..=MAX_SLEEP_SECONDS).contains(&seconds),
            "seconds must be between 1 and {MAX_SLEEP_SECONDS}"
        );
        let reason = required_string(&args, "reason")?;
        ensure!(
            !reason.trim().is_empty() && reason.chars().count() <= MAX_REASON_CHARS,
            "reason must be nonblank and at most {MAX_REASON_CHARS} characters"
        );
        ensure!(
            args.as_object().is_some_and(|fields| fields.len() == 2),
            "workflow__sleep accepts only seconds and reason"
        );

        let started = Instant::now();
        let delay = sleep(Duration::from_secs(seconds));
        let woken_early = if let Some(mut wake) = context.sleep_wake {
            tokio::select! {
                _ = delay => false,
                signal = wake.wait_for(|&pending| pending) => {
                    *signal.context("sleep wake channel closed")?
                }
            }
        } else {
            delay.await;
            false
        };
        Ok(json!({
            "seconds": seconds,
            "reason": reason.trim(),
            "woken_early": woken_early,
            "elapsed_ms": started.elapsed().as_millis(),
        }))
    }
}

#[async_trait]
impl ToolHandler for WorkflowTodosTool {
    fn name(&self) -> &'static str {
        "workflow__todos"
    }

    fn description(&self) -> &'static str {
        "Replace the agent's current todo list with a full snapshot. One snapshot may update multiple items, and multiple items may be in_progress."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "maxItems": MAX_WORKFLOW_TODOS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "maxLength": MAX_WORKFLOW_TODO_FIELD_CHARS,
                                "description": "Stable todo item id"
                            },
                            "content": {
                                "type": "string",
                                "maxLength": MAX_WORKFLOW_TODO_FIELD_CHARS,
                                "description": "Short todo description"
                            },
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "blocked", "completed", "cancelled"],
                                "description": "Todo status"
                            }
                        },
                        "required": ["id", "content", "status"],
                        "additionalProperties": false
                    },
                    "description": "Full current-turn todo list snapshot; one snapshot may update multiple items, including multiple items with status in_progress"
                }
            },
            "required": ["items"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        validate_workflow_todos(&args)?;
        Ok(args)
    }
}

fn validate_workflow_todos(args: &Value) -> Result<()> {
    let Some(items) = args.get("items").and_then(Value::as_array) else {
        bail!("workflow__todos requires an items array");
    };

    if items.len() > MAX_WORKFLOW_TODOS {
        bail!(
            "workflow__todos accepts at most {MAX_WORKFLOW_TODOS} items, got {}",
            items.len()
        );
    }

    let mut seen_ids = BTreeSet::new();

    for (index, item) in items.iter().enumerate() {
        let mut id_value = None;

        for field in ["id", "content"] {
            let Some(value) = item.get(field).and_then(Value::as_str) else {
                bail!("workflow__todos item {index} requires string field '{field}'");
            };
            let length = value.chars().count();
            if length > MAX_WORKFLOW_TODO_FIELD_CHARS {
                bail!(
                    "workflow__todos item {index} field '{field}' exceeds {MAX_WORKFLOW_TODO_FIELD_CHARS} characters"
                );
            }

            if value.trim().is_empty() {
                bail!(
                    "workflow__todos item {index} field '{field}' must not be empty or whitespace"
                );
            }

            if field == "id" {
                id_value = Some(value);
            }
        }

        let id = id_value.expect("id must be captured after validation");
        if !seen_ids.insert(id) {
            bail!("workflow__todos item {index} has duplicate id '{id}'");
        }

        match item.get("status").and_then(Value::as_str) {
            Some("pending" | "in_progress" | "blocked" | "completed" | "cancelled") => {}
            Some(status) => {
                bail!("workflow__todos item {index} has invalid status '{status}'");
            }
            None => bail!("workflow__todos item {index} requires string field 'status'"),
        }
    }

    Ok(())
}

#[cfg(test)]
#[path = "../../tests/internal/tool/workflow/workflow_tests.rs"]
mod tests;

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{ToolHandler, ToolParallelism, ToolRegistry, names};

pub(super) fn register(registry: &mut ToolRegistry) {
    registry.register(CurrentTime);
}

struct CurrentTime;

#[async_trait]
impl ToolHandler for CurrentTime {
    fn name(&self) -> &'static str {
        names::TOOL_CLOCK_CURR_TIME
    }

    fn description(&self) -> &'static str {
        "Read the local system clock. Returns the current UTC time (GMT) and Unix milliseconds."
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false})
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        ensure!(args == json!({}), "clock__curr_time takes no arguments");
        let now = SystemTime::now();
        let elapsed = now.duration_since(UNIX_EPOCH)?;
        ensure!(
            elapsed.as_secs() < 253_402_300_800,
            "system clock exceeds year 9999"
        );
        Ok(json!({"utc": httpdate::fmt_http_date(now), "unix_ms": elapsed.as_millis()}))
    }
}

use super::{ToolHandler, ToolParallelism};
use crate::guidance::skills::SkillRegistry;
use crate::permission::ToolPermissionClass;
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;

pub struct SkillTool {
    registry: Arc<SkillRegistry>,
}

impl SkillTool {
    pub fn new(registry: Arc<SkillRegistry>) -> Self {
        Self { registry }
    }
}

pub struct SkillResourceListTool {
    registry: Arc<SkillRegistry>,
}

impl SkillResourceListTool {
    pub fn new(registry: Arc<SkillRegistry>) -> Self {
        Self { registry }
    }
}

pub struct SkillResourceReadTool {
    registry: Arc<SkillRegistry>,
}

impl SkillResourceReadTool {
    pub fn new(registry: Arc<SkillRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl ToolHandler for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self) -> &str {
        "Load a registered local skill by name and return its full SKILL.md content plus metadata."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Registered skill name from the injected skill cards"
                }
            },
            "required": ["name"],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> ToolPermissionClass {
        ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("missing or invalid string argument: name"))?;
        let entry = self
            .registry
            .get(name)
            .ok_or_else(|| anyhow!("unknown skill: {name}"))?;

        Ok(json!({
            "name": entry.name.clone(),
            "description": entry.description.clone(),
            "content": entry.content.clone(),
            "base_dir": entry.path.parent().map(|base| base.display().to_string()),
            "location": entry.location.clone(),
            "path": entry.path.display().to_string(),
            "files": entry.sample_files()?,
        }))
    }
}

#[async_trait]
impl ToolHandler for SkillResourceListTool {
    fn name(&self) -> &str {
        "skill__resource_list"
    }

    fn description(&self) -> &str {
        "List relative resource file paths for a registered local skill."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Registered skill name from the injected skill cards"
                }
            },
            "required": ["name"],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> ToolPermissionClass {
        ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("missing or invalid string argument: name"))?;

        let files = self.registry.list_resource_paths(name)?;
        let resolved_name = self
            .registry
            .get(name)
            .map(|entry| entry.name.clone())
            .ok_or_else(|| anyhow!("unknown skill: {name}"))?;

        Ok(json!({
            "name": resolved_name,
            "files": files,
        }))
    }
}

#[async_trait]
impl ToolHandler for SkillResourceReadTool {
    fn name(&self) -> &str {
        "skill__resource_read"
    }

    fn description(&self) -> &str {
        "Read a UTF-8 resource file from a registered local skill by relative path."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Registered skill name from the injected skill cards"
                },
                "path": {
                    "type": "string",
                    "description": "Relative resource path within the skill directory"
                }
            },
            "required": ["name", "path"],
            "additionalProperties": false
        })
    }

    fn permission_class(&self) -> ToolPermissionClass {
        ToolPermissionClass::Read
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("missing or invalid string argument: name"))?;
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("missing or invalid string argument: path"))?;

        let content = self.registry.read_resource(name, path)?;
        let resolved_name = self
            .registry
            .get(name)
            .map(|entry| entry.name.clone())
            .ok_or_else(|| anyhow!("unknown skill: {name}"))?;

        Ok(json!({
            "name": resolved_name,
            "path": path,
            "content": content,
        }))
    }
}

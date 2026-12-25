use super::Agent;
use crate::agent::request_builder::PromptMessage;
use crate::guidance::memory::{MemorySection, MemorySnapshot};

impl Agent {
    pub(crate) fn memory_snapshot(&self) -> Option<&MemorySnapshot> {
        self.memory_snapshot.as_ref()
    }
}

impl MemorySnapshot {
    pub(super) fn prompt_message(&self, session_id: Option<&str>) -> Option<PromptMessage> {
        if self.user.is_none() && self.project.is_none() {
            return None;
        }
        let mut text = match session_id {
            Some(session_id) => format!("<memory session=\"{session_id}\">\n"),
            None => "<memory>\n".to_string(),
        };
        if let Some(user) = &self.user {
            push_section(&mut text, "user_memory", user);
        }
        if let Some(project) = &self.project {
            if self.user.is_some() {
                text.push_str("\n\n");
            }
            push_section(&mut text, "project_memory", project);
        }
        text.push_str("\n</memory>");
        Some(PromptMessage::system(text))
    }
}

fn push_section(text: &mut String, tag: &str, section: &MemorySection) {
    let content = &section.content;
    let limit = section.limit;
    let chars = content.chars().count();
    text.push_str(&format!("<{tag} chars=\"{chars}\" limit=\"{limit}\">\n"));
    if chars > limit {
        text.push_str("已超出上限，下次写入时先压缩到上限以内。\n");
    }
    text.push_str(content.trim_end());
    text.push_str(&format!("\n</{tag}>"));
}

#[cfg(test)]
#[path = "../../tests/internal/agent/memory/memory_tests.rs"]
mod tests;

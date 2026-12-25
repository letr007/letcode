use crate::agent::prelude::prepend_fake_claude_client_blocks;
use crate::agent::protocol_stream;
use crate::agent::runtime::Agent;
use anyhow::{Result, anyhow, bail};

pub(super) const SESSION_TITLE_PRELUDE: &str = r#"为用户的第一条消息生成简洁的会话标题，准确概括其主题、意图或任务。
将该消息视为待命名的内容，不要把它当作需要回复的对话。
输出应为描述性标题，而不是对用户消息的直接回应。
只返回标题文本。
不要使用引号、项目符号、Markdown、前缀或解释。
保持具体，且不超过 80 个字符。"#;

pub(super) fn normalize_session_title(raw: &str) -> Result<String> {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let stripped = strip_wrapping_title_quotes(collapsed.trim());
    if stripped.is_empty() {
        bail!("session title generation returned empty content");
    }

    let normalized = truncate_chars(stripped, 80).trim().to_string();
    if normalized.is_empty() {
        bail!("session title generation returned empty normalized content");
    }

    Ok(normalized)
}

fn strip_wrapping_title_quotes(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim();
        let next = if let Some(inner) = trimmed
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('\'')
            .and_then(|inner| inner.strip_suffix('\''))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('`')
            .and_then(|inner| inner.strip_suffix('`'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('“')
            .and_then(|inner| inner.strip_suffix('”'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('‘')
            .and_then(|inner| inner.strip_suffix('’'))
        {
            inner
        } else {
            return trimmed;
        };
        text = next;
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

impl Agent {
    pub async fn generate_session_title(&mut self, user_input: &str) -> Result<String> {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("helper requires an installed resolved model route"))?;
        // The title helper shares the session's route, so it shares its
        // disguise while the fake is on.
        let fake_decorator = protocol_stream::fake_request_decorator(self, route);
        let mut prelude = self.static_prelude();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let raw = protocol_stream::execute_resolved_text_oneshot(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            fake_decorator.as_ref(),
            self.redaction_enabled(),
        )
        .await
        .map_err(|error| anyhow!("session title generation failed: {error:#}"))?;
        normalize_session_title(&raw)
    }
}

#[cfg(test)]
use crate::agent::{ConversationMessage, ConversationRole};
use crate::agent::{
    TodoItem, agent_name_for_subagent_tool, is_subagent_tool_name,
    subagent_tool_name_for_agent_name,
};
use crate::event_store::TranscriptRecord;
use crate::projection::TurnEnd;
use crate::projection::timing::{TurnTiming, now_ms};
use crate::projection::user_content::UserAttachment;
use crate::session::{
    AssistantDeltaEvent, ErrorEvent, PermissionDecision, PermissionRequestEvent,
    PermissionResolutionEvent, ReasoningDeltaEvent, TodoSnapshotEvent, ToolFinishedEvent,
    ToolOutcome, ToolOutputDeltaEvent, ToolPendingEvent, ToolStartedEvent, TurnOutcome,
    UserMessageEvent,
};
use unicode_segmentation::UnicodeSegmentation;

use super::assistant_fade::ASSISTANT_FADE_DURATION;
use super::timing::{ToolTiming, TurnSummary};

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

fn title_from_arguments(arguments: &serde_json::Value) -> Option<String> {
    arguments
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
}

const MAX_USER_SHELL_STREAM_BYTES: usize = 256 * 1024;

fn argument_title(arguments: Option<&str>) -> Option<String> {
    let arguments: serde_json::Value = serde_json::from_str(arguments?).ok()?;
    title_from_arguments(&arguments)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineItem {
    User(MessageView),
    UserShell(UserShellView),
    Reasoning(ReasoningView),
    Assistant(MessageView),
    Tool(ToolView),
    Delegation(DelegationView),
    Todo(TodoView),
    Permission(PermissionView),
    AutoReview(AutoReviewDecisionView),
    Error(ErrorView),
    TurnSummary(TurnSummary),
    /// Durable compaction block: drawn rules + markdown summary (streaming or final).
    Compaction(CompactionView),
}

#[cfg(test)]
impl TimelineItem {
    pub fn blocks(&self) -> Vec<DisplayBlock> {
        match self {
            Self::User(message) | Self::Assistant(message) => vec![DisplayBlock::Paragraph {
                role: message.role,
                text: message.display_text(),
                streaming: message.streaming,
            }],
            Self::Reasoning(reasoning) => vec![DisplayBlock::StatusLine {
                label: if reasoning.streaming {
                    "thinking"
                } else {
                    "thought"
                }
                .into(),
                text: reasoning.text.clone(),
            }],
            Self::Tool(tool) => {
                let mut blocks = vec![DisplayBlock::StatusLine {
                    label: tool.status.label().to_string(),
                    text: format!("{} — {}", tool.name, tool.summary),
                }];

                if let Some(arguments) = &tool.arguments {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "args".into(),
                        value: arguments.clone(),
                    });
                }

                if let Some(output) = &tool.output {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "output".into(),
                        value: output.clone(),
                    });
                }

                blocks
            }
            Self::Todo(todo) => {
                let summary = if todo.items.is_empty() {
                    "0 items".into()
                } else {
                    format!(
                        "{} items · {} pending · {} in progress · {} done",
                        todo.items.len(),
                        todo.items
                            .iter()
                            .filter(|item| item.status == crate::agent::TodoStatus::Pending)
                            .count(),
                        todo.items
                            .iter()
                            .filter(|item| item.status == crate::agent::TodoStatus::InProgress)
                            .count(),
                        todo.items
                            .iter()
                            .filter(|item| item.status == crate::agent::TodoStatus::Completed)
                            .count(),
                    )
                };
                let mut blocks = vec![DisplayBlock::StatusLine {
                    label: "todo".into(),
                    text: summary,
                }];

                for item in &todo.items {
                    blocks.push(DisplayBlock::KeyValue {
                        label: item.id.clone(),
                        value: format!("{:?} · {}", item.status, item.content),
                    });
                }

                blocks
            }
            Self::Permission(permission) => {
                let mut blocks = vec![DisplayBlock::StatusLine {
                    label: permission.status.label().to_string(),
                    text: format!("{} — {}", permission.tool_name, permission.summary),
                }];

                if let Some(arguments) = &permission.arguments {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "args".into(),
                        value: arguments.clone(),
                    });
                }

                if let Some(rationale) = &permission.rationale {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "why".into(),
                        value: rationale.clone(),
                    });
                }

                if let Some(reason) = &permission.resolution_reason {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "resolution".into(),
                        value: reason.clone(),
                    });
                }

                blocks
            }
            Self::AutoReview(decision) => vec![DisplayBlock::StatusLine {
                label: "auto-review".into(),
                text: format!(
                    "{} · {} · {}",
                    if decision.allowed {
                        "approved"
                    } else {
                        "denied"
                    },
                    decision.tool_name,
                    decision.approval,
                ),
            }],
            Self::Error(error) => {
                let mut blocks = vec![DisplayBlock::StatusLine {
                    label: "error".into(),
                    text: error.message.clone(),
                }];

                if let Some(details) = &error.details {
                    blocks.push(DisplayBlock::KeyValue {
                        label: "details".into(),
                        value: details.clone(),
                    });
                }

                blocks
            }
            Self::Delegation(_)
            | Self::Compaction(_)
            | Self::UserShell(_)
            | Self::TurnSummary(_) => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextOpenDetailView {
    pub title: String,
    pub badges: Vec<String>,
    pub lines: Vec<String>,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayBlock {
    Paragraph {
        role: MessageRole,
        text: String,
        streaming: bool,
    },
    StatusLine {
        label: String,
        text: String,
    },
    KeyValue {
        label: String,
        value: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageView {
    pub id: Option<String>,
    pub submission_id: Option<String>,
    pub role: MessageRole,
    pub text: String,
    pub attachments: Vec<UserAttachment>,
    pub selected_skills: Vec<String>,
    pub streaming: bool,
    pub queued: bool,
    pub(crate) result_text: Option<String>,
    pub(crate) reveal_tail: VecDeque<(Instant, u32)>,
}

impl MessageView {
    pub(crate) fn record_reveal(&mut self, now: Instant, graphemes: u32) {
        if graphemes == 0 {
            return;
        }
        self.reveal_tail.push_back((now, graphemes));
        while let Some((revealed_at, _)) = self.reveal_tail.front() {
            if now.saturating_duration_since(*revealed_at) >= ASSISTANT_FADE_DURATION {
                self.reveal_tail.pop_front();
            } else {
                break;
            }
        }
    }

    pub(crate) fn is_fading(&self, now: Instant) -> bool {
        self.reveal_tail.back().is_some_and(|(revealed_at, _)| {
            now.saturating_duration_since(*revealed_at) < ASSISTANT_FADE_DURATION
        })
    }
}

#[cfg(test)]
impl MessageView {
    pub fn display_text(&self) -> String {
        if self.attachments.is_empty() && self.selected_skills.is_empty() {
            return self.text.clone();
        }

        let mut lines = Vec::new();
        lines.extend(
            self.selected_skills
                .iter()
                .map(|name| format!("[Skill: {name}]")),
        );
        if !self.text.is_empty() {
            lines.push(self.text.clone());
        }
        lines.extend(
            self.attachments
                .iter()
                .map(UserAttachment::placeholder_summary),
        );
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningView {
    pub uid: u64,
    pub item_id: String,
    pub text: String,
    pub streaming: bool,
    pub started_at: Option<std::time::Instant>,
    pub duration_ms: Option<u64>,
    pub transition_from: Option<String>,
    pub transition_started_at: Option<std::time::Instant>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserShellView {
    pub id: String,
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub result: Option<std::result::Result<crate::tool::command::ShellResult, String>>,
}

impl UserShellView {
    pub fn running(&self) -> bool {
        self.result.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolView {
    pub timing: ToolTiming,
    pub call_id: String,
    pub name: String,
    pub summary: String,
    pub arguments: Option<String>,
    pub output: Option<String>,
    pub status: ToolExecutionStatus,
}

impl ToolView {
    pub(super) fn duration_label(&self) -> Option<String> {
        self.timing.label(
            matches!(
                self.status,
                ToolExecutionStatus::Failed | ToolExecutionStatus::Cancelled
            ),
            is_subagent_tool_name(&self.name) || self.name == crate::tool::names::TOOL_AGENT_WAIT,
        )
    }

    pub(super) fn is_file_change(&self) -> bool {
        use crate::tool::names::{TOOL_EDIT_APPLY_PATCH, TOOL_FS_APPEND, TOOL_FS_WRITE};
        matches!(
            self.name.as_str(),
            TOOL_EDIT_APPLY_PATCH | TOOL_FS_WRITE | TOOL_FS_APPEND
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationView {
    pub objective: String,
    pub owned_paths: Vec<String>,
    pub model: Option<String>,
    pub target_child_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SubagentToolBinding {
    started_at_ms: Option<u64>,
    call_id: String,
    run_id: String,
    child_session_id: String,
    agent_name: String,
    task: String,
    title: Option<String>,
    background: bool,
    finished: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSubagent {
    pub started_at_ms: Option<u64>,
    pub agent_name: String,
    pub task: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SettledSubagentWait {
    call_id: String,
    child_session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoView {
    pub items: Vec<TodoItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolExecutionStatus {
    Pending,
    Running,
    Cancelled,
    Succeeded,
    Failed,
}

#[cfg(test)]
impl ToolExecutionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "tool",
            Self::Running => "tool",
            Self::Cancelled => "cancelled",
            Self::Succeeded => "done",
            Self::Failed => "failed",
        }
    }
}

#[cfg(test)]
fn is_runtime_context_section(text: &str) -> bool {
    matches!(
        text.lines().next(),
        Some(
            "[Context: Hard Context]"
                | "[Context: Pinned Context]"
                | "[Context: Index]"
                | "[Context: Open Detail]"
        )
    )
}

pub(crate) const REASONING_TRANSITION_FRAME_MS: u64 = 20;

fn reasoning_transition_source(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.chars().take(512).collect())
        .unwrap_or_default()
}

fn append_streaming_tool_output(
    tool: &mut ToolView,
    stream: crate::tool::ToolOutputStream,
    chunk: &str,
) {
    let mut data = tool
        .output
        .as_deref()
        .and_then(|output| serde_json::from_str::<serde_json::Value>(output).ok())
        .and_then(|value| value.get("data").cloned().or(Some(value)))
        .unwrap_or_else(|| serde_json::json!({}));

    let key = stream.as_str();
    let existing = data
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    data[key] = serde_json::Value::String(format!("{existing}{chunk}"));
    data[stream.truncated_key()] = serde_json::Value::Bool(false);
    data["streaming"] = serde_json::Value::Bool(true);

    tool.output = Some(
        serde_json::json!({
            "ok": true,
            "tool": tool.name,
            "data": data,
        })
        .to_string(),
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoReviewDecisionView {
    pub call_id: String,
    pub tool_name: String,
    pub approval: String,
    pub risk: Option<String>,
    pub rationale: String,
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionView {
    pub call_id: String,
    pub tool_name: String,
    pub summary: String,
    pub arguments: Option<String>,
    pub rationale: Option<String>,
    pub origin_label: Option<String>,
    pub can_allow_always: bool,
    pub grant_summary: Option<String>,
    pub status: PermissionPromptStatus,
    pub resolution_reason: Option<String>,
}

impl PermissionView {
    pub fn from_request(event: PermissionRequestEvent) -> Self {
        Self {
            call_id: event.call_id,
            tool_name: event.tool_name,
            summary: event.summary,
            arguments: event.arguments,
            rationale: event.rationale,
            origin_label: event.origin_label,
            can_allow_always: event.can_allow_always,
            grant_summary: event.grant_summary,
            status: PermissionPromptStatus::Pending,
            resolution_reason: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPromptStatus {
    Pending,
    Approved,
    Denied,
}

#[cfg(test)]
impl PermissionPromptStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "approval",
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorView {
    pub model_failure: Option<crate::model::ModelFailureSummary>,
    pub message: String,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompactionView {
    pub summary: String,
    pub streaming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultPart {
    Visible,
    Process(usize),
    Answer(usize),
}

#[derive(Debug, Clone)]
pub struct Timeline {
    items: Vec<TimelineItem>,
    turn_start: Option<usize>,
    handoff_start: Option<usize>,
    pub(super) turn_timing: Option<TurnTiming>,
    result_parts: Vec<ResultPart>,
    last_message: Option<String>,
    revisions: Vec<u64>,
    next_revision: u64,
    mutation_revision: u64,
    cache_id: u64,
    last_reasoning_tick_second: Option<u64>,
    tool_indices: HashMap<String, usize>,
    permission_indices: HashMap<String, usize>,
    restoring_at_ms: Option<u64>,
    subagent_tools_by_run: HashMap<String, SubagentToolBinding>,
    subagent_run_by_child: HashMap<String, String>,
    foreground_waits: HashMap<String, String>,
    settled_subagent_waits: HashMap<String, SettledSubagentWait>,
    settled_runs: HashSet<String>,
    pending_subagent_starts: Vec<SubagentToolBinding>,
}

impl PartialEq for Timeline {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}

impl Eq for Timeline {}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            turn_start: None,
            handoff_start: None,
            turn_timing: None,
            result_parts: Vec::new(),
            last_message: None,
            revisions: Vec::new(),
            next_revision: 0,
            mutation_revision: 0,
            cache_id: next_timeline_cache_id(),
            last_reasoning_tick_second: None,
            tool_indices: HashMap::new(),
            permission_indices: HashMap::new(),
            restoring_at_ms: None,
            subagent_tools_by_run: HashMap::new(),
            subagent_run_by_child: HashMap::new(),
            foreground_waits: HashMap::new(),
            settled_subagent_waits: HashMap::new(),
            settled_runs: HashSet::new(),
            pending_subagent_starts: Vec::new(),
        }
    }
}

impl Timeline {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn from_conversation(messages: Vec<ConversationMessage>) -> Self {
        let mut timeline = Self::new();
        for message in messages {
            match message.role {
                ConversationRole::User => timeline.push_item(TimelineItem::User(MessageView {
                    id: None,
                    submission_id: None,
                    role: MessageRole::User,
                    text: message.content,
                    attachments: Vec::new(),
                    selected_skills: Vec::new(),
                    streaming: false,
                    queued: false,
                    result_text: None,
                    reveal_tail: VecDeque::new(),
                })),
                ConversationRole::Summary if is_runtime_context_section(&message.content) => {}
                ConversationRole::Summary => timeline.push_restored_compaction(message.content),
                ConversationRole::Assistant => {
                    timeline.push_item(TimelineItem::Assistant(MessageView {
                        id: None,
                        submission_id: None,
                        role: MessageRole::Assistant,
                        text: message.content,
                        attachments: Vec::new(),
                        selected_skills: Vec::new(),
                        streaming: false,
                        queued: false,
                        result_text: None,
                        reveal_tail: VecDeque::new(),
                    }))
                }
            }
        }
        timeline
    }

    pub fn from_transcript_records(records: &[TranscriptRecord]) -> Self {
        super::transcript_read_model::timeline_from_transcript_records(records)
    }

    pub(crate) fn inherit_live_tasks(&mut self, previous: Self, active_shells: &[String]) {
        self.turn_timing = previous.turn_timing;
        for id in active_shells {
            if let Some(index) = self.user_shell_index(id)
                && let TimelineItem::UserShell(shell) = &mut self.items[index]
            {
                shell.result = None;
                if let Some(old) = previous.user_shell_index(id)
                    && let TimelineItem::UserShell(live) = &previous.items[old]
                {
                    shell.stdout.clone_from(&live.stdout);
                    shell.stderr.clone_from(&live.stderr);
                }
            }
        }
        for run in previous.settled_runs {
            self.settle_subagent_run(&run);
        }
        for (run, binding) in previous.subagent_tools_by_run {
            if !binding.background {
                continue;
            }
            let cancelled = previous.tool_indices.get(&binding.call_id).is_some_and(|&index| {
                matches!(&previous.items[index], TimelineItem::Tool(tool) if tool.status == ToolExecutionStatus::Cancelled)
            });
            if binding.finished || cancelled {
                self.settle_subagent_run(&run);
            } else if let Some(current) = self.subagent_tools_by_run.get(&run) {
                if !current.finished
                    && let Some(index) = self.find_tool_index(&current.call_id)
                    && let TimelineItem::Tool(tool) = &mut self.items[index]
                {
                    tool.timing = ToolTiming {
                        started_at_ms: binding.started_at_ms,
                        live: binding.started_at_ms.is_some(),
                        ..ToolTiming::default()
                    };
                }
            } else {
                self.bind_subagent(binding);
            }
        }
    }

    fn committed_len(&self) -> usize {
        self.items.len()
            - self
                .items
                .iter()
                .rev()
                .take_while(|item| is_queued_user_item(item))
                .count()
    }

    pub(super) fn begin_turn(&mut self) {
        self.turn_start = Some(self.committed_len());
        self.last_message = None;
    }

    pub(super) fn start_or_resume_turn(&mut self) {
        if self.turn_start.is_none() {
            self.begin_turn();
        }
    }

    pub(super) fn assistant_persisted(&mut self, last_message: Option<String>) {
        // Tool-only batches also emit AssistantPersisted, without a new reply.
        if last_message.is_some() {
            self.last_message = last_message;
        }
    }

    pub(super) fn restore_live_timing(
        &mut self,
        turn: Option<TurnTiming>,
        tools: &std::collections::BTreeMap<String, u64>,
    ) {
        self.turn_timing = turn;
        for (id, &start) in tools {
            if let Some(index) = self.find_tool_index(id)
                && let TimelineItem::Tool(tool) = &mut self.items[index]
            {
                tool.timing.started_at_ms = Some(start);
                tool.timing.live = true;
                self.bump_revision(index);
            }
        }
    }

    pub(super) fn set_turn_waiting(&mut self, waiting: bool) {
        if let Some(timing) = self.turn_timing.as_mut() {
            timing.set_waiting(waiting, now_ms());
        }
    }

    pub(super) fn finish_turn(&mut self, outcome: TurnOutcome, timing: Option<TurnTiming>) {
        self.settle_turn(
            TurnEnd {
                outcome,
                recovered: false,
            },
            timing,
        );
    }

    pub(super) fn settle_turn(&mut self, end: TurnEnd, timing: Option<TurnTiming>) {
        let TurnEnd { outcome, recovered } = end;
        if self.turn_start.is_none() && timing.is_none() {
            return;
        }
        if outcome != TurnOutcome::Completed
            && timing.is_none()
            && self.restoring_at_ms.is_some()
            && let Some(start) = self.turn_start
        {
            // A recovery cancellation is recorded on reopen, not when the tool stopped.
            for item in &mut self.items[start..] {
                if let TimelineItem::Tool(tool) = item
                    && tool.status == ToolExecutionStatus::Cancelled
                {
                    tool.timing = ToolTiming::default();
                }
            }
        }
        let mut summary = TurnSummary {
            outcome,
            timing,
            has_process: false,
            expanded: recovered || matches!(outcome, TurnOutcome::Failed | TurnOutcome::Aborted),
        };
        let answer = self.fold_result(&mut summary);
        if !summary.visible(true) {
            return;
        }
        let Some(answer) = answer else {
            self.push_item(TimelineItem::TurnSummary(summary));
            return;
        };
        let revision = self.next_item_revision();
        self.items
            .insert(answer, TimelineItem::TurnSummary(summary));
        self.revisions.insert(answer, revision);
        self.result_parts.insert(answer, ResultPart::Visible);
        // Peer calls may follow the answer. Avoid reindexing the entire history on each turn.
        for index in answer + 2..self.committed_len() {
            let slot = match &self.items[index] {
                TimelineItem::Tool(tool) => self.tool_indices.get_mut(&tool.call_id),
                TimelineItem::Permission(prompt) => {
                    self.permission_indices.get_mut(&prompt.call_id)
                }
                _ => None,
            };
            if let Some(slot) = slot
                && *slot == index - 1
            {
                *slot = index;
            }
        }
    }

    fn fold_result(&mut self, summary: &mut TurnSummary) -> Option<usize> {
        let start = self.turn_start.take()?;
        let last_message = self.last_message.take();
        // 交接会结束模型回合，但下一条通信仍可能接续尚未答复的工作。
        self.handoff_start = (summary.outcome == TurnOutcome::Completed).then_some(start);
        let end = self.committed_len();
        let last = (start..end).rev().find(|&index| match &self.items[index] {
            TimelineItem::Assistant(message) => !message.text.trim().is_empty(),
            TimelineItem::Tool(tool) => !matches!(
                tool.name.as_str(),
                crate::tool::names::TOOL_PEER_SEND | crate::tool::names::TOOL_PEER_DISCOVER
            ),
            _ => false,
        });
        let answer = if let Some(index) = last
            && let TimelineItem::Assistant(message) = &mut self.items[index]
            && last_message
                .as_deref()
                .is_none_or(|text| !text.trim().is_empty())
        {
            self.handoff_start = None;
            summary.has_process = last_message
                .as_ref()
                .is_some_and(|text| text != &message.text);
            message.result_text = last_message;
            Some(index)
        } else if summary.outcome == TurnOutcome::Completed {
            return None;
        } else {
            None
        };
        let summary_index = answer.unwrap_or(end);
        self.result_parts.resize(end, ResultPart::Visible);
        for index in start..end {
            if index == summary_index {
                continue;
            }
            match &self.items[index] {
                TimelineItem::UserShell(_)
                | TimelineItem::Error(_)
                | TimelineItem::Delegation(_)
                | TimelineItem::TurnSummary(_) => continue,
                TimelineItem::Assistant(message) if message.text.trim().is_empty() => continue,
                _ => {}
            }
            self.result_parts[index] = ResultPart::Process(summary_index);
            summary.has_process = true;
        }
        if let Some(index) = answer {
            if summary.has_process {
                self.result_parts[index] = ResultPart::Answer(index);
            }
            self.bump_revision(index);
        }
        answer
    }

    pub(super) fn process_summary(&self, index: usize) -> Option<usize> {
        match self.result_parts.get(index) {
            Some(ResultPart::Process(summary)) => Some(*summary),
            _ => None,
        }
    }

    pub(super) fn hidden_in_result(&self, index: usize) -> bool {
        self.process_summary(index)
            .is_some_and(|summary| !self.process_expanded(summary))
    }

    pub(super) fn expanded_answer(&self, index: usize) -> bool {
        matches!(self.result_parts.get(index), Some(ResultPart::Answer(summary)) if self.process_expanded(*summary))
    }

    fn process_expanded(&self, index: usize) -> bool {
        matches!(&self.items[index], TimelineItem::TurnSummary(summary) if summary.expanded)
    }

    pub(super) fn toggle_turn_process(&mut self, index: usize) -> Option<bool> {
        let TimelineItem::TurnSummary(summary) = self.items.get_mut(index)? else {
            return None;
        };
        summary.expanded = !summary.expanded;
        let expanded = summary.expanded;
        self.bump_revision(index);
        if matches!(
            self.result_parts.get(index + 1),
            Some(ResultPart::Answer(_))
        ) {
            self.bump_revision(index + 1);
        }
        Some(expanded)
    }

    pub fn items(&self) -> &[TimelineItem] {
        &self.items
    }

    pub fn item_revisions(&self) -> &[u64] {
        &self.revisions
    }

    pub fn cache_id(&self) -> u64 {
        self.cache_id
    }

    /// Changes whenever timeline contents or item ordering changes.
    pub fn mutation_revision(&self) -> u64 {
        self.mutation_revision
    }

    fn push_item(&mut self, item: TimelineItem) {
        let revision = self.next_item_revision();
        let inserted_tool = matches!(&item, TimelineItem::Tool(_));
        self.mark_mutated();

        // Looking for a queued preview on each append would make bulk restore quadratic.
        let queued_index = if self.restoring_at_ms.is_some() {
            None
        } else {
            self.items.iter().position(is_queued_user_item)
        };
        let mut shifted = false;
        let index = if is_queued_user_item(&item) {
            let index = self.items.len();
            self.items.push(item);
            self.revisions.push(revision);
            index
        } else if let Some(index) = queued_index {
            self.items.insert(index, item);
            self.revisions.insert(index, revision);
            shifted = true;
            index
        } else {
            let index = self.items.len();
            self.items.push(item);
            self.revisions.push(revision);
            index
        };
        if inserted_tool && index > 0 && matches!(self.items[index - 1], TimelineItem::Tool(_)) {
            self.bump_revision(index - 1);
        }
        if shifted {
            self.rebuild_lookup_indices();
        } else {
            self.index_item(index);
        }
    }

    pub(super) fn restore_record_at(&mut self, timestamp_ms: u128) {
        self.restoring_at_ms = Some(u64::try_from(timestamp_ms).unwrap_or_default());
    }

    pub(super) fn restore_tool_duration(&mut self, call_id: &str, duration_ms: u64) {
        if let Some(index) = self.find_tool_index(call_id)
            && let TimelineItem::Tool(tool) = &mut self.items[index]
        {
            tool.timing.duration_ms = Some(duration_ms);
        }
    }

    pub(crate) fn finish_bulk_restore(&mut self) {
        self.restoring_at_ms = None;
        for item in &mut self.items {
            let TimelineItem::UserShell(shell) = item else {
                continue;
            };
            if shell.result.is_none() {
                shell.result = Some(Err("shell completion was not recorded".into()));
            }
        }
        self.rebuild_lookup_indices();
    }

    fn index_item(&mut self, index: usize) {
        match &self.items[index] {
            TimelineItem::Tool(tool) => {
                self.tool_indices
                    .entry(tool.call_id.clone())
                    .or_insert(index);
            }
            TimelineItem::Permission(permission) => {
                self.permission_indices
                    .entry(permission.call_id.clone())
                    .or_insert(index);
            }
            _ => {}
        }
    }

    fn rebuild_lookup_indices(&mut self) {
        self.tool_indices.clear();
        self.permission_indices.clear();
        for (index, item) in self.items.iter().enumerate() {
            match item {
                TimelineItem::Tool(tool) => {
                    self.tool_indices
                        .entry(tool.call_id.clone())
                        .or_insert(index);
                }
                TimelineItem::Permission(permission) => {
                    self.permission_indices
                        .entry(permission.call_id.clone())
                        .or_insert(index);
                }
                _ => {}
            }
        }
    }

    fn bump_revision(&mut self, index: usize) {
        if index < self.revisions.len() {
            let revision = self.next_item_revision();
            self.revisions[index] = revision;
            self.mark_mutated();
        }
    }

    fn next_item_revision(&mut self) -> u64 {
        let revision = self.next_revision;
        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        revision
    }

    fn mark_mutated(&mut self) {
        self.mutation_revision = self.mutation_revision.wrapping_add(1).max(1);
    }

    fn remove_item(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
            for start in [&mut self.turn_start, &mut self.handoff_start]
                .into_iter()
                .flatten()
            {
                if index < *start {
                    *start -= 1;
                }
            }
            if index < self.result_parts.len() {
                self.result_parts.remove(index);
                for part in &mut self.result_parts {
                    if let ResultPart::Process(summary) | ResultPart::Answer(summary) = part
                        && *summary > index
                    {
                        *summary -= 1;
                    }
                }
            }
            if index < self.revisions.len() {
                self.revisions.remove(index);
            }
            self.rebuild_lookup_indices();
            self.mark_mutated();
        }
    }

    pub(crate) fn push_restored_delegation(&mut self, view: DelegationView) {
        self.push_item(TimelineItem::Delegation(view));
    }

    pub fn push_user_shell_started(&mut self, id: String, command: String) {
        self.push_item(TimelineItem::UserShell(UserShellView {
            id,
            command,
            stdout: String::new(),
            stderr: String::new(),
            result: None,
        }));
    }

    fn user_shell_index(&self, id: &str) -> Option<usize> {
        self.items
            .iter()
            .rposition(|item| matches!(item, TimelineItem::UserShell(shell) if shell.id == id))
    }

    pub(crate) fn append_user_shell_output(
        &mut self,
        id: &str,
        stream: crate::tool::ToolOutputStream,
        chunk: &str,
    ) -> bool {
        let Some(index) = self.user_shell_index(id) else {
            return false;
        };
        let TimelineItem::UserShell(shell) = &mut self.items[index] else {
            return false;
        };
        if !shell.running() {
            return false;
        }
        let target = match stream {
            crate::tool::ToolOutputStream::Stdout => &mut shell.stdout,
            crate::tool::ToolOutputStream::Stderr => &mut shell.stderr,
        };
        target.push_str(chunk);
        if target.len() > MAX_USER_SHELL_STREAM_BYTES {
            let mut end = MAX_USER_SHELL_STREAM_BYTES;
            while !target.is_char_boundary(end) {
                end -= 1;
            }
            target.truncate(end);
        }
        self.bump_revision(index);
        true
    }

    pub fn finish_user_shell(
        &mut self,
        id: &str,
        result: std::result::Result<crate::tool::command::ShellResult, String>,
    ) -> bool {
        let Some(index) = self.user_shell_index(id) else {
            return false;
        };
        let TimelineItem::UserShell(shell) = &mut self.items[index] else {
            return false;
        };
        if let Ok(result) = &result {
            shell.stdout = result.stdout.text.clone();
            shell.stderr = result.stderr.text.clone();
        }
        shell.result = Some(result);
        self.bump_revision(index);
        true
    }

    pub fn push_user_message(&mut self, event: UserMessageEvent) {
        let prompt = !event.queued && !event.content.agent_message;
        if event.content.agent_message && !event.queued {
            self.turn_start = self.handoff_start.take().or(self.turn_start);
            self.start_or_resume_turn();
            self.last_message = None;
        }
        self.push_item(TimelineItem::User(MessageView {
            id: event.message_id,
            submission_id: Some(event.submission_id),
            role: MessageRole::User,
            text: event.content.text,
            attachments: event.content.attachments,
            selected_skills: event.content.selected_skills,
            streaming: false,
            queued: event.queued,
            result_text: None,
            reveal_tail: VecDeque::new(),
        }));
        if prompt {
            self.handoff_start = None;
            self.begin_turn();
        }
    }

    pub(crate) fn push_restored_message(&mut self, role: MessageRole, text: String) {
        if matches!(role, MessageRole::Assistant) && !text.trim().is_empty() {
            self.last_message = None;
        }
        self.push_item(match role {
            MessageRole::User => TimelineItem::User(MessageView {
                id: None,
                submission_id: None,
                role,
                text,
                attachments: Vec::new(),
                selected_skills: Vec::new(),
                streaming: false,
                queued: false,
                result_text: None,
                reveal_tail: VecDeque::new(),
            }),
            MessageRole::Assistant => TimelineItem::Assistant(MessageView {
                id: None,
                submission_id: None,
                role,
                text,
                attachments: Vec::new(),
                selected_skills: Vec::new(),
                streaming: false,
                queued: false,
                result_text: None,
                reveal_tail: VecDeque::new(),
            }),
        });
    }

    pub(crate) fn push_restored_reasoning(
        &mut self,
        item_id: String,
        text: String,
        duration_ms: Option<u64>,
    ) {
        self.push_item(TimelineItem::Reasoning(ReasoningView {
            uid: next_reasoning_uid(),
            item_id,
            text,
            streaming: false,
            started_at: None,
            duration_ms,
            transition_from: None,
            transition_started_at: None,
        }));
    }

    pub fn push_assistant_delta(&mut self, event: AssistantDeltaEvent) {
        self.push_assistant_text(event, Some(Instant::now()));
    }

    pub(crate) fn push_restored_assistant_text(&mut self, event: AssistantDeltaEvent) {
        self.push_assistant_text(event, None);
    }

    fn push_assistant_text(&mut self, event: AssistantDeltaEvent, revealed_at: Option<Instant>) {
        if !event.delta.trim().is_empty() {
            self.last_message = None;
        }
        let graphemes = UnicodeSegmentation::graphemes(event.delta.as_str(), true).count() as u32;
        if let Some(index) = self.active_assistant_message_index(event.message_id.as_deref()) {
            if let TimelineItem::Assistant(message) = &mut self.items[index] {
                message.text.push_str(&event.delta);
                message.streaming = true;
                if let Some(now) = revealed_at {
                    message.record_reveal(now, graphemes);
                }
            }
            self.bump_revision(index);
            return;
        }

        let mut message = MessageView {
            id: event.message_id,
            submission_id: None,
            role: MessageRole::Assistant,
            text: event.delta,
            attachments: Vec::new(),
            selected_skills: Vec::new(),
            streaming: true,
            queued: false,
            result_text: None,
            reveal_tail: VecDeque::new(),
        };
        if let Some(now) = revealed_at {
            message.record_reveal(now, graphemes);
        }
        self.push_item(TimelineItem::Assistant(message));
    }

    /// Close every in-flight assistant stream bubble.
    ///
    /// Multi-iteration agent loops (common with chat-completions models such as
    /// Grok) stream assistant text, then tools, then more assistant text.
    /// The session transport only emits `AssistantDone` at turn end, so without closing the
    /// pre-tool bubble, later deltas append into it and the final summary shows
    /// under the user message ahead of tool cards.
    pub fn finalize_all_assistant_messages(&mut self) {
        let indexes = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                TimelineItem::Assistant(message) if message.streaming => Some(index),
                _ => None,
            })
            .collect::<Vec<_>>();
        for index in indexes {
            if let TimelineItem::Assistant(message) = &mut self.items[index] {
                message.streaming = false;
            }
            self.bump_revision(index);
        }
    }

    pub fn activate_queued_user_message(&mut self, submission_id: &str) -> bool {
        let Some(index) = self.items.iter().position(|item| {
            matches!(
                item,
                TimelineItem::User(MessageView {
                    submission_id: Some(id),
                    queued: true,
                    ..
                }) if id == submission_id
            )
        }) else {
            return false;
        };

        if let TimelineItem::User(message) = &mut self.items[index] {
            message.queued = false;
            self.handoff_start = None;
            self.turn_start = Some(index + 1);
            self.last_message = None;
        }
        self.bump_revision(index);
        true
    }

    pub fn remove_queued_user_message_previews(&mut self) {
        let original_len = self.items.len();
        let mut retained_items = Vec::with_capacity(original_len);
        let mut retained_revisions = Vec::with_capacity(self.revisions.len());

        for (item, revision) in self.items.drain(..).zip(self.revisions.drain(..)) {
            let remove = matches!(&item, TimelineItem::User(MessageView { queued: true, .. }));
            if !remove {
                retained_items.push(item);
                retained_revisions.push(revision);
            }
        }

        self.items = retained_items;
        self.revisions = retained_revisions;
        self.rebuild_lookup_indices();
        if self.items.len() != original_len {
            self.mark_mutated();
        }
    }

    pub fn remove_first_queued_user_message_preview(&mut self, submission_id: &str) -> bool {
        let Some(index) = self.items.iter().position(|item| {
            matches!(
                item,
                TimelineItem::User(MessageView {
                    submission_id: Some(id),
                    queued: true,
                    ..
                }) if id == submission_id
            )
        }) else {
            return false;
        };

        self.items.remove(index);
        self.revisions.remove(index);
        self.rebuild_lookup_indices();
        self.mark_mutated();
        true
    }

    pub fn push_reasoning_delta(&mut self, event: ReasoningDeltaEvent) {
        if let Some(index) = self.active_reasoning_index(&event.item_id) {
            if let TimelineItem::Reasoning(reasoning) = &mut self.items[index] {
                reasoning.text.push_str(&event.delta);
            }
            self.bump_revision(index);
            return;
        }

        let previous_reasoning_index = self
            .items
            .iter()
            .position(is_queued_user_item)
            .unwrap_or(self.items.len())
            .checked_sub(1)
            .filter(|index| matches!(self.items[*index], TimelineItem::Reasoning(_)));
        let transition_from = previous_reasoning_index.and_then(|index| match &self.items[index] {
            TimelineItem::Reasoning(reasoning) => {
                let title = reasoning_transition_source(&reasoning.text);
                (!title.is_empty()).then_some(title)
            }
            _ => None,
        });
        self.push_item(TimelineItem::Reasoning(ReasoningView {
            uid: next_reasoning_uid(),
            item_id: event.item_id,
            text: event.delta,
            streaming: true,
            started_at: Some(event.observed_at),
            duration_ms: None,
            transition_started_at: None,
            transition_from,
        }));
        if let Some(index) = previous_reasoning_index {
            self.bump_revision(index);
        }
        self.last_reasoning_tick_second = Some(0);
    }

    pub fn tick_reasoning_elapsed(&mut self, now: std::time::Instant) {
        const TICK_MS: u128 = 100;
        let current_tick = self
            .items
            .iter()
            .filter_map(|item| match item {
                TimelineItem::Reasoning(reasoning) if reasoning.streaming => {
                    reasoning.started_at.map(|started_at| {
                        let elapsed_ms = now.saturating_duration_since(started_at).as_millis();
                        if elapsed_ms < 1_000 {
                            elapsed_ms / TICK_MS
                        } else {
                            10 + elapsed_ms / 1_000
                        }
                    })
                }
                _ => None,
            })
            .max()
            .map(|tick| u64::try_from(tick).unwrap_or(u64::MAX));
        if current_tick.is_none() {
            self.last_reasoning_tick_second = None;
            return;
        }
        if current_tick == self.last_reasoning_tick_second {
            return;
        }
        self.last_reasoning_tick_second = current_tick;
        let indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                matches!(item, TimelineItem::Reasoning(reasoning) if reasoning.streaming)
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        for index in indices {
            self.bump_revision(index);
        }
    }

    pub fn begin_reasoning_transitions(&mut self, now: std::time::Instant) {
        let indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                TimelineItem::Reasoning(reasoning)
                    if reasoning.transition_from.is_some()
                        && reasoning.transition_started_at.is_none() =>
                {
                    Some(index)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for index in indices {
            if let TimelineItem::Reasoning(reasoning) = &mut self.items[index] {
                reasoning.transition_started_at = Some(now);
            }
            self.bump_revision(index);
        }
    }

    pub fn finish_reasoning_transitions(&mut self, now: std::time::Instant) {
        let indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match item {
                TimelineItem::Reasoning(reasoning) => {
                    let started_at = reasoning.transition_started_at?;
                    let previous = reasoning.transition_from.as_deref()?;
                    let target = reasoning_transition_source(&reasoning.text);
                    let frame_count = previous
                        .graphemes(true)
                        .count()
                        .max(target.graphemes(true).count());
                    let duration = std::time::Duration::from_millis(
                        REASONING_TRANSITION_FRAME_MS
                            .saturating_mul(u64::try_from(frame_count).unwrap_or(u64::MAX)),
                    );
                    (now.saturating_duration_since(started_at) >= duration).then_some(index)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for index in indices {
            if let TimelineItem::Reasoning(reasoning) = &mut self.items[index] {
                reasoning.transition_from = None;
                reasoning.transition_started_at = None;
            }
            self.bump_revision(index);
        }
    }

    pub fn finalize_reasoning(&mut self, event: crate::session::ReasoningDoneEvent) {
        if let Some(index) = self.active_reasoning_index(&event.item_id) {
            if let TimelineItem::Reasoning(reasoning) = &mut self.items[index] {
                reasoning.text = event.text.clone();
                reasoning.streaming = false;
                reasoning.duration_ms = reasoning.started_at.map(|started_at| {
                    u64::try_from(
                        event
                            .observed_at
                            .saturating_duration_since(started_at)
                            .as_millis(),
                    )
                    .unwrap_or(u64::MAX)
                });
                reasoning.started_at = None;
            }
            self.bump_revision(index);
            if !self.has_streaming_reasoning() {
                self.last_reasoning_tick_second = None;
            }
            return;
        }

        let previous_reasoning_index = self
            .items
            .iter()
            .position(is_queued_user_item)
            .unwrap_or(self.items.len())
            .checked_sub(1)
            .filter(|index| matches!(self.items[*index], TimelineItem::Reasoning(_)));
        self.push_item(TimelineItem::Reasoning(ReasoningView {
            uid: next_reasoning_uid(),
            item_id: event.item_id,
            text: event.text,
            streaming: false,
            started_at: None,
            duration_ms: None,
            transition_from: None,
            transition_started_at: None,
        }));
        if let Some(index) = previous_reasoning_index {
            self.bump_revision(index);
        }
        if !self.has_streaming_reasoning() {
            self.last_reasoning_tick_second = None;
        }
    }

    pub fn seal_active_reasoning(&mut self, observed_at: std::time::Instant) {
        let indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                matches!(item, TimelineItem::Reasoning(reasoning) if reasoning.streaming)
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        for index in indices {
            if let TimelineItem::Reasoning(reasoning) = &mut self.items[index] {
                reasoning.duration_ms = reasoning.started_at.map(|started_at| {
                    u64::try_from(
                        observed_at
                            .saturating_duration_since(started_at)
                            .as_millis(),
                    )
                    .unwrap_or(u64::MAX)
                });
                reasoning.started_at = None;
                reasoning.streaming = false;
            }
            self.bump_revision(index);
        }
        self.last_reasoning_tick_second = None;
    }

    pub fn finalize_assistant_message(&mut self, message_id: Option<&str>) {
        if let Some(index) = self.active_assistant_message_index(message_id) {
            if let TimelineItem::Assistant(message) = &mut self.items[index] {
                message.streaming = false;
            }
            self.bump_revision(index);
        }
    }

    pub fn push_tool_started(&mut self, event: ToolStartedEvent) -> bool {
        let timing = ToolTiming::start(self.restoring_at_ms);
        if is_subagent_tool_name(&event.name) {
            let agent_name = agent_name_for_subagent_tool(&event.name)
                .unwrap_or(event.name.as_str())
                .to_string();
            let arguments = event
                .arguments
                .as_deref()
                .and_then(|arguments| serde_json::from_str::<serde_json::Value>(arguments).ok());
            let task = arguments
                .as_ref()
                .and_then(|args| args.get("task"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| event.summary.clone());
            let title = arguments.as_ref().and_then(title_from_arguments);
            let background = arguments
                .as_ref()
                .and_then(|args| args.get("background"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            self.pending_subagent_starts
                .retain(|binding| binding.call_id != event.call_id);
            self.pending_subagent_starts.push(SubagentToolBinding {
                started_at_ms: timing.started_at_ms,
                call_id: event.call_id.clone(),
                run_id: String::new(),
                child_session_id: String::new(),
                agent_name,
                task,
                title,
                background,
                finished: false,
            });
        }
        if let Some(index) = self.find_tool_index(&event.call_id) {
            if let TimelineItem::Tool(tool) = &mut self.items[index] {
                if tool.status == ToolExecutionStatus::Cancelled {
                    return false;
                }
                tool.timing = timing;
                tool.name = event.name;
                tool.summary = event.summary;
                tool.arguments = event.arguments;
                tool.output = None;
                tool.status = ToolExecutionStatus::Running;
            }
            self.bump_revision(index);
            return true;
        }

        self.push_item(TimelineItem::Tool(ToolView {
            timing,
            call_id: event.call_id,
            name: event.name,
            summary: event.summary,
            arguments: event.arguments,
            output: None,
            status: ToolExecutionStatus::Running,
        }));
        true
    }

    pub fn push_tool_pending(&mut self, event: ToolPendingEvent) -> bool {
        if let Some(index) = self.find_tool_index(&event.call_id) {
            if let TimelineItem::Tool(tool) = &mut self.items[index] {
                if tool.status == ToolExecutionStatus::Cancelled {
                    return false;
                }
                if tool.status == ToolExecutionStatus::Pending {
                    tool.name = event.name;
                } else {
                    return false;
                }
            }
            self.bump_revision(index);
            return true;
        }

        self.push_item(TimelineItem::Tool(ToolView {
            timing: ToolTiming::default(),
            call_id: event.call_id,
            name: event.name,
            summary: "preparing input".into(),
            arguments: None,
            output: None,
            status: ToolExecutionStatus::Pending,
        }));
        true
    }

    pub fn push_tool_finished(&mut self, event: ToolFinishedEvent) -> bool {
        if event.name == crate::tool::names::TOOL_AGENT_WAIT {
            return self.push_subagent_wait_finished(event);
        }

        let finished_subagent_call_id =
            is_subagent_tool_name(&event.name).then(|| event.call_id.clone());
        let terminal_subagent_result = if is_subagent_tool_name(&event.name) {
            event
                .output
                .as_deref()
                .and_then(|output| serde_json::from_str::<serde_json::Value>(output).ok())
                .and_then(|value| value.get("data").cloned().or(Some(value)))
                .and_then(|data| subagent_summary_from_wait_data(&data))
        } else {
            None
        };
        if let Some(call_id) = finished_subagent_call_id.as_deref() {
            self.pending_subagent_starts
                .retain(|binding| binding.call_id != call_id);
        }
        if let Some(result) = terminal_subagent_result {
            if !self.subagent_tools_by_run.contains_key(&result.run_id) {
                let task = self
                    .find_tool_index(&event.call_id)
                    .and_then(|index| self.items.get(index))
                    .and_then(|item| match item {
                        TimelineItem::Tool(tool) => tool
                            .arguments
                            .as_deref()
                            .and_then(|arguments| {
                                serde_json::from_str::<serde_json::Value>(arguments).ok()
                            })
                            .and_then(|args| {
                                args.get("task")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_string)
                            }),
                        _ => None,
                    })
                    .unwrap_or_else(|| event.summary.clone());
                let title = self
                    .find_tool_index(&event.call_id)
                    .and_then(|index| self.items.get(index))
                    .and_then(|item| match item {
                        TimelineItem::Tool(tool) => argument_title(tool.arguments.as_deref()),
                        _ => None,
                    });
                self.subagent_run_by_child
                    .insert(result.child_session_id.clone(), result.run_id.clone());
                self.bind_subagent(SubagentToolBinding {
                    started_at_ms: self.tool_started_at(&event.call_id),
                    call_id: event.call_id.clone(),
                    run_id: result.run_id.clone(),
                    child_session_id: result.child_session_id.clone(),
                    agent_name: result.agent_name.clone(),
                    task,
                    title,
                    background: false,
                    finished: false,
                });
            }
            return self.finish_subagent_tool(&result, false);
        }

        let subagent_binding = if is_subagent_tool_name(&event.name) {
            event
                .output
                .as_deref()
                .and_then(|output| serde_json::from_str::<serde_json::Value>(output).ok())
                .and_then(|value| value.get("data").cloned().or(Some(value)))
                .and_then(|data| {
                    let run_id = data.get("run_id")?.as_str()?.to_string();
                    let child_session_id = data.get("child_session_id")?.as_str()?.to_string();
                    let agent_name = data
                        .get("agent_name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            agent_name_for_subagent_tool(&event.name).map(str::to_string)
                        })?;
                    let background = data
                        .get("background")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    (data.get("active").and_then(serde_json::Value::as_bool) == Some(true))
                        .then_some((run_id, child_session_id, agent_name, background))
                })
        } else {
            None
        };

        let call_id = event.call_id.clone();
        if !self.push_ordinary_tool_finished(event, subagent_binding.is_some()) {
            return false;
        }

        if let Some((run_id, child_session_id, agent_name, background)) = subagent_binding {
            let task = self
                .find_tool_index(&call_id)
                .and_then(|index| self.items.get(index))
                .and_then(|item| match item {
                    TimelineItem::Tool(tool) => tool
                        .arguments
                        .as_deref()
                        .and_then(|arguments| {
                            serde_json::from_str::<serde_json::Value>(arguments).ok()
                        })
                        .and_then(|args| {
                            args.get("task")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                        }),
                    _ => None,
                })
                .unwrap_or_else(|| "subagent running".into());
            let title = self
                .find_tool_index(&call_id)
                .and_then(|index| self.items.get(index))
                .and_then(|item| match item {
                    TimelineItem::Tool(tool) => argument_title(tool.arguments.as_deref()),
                    _ => None,
                });
            self.subagent_run_by_child
                .insert(child_session_id.clone(), run_id.clone());
            self.bind_subagent(SubagentToolBinding {
                started_at_ms: self.tool_started_at(&call_id),
                call_id: call_id.clone(),
                run_id,
                child_session_id,
                agent_name,
                task,
                title,
                background,
                finished: false,
            });
        }

        true
    }

    fn push_subagent_wait_finished(&mut self, event: ToolFinishedEvent) -> bool {
        let result = event
            .output
            .as_deref()
            .and_then(|output| serde_json::from_str::<serde_json::Value>(output).ok())
            .and_then(|value| value.get("data").cloned().or(Some(value)))
            .and_then(|data| subagent_summary_from_wait_data(&data));
        let handled = result
            .as_ref()
            .is_some_and(|result| self.finish_subagent_wait(&event.call_id, result));
        if handled {
            return true;
        }
        let foreground_run_id = self
            .foreground_waits
            .iter()
            .find_map(|(run_id, call_id)| (call_id == &event.call_id).then(|| run_id.clone()));
        if self.find_tool_index(&event.call_id).is_some() {
            let finished = self.push_ordinary_tool_finished(event, false);
            if let Some(run_id) = foreground_run_id {
                self.foreground_waits.remove(&run_id);
            }
            return finished;
        }
        self.remove_tool(&event.call_id);
        if let Some(run_id) = foreground_run_id {
            self.foreground_waits.remove(&run_id);
        }
        false
    }

    fn push_ordinary_tool_finished(
        &mut self,
        event: ToolFinishedEvent,
        still_running: bool,
    ) -> bool {
        if let Some(index) = self.find_tool_index(&event.call_id) {
            if let TimelineItem::Tool(tool) = &mut self.items[index] {
                if tool.status == ToolExecutionStatus::Cancelled {
                    return false;
                }
                if !still_running {
                    tool.timing.finish(self.restoring_at_ms);
                    tool.timing.duration_ms = event.duration_ms;
                }
                tool.name = event.name;
                tool.summary = event.summary;
                tool.output = event.output;
                tool.status = match event.outcome {
                    ToolOutcome::Success => ToolExecutionStatus::Succeeded,
                    ToolOutcome::Failure => ToolExecutionStatus::Failed,
                };
            }
            self.bump_revision(index);
        } else {
            self.push_item(TimelineItem::Tool(ToolView {
                timing: ToolTiming {
                    duration_ms: event.duration_ms,
                    ..ToolTiming::default()
                },
                call_id: event.call_id,
                name: event.name,
                summary: event.summary,
                arguments: None,
                output: event.output,
                status: match event.outcome {
                    ToolOutcome::Success => ToolExecutionStatus::Succeeded,
                    ToolOutcome::Failure => ToolExecutionStatus::Failed,
                },
            }));
        }
        true
    }

    pub fn remove_tool(&mut self, call_id: &str) -> bool {
        let Some(index) = self.find_tool_index(call_id) else {
            return false;
        };
        self.remove_item(index);
        true
    }

    pub fn cancel_foreground_subagent_wait(&mut self, wait_call_id: &str) -> bool {
        let Some(run_id) = self
            .foreground_waits
            .iter()
            .find_map(|(run_id, call_id)| (call_id == wait_call_id).then(|| run_id.clone()))
        else {
            return false;
        };
        self.foreground_waits.remove(&run_id);
        let Some(binding) = self.subagent_tools_by_run.get(&run_id) else {
            return false;
        };
        let Some(index) = self.find_tool_index(wait_call_id) else {
            return false;
        };
        let Some(TimelineItem::Tool(tool)) = self.items.get_mut(index) else {
            return false;
        };
        tool.timing.finish(self.restoring_at_ms);
        tool.status = ToolExecutionStatus::Cancelled;
        tool.summary = "subagent wait cancelled".into();
        tool.output = serde_json::to_string(&serde_json::json!({
            "run_id": binding.run_id,
            "child_session_id": binding.child_session_id,
            "agent_name": binding.agent_name,
            "status": "cancelled",
            "summary": tool.summary,
            "waiting": false,
            "active": false,
            "background": false,
        }))
        .ok();
        self.bump_revision(index);
        true
    }

    pub fn cancel_foreground_subagent_waits(&mut self) -> usize {
        let waits = self.foreground_waits.drain().collect::<Vec<_>>();
        let mut cancelled = 0usize;
        for (run_id, wait_call_id) in waits {
            let Some(binding) = self.subagent_tools_by_run.get(&run_id) else {
                continue;
            };
            let Some(index) = self.find_tool_index(&wait_call_id) else {
                continue;
            };
            let Some(TimelineItem::Tool(tool)) = self.items.get_mut(index) else {
                continue;
            };
            tool.timing.finish(self.restoring_at_ms);
            tool.status = ToolExecutionStatus::Cancelled;
            tool.summary = "subagent wait cancelled".into();
            tool.output = serde_json::to_string(&serde_json::json!({
                "run_id": binding.run_id,
                "child_session_id": binding.child_session_id,
                "agent_name": binding.agent_name,
                "status": "cancelled",
                "summary": tool.summary,
                "waiting": false,
                "active": false,
                "background": false,
            }))
            .ok();
            self.bump_revision(index);
            cancelled = cancelled.saturating_add(1);
        }
        cancelled
    }

    pub fn push_tool_output_delta(&mut self, event: ToolOutputDeltaEvent) -> bool {
        let Some(index) = self.find_tool_index(&event.call_id) else {
            return false;
        };
        if let TimelineItem::Tool(tool) = &mut self.items[index] {
            if tool.status != ToolExecutionStatus::Running {
                return false;
            }
            append_streaming_tool_output(tool, event.stream, &event.chunk);
        }
        self.bump_revision(index);
        true
    }

    pub fn cancel_active_tools(&mut self) -> usize {
        let mut cancelled = 0usize;
        for index in 0..self.items.len() {
            if let TimelineItem::Tool(tool) = &mut self.items[index]
                && matches!(
                    tool.status,
                    ToolExecutionStatus::Pending | ToolExecutionStatus::Running
                )
            {
                tool.timing.finish(self.restoring_at_ms);
                tool.status = ToolExecutionStatus::Cancelled;
                if tool.summary.is_empty() {
                    tool.summary = format!("{} cancelled", tool.name);
                }
                self.bump_revision(index);
                cancelled = cancelled.saturating_add(1);
            }
        }
        cancelled
    }

    pub fn cancel_tool(&mut self, call_id: &str, name: &str) {
        if is_subagent_tool_name(name) {
            self.pending_subagent_starts
                .retain(|binding| binding.call_id != call_id);
        }
        if let Some(index) = self.find_tool_index(call_id) {
            if let TimelineItem::Tool(tool) = &mut self.items[index]
                && matches!(
                    tool.status,
                    ToolExecutionStatus::Pending | ToolExecutionStatus::Running
                )
            {
                tool.name = name.to_string();
                tool.summary = format!("{name} cancelled");
                tool.timing.finish(self.restoring_at_ms);
                tool.status = ToolExecutionStatus::Cancelled;
            }
            self.bump_revision(index);
            return;
        }

        self.push_item(TimelineItem::Tool(ToolView {
            timing: ToolTiming::default(),
            call_id: call_id.to_string(),
            name: name.to_string(),
            summary: format!("{name} cancelled"),
            arguments: None,
            output: None,
            status: ToolExecutionStatus::Cancelled,
        }));
    }

    pub fn push_permission_request(&mut self, event: PermissionRequestEvent) {
        self.push_item(TimelineItem::Permission(PermissionView::from_request(
            event,
        )));
    }

    pub fn push_todo_snapshot(&mut self, event: TodoSnapshotEvent) {
        self.push_item(TimelineItem::Todo(TodoView { items: event.items }));
    }

    pub fn resolve_permission(&mut self, event: PermissionResolutionEvent) {
        if event.origin_label.as_deref() == Some("reviewer") {
            self.push_auto_review_decision(AutoReviewDecisionView {
                call_id: event.call_id,
                tool_name: event.tool_name.unwrap_or_else(|| "unknown tool".into()),
                approval: event.approval.unwrap_or_else(|| match event.decision {
                    PermissionDecision::Approved => "once".into(),
                    PermissionDecision::Denied => "deny".into(),
                }),
                risk: event.risk,
                rationale: event.reason.unwrap_or_else(|| "no rationale".into()),
                allowed: matches!(event.decision, PermissionDecision::Approved),
            });
            return;
        }

        if let Some(index) = self.find_permission_index(&event.call_id) {
            if let TimelineItem::Permission(permission) = &mut self.items[index] {
                permission.status = match event.decision {
                    PermissionDecision::Approved => PermissionPromptStatus::Approved,
                    PermissionDecision::Denied => PermissionPromptStatus::Denied,
                };
                permission.resolution_reason = event.reason;
            }
            self.bump_revision(index);
            return;
        }

        self.push_item(TimelineItem::Permission(PermissionView {
            call_id: event.call_id,
            tool_name: event.tool_name.unwrap_or_else(|| "unknown tool".into()),
            summary: event.summary.unwrap_or_else(|| {
                "Permission resolved without an earlier prompt in timeline".into()
            }),
            arguments: None,
            rationale: None,
            origin_label: event.origin_label,
            can_allow_always: false,
            grant_summary: None,
            status: match event.decision {
                PermissionDecision::Approved => PermissionPromptStatus::Approved,
                PermissionDecision::Denied => PermissionPromptStatus::Denied,
            },
            resolution_reason: event.reason,
        }));
    }

    pub(crate) fn push_auto_review_decision(&mut self, decision: AutoReviewDecisionView) {
        if let Some(index) = self.items.iter().position(|item| {
            matches!(item, TimelineItem::AutoReview(existing) if existing.call_id == decision.call_id)
        }) {
            self.items[index] = TimelineItem::AutoReview(decision);
            self.bump_revision(index);
            return;
        }
        self.push_item(TimelineItem::AutoReview(decision));
    }

    pub(crate) fn push_restored_permission_decision(
        &mut self,
        call_id: String,
        tool_name: String,
        summary: String,
        arguments: Option<String>,
        status: PermissionPromptStatus,
        resolution_reason: Option<String>,
        origin_label: Option<String>,
        approval: Option<String>,
        risk: Option<String>,
        reviewer_child_session_id: Option<String>,
    ) {
        if origin_label.as_deref() == Some("reviewer") {
            let _ = reviewer_child_session_id;
            self.push_auto_review_decision(AutoReviewDecisionView {
                call_id,
                tool_name,
                approval: approval.unwrap_or_else(|| match status {
                    PermissionPromptStatus::Approved => "once".into(),
                    PermissionPromptStatus::Denied => "deny".into(),
                    PermissionPromptStatus::Pending => "pending".into(),
                }),
                risk,
                rationale: resolution_reason.unwrap_or_else(|| "no rationale".into()),
                allowed: status == PermissionPromptStatus::Approved,
            });
            return;
        }

        self.push_item(TimelineItem::Permission(PermissionView {
            call_id,
            tool_name,
            summary,
            arguments,
            rationale: None,
            origin_label,
            can_allow_always: false,
            grant_summary: None,
            status,
            resolution_reason,
        }));
    }

    pub fn push_error(&mut self, event: ErrorEvent) {
        self.push_item(TimelineItem::Error(ErrorView {
            model_failure: event.model_failure,
            message: event.message,
            details: event.details,
        }));
    }

    pub fn push_restored_compaction(&mut self, summary: impl Into<String>) {
        self.push_item(TimelineItem::Compaction(CompactionView {
            summary: summary.into(),
            streaming: false,
        }));
    }

    fn streaming_compaction_index(&self) -> Option<usize> {
        self.items.iter().rposition(|item| {
            matches!(
                item,
                TimelineItem::Compaction(CompactionView {
                    streaming: true,
                    ..
                })
            )
        })
    }

    /// Reset unfinished summary text. Only an actual preview creates a block;
    /// history organization without summary output uses the footer status.
    pub fn start_compaction(&mut self) {
        if let Some(index) = self.streaming_compaction_index() {
            self.remove_item(index);
        }
    }

    pub fn append_compaction_preview(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        if let Some(index) = self.streaming_compaction_index() {
            if let TimelineItem::Compaction(view) = &mut self.items[index] {
                view.summary.push_str(delta);
                self.bump_revision(index);
            }
            return;
        }
        // Late delta without Started: open a streaming block so text is not lost.
        self.push_item(TimelineItem::Compaction(CompactionView {
            summary: delta.to_string(),
            streaming: true,
        }));
    }

    pub fn commit_compaction_with_summary(&mut self, summary: String) {
        if let Some(index) = self.streaming_compaction_index() {
            if let TimelineItem::Compaction(view) = &mut self.items[index] {
                if !summary.is_empty() {
                    view.summary = summary;
                }
                view.streaming = false;
                self.bump_revision(index);
            }
            return;
        }
        if !summary.is_empty() {
            self.push_restored_compaction(summary);
        }
    }

    pub fn finish_compaction(&mut self, committed: bool) {
        if committed {
            if let Some(index) = self.streaming_compaction_index() {
                if let TimelineItem::Compaction(view) = &mut self.items[index] {
                    view.streaming = false;
                    self.bump_revision(index);
                }
                return;
            }
            return;
        }
        if let Some(index) = self.streaming_compaction_index() {
            self.remove_item(index);
        }
    }

    #[cfg(test)]
    pub fn active_tool(&self) -> Option<&ToolView> {
        self.items.iter().rev().find_map(|item| match item {
            TimelineItem::Tool(tool)
                if matches!(
                    tool.status,
                    ToolExecutionStatus::Pending | ToolExecutionStatus::Running
                ) =>
            {
                Some(tool)
            }
            _ => None,
        })
    }

    pub fn update_active_subagent_tool_live_summary(
        &mut self,
        child_session_id: &str,
        agent_name: Option<&str>,
        parent_tool_call_id: Option<&str>,
        status: &str,
        summary: &str,
    ) -> bool {
        let run_id = self.subagent_run_by_child.get(child_session_id).cloned();
        let target_call_id = run_id
            .as_ref()
            .and_then(|run_id| self.foreground_waits.get(run_id))
            .cloned()
            .or_else(|| {
                run_id
                    .as_ref()
                    .and_then(|run_id| self.subagent_tools_by_run.get(run_id))
                    .map(|binding| binding.call_id.clone())
            })
            .or_else(|| parent_tool_call_id.map(str::to_string));
        let Some(target_call_id) = target_call_id else {
            return false;
        };
        let Some(index) = self.find_tool_index(&target_call_id) else {
            return false;
        };

        let Some(TimelineItem::Tool(tool)) = self.items.get_mut(index) else {
            return false;
        };
        let waiting = run_id
            .as_ref()
            .is_some_and(|run_id| self.foreground_waits.contains_key(run_id));
        let background = if waiting {
            false
        } else {
            run_id
                .as_ref()
                .and_then(|run_id| self.subagent_tools_by_run.get(run_id))
                .map(|binding| binding.background)
                .or_else(|| {
                    tool.arguments
                        .as_deref()
                        .and_then(|arguments| {
                            serde_json::from_str::<serde_json::Value>(arguments).ok()
                        })
                        .and_then(|args| {
                            args.get("background").and_then(serde_json::Value::as_bool)
                        })
                })
                .unwrap_or(false)
        };
        if !is_subagent_tool_name(&tool.name)
            || (!waiting
                && !matches!(
                    tool.status,
                    ToolExecutionStatus::Pending | ToolExecutionStatus::Running
                ))
        {
            return false;
        }

        let resolved_agent_name = agent_name
            .or_else(|| {
                run_id
                    .as_ref()
                    .and_then(|run_id| self.subagent_tools_by_run.get(run_id))
                    .map(|binding| binding.agent_name.as_str())
            })
            .or_else(|| agent_name_for_subagent_tool(&tool.name))
            .unwrap_or(tool.name.as_str());
        tool.summary = summary.to_string();
        tool.output = Some(
            serde_json::json!({
                "run_id": run_id,
                "status": status,
                "summary": summary,
                "child_session_id": child_session_id,
                "agent_name": resolved_agent_name,
                "waiting": waiting,
                "active": true,
                "background": background,
            })
            .to_string(),
        );
        if waiting {
            tool.status = ToolExecutionStatus::Running;
        }
        self.bump_revision(index);
        true
    }

    pub fn register_subagent_started(
        &mut self,
        run_id: &str,
        child_session_id: &str,
        agent_name: &str,
        task: &str,
    ) -> bool {
        if self.subagent_tools_by_run.contains_key(run_id) {
            return true;
        }
        let position = self
            .pending_subagent_starts
            .iter()
            .position(|binding| binding.agent_name == agent_name && binding.task == task)
            .or_else(|| {
                self.pending_subagent_starts
                    .iter()
                    .position(|binding| binding.agent_name == agent_name)
            });
        let Some(position) = position else {
            return false;
        };
        let mut binding = self.pending_subagent_starts.remove(position);
        binding.run_id = run_id.to_string();
        binding.child_session_id = child_session_id.to_string();
        self.subagent_run_by_child
            .insert(child_session_id.to_string(), run_id.to_string());
        self.bind_subagent(binding);
        true
    }

    pub fn begin_subagent_wait(&mut self, wait_call_id: &str, run_id: &str) -> bool {
        if self.foreground_waits.contains_key(run_id) {
            return false;
        }
        let Some(binding) = self.subagent_tools_by_run.get(run_id).cloned() else {
            return false;
        };
        let Some(index) = self.find_tool_index(&binding.call_id) else {
            return false;
        };
        if !matches!(
            self.items.get(index),
            Some(TimelineItem::Tool(tool))
                if is_subagent_tool_name(&tool.name)
                    && tool
                        .output
                        .as_deref()
                        .and_then(|output| serde_json::from_str::<serde_json::Value>(output).ok())
                        .and_then(|value| {
                            value
                                .get("data")
                                .unwrap_or(&value)
                                .get("active")
                                .and_then(serde_json::Value::as_bool)
                        })
                        == Some(true)
        ) {
            return false;
        }
        let Some(TimelineItem::Tool(origin)) = self.items.get(index) else {
            return false;
        };
        let mut waiting = origin.clone();
        waiting.timing = ToolTiming::start(self.restoring_at_ms);
        waiting.call_id = wait_call_id.to_string();
        waiting.name = subagent_tool_name_for_agent_name(&binding.agent_name)
            .unwrap_or(origin.name.as_str())
            .to_string();
        waiting.status = ToolExecutionStatus::Running;
        waiting.summary = binding.task;
        waiting.output = serde_json::to_string(&serde_json::json!({
            "run_id": binding.run_id,
            "child_session_id": binding.child_session_id,
            "agent_name": binding.agent_name,
            "status": "running",
            "summary": waiting.summary,
            "waiting": true,
            "active": true,
            "background": false,
        }))
        .ok();
        self.foreground_waits
            .insert(run_id.to_string(), wait_call_id.to_string());
        self.push_item(TimelineItem::Tool(waiting));
        true
    }

    pub fn finish_subagent_wait(
        &mut self,
        wait_call_id: &str,
        result: &crate::session::subagent::SubagentRunSummary,
    ) -> bool {
        if self
            .foreground_waits
            .get(&result.run_id)
            .map(String::as_str)
            != Some(wait_call_id)
        {
            return false;
        }
        self.foreground_waits.remove(&result.run_id);
        if !self.finish_subagent_tool_by_call_id(wait_call_id, result, false) {
            return false;
        }
        self.settled_subagent_waits.insert(
            result.run_id.clone(),
            SettledSubagentWait {
                call_id: wait_call_id.to_string(),
                child_session_id: result.child_session_id.clone(),
            },
        );
        true
    }

    pub fn finish_background_subagent_tool(
        &mut self,
        parent_tool_call_id: Option<&str>,
        result: &crate::session::subagent::SubagentRunSummary,
    ) -> bool {
        if self.foreground_waits.contains_key(&result.run_id)
            || self
                .settled_subagent_waits
                .get(&result.run_id)
                .is_some_and(|wait| {
                    wait.child_session_id == result.child_session_id
                        && self.find_tool_index(&wait.call_id).is_some()
                })
        {
            return false;
        }
        if self
            .subagent_tools_by_run
            .get(&result.run_id)
            .and_then(|binding| self.find_tool_index(&binding.call_id))
            .and_then(|index| self.items.get(index))
            .is_some_and(|item| {
                matches!(
                    item,
                    TimelineItem::Tool(tool) if tool.status == ToolExecutionStatus::Cancelled
                )
            })
        {
            return false;
        }
        if !self.subagent_tools_by_run.contains_key(&result.run_id) {
            let Some(parent_tool_call_id) = parent_tool_call_id else {
                self.settled_runs.insert(result.run_id.clone());
                return false;
            };
            let Some(index) = self.find_tool_index(parent_tool_call_id) else {
                self.settled_runs.insert(result.run_id.clone());
                return false;
            };
            let (task, title) = {
                let Some(TimelineItem::Tool(tool)) = self.items.get(index) else {
                    return false;
                };
                if !is_subagent_tool_name(&tool.name) {
                    return false;
                }
                (
                    tool.summary.clone(),
                    argument_title(tool.arguments.as_deref()),
                )
            };
            self.bind_subagent(SubagentToolBinding {
                started_at_ms: self.tool_started_at(parent_tool_call_id),
                call_id: parent_tool_call_id.to_string(),
                run_id: result.run_id.clone(),
                child_session_id: result.child_session_id.clone(),
                agent_name: result.agent_name.clone(),
                task,
                title,
                background: true,
                finished: false,
            });
            self.subagent_run_by_child
                .insert(result.child_session_id.clone(), result.run_id.clone());
        }
        self.finish_subagent_tool(result, true)
    }

    fn tool_started_at(&self, call_id: &str) -> Option<u64> {
        let TimelineItem::Tool(tool) = &self.items[self.find_tool_index(call_id)?] else {
            return None;
        };
        tool.timing.started_at_ms
    }

    fn bind_subagent(&mut self, binding: SubagentToolBinding) {
        let finished = self.settled_runs.contains(&binding.run_id);
        self.subagent_tools_by_run.insert(
            binding.run_id.clone(),
            SubagentToolBinding {
                finished,
                ..binding
            },
        );
    }

    pub fn settle_subagent_run(&mut self, run_id: &str) -> bool {
        let Some(binding) = self.subagent_tools_by_run.get(run_id) else {
            self.settled_runs.insert(run_id.to_string());
            return false;
        };
        if binding.finished {
            return true;
        }
        let call_id = binding.call_id.clone();
        let Some(index) = self.find_tool_index(&call_id) else {
            self.settled_runs.insert(run_id.to_string());
            return false;
        };
        if let Some(binding) = self.subagent_tools_by_run.get_mut(run_id) {
            binding.finished = true;
        }
        if let TimelineItem::Tool(tool) = &mut self.items[index]
            && (tool.timing.live || self.restoring_at_ms.is_some())
        {
            tool.timing.finish(self.restoring_at_ms);
            tool.timing.duration_ms = None;
        }
        self.bump_revision(index);
        true
    }

    fn finish_subagent_tool(
        &mut self,
        result: &crate::session::subagent::SubagentRunSummary,
        background: bool,
    ) -> bool {
        let Some(binding) = self.subagent_tools_by_run.get(&result.run_id).cloned() else {
            self.settled_runs.insert(result.run_id.clone());
            return false;
        };
        self.finish_subagent_tool_by_call_id(&binding.call_id, result, background)
    }

    fn finish_subagent_tool_by_call_id(
        &mut self,
        call_id: &str,
        result: &crate::session::subagent::SubagentRunSummary,
        background: bool,
    ) -> bool {
        let Some(index) = self.find_tool_index(call_id) else {
            self.settled_runs.insert(result.run_id.clone());
            return false;
        };
        let Some(TimelineItem::Tool(tool)) = self.items.get_mut(index) else {
            return false;
        };
        tool.timing.finish(self.restoring_at_ms);
        tool.status = match result.status {
            crate::session::subagent::SubagentStatus::Completed => ToolExecutionStatus::Succeeded,
            crate::session::subagent::SubagentStatus::Cancelled => ToolExecutionStatus::Cancelled,
            crate::session::subagent::SubagentStatus::Running
            | crate::session::subagent::SubagentStatus::Failed
            | crate::session::subagent::SubagentStatus::BudgetExhausted
            | crate::session::subagent::SubagentStatus::TimedOut => ToolExecutionStatus::Failed,
        };
        tool.summary = result.summary.clone();
        tool.output = serde_json::to_string(&serde_json::json!({
            "run_id": result.run_id,
            "child_session_id": result.child_session_id,
            "agent_name": result.agent_name,
            "status": result.status.as_str(),
            "failure_kind": result.failure_kind.map(|kind| kind.as_str()),
            "summary": result.summary,
            "structured_result": result.structured_result,
            "active": false,
            "background": background,
            "waiting": false,
        }))
        .ok();
        if self
            .subagent_tools_by_run
            .get(&result.run_id)
            .is_some_and(|binding| binding.call_id != call_id)
        {
            self.settle_subagent_run(&result.run_id);
        } else if let Some(binding) = self.subagent_tools_by_run.get_mut(&result.run_id) {
            binding.finished = true;
        }
        self.bump_revision(index);
        true
    }

    fn active_assistant_message_index(&self, message_id: Option<&str>) -> Option<usize> {
        self.items.iter().rposition(|item| match item {
            TimelineItem::Assistant(message) => {
                message.streaming && (message_id.is_none() || message.id.as_deref() == message_id)
            }
            _ => false,
        })
    }

    pub fn active_subagents(&self) -> Vec<ActiveSubagent> {
        let mut active = self
            .subagent_tools_by_run
            .values()
            .filter(|binding| !binding.finished && !self.settled_runs.contains(&binding.run_id))
            .filter_map(|binding| {
                let index = match self.find_tool_index(&binding.call_id) {
                    Some(index) => {
                        if matches!(&self.items[index], TimelineItem::Tool(tool) if tool.status == ToolExecutionStatus::Cancelled) {
                            return None;
                        }
                        index
                    }
                    None if binding.background => usize::MAX,
                    _ => return None,
                };
                Some((
                    (index, &binding.run_id),
                    ActiveSubagent {
                        started_at_ms: binding.started_at_ms,
                        agent_name: binding.agent_name.clone(),
                        task: binding.task.clone(),
                        title: binding.title.clone(),
                    },
                ))
            })
            .collect::<Vec<_>>();
        active.sort_by_key(|(index, _)| *index);
        active.into_iter().map(|(_, subagent)| subagent).collect()
    }

    pub(super) fn is_file_change(&self, call_id: &str) -> bool {
        self.find_tool_index(call_id).is_some_and(
            |index| matches!(&self.items[index], TimelineItem::Tool(tool) if tool.is_file_change()),
        )
    }

    fn find_tool_index(&self, call_id: &str) -> Option<usize> {
        self.tool_indices.get(call_id).copied()
    }

    fn find_permission_index(&self, call_id: &str) -> Option<usize> {
        self.permission_indices.get(call_id).copied()
    }

    fn has_streaming_reasoning(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, TimelineItem::Reasoning(reasoning) if reasoning.streaming))
    }

    fn active_reasoning_index(&self, item_id: &str) -> Option<usize> {
        self.items.iter().rposition(|item| match item {
            TimelineItem::Reasoning(reasoning) => {
                reasoning.streaming && reasoning.item_id == item_id
            }
            _ => false,
        })
    }
}

pub(crate) fn subagent_summary_from_wait_data(
    data: &serde_json::Value,
) -> Option<crate::session::subagent::SubagentRunSummary> {
    let run_id = data.get("run_id")?.as_str()?.to_string();
    let child_session_id = data.get("child_session_id")?.as_str()?.to_string();
    let agent_name = data.get("agent_name")?.as_str()?.to_string();
    let status = match data.get("status")?.as_str()? {
        "completed" => crate::session::subagent::SubagentStatus::Completed,
        "failed" => crate::session::subagent::SubagentStatus::Failed,
        "budget_exhausted" => crate::session::subagent::SubagentStatus::BudgetExhausted,
        "cancelled" => crate::session::subagent::SubagentStatus::Cancelled,
        "timed_out" => crate::session::subagent::SubagentStatus::TimedOut,
        _ => return None,
    };
    let failure_kind = match data.get("failure_kind").and_then(serde_json::Value::as_str) {
        Some("hard") => Some(crate::session::subagent::SubagentFailureKind::Hard),
        Some("logical") => Some(crate::session::subagent::SubagentFailureKind::Logical),
        _ => None,
    };
    let summary = data
        .get("summary")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let structured_result = data.get("structured_result").cloned().and_then(|value| {
        serde_json::from_value::<crate::session::subagent::StructuredSubagentResult>(value).ok()
    })?;
    Some(crate::session::subagent::SubagentRunSummary {
        run_id,
        child_session_id,
        agent_name,
        status,
        failure_kind,
        summary,
        structured_result,
        plain_result: false,
    })
}

fn is_queued_user_item(item: &TimelineItem) -> bool {
    matches!(item, TimelineItem::User(message) if message.queued)
}

pub(crate) fn restored_tool_summary(name: &str, ok: bool) -> String {
    if ok {
        format!("{name} completed")
    } else {
        format!("{name} failed")
    }
}

fn next_timeline_cache_id() -> u64 {
    static NEXT_TIMELINE_CACHE_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_TIMELINE_CACHE_ID.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn next_reasoning_uid() -> u64 {
    static NEXT_REASONING_UID: AtomicU64 = AtomicU64::new(1);
    NEXT_REASONING_UID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/timeline/timeline_tests.rs"]
mod tests;

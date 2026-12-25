use crate::event_store::ToolResult;
use crate::projection::context_history::{HistoryApplication, HistoryArchive, HistoryTier};
use crate::projection::protocol_frames::ProtocolToolCall as HistoryToolCall;
use indexmap::IndexMap;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionHistoryToolStatus {
    Pending,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SessionHistoryDetail {
    Reasoning {
        content: String,
        duration_ms: Option<u64>,
    },
    Tool {
        call_id: String,
        name: String,
        arguments: String,
        status: SessionHistoryToolStatus,
        output: Option<String>,
    },
    Compaction {
        content: String,
    },
    Shell {
        output: String,
    },
}

impl SessionHistoryDetail {
    pub(super) fn compaction(archive: &HistoryArchive, application: &HistoryApplication) -> Self {
        let sections = application
            .baseline
            .iter()
            .chain(&application.delta)
            .filter_map(|selection| {
                let compartment = archive.compartment(&selection.compartment_id)?;
                let tier = match selection.tier {
                    HistoryTier::Detailed => "detailed",
                    HistoryTier::Compact => "compact",
                    HistoryTier::Anchor => "anchor",
                };
                Some(format!(
                    "{} · {tier}\n{}",
                    compartment.title,
                    compartment.text(selection.tier)
                ))
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let content = [
            application.legacy_summary.clone().unwrap_or_default(),
            sections,
            archive.render_facts(&application.baseline_fact_ids),
            archive.render_facts(&application.delta_fact_ids),
        ]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        Self::Compaction { content }
    }
}

#[derive(Default)]
pub(super) struct ToolBatch {
    pub(super) sequence: u64,
    pub(super) label: Option<String>,
    pub(super) declared: bool,
    calls: IndexMap<String, Call>,
}

struct Call {
    name: String,
    arguments: String,
    status: SessionHistoryToolStatus,
    output: Option<String>,
}

impl Call {
    fn pending(name: &str, arguments: String) -> Self {
        Self {
            name: name.to_owned(),
            arguments,
            status: SessionHistoryToolStatus::Pending,
            output: None,
        }
    }
}

impl ToolBatch {
    pub(super) fn declare<'a>(
        &mut self,
        sequence: u64,
        label: Option<String>,
        calls: impl Iterator<Item = &'a HistoryToolCall>,
    ) {
        self.declared = true;
        self.sequence = sequence;
        self.label = label;
        self.calls = calls
            .map(|call| {
                (
                    call.call_id.clone(),
                    Call::pending(&call.name, call.arguments_json.clone()),
                )
            })
            .collect();
    }

    pub(super) fn start(
        &mut self,
        sequence: u64,
        call_id: &str,
        name: &str,
        args: &serde_json::Value,
    ) {
        if self.calls.is_empty() {
            self.sequence = sequence;
        }
        self.calls
            .entry(call_id.to_owned())
            .or_insert_with(|| Call::pending(name, args.to_string()));
    }

    pub(super) fn finish(&mut self, call_id: &str, result: Option<(bool, &ToolResult)>) -> bool {
        let Some(call) = self.calls.get_mut(call_id) else {
            return false;
        };
        match result {
            Some((ok, result)) => {
                call.status = if ok {
                    SessionHistoryToolStatus::Completed
                } else {
                    SessionHistoryToolStatus::Failed
                };
                call.output = result
                    .error
                    .as_ref()
                    .map(|err| err.message.clone())
                    .or_else(|| result.data.as_ref().map(ToString::to_string))
                    .or_else(|| result.model_text.clone());
            }
            None => call.status = SessionHistoryToolStatus::Cancelled,
        }
        !self.pending()
    }

    pub(super) fn pending(&self) -> bool {
        self.calls
            .values()
            .any(|call| call.status == SessionHistoryToolStatus::Pending)
    }

    pub(super) fn has_calls(&self) -> bool {
        !self.calls.is_empty()
    }

    pub(super) fn into_details(self) -> impl Iterator<Item = SessionHistoryDetail> {
        self.calls
            .into_iter()
            .map(|(call_id, call)| SessionHistoryDetail::Tool {
                call_id,
                name: call.name,
                arguments: call.arguments,
                status: call.status,
                output: call.output,
            })
    }
}

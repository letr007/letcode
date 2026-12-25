use super::{DialogItem, TuiState};
use crate::projection::{
    SessionHistoryDetail, SessionHistoryEntry, SessionHistoryEntryKind, SessionHistoryToolStatus,
};

pub(super) fn history_tree_dialog_items(
    state: &TuiState,
    entries: &[SessionHistoryEntry],
) -> Vec<DialogItem> {
    let values = crate::session::redact::installed().and_then(|redactor| {
        crate::session::redact::session_restore_map(&redactor, state.session_id.as_deref())
    });
    let restore = |text: &str| match &values {
        Some(values) => crate::session::redact::restore_text(values, text),
        None => text.to_owned(),
    };
    entries
        .iter()
        .map(|entry| {
            let label = restore(&entry.label);
            let label = match entry.kind {
                SessionHistoryEntryKind::User => {
                    state.t_fmt("cli.session_user", &[("text", &label)])
                }
                SessionHistoryEntryKind::Assistant => {
                    state.t_fmt("cli.session_assistant", &[("text", &label)])
                }
                SessionHistoryEntryKind::Other => label,
            };
            let current = if entry.is_current { "● " } else { "" };
            let mut item = DialogItem::new(entry.id.clone(), label, None).with_section(format!(
                "{current}@{} · {}",
                entry.sequence, entry.branch_id
            ));
            item.detail_only = entry.tree_target_id().is_none();
            if !entry.details.is_empty() {
                let text = entry
                    .details
                    .iter()
                    .map(|detail| format_detail(state, detail, &restore))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                item.history_detail = Some(text.into());
                item.right_detail = Some(format!("{} →", state.t("subagent.details")));
            }
            item
        })
        .collect()
}

fn format_detail(
    state: &TuiState,
    detail: &SessionHistoryDetail,
    restore: &impl Fn(&str) -> String,
) -> String {
    match detail {
        SessionHistoryDetail::Reasoning {
            content,
            duration_ms,
        } => {
            let elapsed = duration_ms
                .map(|ms| format!(" · {ms} ms"))
                .unwrap_or_default();
            format!("{}{elapsed}\n{}", state.t("cli.thinking"), restore(content))
        }
        SessionHistoryDetail::Tool {
            call_id,
            name,
            arguments,
            status,
            output,
        } => {
            let status = state.t(match status {
                SessionHistoryToolStatus::Pending => "status.pending",
                SessionHistoryToolStatus::Completed => "status.completed",
                SessionHistoryToolStatus::Failed => "status.failed",
                SessionHistoryToolStatus::Cancelled => "status.cancelled",
            });
            let mut text = format!(
                "{name} · {call_id} · {status}\n{}\n{}",
                state.t("usage.input"),
                restore(arguments)
            );
            if let Some(output) = output {
                text.push_str(&format!(
                    "\n{}\n{}",
                    state.t("usage.output"),
                    restore(output)
                ));
            }
            text
        }
        SessionHistoryDetail::Compaction { content } => restore(content),
        SessionHistoryDetail::Shell { output } => restore(output),
    }
}

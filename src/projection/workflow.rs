use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::projection::workflow_state::TodoItem;

pub fn restore_latest_todo_snapshot(records: &[TranscriptRecord]) -> Option<Vec<TodoItem>> {
    let items = records
        .iter()
        .rev()
        .find_map(|record| match &record.event {
            TranscriptEvent::TodoSnapshot { items } => Some(items),
            _ => None,
        })?;
    (!items.is_empty()).then(|| items.clone())
}

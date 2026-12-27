use super::state::TuiState;
use crate::frontend::command::{CommandIntent, command_metadata, parse_command, visible_in_tui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommandEntry {
    pub command: &'static str,
    pub insert_text: &'static str,
    pub description_key: &'static str,
}

pub const MAX_VISIBLE_SLASH_COMMANDS: usize = 5;

pub fn slash_commands() -> Vec<SlashCommandEntry> {
    command_metadata()
        .iter()
        .filter(|command| command.visible_in_slash && visible_in_tui(command))
        .map(|command| SlashCommandEntry {
            command: command.name,
            insert_text: command.insert_text,
            description_key: command.description_key,
        })
        .collect()
}

pub fn slash_query(input: &str) -> Option<&str> {
    let trimmed_start = input.trim_start();
    if !trimmed_start.starts_with('/') {
        return None;
    }

    Some(trimmed_start.trim_end())
}

pub fn completion_query(input: &str) -> Option<&str> {
    slash_query(input)
}

pub fn matching_slash_commands(input: &str) -> Vec<SlashCommandEntry> {
    let Some(query) = slash_query(input) else {
        return Vec::new();
    };

    slash_commands()
        .into_iter()
        .filter(|entry| entry.command.starts_with(query))
        .collect()
}

pub(super) fn available_in_side(intent: &CommandIntent) -> bool {
    !matches!(
        intent,
        CommandIntent::Child(_)
            | CommandIntent::Side(_)
            | CommandIntent::NewSession
            | CommandIntent::Resume(_)
            | CommandIntent::ResumeShow
            | CommandIntent::Rename(_)
            | CommandIntent::Tree
            | CommandIntent::Undo
            | CommandIntent::Redo
            | CommandIntent::ConfigShow
            | CommandIntent::ToggleRedact
            | CommandIntent::Theme(_)
            | CommandIntent::Language(_)
            | CommandIntent::ModelShow
            | CommandIntent::ModelSet(_)
            | CommandIntent::ReasoningShow
            | CommandIntent::ReasoningSet(_)
            | CommandIntent::TogglePersistent
            | CommandIntent::AgentsShow
    )
}

pub fn matching_completion_commands(state: &TuiState) -> Vec<SlashCommandEntry> {
    let mut matches = matching_slash_commands(&state.input_buffer);
    if state.is_side {
        matches.retain(|entry| {
            parse_command(entry.command).is_ok_and(|intent| available_in_side(&intent))
        });
    }
    matches
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/slash/slash_tests.rs"]
mod tests;

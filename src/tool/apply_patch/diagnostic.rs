use anyhow::{Error, anyhow};

use super::matching::MatchError;

pub(super) fn line_number(text: &str, offset: usize) -> usize {
    text[..offset].bytes().filter(|&b| b == b'\n').count() + 1
}

pub(super) fn describe(
    error: MatchError,
    label: &str,
    index: usize,
    original: &str,
    find: &str,
    allow_excerpt: bool,
) -> Error {
    match error {
        MatchError::Ambiguous(offsets) => {
            let count = if offsets.len() > 5 {
                "at least 6".to_owned()
            } else {
                offsets.len().to_string()
            };
            let lines = offsets
                .iter()
                .take(5)
                .map(|&pos| line_number(original, pos).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            anyhow!(
                "edits[{index}] matched {count} occurrences in {label} at lines {lines}; include more context"
            )
        }
        MatchError::Missing => {
            let hint = match anchor(original, find) {
                Some(line) if allow_excerpt => excerpt(original, line),
                Some(line) => format!("; re-read near line {line}"),
                None => "; re-read the target region".to_owned(),
            };
            anyhow!("edits[{index}] did not match any text in {label}{hint}")
        }
    }
}

fn anchor(original: &str, find: &str) -> Option<usize> {
    let mut lines = find.lines().filter(|s| !s.trim().is_empty());
    let first = lines.next()?;
    let last = lines.next_back()?;
    for candidate in [first, last] {
        let mut hits = original
            .lines()
            .enumerate()
            .filter(|(_, line)| *line == candidate);
        if let Some((index, _)) = hits.next()
            && hits.next().is_none()
        {
            return Some(index + 1);
        }
    }
    None
}

fn excerpt(original: &str, line: usize) -> String {
    let mut hint = String::from("; original lines near the matching context:");
    for (i, text) in original
        .lines()
        .enumerate()
        .skip(line.saturating_sub(3))
        .take(5)
    {
        let shortened: String = text
            .chars()
            .take(160)
            .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
            .collect();
        let suffix = if text.chars().nth(160).is_some() {
            "…"
        } else {
            ""
        };
        hint.push_str(&format!("\n{} | {shortened}{suffix}", i + 1));
    }
    hint
}

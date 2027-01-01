use std::sync::OnceLock;

use regex::Regex;

use super::Span;

struct Rule {
    regex: Regex,
    kind: &'static str,
    unquoted_group: Option<usize>,
}

fn rule(pattern: &str, kind: &'static str) -> Rule {
    Rule {
        regex: Regex::new(pattern).expect("a built-in rule compiles"),
        kind,
        unquoted_group: None,
    }
}

fn assignment_rule(pattern: &str, kind: &'static str, unquoted_group: usize) -> Rule {
    Rule {
        unquoted_group: Some(unquoted_group),
        ..rule(pattern, kind)
    }
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            rule(
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
                "common_secret",
            ),
            rule(r"\bsk-[A-Za-z0-9_-]{16,}", "common_secret"),
            rule(r"\bAKIA[0-9A-Z]{16}\b", "common_secret"),
            rule(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})", "common_secret"),
            rule(r"\bglpat-[A-Za-z0-9_-]{20,}", "common_secret"),
            rule(r"\bxox[abposr]-[A-Za-z0-9-]{10,}", "common_secret"),
            rule(r"\bAIza[0-9A-Za-z_-]{35}", "common_secret"),
            rule(
                r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
                "common_secret",
            ),
            assignment_rule(
                r#"(?i)(?:password|passwd|pwd|secret|token|api[_-]?key)\s*[:=]\s*(?:"([^"]+)"|'([^']+)'|([^\s,;'"]{6,}))"#,
                "common_secret",
                3,
            ),
            rule(r"(?i)authorization:\s*\S+\s+(\S{12,})", "common_secret"),
            rule(r"\b[a-z][a-z0-9+.-]*://[^/\s:@]+:([^/\s@]+)@", "common_secret"),
            rule(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b", "email"),
            rule(r"\b1[3-9]\d{9}\b", "phone"),
            rule(
                r"\b[1-9]\d{5}(?:18|19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3}[\dXx]\b",
                "account",
            ),
            rule(r"\b(?:\d{13,17}|\d{19})\b", "payment_card"),
        ]
    })
}

#[cfg(test)]
pub(crate) fn scan(text: &str) -> Vec<Span> {
    let placeholders = super::masker::placeholder_ranges(text);
    scan_with_placeholders(text, &placeholders)
}

pub(crate) fn scan_with_placeholders(text: &str, placeholders: &[(usize, usize)]) -> Vec<Span> {
    let mut spans = Vec::new();
    for rule in rules() {
        let mut offset = 0;
        while let Some(captures) = rule.regex.captures_at(text, offset) {
            let full = captures.get(0).expect("a match has a whole group");
            let matched = captures.iter().skip(1).flatten().next().unwrap_or(full);
            if rule
                .unquoted_group
                .is_some_and(|index| captures.get(index).is_some())
                && is_code_expression(text, matched.start(), matched.end())
            {
                if matched.start() <= offset {
                    break;
                }
                offset = matched.start();
                continue;
            }
            if full.end() <= offset {
                break;
            }
            offset = full.end();
            for (start, end) in super::masker::subtract_placeholders(
                text,
                placeholders,
                matched.start(),
                matched.end(),
            ) {
                if !accepted(rule.kind, &text[start..end]) {
                    continue;
                }
                spans.push(Span {
                    start,
                    end,
                    kind: rule.kind,
                    score: 1.0,
                });
            }
        }
    }
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    spans.dedup_by(|a, b| a.start == b.start && a.end == b.end);
    spans
}

fn accepted(kind: &str, value: &str) -> bool {
    match kind {
        "account" => id_card_checksum(value),
        "payment_card" => luhn(value),
        _ => true,
    }
}

fn is_code_expression(text: &str, start: usize, end: usize) -> bool {
    let value = &text[start..end];
    if let Some(prev) = start.checked_sub(1).map(|i| text.as_bytes()[i])
        && ((prev == b':' && value.starts_with(':')) || (prev == b'=' && value.starts_with('=')))
    {
        return true;
    }

    let mut rest = value
        .strip_prefix('&')
        .or_else(|| value.strip_prefix('*'))
        .unwrap_or(value);
    let first_len = ident_prefix_len(rest);
    if first_len == 0 {
        return false;
    }
    rest = &rest[first_len..];
    if rest.is_empty() {
        return false;
    }

    let mut saw_syntax = false;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("::") {
            let len = ident_prefix_len(after);
            if len == 0 {
                return false;
            }
            saw_syntax = true;
            rest = &after[len..];
        } else if saw_syntax && let Some(after) = rest.strip_prefix('.') {
            let len = ident_prefix_len(after);
            if len == 0 {
                return false;
            }
            rest = &after[len..];
        } else if let Some(open) = rest
            .bytes()
            .next()
            .filter(|b| matches!(b, b'(' | b'[' | b'<'))
        {
            let close = match open {
                b'(' => ')',
                b'[' => ']',
                b'<' => '>',
                _ => unreachable!(),
            };
            let tail = &rest[1..];
            let Some(close_pos) = matching_close(tail, open as char, close) else {
                return false;
            };
            saw_syntax = true;
            rest = &tail[close_pos + 1..];
        } else {
            return saw_syntax && rest.bytes().all(|b| matches!(b, b')' | b']' | b'}' | b'?'));
        }
    }
    saw_syntax
}

fn ident_prefix_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let Some(&first) = bytes.first() else {
        return 0;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return 0;
    }
    bytes
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .unwrap_or(bytes.len())
}

fn matching_close(tail: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 1usize;
    for (idx, ch) in tail.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn luhn(value: &str) -> bool {
    let digits: Vec<u32> = value.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() < 13 {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(index, &digit)| {
            if index % 2 == 1 {
                let doubled = digit * 2;
                if doubled > 9 { doubled - 9 } else { doubled }
            } else {
                digit
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn id_card_checksum(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 18 {
        return false;
    }
    const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    const CHECK: [u8; 11] = *b"10X98765432";
    let mut sum = 0u32;
    for (index, weight) in WEIGHTS.iter().enumerate() {
        let Some(digit) = bytes[index].checked_sub(b'0') else {
            return false;
        };
        if digit > 9 {
            return false;
        }
        sum += u32::from(digit) * weight;
    }
    CHECK[(sum % 11) as usize] == bytes[17].to_ascii_uppercase()
}

#[cfg(test)]
#[path = "../../../tests/internal/session/redact/rules/rules_tests.rs"]
mod tests;

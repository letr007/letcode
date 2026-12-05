use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::{Ready, RestoreMap};

pub(crate) fn kind_of(label: &str) -> &'static str {
    match label {
        "email" => "EMAIL",
        "phone" => "PHONE",
        "account" => "ACCOUNT",
        "payment_card" => "CARD",
        "ip_address" => "IP",
        "url" => "URL",
        "common_secret" => "SECRET",
        "private_address" => "ADDRESS",
        "private_date" => "DATE",
        "private_person" => "PERSON",
        _ => "OTHER",
    }
}

pub(crate) struct Masker {
    ready: Arc<Ready>,
    values: HashMap<String, String>,
    placeholders: HashMap<(String, String), String>,
}

impl Masker {
    pub(crate) fn new(ready: Arc<Ready>) -> Self {
        Self {
            ready,
            values: HashMap::new(),
            placeholders: HashMap::new(),
        }
    }

    pub(crate) fn mask_tracked(&mut self, text: &str, cancel: &AtomicBool) -> Result<String> {
        if cancel.load(Ordering::Relaxed) {
            bail!("redaction cancelled");
        }
        let spans = self.ready.model.detect(text, cancel)?;
        if spans.is_empty() {
            return Ok(text.to_string());
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for span in &spans {
            if span.start < at || span.end > text.len() {
                continue;
            }
            let placeholder = self.placeholder(kind_of(span.kind), &text[span.start..span.end]);
            out.push_str(&text[at..span.start]);
            out.push_str(&placeholder);
            at = span.end;
        }
        out.push_str(&text[at..]);
        Ok(out)
    }

    pub(crate) fn mask_value(
        &mut self,
        value: &mut serde_json::Value,
        cancel: &AtomicBool,
    ) -> Result<()> {
        match value {
            serde_json::Value::String(text) => *text = self.mask_tracked(text, cancel)?,
            serde_json::Value::Array(items) => {
                for item in items {
                    self.mask_value(item, cancel)?;
                }
            }
            serde_json::Value::Object(map) => {
                for item in map.values_mut() {
                    self.mask_value(item, cancel)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Arc<RestoreMap> {
        Arc::new(self.values)
    }

    fn placeholder(&mut self, kind: &str, value: &str) -> String {
        let id = (kind.to_string(), value.to_string());
        if let Some(existing) = self.placeholders.get(&id) {
            return existing.clone();
        }
        let body = format!("{kind}:{}", tag(&self.ready.key, kind, value));
        let placeholder = format!("{OPEN}{body}{CLOSE}");
        self.placeholders.insert(id, placeholder.clone());
        self.values.insert(body, value.to_string());
        placeholder
    }
}
pub(crate) fn tag(key: &[u8; 32], kind: &str, value: &str) -> String {
    let mut data = Vec::with_capacity(kind.len() + value.len() + 1);
    data.extend_from_slice(kind.as_bytes());
    data.push(0);
    data.extend_from_slice(value.as_bytes());
    base32(&hmac_sha256(key, &data))[..8].to_string()
}

const OPEN: &str = "{|>";
const CLOSE: &str = "<|}";

pub(crate) fn is_placeholder(body: &str) -> bool {
    let Some((kind, tag)) = body.split_once(':') else {
        return false;
    };
    !kind.is_empty()
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
        && tag.len() == 8
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

pub(crate) fn placeholder_ranges(text: &str) -> Vec<(usize, usize)> {
    if !text.contains(OPEN) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut offset = 0;
    while let Some(rel_open) = text[offset..].find(OPEN) {
        let start = offset + rel_open;
        let after_start = start + OPEN.len();
        let Some(rel_close) = text[after_start..].find(CLOSE) else {
            break;
        };
        let body = &text[after_start..after_start + rel_close];
        if is_placeholder(body) {
            let end = after_start + rel_close + CLOSE.len();
            ranges.push((start, end));
            offset = end;
        } else {
            offset = after_start;
        }
    }
    ranges
}

pub(crate) fn subtract_placeholders(
    text: &str,
    placeholders: &[(usize, usize)],
    start: usize,
    end: usize,
) -> Vec<(usize, usize)> {
    if start >= end {
        return Vec::new();
    }
    if !placeholders
        .iter()
        .any(|&(p_start, p_end)| start < p_end && p_start < end)
    {
        return vec![(start, end)];
    }
    let mut out = Vec::new();
    let mut cursor = start;
    for &(p_start, p_end) in placeholders {
        if p_end <= cursor {
            continue;
        }
        if p_start >= end {
            break;
        }
        if p_start > cursor
            && let Some(range) = trim_placeholder_remainder(text, cursor, p_start)
        {
            out.push(range);
        }
        cursor = cursor.max(p_end.min(end));
    }
    if cursor < end
        && let Some(range) = trim_placeholder_remainder(text, cursor, end)
    {
        out.push(range);
    }
    out
}

fn trim_placeholder_remainder(text: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let mut slice_start = start;
    let mut slice_end = end;
    while slice_start < slice_end {
        let ch = text[slice_start..slice_end].chars().next()?;
        if ch.is_whitespace() || ch == '"' || ch == '\'' {
            slice_start += ch.len_utf8();
        } else {
            break;
        }
    }
    while slice_start < slice_end {
        let ch = text[slice_start..slice_end].chars().next_back()?;
        if ch.is_whitespace() || ch == '"' || ch == '\'' {
            slice_end -= ch.len_utf8();
        } else {
            break;
        }
    }
    (slice_start < slice_end).then_some((slice_start, slice_end))
}

pub(crate) fn split_placeholder(delta: &str) -> (&str, &str) {
    if let Some(open) = delta.rfind(OPEN)
        && !delta[open..].contains(CLOSE)
    {
        return delta.split_at(open);
    }
    let suffix = (1..OPEN.len())
        .rev()
        .find(|&length| delta.ends_with(&OPEN[..length]))
        .unwrap_or(0);
    delta.split_at(delta.len() - suffix)
}

pub(crate) fn restore_values(values: &HashMap<String, String>, text: &str) -> String {
    if values.is_empty() || !text.contains(OPEN) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(OPEN) {
        out.push_str(&rest[..open]);
        let after = &rest[open + OPEN.len()..];
        let Some(close) = after.find(CLOSE) else {
            out.push_str(&rest[open..]);
            return out;
        };
        let body = &after[..close];
        match values.get(body).filter(|_| is_placeholder(body)) {
            Some(value) => {
                out.push_str(value);
                rest = &after[close + CLOSE.len()..];
            }
            None => {
                out.push_str(OPEN);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn load_or_create_key(path: &Path) -> Result<[u8; 32]> {
    if let Ok(bytes) = std::fs::read(path) {
        let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()) else {
            bail!("{} is not a 32 byte key", path.display());
        };
        return Ok(key);
    }
    if let Ok(sessions) = crate::memory::configured_memory_sessions_dir()
        && sessions
            .join("maps")
            .read_dir()
            .is_ok_and(|mut e| e.next().is_some())
    {
        bail!(
            "{} is missing but masked sessions exist; restore it or the sessions cannot be read",
            path.display()
        );
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).context("reading random bytes")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    write_private(path, &key)?;
    Ok(key)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?
        .write_all(bytes)?;
    Ok(())
}

pub(crate) fn key_path(config_dir: &Path) -> PathBuf {
    config_dir.join("redact.key")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut padded = [0u8; 64];
    if key.len() > 64 {
        padded[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        padded[..key.len()].copy_from_slice(key);
    }
    let (mut inner, mut outer) = ([0u8; 64], [0u8; 64]);
    for i in 0..64 {
        inner[i] = padded[i] ^ 0x36;
        outer[i] = padded[i] ^ 0x5c;
    }
    let mut hasher = Sha256::new();
    hasher.update(inner);
    hasher.update(data);
    let inner = hasher.finalize();
    let mut hasher = Sha256::new();
    hasher.update(outer);
    hasher.update(inner);
    hasher.finalize().into()
}

fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_value_keeps_one_placeholder_and_comes_back() {
        let key = [7u8; 32];
        assert_eq!(
            tag(&key, "SECRET", "sk-test-123"),
            tag(&key, "SECRET", "sk-test-123")
        );
        assert_ne!(tag(&key, "SECRET", "one"), tag(&key, "SECRET", "two"));

        let id = tag(&key, "SECRET", "sk-test-123");
        let name = format!("{{|>SECRET:{id}<|}}");
        let values = HashMap::from([(format!("SECRET:{id}"), "sk-test-123".to_string())]);
        let text =
            format!("auth {name}, again {name} and {{|>SECRET:unknown<|}} {{|l|c|}} {{{{name}}}}");
        assert_eq!(
            restore_values(&values, &text),
            "auth sk-test-123, again sk-test-123 and {|>SECRET:unknown<|} {|l|c|} {{name}}"
        );
        let whole = format!("mail {name} sen");
        assert_eq!(split_placeholder(&whole), (whole.as_str(), ""));
        assert_eq!(
            split_placeholder(&format!("mail {name} {{|>EMA")),
            (format!("mail {name} ").as_str(), "{|>EMA")
        );
    }
}

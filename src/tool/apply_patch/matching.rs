use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, bail};

use super::{ParsedApplyPatchEdit, PreparedApplyPatchInner, bound_display, diagnostic};

struct Change {
    index: usize,
    range: Range<usize>,
}

pub(super) fn stage(
    originals: &BTreeMap<PathBuf, String>,
    batch: &PreparedApplyPatchInner,
    edits: &[ParsedApplyPatchEdit],
    allow_excerpt: bool,
) -> Result<BTreeMap<PathBuf, String>> {
    let mut files = BTreeMap::<_, Vec<usize>>::new();
    for (index, path) in batch.edit_targets.iter().enumerate() {
        files.entry(path).or_default().push(index);
    }
    let mut contents = BTreeMap::new();
    for (path, indices) in files {
        let original = &originals[path];
        let label = bound_display(&batch.workspace_root, path);
        let normalized = OnceCell::new();
        let mut changes = Vec::with_capacity(indices.len());
        for index in indices {
            let find = &edits[index].find;
            let range = locate(original, &normalized, find).map_err(|error| {
                diagnostic::describe(error, &label, index, original, find, allow_excerpt)
            })?;
            changes.push(Change { index, range });
        }
        changes.sort_unstable_by_key(|change| change.range.start);
        for pair in changes.windows(2) {
            let (left, right) = (&pair[0], &pair[1]);
            if left.range.end > right.range.start {
                let line = diagnostic::line_number(original, right.range.start);
                bail!(
                    "edits[{}] and edits[{}] overlap in {label} at line {line}; combine them into one edit",
                    left.index,
                    right.index
                );
            }
        }
        let mut content = String::with_capacity(original.len());
        let mut cursor = 0;
        for Change { index, range } in changes {
            content.push_str(&original[cursor..range.start]);
            append_replacement(&mut content, original, range.start, &edits[index].replace);
            cursor = range.end;
        }
        content.push_str(&original[cursor..]);
        contents.insert(path.clone(), content);
    }
    Ok(contents)
}

struct Normalized {
    text: String,
    crlf: Vec<usize>,
}

impl Normalized {
    fn new(original: &str) -> Self {
        let crlf = original
            .match_indices("\r\n")
            .enumerate()
            .map(|(i, (offset, _))| offset - i)
            .collect();
        Self {
            text: original.replace("\r\n", "\n"),
            crlf,
        }
    }

    fn offset(&self, pos: usize) -> usize {
        pos + self.crlf.partition_point(|&lf| lf < pos)
    }
}

pub(super) enum MatchError {
    Missing,
    Ambiguous(Vec<usize>),
}

fn locate(
    original: &str,
    normalized: &OnceCell<Normalized>,
    find: &str,
) -> Result<Range<usize>, MatchError> {
    match unique(original, find) {
        Err(MatchError::Missing)
            if find.contains('\n') && (find.contains("\r\n") || original.contains("\r\n")) =>
        {
            let view = normalized.get_or_init(|| Normalized::new(original));
            let needle = find.replace("\r\n", "\n");
            match unique(&view.text, &needle) {
                Ok(range) => Ok(view.offset(range.start)..view.offset(range.end)),
                Err(MatchError::Ambiguous(offsets)) => Err(MatchError::Ambiguous(
                    offsets.into_iter().map(|p| view.offset(p)).collect(),
                )),
                Err(e) => Err(e),
            }
        }
        result => result,
    }
}

fn unique(text: &str, find: &str) -> Result<Range<usize>, MatchError> {
    let mut cursor = 0;
    let mut matches = std::iter::from_fn(|| {
        while let Some(relative) = text[cursor..].find(find) {
            let start = cursor + relative;
            let end = start + find.len();
            cursor = start + find.chars().next()?.len_utf8();
            if (find.starts_with('\n') && text[..start].ends_with('\r'))
                || (find.ends_with('\r') && text[end..].starts_with('\n'))
            {
                continue;
            }
            return Some(start);
        }
        None
    });
    let first = matches.next().ok_or(MatchError::Missing)?;
    if let Some(second) = matches.next() {
        let mut offsets = vec![first, second];
        offsets.extend(matches.take(4));
        return Err(MatchError::Ambiguous(offsets));
    }
    Ok(first..first + find.len())
}

fn append_replacement(out: &mut String, original: &str, start: usize, replace: &str) {
    if !replace.contains('\n') {
        out.push_str(replace);
        return;
    }
    let next = original[start..].find('\n').map(|i| start + i);
    let newline = match next.or_else(|| original[..start].rfind('\n')) {
        Some(i) if original[..i].ends_with('\r') => "\r\n",
        Some(_) => "\n",
        None => {
            out.push_str(replace);
            return;
        }
    };
    for part in replace.split_inclusive('\n') {
        if let Some(line) = part.strip_suffix('\n') {
            out.push_str(line.strip_suffix('\r').unwrap_or(line));
            out.push_str(newline);
        } else {
            out.push_str(part);
        }
    }
}

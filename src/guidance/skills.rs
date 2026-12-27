use anyhow::{Context, Result, anyhow, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

const SKILL_FILE_NAME: &str = "SKILL.md";
const MAX_SKILL_FILE_SAMPLES: usize = 32;
const MAX_SKILL_FILE_DEPTH: usize = 4;
const MAX_SKILL_MD_BYTES: u64 = 1024 * 1024;
const MAX_SKILL_RESOURCE_BYTES: u64 = MAX_SKILL_MD_BYTES;
const MAX_SKILL_NAME_CHARS: usize = 64;
const BUILTIN_SKILL_LOCATION: &str = "<built-in>";
const BUILTIN_SKILL_CONTENTS: [(&str, &str); 5] = [
    (
        "customize-letcode",
        include_str!("../../skills/customize-letcode/SKILL.md"),
    ),
    ("git", include_str!("../../skills/git/SKILL.md")),
    (
        "verification-planning",
        include_str!("../../skills/verification-planning/SKILL.md"),
    ),
    ("worktrees", include_str!("../../skills/worktrees/SKILL.md")),
    ("simplify", include_str!("../../skills/simplify/SKILL.md")),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCard {
    pub name: String,
    pub description: String,
    pub location: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub body: String,
    pub content: String,
    pub location: String,
    pub path: PathBuf,
    pub resource_dir: Option<PathBuf>,
}

impl SkillEntry {
    pub(crate) fn sample_files(&self) -> Result<Vec<String>> {
        match &self.resource_dir {
            Some(base) => sample_relative_files(base, MAX_SKILL_FILE_SAMPLES),
            None => Ok(Vec::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkillLoadError {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct SkillRegistry {
    skills: BTreeMap<String, SkillEntry>,
    errors: Vec<SkillLoadError>,
}

impl SkillRegistry {
    pub fn load(config_dir: &Path, workspace: &crate::workspace::Workspace) -> Result<Self> {
        Self::load_from_roots(skill_roots(config_dir, workspace, true))
    }

    fn load_from_roots(roots: Vec<(PathBuf, String)>) -> Result<Self> {
        let mut registry = Self::from_entries(builtin_skills())?;
        for (root, location) in roots {
            discover_skill_entries(&root, &location, &mut registry)?;
        }
        Ok(registry)
    }

    pub fn from_entries(entries: Vec<SkillEntry>) -> Result<Self> {
        let mut registry = Self::default();
        for entry in entries {
            registry.insert(entry);
        }
        Ok(registry)
    }

    fn insert(&mut self, entry: SkillEntry) {
        if let Some(existing) = self.skills.get(&entry.name) {
            warn!(
                skill = %entry.name,
                previous = %existing.path.display(),
                replacement = %entry.path.display(),
                "replacing lower-priority skill with later discovered skill"
            );
        }
        self.skills.insert(entry.name.clone(), entry);
    }

    pub(crate) fn errors(&self) -> &[SkillLoadError] {
        &self.errors
    }

    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&SkillEntry> {
        self.skills.get(name).or_else(|| {
            let normalized = normalize_skill_name(name);
            self.skills.get(&normalized)
        })
    }

    pub fn cards(&self) -> Vec<SkillCard> {
        self.skills
            .values()
            .map(|entry| SkillCard {
                name: entry.name.clone(),
                description: entry.description.clone(),
                location: entry.location.clone(),
                path: entry.path.clone(),
            })
            .collect()
    }

    pub fn list_resource_paths(&self, name: &str) -> Result<Vec<String>> {
        let entry = self
            .get(name)
            .ok_or_else(|| anyhow!("unknown skill: {name}"))?;
        match &entry.resource_dir {
            Some(base) => list_relative_resource_files(base),
            None => Ok(Vec::new()),
        }
    }

    pub fn read_resource(&self, name: &str, path: &str) -> Result<String> {
        let entry = self
            .get(name)
            .ok_or_else(|| anyhow!("unknown skill: {name}"))?;
        let base = entry
            .resource_dir
            .as_deref()
            .ok_or_else(|| anyhow!("skill resource not found: {name}/{path}"))?;
        let resource_path = resolve_skill_resource_path(base, path)?;
        read_utf8_resource_file(&resource_path)
    }
}

fn discover_skill_entries(root: &Path, location: &str, registry: &mut SkillRegistry) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    if !root.is_dir() {
        bail!("skills root is not a directory: {}", root.display());
    }

    let mut skill_dirs = fs::read_dir(root)
        .with_context(|| format!("failed to read skills directory {}", root.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed to enumerate skills directory {}", root.display()))?;
    skill_dirs.sort_by_key(|entry| entry.file_name());

    for entry in skill_dirs {
        let path = entry.path().join(SKILL_FILE_NAME);
        match parse_skill_entry(&path, location) {
            Ok(Some(skill)) => registry.insert(skill),
            Ok(None) => {}
            Err(error) => registry.errors.push(SkillLoadError {
                path,
                reason: format!("{error:#}"),
            }),
        }
    }
    Ok(())
}

fn parse_skill_entry(skill_file: &Path, location: &str) -> Result<Option<SkillEntry>> {
    let metadata = match fs::symlink_metadata(skill_file) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error).context("failed to inspect skill file"),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("skill file must be a regular file");
    }
    let size = metadata.len();
    if size > MAX_SKILL_MD_BYTES {
        bail!("skill file is too large ({size} bytes, limit {MAX_SKILL_MD_BYTES} bytes)");
    }

    let content = fs::read_to_string(skill_file).context("failed to read skill file")?;
    let parsed = parse_skill_markdown(&content)?;

    let base_dir = skill_file
        .parent()
        .ok_or_else(|| anyhow!("skill file has no parent directory"))?;
    let dir_name = base_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("skill directory name is not valid UTF-8"))?;
    validate_skill_name(&parsed.name)?;
    if dir_name != parsed.name {
        bail!(
            "skill directory '{dir_name}' must match name '{}'",
            parsed.name
        );
    }

    Ok(Some(SkillEntry {
        name: parsed.name,
        description: parsed.description,
        body: parsed.body,
        content,
        location: location.to_string(),
        path: skill_file.to_path_buf(),
        resource_dir: Some(base_dir.to_owned()),
    }))
}

#[derive(Debug)]
struct ParsedSkill {
    name: String,
    description: String,
    body: String,
}

fn parse_skill_markdown(content: &str) -> Result<ParsedSkill> {
    let all_lines = content.lines().collect::<Vec<_>>();
    if all_lines.first().copied() != Some("---") {
        bail!("missing opening frontmatter delimiter '---'");
    }

    let mut name = None;
    let mut description = None;
    let mut body_start = None;

    for (index, line) in all_lines.iter().enumerate().skip(1) {
        if *line == "---" {
            body_start = Some(index + 1);
            break;
        }
    }

    let body_start =
        body_start.ok_or_else(|| anyhow!("missing closing frontmatter delimiter '---'"))?;
    let frontmatter_end = body_start - 1;
    let mut index = 1;
    while index < frontmatter_end {
        let line = all_lines[index];
        if line.trim().is_empty() {
            index += 1;
            continue;
        }

        let Some((key, raw_value)) = line.split_once(':') else {
            if line.chars().next().is_some_and(char::is_whitespace)
                || line.trim_start().starts_with('-')
            {
                index += 1;
                continue;
            }
            bail!("invalid frontmatter line '{}': expected key: value", line);
        };
        let key = key.trim();
        let raw_value = raw_value.trim();
        let (value, next_index) =
            parse_frontmatter_value(raw_value, &all_lines, index + 1, frontmatter_end);
        match key {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
        index = next_index;
    }

    let name = name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("missing frontmatter field 'name'"))?;
    let description = description
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("missing frontmatter field 'description'"))?;
    let body = all_lines[body_start..].join("\n");

    Ok(ParsedSkill {
        name,
        description,
        body,
    })
}

fn parse_frontmatter_value(
    raw_value: &str,
    all_lines: &[&str],
    mut next_index: usize,
    frontmatter_end: usize,
) -> (String, usize) {
    let is_folded_block = matches!(raw_value, ">" | ">-");
    let is_literal_block = matches!(raw_value, "|" | "|-");
    if !is_folded_block && !is_literal_block {
        return (parse_scalar(raw_value), next_index);
    }

    let mut parts = Vec::new();
    while next_index < frontmatter_end {
        let line = all_lines[next_index];
        if !line.trim().is_empty()
            && !line.chars().next().is_some_and(char::is_whitespace)
            && !line.trim_start().starts_with('-')
        {
            break;
        }
        if !line.trim().is_empty() {
            parts.push(line.trim().to_string());
        }
        next_index += 1;
    }

    let value = if is_folded_block {
        parts.join(" ")
    } else {
        parts.join("\n")
    };
    (value, next_index)
}

fn parse_scalar(value: &str) -> String {
    let stripped = value.trim();
    if stripped.len() >= 2 {
        let first = stripped.chars().next().unwrap_or_default();
        let last = stripped.chars().last().unwrap_or_default();
        if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
            return stripped[1..stripped.len() - 1].trim().to_string();
        }
    }
    stripped.to_string()
}

pub fn normalize_skill_name(name: &str) -> String {
    let mut normalized = String::new();
    let mut previous_was_sep = false;

    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch.to_ascii_lowercase());
            previous_was_sep = false;
        } else if !previous_was_sep && !normalized.is_empty() {
            normalized.push('-');
            previous_was_sep = true;
        }
    }

    normalized.trim_matches('-').to_string()
}

fn validate_skill_name(name: &str) -> Result<()> {
    let len = name.chars().count();
    if len == 0 || len > MAX_SKILL_NAME_CHARS {
        bail!("skill name must be 1-{MAX_SKILL_NAME_CHARS} characters");
    }
    let mut previous_was_dash = false;
    for (index, ch) in name.chars().enumerate() {
        match ch {
            'a'..='z' | '0'..='9' => previous_was_dash = false,
            '-' => {
                if index == 0 || previous_was_dash {
                    bail!(
                        "skill name must use lowercase kebab-case without leading, trailing, or repeated dashes"
                    );
                }
                previous_was_dash = true;
            }
            _ => bail!("skill name must use lowercase kebab-case"),
        }
    }
    if previous_was_dash {
        bail!(
            "skill name must use lowercase kebab-case without leading, trailing, or repeated dashes"
        );
    }
    Ok(())
}

fn skill_roots(
    config_dir: &Path,
    workspace: &crate::workspace::Workspace,
    include_user_roots: bool,
) -> Vec<(PathBuf, String)> {
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();

    if include_user_roots && let Some(home) = crate::configuration::home_dir() {
        push_skill_root(
            &mut roots,
            &mut seen,
            home.join(".config").join("opencode").join("skills"),
            "~/.config/opencode/skills",
        );
        push_skill_root(
            &mut roots,
            &mut seen,
            home.join(".agents").join("skills"),
            "~/.agents/skills",
        );
        push_skill_root(
            &mut roots,
            &mut seen,
            home.join(".claude").join("skills"),
            "~/.claude/skills",
        );
    }

    push_skill_root(
        &mut roots,
        &mut seen,
        config_dir.join("skills"),
        "letcode config skills",
    );

    for ancestor in workspace.project_directories() {
        push_skill_root(
            &mut roots,
            &mut seen,
            ancestor.join(".agents").join("skills"),
            ".agents/skills",
        );
        push_skill_root(
            &mut roots,
            &mut seen,
            ancestor.join(".claude").join("skills"),
            ".claude/skills",
        );
        push_skill_root(
            &mut roots,
            &mut seen,
            ancestor.join(".opencode").join("skills"),
            ".opencode/skills",
        );
        push_skill_root(
            &mut roots,
            &mut seen,
            ancestor.join(".letcode").join("skills"),
            ".letcode/skills",
        );
    }

    roots
}

fn push_skill_root(
    roots: &mut Vec<(PathBuf, String)>,
    seen: &mut BTreeSet<PathBuf>,
    root: PathBuf,
    location: &str,
) {
    if seen.insert(root.clone()) {
        roots.push((root, location.to_string()));
    }
}

fn sample_relative_files(base_dir: &Path, limit: usize) -> Result<Vec<String>> {
    if !base_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_relative_files(base_dir, base_dir, &mut files, limit, 0)?;
    files.sort();
    Ok(files)
}

fn list_relative_resource_files(base_dir: &Path) -> Result<Vec<String>> {
    if !base_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_relative_resource_files(base_dir, base_dir, &mut files)?;
    files.sort();
    Ok(files)
}

fn builtin_skills() -> Vec<SkillEntry> {
    BUILTIN_SKILL_CONTENTS
        .into_iter()
        .map(|(expected_name, content)| {
            let parsed = parse_skill_markdown(content).unwrap_or_else(|error| {
                panic!("built-in {expected_name} skill must parse: {error}")
            });
            assert_eq!(
                parsed.name, expected_name,
                "built-in skill name must match its registration"
            );
            let base_dir = PathBuf::from(format!("{BUILTIN_SKILL_LOCATION}/{}", parsed.name));
            SkillEntry {
                name: parsed.name,
                description: parsed.description,
                body: parsed.body,
                content: content.to_string(),
                location: BUILTIN_SKILL_LOCATION.to_string(),
                path: base_dir.join(SKILL_FILE_NAME),
                resource_dir: None,
            }
        })
        .collect()
}

fn collect_relative_files(
    base_dir: &Path,
    current: &Path,
    files: &mut Vec<String>,
    limit: usize,
    depth: usize,
) -> Result<()> {
    if files.len() >= limit || depth > MAX_SKILL_FILE_DEPTH {
        return Ok(());
    }
    let mut entries = fs::read_dir(current)
        .with_context(|| format!("failed to read skill directory {}", current.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed to enumerate skill directory {}", current.display()))?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        if files.len() >= limit {
            break;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .with_context(|| format!("failed to inspect skill path {}", path.display()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_relative_files(base_dir, &path, files, limit, depth + 1)?;
        } else if metadata.is_file() {
            let relative = path
                .strip_prefix(base_dir)
                .with_context(|| format!("failed to make relative path for {}", path.display()))?;
            if relative == Path::new(SKILL_FILE_NAME) {
                continue;
            }
            files.push(relative.to_string_lossy().to_string());
        }
    }

    Ok(())
}

fn collect_relative_resource_files(
    base_dir: &Path,
    current: &Path,
    files: &mut Vec<String>,
) -> Result<()> {
    let mut entries = fs::read_dir(current)
        .with_context(|| format!("failed to read skill directory {}", current.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed to enumerate skill directory {}", current.display()))?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .with_context(|| format!("failed to inspect skill path {}", path.display()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_relative_resource_files(base_dir, &path, files)?;
            continue;
        }
        if !metadata.is_file() {
            continue;
        }

        let relative = path
            .strip_prefix(base_dir)
            .with_context(|| format!("failed to make relative path for {}", path.display()))?;
        if relative == Path::new(SKILL_FILE_NAME) {
            continue;
        }
        files.push(relative.to_string_lossy().to_string());
    }

    Ok(())
}

fn resolve_skill_resource_path(base_dir: &Path, raw_path: &str) -> Result<PathBuf> {
    let candidate = Path::new(raw_path);
    if candidate.as_os_str().is_empty() {
        bail!("resource path must not be empty");
    }
    if candidate.is_absolute() {
        bail!("resource path must be relative");
    }
    if candidate == Path::new(SKILL_FILE_NAME) {
        bail!("resource path must not reference {SKILL_FILE_NAME}");
    }

    let mut resolved = base_dir.to_path_buf();
    let mut components = candidate.components().peekable();
    while let Some(component) = components.next() {
        match component {
            std::path::Component::Normal(part) => {
                resolved.push(part);
                let metadata = fs::symlink_metadata(&resolved).with_context(|| {
                    format!("failed to inspect skill resource {}", resolved.display())
                })?;
                if metadata.file_type().is_symlink() {
                    bail!("resource path must not traverse symlinks: {raw_path}");
                }
                if components.peek().is_some() {
                    if !metadata.is_dir() {
                        bail!("resource path component is not a directory: {raw_path}");
                    }
                } else if !metadata.is_file() {
                    bail!("skill resource must be a regular file: {raw_path}");
                }
            }
            std::path::Component::CurDir => {
                bail!("resource path must not contain '.' components");
            }
            std::path::Component::ParentDir => {
                bail!("resource path must not contain '..' components");
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                bail!("resource path must be relative");
            }
        }
    }

    Ok(resolved)
}

fn read_utf8_resource_file(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect skill resource {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("skill resource must be a regular file: {}", path.display());
    }
    let size = metadata.len();
    if size > MAX_SKILL_RESOURCE_BYTES {
        bail!(
            "skill resource {} is too large: {} bytes exceeds {} bytes",
            path.display(),
            size,
            MAX_SKILL_RESOURCE_BYTES
        );
    }

    fs::read_to_string(path).with_context(|| format!("failed to read {} as UTF-8", path.display()))
}

#[cfg(test)]
#[path = "../../tests/internal/guidance/skills/skills_tests.rs"]
mod tests;

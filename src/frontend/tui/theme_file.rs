use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ratatui::style::Color;
use serde::Deserialize;

use super::theme::{
    ComposerLayout, FrameStyle, MeterStyle, SeparatorStyle, SpinnerStyle, Theme, ThemeName,
    TranscriptStyle,
};
use super::{palette::Palette, skin::Skin};

const THEMES_DIR: &str = "themes";

const BUNDLED_THEMES: &[(&str, &str)] = &[
    (
        "tokyonight-night",
        include_str!("../../../themes/tokyonight-night.toml"),
    ),
    ("matrix", include_str!("../../../themes/matrix.toml")),
    ("tidy", include_str!("../../../themes/tidy.toml")),
    ("folio", include_str!("../../../themes/folio.toml")),
    (
        "github-dark",
        include_str!("../../../themes/github-dark.toml"),
    ),
    ("anthropic", include_str!("../../../themes/anthropic.toml")),
    (
        "github-light",
        include_str!("../../../themes/github-light.toml"),
    ),
    (
        "gruvbox-light",
        include_str!("../../../themes/gruvbox-light.toml"),
    ),
    (
        "catppuccin-latte",
        include_str!("../../../themes/catppuccin-latte.toml"),
    ),
    (
        "catppuccin-frappe",
        include_str!("../../../themes/catppuccin-frappe.toml"),
    ),
    (
        "catppuccin-macchiato",
        include_str!("../../../themes/catppuccin-macchiato.toml"),
    ),
    (
        "catppuccin-mocha",
        include_str!("../../../themes/catppuccin-mocha.toml"),
    ),
    (
        "tokyonight-storm",
        include_str!("../../../themes/tokyonight-storm.toml"),
    ),
    (
        "tokyonight-moon",
        include_str!("../../../themes/tokyonight-moon.toml"),
    ),
    (
        "tokyonight-day",
        include_str!("../../../themes/tokyonight-day.toml"),
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomThemeInfo {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Default, Deserialize)]
struct ComposerColors {
    accent: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SidebarColors {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ThemeFile {
    #[serde(default)]
    composer: ComposerColors,
    #[serde(default)]
    sidebar: SidebarColors,
    skin: Option<String>,
    palette: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    root_bg: Option<String>,
    #[serde(default)]
    surface_bg: Option<String>,
    #[serde(default)]
    element_bg: Option<String>,
    #[serde(default)]
    elevated_bg: Option<String>,
    #[serde(default)]
    frame_style: Option<String>,
    #[serde(default)]
    transcript_style: Option<String>,
    #[serde(default)]
    separator_style: Option<String>,
    #[serde(default)]
    meter_style: Option<String>,
    #[serde(default)]
    composer_layout: Option<String>,
    #[serde(default)]
    spinner_style: Option<String>,
    #[serde(default)]
    light: Option<bool>,
    #[serde(default)]
    border: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    muted_text: Option<String>,
    #[serde(default)]
    dim_text: Option<String>,
    #[serde(default)]
    on_accent: Option<String>,
    #[serde(default)]
    accent: Option<String>,
    #[serde(default)]
    assistant: Option<String>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    success: Option<String>,
    #[serde(default)]
    warning: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    approval: Option<String>,
    #[serde(default)]
    notice: Option<String>,
    #[serde(default)]
    fake: Option<String>,
    #[serde(default)]
    diff_add_bg: Option<String>,
    #[serde(default)]
    diff_delete_bg: Option<String>,
    #[serde(default)]
    diff_hunk_bg: Option<String>,
}

pub fn themes_dir(preferences_dir: &Path) -> PathBuf {
    preferences_dir.join(THEMES_DIR)
}

pub fn theme_file_path(preferences_dir: &Path, id: &str) -> PathBuf {
    themes_dir(preferences_dir).join(format!("{id}.toml"))
}

pub fn is_reserved_theme_id(id: &str) -> bool {
    ThemeName::parse(id).is_some()
}

pub fn normalize_theme_id(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(builtin) = ThemeName::parse(trimmed) {
        return Some(builtin.as_str().to_string());
    }
    let id = trimmed.to_ascii_lowercase();
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return None;
    }
    Some(id)
}

/// Seed shipped `themes/*.toml` if missing.
pub fn ensure_bundled_themes(preferences_dir: &Path) {
    let dir = themes_dir(preferences_dir);
    if let Err(error) = fs::create_dir_all(&dir) {
        tracing::warn!(%error, path = %dir.display(), "failed to create themes directory");
        return;
    }
    for (id, contents) in BUNDLED_THEMES {
        let path = dir.join(format!("{id}.toml"));
        if path.exists() {
            continue;
        }
        if let Err(error) = fs::write(&path, contents) {
            tracing::warn!(%error, path = %path.display(), "failed to seed bundled theme");
        }
    }
}

pub fn discover_custom_themes(preferences_dir: &Path) -> Vec<CustomThemeInfo> {
    let dir = themes_dir(preferences_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };

    let mut themes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some(id) = normalize_theme_id(stem) else {
            continue;
        };
        if is_reserved_theme_id(&id) {
            tracing::warn!(
                path = %path.display(),
                "ignoring theme file that shadows a builtin theme name"
            );
            continue;
        }
        match load_theme_file(&path) {
            Ok((file, _)) => {
                let label = file
                    .label
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| id.clone());
                themes.push(CustomThemeInfo { id, label });
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "skipping invalid custom theme");
            }
        }
    }
    themes.sort_by(|left, right| left.id.cmp(&right.id));
    themes
}

pub fn load_custom_theme(preferences_dir: &Path, id: &str) -> Result<Theme> {
    let id = normalize_theme_id(id).context("invalid theme id")?;
    if is_reserved_theme_id(&id) {
        bail!("'{id}' is a builtin theme");
    }
    let path = theme_file_path(preferences_dir, &id);
    let (_, theme) = load_theme_file(&path)
        .with_context(|| format!("failed to load theme '{}'", path.display()))?;
    Ok(theme)
}

fn load_theme_file(path: &Path) -> Result<(ThemeFile, Theme)> {
    let file = read_theme_file(path)?;
    let mut sources = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut next = file.palette.clone();
    let mut base = Theme::dark();
    while let Some(name) = next {
        let id = normalize_theme_id(&name).context("invalid palette id")?;
        if let Some(builtin) = ThemeName::parse(&id) {
            base = Theme::preset(builtin);
            break;
        }
        if !seen.insert(id.clone()) {
            bail!("cyclic palette reference: {id}");
        }
        let source = read_theme_file(&path.with_file_name(format!("{id}.toml")))?;
        next = source.palette.clone();
        sources.push(source);
    }
    base.skin = file.skin()?;
    for source in sources.iter().rev().chain(std::iter::once(&file)) {
        source.apply_colors(&mut base)?;
    }
    Ok((file, base))
}

fn read_theme_file(path: &Path) -> Result<ThemeFile> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read theme file {}", path.display()))?;
    let file: ThemeFile = toml::from_str(&text)
        .with_context(|| format!("failed to parse theme file {}", path.display()))?;
    Ok(file)
}

impl ThemeFile {
    fn skin(&self) -> Result<Skin> {
        let name = self.skin.as_deref().unwrap_or("default");
        let base = Skin::parse(name).with_context(|| format!("unknown skin: {name}"))?;
        Ok(Skin {
            workspace: base.workspace,
            frame_style: parse_optional_enum(
                self.frame_style.as_deref(),
                "frame_style",
                "none, square, or rounded",
                FrameStyle::parse,
            )?
            .unwrap_or(base.frame_style),
            transcript_style: parse_optional_enum(
                self.transcript_style.as_deref(),
                "transcript_style",
                "classic or cards",
                TranscriptStyle::parse,
            )?
            .unwrap_or(base.transcript_style),
            separator_style: parse_optional_enum(
                self.separator_style.as_deref(),
                "separator_style",
                "dot or space",
                SeparatorStyle::parse,
            )?
            .unwrap_or(base.separator_style),
            meter_style: parse_optional_enum(
                self.meter_style.as_deref(),
                "meter_style",
                "block or hairline",
                MeterStyle::parse,
            )?
            .unwrap_or(base.meter_style),
            composer_layout: parse_optional_enum(
                self.composer_layout.as_deref(),
                "composer_layout",
                "standard or compact",
                ComposerLayout::parse,
            )?
            .unwrap_or(base.composer_layout),
            spinner_style: parse_optional_enum(
                self.spinner_style.as_deref(),
                "spinner_style",
                "scanner or ripple",
                SpinnerStyle::parse,
            )?
            .unwrap_or(base.spinner_style),
        })
    }

    fn apply_colors(&self, theme: &mut Theme) -> Result<()> {
        use super::theme::PaletteEffect;
        match &mut theme.effect {
            PaletteEffect::Static => (),
            PaletteEffect::Plain {
                surface,
                element,
                elevated,
            } => {
                *surface &= self.surface_bg.is_none();
                *element &= self.element_bg.is_none();
                *elevated &= self.elevated_bg.is_none();
            }
            PaletteEffect::Rainbow {
                accent,
                user,
                assistant,
                approval,
                notice,
                border,
            } => {
                *accent &= self.accent.is_none();
                *user &= self.user.is_none();
                *assistant &= self.assistant.is_none();
                *approval &= self.approval.is_none();
                *notice &= self.notice.is_none();
                *border &= self.border.is_none();
            }
        }
        let base = theme.palette;
        theme.palette = Palette {
            composer_accent: parse_optional_color(
                self.composer.accent.as_deref(),
                "composer.accent",
            )?
            .or(base.composer_accent),
            sidebar_title: parse_optional_color(self.sidebar.title.as_deref(), "sidebar.title")?
                .or(base.sidebar_title),
            root_bg: parse_optional_color(self.root_bg.as_deref(), "root_bg")?
                .unwrap_or(base.root_bg),
            surface_bg: parse_optional_color(self.surface_bg.as_deref(), "surface_bg")?
                .unwrap_or(base.surface_bg),
            element_bg: parse_optional_color(self.element_bg.as_deref(), "element_bg")?
                .unwrap_or(base.element_bg),
            elevated_bg: parse_optional_color(self.elevated_bg.as_deref(), "elevated_bg")?
                .unwrap_or(base.elevated_bg),
            light: self.light.unwrap_or(base.light),
            border: parse_optional_color(self.border.as_deref(), "border")?.unwrap_or(base.border),
            text: parse_optional_color(self.text.as_deref(), "text")?.unwrap_or(base.text),
            muted_text: parse_optional_color(self.muted_text.as_deref(), "muted_text")?
                .unwrap_or(base.muted_text),
            dim_text: parse_optional_color(self.dim_text.as_deref(), "dim_text")?
                .unwrap_or(base.dim_text),
            on_accent: parse_optional_color(self.on_accent.as_deref(), "on_accent")?
                .unwrap_or(base.on_accent),
            accent: parse_optional_color(self.accent.as_deref(), "accent")?.unwrap_or(base.accent),
            assistant: parse_optional_color(self.assistant.as_deref(), "assistant")?
                .unwrap_or(base.assistant),
            user: parse_optional_color(self.user.as_deref(), "user")?.unwrap_or(base.user),
            success: parse_optional_color(self.success.as_deref(), "success")?
                .unwrap_or(base.success),
            warning: parse_optional_color(self.warning.as_deref(), "warning")?
                .unwrap_or(base.warning),
            error: parse_optional_color(self.error.as_deref(), "error")?.unwrap_or(base.error),
            approval: parse_optional_color(self.approval.as_deref(), "approval")?
                .unwrap_or(base.approval),
            notice: parse_optional_color(self.notice.as_deref(), "notice")?.unwrap_or(base.notice),
            fake: parse_optional_color(self.fake.as_deref(), "fake")?.unwrap_or(base.fake),
            diff_add_bg: parse_optional_color(self.diff_add_bg.as_deref(), "diff_add_bg")?
                .unwrap_or(base.diff_add_bg),
            diff_delete_bg: parse_optional_color(self.diff_delete_bg.as_deref(), "diff_delete_bg")?
                .unwrap_or(base.diff_delete_bg),
            diff_hunk_bg: parse_optional_color(self.diff_hunk_bg.as_deref(), "diff_hunk_bg")?
                .unwrap_or(base.diff_hunk_bg),
        };
        Ok(())
    }
}

const COLOR_SYNTAX: &str = "expected #RRGGBB, #RGB, or \"default\"";

fn parse_optional_enum<T>(
    value: Option<&str>,
    field: &str,
    expected: &str,
    parse: fn(&str) -> Option<T>,
) -> Result<Option<T>> {
    match value {
        None => Ok(None),
        Some(raw) => parse(raw)
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("invalid {field}: {raw} (expected {expected})")),
    }
}

fn parse_optional_color(value: Option<&str>, field: &str) -> Result<Option<Color>> {
    match value {
        None => Ok(None),
        Some(raw) => parse_color(raw)
            .with_context(|| format!("invalid color for {field}: {raw}"))
            .map(Some),
    }
}

/// `"default"` 把这一槽位交给终端：文字后面是 SGR 49，文字本身是 SGR 39。
fn parse_color(value: &str) -> Result<Color> {
    let raw = value.trim();
    if raw.eq_ignore_ascii_case("default") {
        return Ok(Color::Reset);
    }
    parse_hex_color(raw)
}

fn parse_hex_color(value: &str) -> Result<Color> {
    let raw = value.trim();
    let hex = raw
        .strip_prefix('#')
        .ok_or_else(|| anyhow::anyhow!(COLOR_SYNTAX))?;
    let (r, g, b) = match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16)? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16)? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16)? * 17;
            (r, g, b)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16)?;
            let g = u8::from_str_radix(&hex[2..4], 16)?;
            let b = u8::from_str_radix(&hex[4..6], 16)?;
            (r, g, b)
        }
        _ => bail!(COLOR_SYNTAX),
    };
    Ok(Color::Rgb(r, g, b))
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/theme_file/theme_file_integration_tests.rs"]
mod integration_tests;

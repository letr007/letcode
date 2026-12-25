use super::*;

fn temp_prefs_dir(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "letcode-theme-file-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time ok")
            .as_nanos()
    ));
    fs::create_dir_all(themes_dir(&base)).expect("create themes dir");
    base
}

#[test]
fn default_leaves_a_slot_to_the_terminal() {
    let prefs = temp_prefs_dir("default-color");
    fs::write(
        theme_file_path(&prefs, "translucent"),
        r##"
                root_bg = "default"
                element_bg = "Default"
                accent = "#010203"
            "##,
    )
    .expect("write theme");

    let theme = load_custom_theme(&prefs, "translucent").expect("load theme");

    assert_eq!(theme.root_bg, Color::Reset);
    assert_eq!(theme.element_bg, Color::Reset);
    assert_eq!(theme.accent, Color::Rgb(0x01, 0x02, 0x03));
    assert!(!theme.paints_panels());
}

#[test]
fn discovered_ids_load_the_discovered_file() {
    let prefs = temp_prefs_dir("discover-roundtrip");
    fs::write(
        theme_file_path(&prefs, "tokyo-night"),
        r##"label = "Mine"
accent = "#010203""##,
    )
    .expect("write theme");

    let ids = discover_custom_themes(&prefs)
        .into_iter()
        .map(|theme| theme.id)
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["tokyo-night"]);

    let theme = load_custom_theme(&prefs, "tokyo-night").expect("load discovered theme");
    assert_eq!(theme.accent, Color::Rgb(0x01, 0x02, 0x03));
}

#[test]
fn unknown_color_values_name_their_field() {
    let prefs = temp_prefs_dir("bad-color");
    fs::write(
        theme_file_path(&prefs, "translucent"),
        r##"muted_text = "defaults""##,
    )
    .expect("write theme");

    let error = load_custom_theme(&prefs, "translucent").expect_err("reject unknown value");

    assert!(format!("{error:#}").contains("muted_text"), "{error:#}");
}

#[test]
fn ensure_bundled_themes_seeds_missing_only() {
    let prefs = temp_prefs_dir("bundled");
    ensure_bundled_themes(&prefs);

    let anthropic_path = theme_file_path(&prefs, "anthropic");
    assert!(anthropic_path.exists());
    assert_eq!(
        load_custom_theme(&prefs, "anthropic")
            .expect("load anthropic")
            .accent,
        Color::Rgb(0xd9, 0x77, 0x57)
    );

    fs::write(&anthropic_path, r##"accent = "#010203""##).expect("edit anthropic");
    ensure_bundled_themes(&prefs);
    assert_eq!(
        load_custom_theme(&prefs, "anthropic")
            .expect("reload anthropic")
            .accent,
        Color::Rgb(0x01, 0x02, 0x03)
    );

    let ids = discover_custom_themes(&prefs)
        .into_iter()
        .map(|theme| theme.id)
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        vec![
            "anthropic",
            "catppuccin-frappe",
            "catppuccin-latte",
            "catppuccin-macchiato",
            "catppuccin-mocha",
            "github-dark",
            "github-light",
            "gruvbox-light",
            "matrix",
            "tidy",
            "tokyonight-day",
            "tokyonight-moon",
            "tokyonight-night",
            "tokyonight-storm",
        ]
    );

    let tidy = load_custom_theme(&prefs, "tidy").expect("load bundled tidy");
    assert!(!tidy.paints_panels());
    assert_eq!(tidy.root_bg, Color::Reset);
    assert_eq!(tidy.accent, Color::Rgb(0x4f, 0xd6, 0xbe));
    assert_eq!(tidy.frame_style, FrameStyle::Rounded);
    assert_eq!(tidy.transcript_style, TranscriptStyle::Cards);
    assert_eq!(tidy.separator_style, SeparatorStyle::Space);
    assert_eq!(tidy.meter_style, MeterStyle::Hairline);
    assert_eq!(tidy.composer_layout, ComposerLayout::Compact);
    assert_eq!(tidy.spinner_style, SpinnerStyle::Ripple);
}

#[test]
fn theme_file_parses_optional_visual_capabilities_orthogonally() {
    let prefs = temp_prefs_dir("capabilities");
    fs::write(
        theme_file_path(&prefs, "rounded-standard"),
        r##"
            label = "Rounded Standard"
            frame_style = "rounded"
            transcript_style = "cards"
            separator_style = "space"
            meter_style = "hairline"
            spinner_style = "ripple"
        "##,
    )
    .expect("write theme");
    fs::write(
        theme_file_path(&prefs, "square-compact"),
        r##"
            frame_style = "square"
            composer_layout = "compact"
        "##,
    )
    .expect("write theme");

    let rounded = load_custom_theme(&prefs, "rounded-standard").expect("load rounded-standard");
    assert_eq!(rounded.frame_style, FrameStyle::Rounded);
    assert_eq!(rounded.transcript_style, TranscriptStyle::Cards);
    assert_eq!(rounded.separator_style, SeparatorStyle::Space);
    assert_eq!(rounded.meter_style, MeterStyle::Hairline);
    assert_eq!(rounded.composer_layout, ComposerLayout::Standard);
    assert_eq!(rounded.spinner_style, SpinnerStyle::Ripple);

    let compact = load_custom_theme(&prefs, "square-compact").expect("load square-compact");
    assert_eq!(compact.frame_style, FrameStyle::Square);
    assert_eq!(compact.transcript_style, TranscriptStyle::Classic);
    assert_eq!(compact.separator_style, SeparatorStyle::Dot);
    assert_eq!(compact.meter_style, MeterStyle::Block);
    assert_eq!(compact.composer_layout, ComposerLayout::Compact);
    assert_eq!(compact.spinner_style, SpinnerStyle::Scanner);
}

#[test]
fn theme_file_defaults_preserve_v038_capabilities_when_omitted() {
    let prefs = temp_prefs_dir("defaults");
    fs::write(
        theme_file_path(&prefs, "minimal"),
        r##"accent = "#112233""##,
    )
    .expect("write theme");

    let theme = load_custom_theme(&prefs, "minimal").expect("load theme");
    assert_eq!(theme.frame_style, FrameStyle::None);
    assert_eq!(theme.transcript_style, TranscriptStyle::Classic);
    assert_eq!(theme.separator_style, SeparatorStyle::Dot);
    assert_eq!(theme.meter_style, MeterStyle::Block);
    assert_eq!(theme.composer_layout, ComposerLayout::Standard);
    assert_eq!(theme.spinner_style, SpinnerStyle::Scanner);
}

#[test]
fn invalid_capability_values_name_their_field() {
    let prefs = temp_prefs_dir("bad-capabilities");
    for (field, value) in [
        ("frame_style", "double"),
        ("transcript_style", "bubbles"),
        ("separator_style", "pipe"),
        ("meter_style", "dotted"),
        ("composer_layout", "floating"),
        ("spinner_style", "orbit"),
    ] {
        let id = format!("bad-{field}");
        fs::write(
            theme_file_path(&prefs, &id),
            format!(r##"{field} = "{value}""##),
        )
        .expect("write invalid theme");
        let error = load_custom_theme(&prefs, &id).expect_err("reject invalid capability");
        assert!(format!("{error:#}").contains(field), "{error:#}");
    }
}

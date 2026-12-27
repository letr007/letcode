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
            "folio",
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
    assert_eq!(tidy.skin.frame_style, FrameStyle::Rounded);
    assert_eq!(tidy.skin.transcript_style, TranscriptStyle::Cards);
    assert_eq!(tidy.skin.separator_style, SeparatorStyle::Space);
    assert_eq!(tidy.skin.meter_style, MeterStyle::Hairline);
    assert_eq!(tidy.skin.composer_layout, ComposerLayout::Compact);
    assert_eq!(tidy.skin.spinner_style, SpinnerStyle::Ripple);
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
    assert_eq!(rounded.skin.frame_style, FrameStyle::Rounded);
    assert_eq!(rounded.skin.transcript_style, TranscriptStyle::Cards);
    assert_eq!(rounded.skin.separator_style, SeparatorStyle::Space);
    assert_eq!(rounded.skin.meter_style, MeterStyle::Hairline);
    assert_eq!(rounded.skin.composer_layout, ComposerLayout::Standard);
    assert_eq!(rounded.skin.spinner_style, SpinnerStyle::Ripple);

    let compact = load_custom_theme(&prefs, "square-compact").expect("load square-compact");
    assert_eq!(compact.skin.frame_style, FrameStyle::Square);
    assert_eq!(compact.skin.transcript_style, TranscriptStyle::Classic);
    assert_eq!(compact.skin.separator_style, SeparatorStyle::Dot);
    assert_eq!(compact.skin.meter_style, MeterStyle::Block);
    assert_eq!(compact.skin.composer_layout, ComposerLayout::Compact);
    assert_eq!(compact.skin.spinner_style, SpinnerStyle::Scanner);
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
    assert_eq!(theme.skin.frame_style, FrameStyle::None);
    assert_eq!(theme.skin.transcript_style, TranscriptStyle::Classic);
    assert_eq!(theme.skin.separator_style, SeparatorStyle::Dot);
    assert_eq!(theme.skin.meter_style, MeterStyle::Block);
    assert_eq!(theme.skin.composer_layout, ComposerLayout::Standard);
    assert_eq!(theme.skin.spinner_style, SpinnerStyle::Scanner);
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

#[test]
fn palette_references_carry_only_colors_and_keep_local_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path();
    ensure_bundled_themes(prefs);
    let path = theme_file_path(prefs, "reading");
    fs::write(&path, "palette = 'tidy'\n").unwrap();
    let plain = load_custom_theme(prefs, "reading").unwrap();
    assert_eq!(plain.skin, Skin::DEFAULT);
    assert_eq!(
        plain.palette,
        load_custom_theme(prefs, "tidy").unwrap().palette
    );

    fs::write(&path, "skin = 'tidy'\npalette = 'github-light'\n[composer]\naccent = '#abc'\n[sidebar]\ntitle = '#123'\n").unwrap();
    let light = load_custom_theme(prefs, "reading").unwrap();
    assert_eq!(light.skin, Skin::TIDY);
    assert!(light.light);
    assert_eq!(light.composer_accent, Some(Color::Rgb(170, 187, 204)));
    assert_eq!(light.sidebar_title, Some(Color::Rgb(17, 34, 51)));
    assert_eq!(
        light.accent,
        load_custom_theme(prefs, "github-light").unwrap().accent
    );

    fs::write(
        &path,
        "skin = 'wireframe'\npalette = 'rainbow'\naccent = '#fed'\n",
    )
    .unwrap();
    let rainbow = load_custom_theme(prefs, "reading").unwrap();
    let a = rainbow.resolve(0, None);
    let b = rainbow.resolve(3, None);
    assert_eq!(a.skin, Skin::WIREFRAME);
    assert_eq!(a.accent, Color::Rgb(255, 238, 221));
    assert_eq!(a.accent, b.accent);
    assert_ne!(a.user, b.user);
}

#[test]
fn invalid_combinations_do_not_enter_theme_picker() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path();
    fs::create_dir(themes_dir(prefs)).unwrap();
    for (id, content) in [
        ("a", "palette = 'b'"),
        ("b", "palette = 'a'"),
        ("bad", "skin = 'unknown'"),
        ("external", "palette = '../other'"),
    ] {
        fs::write(theme_file_path(prefs, id), content).unwrap();
    }
    assert!(discover_custom_themes(prefs).is_empty());
    assert!(load_custom_theme(prefs, "a").is_err());
}

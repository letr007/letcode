use super::*;

fn vars<'a>(values: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        values
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
    }
}

#[test]
fn automatic_selection_prefers_kitty_when_both_are_available() {
    let mode = GraphicsMode::from_override(None);
    let mut capabilities = TerminalCapabilities::default();
    assert_eq!(mode.select_protocol(&capabilities), None);
    capabilities.sixel = true;
    assert_eq!(mode.select_protocol(&capabilities), Some(Protocol::Sixel));
    capabilities.kitty = true;
    assert_eq!(mode.select_protocol(&capabilities), Some(Protocol::Kitty));
}

#[test]
fn explicit_graphics_modes_skip_protocol_queries_and_override_capabilities() {
    let both = TerminalCapabilities {
        kitty: true,
        sixel: true,
        ..Default::default()
    };
    for (value, expected) in [
        (" Kitty ", Some(Protocol::Kitty)),
        ("sixel", Some(Protocol::Sixel)),
        ("off", None),
    ] {
        let mode = GraphicsMode::from_override(Some(value));
        assert!(!mode.probe_request().graphics);
        assert_eq!(mode.select_protocol(&both), expected);
        assert_eq!(
            mode.select_protocol(&TerminalCapabilities::default()),
            expected
        );
    }
}

#[test]
fn only_windows_terminal_uses_its_virtual_sixel_grid() {
    let wt = vars(&[("WT_SESSION", "id")]);
    let measured = Some((9, 18));
    assert_eq!(
        resolve_size(Protocol::Sixel, measured, &wt, || None),
        Some((10, 20))
    );
    assert_eq!(
        resolve_size(Protocol::Kitty, measured, wt, || None),
        measured
    );
    for marker in [("TMUX", "socket"), ("TERM_PROGRAM", "vscode")] {
        let env = [("WT_SESSION", "id"), marker];
        assert_eq!(
            resolve_size(Protocol::Sixel, measured, vars(&env), || None),
            measured
        );
    }
}

#[test]
fn window_pixels_are_divided_by_current_columns_and_rows() {
    let size = |columns, rows, width, height| {
        resolve_size(Protocol::Kitty, None, vars(&[]), || {
            Some(WindowSize {
                columns,
                rows,
                width,
                height,
            })
        })
    };
    assert_eq!(size(80, 24, 720, 432), Some((9, 18)));
    assert_eq!(size(120, 30, 1441, 720), Some((12, 24)));
    assert_eq!(size(0, 24, 720, 432), None);
    assert_eq!(size(80, 0, 720, 432), None);
    assert_eq!(size(80, 24, 0, 432), None);
    assert_eq!(size(80, 24, 720, 1), None);
}

#[test]
fn cell_override_requires_two_positive_dimensions() {
    let size = |value: &str| {
        let env = [("WT_SESSION", "id"), ("LETCODE_CELL_SIZE", value)];
        resolve_size(Protocol::Sixel, Some((9, 18)), vars(&env), || None)
    };
    assert_eq!(size("11x23"), Some((11, 23)));
    for value in ["", "0x18", "9x0", "9x-1", "9x65536", "9x18x2"] {
        assert_eq!(size(value), None);
    }
}

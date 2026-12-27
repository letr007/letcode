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
fn recognizes_direct_terminals_but_not_inherited_markers() {
    for marker in [
        ("TERM_PROGRAM", "Ghostty"),
        ("TERM", "xterm-ghostty"),
        ("TERM", "xterm-kitty"),
        ("KITTY_WINDOW_ID", "3"),
    ] {
        assert_eq!(protocol_from_env(vars(&[marker])), Some(Protocol::Kitty));
    }
    assert_eq!(protocol_from_env(vars(&[("TERM", "xterm-256color")])), None);
    for marker in [
        ("TERM", "dumb"),
        ("TERM", "screen-256color"),
        ("TMUX", "socket"),
        ("TERM_PROGRAM", "vscode"),
    ] {
        assert_eq!(
            protocol_from_env(vars(&[marker, ("WT_SESSION", "id")])),
            None
        );
    }
}

#[test]
fn graphics_override_precedes_detection() {
    for (value, expected) in [
        ("kitty", Some(Protocol::Kitty)),
        ("sixel", Some(Protocol::Sixel)),
        ("off", None),
    ] {
        let env = [("TERM", "xterm-kitty"), ("LETCODE_GRAPHICS", value)];
        assert_eq!(protocol_from_env(vars(&env)), expected);
    }
}

#[test]
fn only_windows_terminal_uses_its_virtual_sixel_grid() {
    let wt = vars(&[("WT_SESSION", "id")]);
    assert_eq!(protocol_from_env(&wt), Some(Protocol::Sixel));
    assert_eq!(resolve_size(Protocol::Sixel, &wt, || None), Some((10, 20)));
    assert_eq!(resolve_size(Protocol::Kitty, wt, || None), None);
    assert_eq!(resolve_size(Protocol::Sixel, vars(&[]), || None), None);
}

#[test]
fn window_pixels_are_divided_by_current_columns_and_rows() {
    let size = |columns, rows, width, height| {
        resolve_size(Protocol::Kitty, vars(&[]), || {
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
        resolve_size(Protocol::Sixel, vars(&env), || None)
    };
    assert_eq!(size("11x23"), Some((11, 23)));
    for value in ["", "0x18", "9x0", "9x-1", "9x65536", "9x18x2"] {
        assert_eq!(size(value), None);
    }
}

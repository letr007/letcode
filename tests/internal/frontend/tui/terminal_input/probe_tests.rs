use super::*;

fn full_probe() -> Probe {
    Probe::new(TerminalProbeRequest {
        graphics: true,
        cell_size: true,
    })
}

#[test]
fn fragmented_replies_preserve_input_and_report_both_protocols() {
    let mut probe = full_probe();
    let bytes = b"x\x1b]11;rgb:11/22/33\x07\x1b[A\x1b[6;18;9t\x1b_Gi=31;OK\x1b\\\x1b[?62;4;22cy";
    let mut input = bytes.to_vec();
    let mut replies = Vec::new();
    for end in 1..=bytes.len() {
        probe.scan(&bytes[..end], |range| replies.push(range));
    }
    for range in replies.into_iter().rev() {
        input.drain(range);
    }
    assert_eq!(input, b"x\x1b[Ay");
    assert_eq!(probe.result.background, Some((17, 34, 51)));
    assert_eq!(probe.result.cell_size, Some((9, 18)));
    assert!(probe.result.kitty && probe.result.sixel);
}

#[test]
fn early_device_attributes_leave_other_queries_pending() {
    let mut probe = full_probe();
    let mut bytes = b"\x1b[?61;4c".to_vec();
    assert!(!probe.scan(&bytes, |_| {}));
    assert!(probe.result.sixel);
    bytes.extend_from_slice(b"\x1b]11;rgb:0/0/0\x1b\\");
    assert!(!probe.scan(&bytes, |_| {}));
    bytes.extend_from_slice(b"\x1b[6;20;10t");
    assert!(!probe.scan(&bytes, |_| {}));
    bytes.extend_from_slice(b"\x1b_Gi=31;OK\x1b\\");
    assert!(probe.scan(&bytes, |_| {}));
    assert_eq!(probe.result.background, Some((0, 0, 0)));
    assert_eq!(probe.result.cell_size, Some((10, 20)));
    assert!(probe.result.kitty && probe.result.sixel);
}

#[test]
fn only_positive_replies_confirm_graphics_support() {
    for (reply, kitty, sixel) in [
        ("\x1b_Gi=31;OK\x1b\\", true, false),
        ("\x1b[?61;4;6;14;42c", false, true),
        ("\x1b_Gi=31;EINVAL\x1b\\\x1b[?62;4c", false, true),
        ("\x1b[?64;14;24;42c", false, false),
        ("\x1b_Gi=3;OK\x1b\\\x1b[?1;2c", false, false),
        ("\x1b[?62;4", false, false),
        ("", false, false),
    ] {
        let mut probe = full_probe();
        probe.scan(reply.as_bytes(), |_| {});
        assert_eq!(
            (probe.result.kitty, probe.result.sixel),
            (kitty, sixel),
            "{reply:?}"
        );
    }
}

#[test]
fn background_only_does_not_wait_for_graphics_or_size() {
    let mut probe = Probe::new(TerminalProbeRequest {
        graphics: false,
        cell_size: false,
    });
    assert_eq!(probe.query(), BACKGROUND);
    assert!(probe.scan(b"\x1b]11;rgb:0/0/0\x1b\\", |_| {}));
}

#[cfg(unix)]
#[test]
fn bracketed_paste_during_probe_is_delivered_as_one_event() {
    let mut input = TerminalInput::new().unwrap();
    let mut probe = full_probe();
    let first = b"\x1b[200~\x1b[?62;4c";
    assert!(!probe.scan(first, |_| panic!("paste consumed as reply")));
    input.replay(first);
    input.replay(b"abc\x1b[201~");
    assert_eq!(
        input.read(Duration::ZERO).unwrap(),
        Some(crossterm::event::Event::Paste("\x1b[?62;4cabc".to_string()))
    );
    assert!(input.paste.is_none());
}

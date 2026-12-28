pub type Rgb = (u8, u8, u8);

const REPLY_PREFIX: &[u8] = b"\x1b]11;";

pub(super) fn parse_reply(bytes: &[u8]) -> Option<Rgb> {
    let start = bytes
        .windows(REPLY_PREFIX.len())
        .position(|window| window == REPLY_PREFIX)?
        + REPLY_PREFIX.len();
    let payload = &bytes[start..];
    let end = osc_payload_end(payload)?;
    parse_color_spec(std::str::from_utf8(&payload[..end]).ok()?)
}

fn osc_payload_end(bytes: &[u8]) -> Option<usize> {
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            0x07 => return Some(index),
            0x1b if bytes.get(index + 1) == Some(&b'\\') => return Some(index),
            _ => index += 1,
        }
    }
    None
}

fn parse_color_spec(spec: &str) -> Option<Rgb> {
    let (kind, values) = spec.trim().split_once(':')?;
    let kind = kind.to_ascii_lowercase();
    if kind != "rgb" && kind != "rgba" {
        return None;
    }

    let mut parts = values.split('/');
    let red = parse_component(parts.next()?)?;
    let green = parse_component(parts.next()?)?;
    let blue = parse_component(parts.next()?)?;
    if kind == "rgba" {
        parse_component(parts.next()?)?;
    }
    parts.next().is_none().then_some((red, green, blue))
}

/// 分量是 1–4 位十六进制，按自身位宽归一到 8 位。
fn parse_component(component: &str) -> Option<u8> {
    if !(1..=4).contains(&component.len()) {
        return None;
    }
    let value = u32::from(u16::from_str_radix(component, 16).ok()?);
    let maximum = (1_u32 << (component.len() * 4)) - 1;
    Some((value * u32::from(u8::MAX) / maximum) as u8)
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/terminal_bg/terminal_bg_tests.rs"]
mod tests;

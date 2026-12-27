use std::io::{self, Write};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::RgbaImage;
use ratatui::layout::Rect;

pub(super) fn upload(out: &mut impl Write, id: u32, image: &RgbaImage) -> io::Result<()> {
    const PAYLOAD: usize = 4096;
    let (width, height) = image.dimensions();
    let chunks = image.as_raw().chunks(PAYLOAD / 4 * 3);
    let count = chunks.len();
    let mut data = String::with_capacity(PAYLOAD);
    for (index, chunk) in chunks.enumerate() {
        data.clear();
        STANDARD.encode_string(chunk, &mut data);
        out.write_all(b"\x1b_G")?;
        if index == 0 {
            write!(out, "a=t,f=32,t=d,i={id},s={width},v={height},")?;
        }
        let more = u8::from(index + 1 < count);
        write!(out, "q=2,m={more};{data}\x1b\\")?;
    }
    Ok(())
}

pub(super) fn place(
    out: &mut impl Write,
    id: u32,
    placement: u32,
    area: Rect,
    (x, y, w, h): (u32, u32, u32, u32),
) -> io::Result<()> {
    write!(
        out,
        "\x1b7\x1b[{};{}H\x1b_Ga=p,i={id},p={placement},x={x},y={y},w={w},h={h},c={},r={},C=1,q=2\x1b\\\x1b8",
        area.y + 1,
        area.x + 1,
        area.width,
        area.height
    )
}

pub(super) fn remove(out: &mut impl Write, id: u32, placement: u32) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=i,i={id},p={placement},q=2\x1b\\")
}

pub(super) fn release(out: &mut impl Write, id: u32) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\")
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/kitty_tests.rs"]
mod tests;

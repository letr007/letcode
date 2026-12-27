use std::io::{self, Write};

use image::RgbaImage;
use ratatui::layout::Rect;

pub(super) fn draw(
    out: &mut impl Write,
    area: Rect,
    image: &RgbaImage,
    (x, y, width, height): (u32, u32, u32, u32),
) -> io::Result<()> {
    write!(
        out,
        "\x1b7\x1b[{};{}H\x1bP7;1;0q\"1;1;{width};{height}",
        area.y + 1,
        area.x + 1
    )?;

    // 固定色号，避免共享调色板的终端改变已绘制图片的颜色。
    let mut defined = [false; 216];
    let mut planes: [Vec<(u32, u8)>; 216] = std::array::from_fn(|_| Vec::new());
    let mut data = Vec::new();
    let mut row = 0;
    for top in (0..height).step_by(6) {
        for col in 0..width {
            for bit in 0..6.min(height - top) {
                let [r, g, b, a] = image.get_pixel(x + col, y + top + bit).0;
                if a < 128 {
                    continue;
                }
                let [r, g, b] = [r, g, b].map(|v| (usize::from(v) + 25) / 51);
                let plane = &mut planes[36 * r + 6 * g + b];
                match plane.last_mut() {
                    Some((last, mask)) if *last == col => *mask |= 1 << bit,
                    _ => plane.push((col, 1 << bit)),
                }
            }
        }

        data.clear();
        for (color, plane) in planes.iter_mut().enumerate() {
            if plane.is_empty() {
                continue;
            }
            if !data.is_empty() {
                data.push(b'$');
            }
            while row < top {
                data.push(b'-');
                row += 6;
            }
            if !defined[color] {
                let [r, g, b] = [color / 36, color / 6 % 6, color % 6].map(|v| v * 20);
                write!(data, "#{color};2;{r};{g};{b}")?;
                defined[color] = true;
            }
            write!(data, "#{color}")?;
            let mut cursor = 0;
            for run in plane.chunk_by(|a, b| a.0 + 1 == b.0 && a.1 == b.1) {
                let (start, mask) = run[0];
                repeat(&mut data, b'?', start - cursor)?;
                repeat(&mut data, b'?' + mask, run.len() as u32)?;
                cursor = start + run.len() as u32;
            }
            plane.clear();
        }
        out.write_all(&data)?;
    }
    out.write_all(b"\x1b\\\x1b8")
}

fn repeat(data: &mut Vec<u8>, byte: u8, mut count: u32) -> io::Result<()> {
    while count >= 4 {
        let n = count.min(255);
        write!(data, "!{n}")?;
        data.push(byte);
        count -= n;
    }
    data.resize(data.len() + count as usize, byte);
    Ok(())
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/sixel_tests.rs"]
mod tests;

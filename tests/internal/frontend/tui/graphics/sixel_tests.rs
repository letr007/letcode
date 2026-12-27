use super::*;
use image::Rgba;

#[test]
fn draw_crops_to_source_and_leaves_unset_pixels_transparent() {
    let mut image = RgbaImage::from_pixel(4, 9, Rgba([255, 255, 255, 255]));
    for y in 1..=7 {
        image.put_pixel(1, y, Rgba([255, 0, 0, 255]));
        image.put_pixel(2, y, Rgba([0, 255, 0, 0]));
    }
    image.put_pixel(1, 2, Rgba([0, 0, 255, 255]));
    image.put_pixel(2, 6, Rgba([0, 0, 255, 255]));

    let mut out = Vec::new();
    draw(&mut out, Rect::new(4, 2, 1, 1), &image, (1, 1, 2, 7)).unwrap();
    assert_eq!(
        out,
        b"\x1b7\x1b[3;5H\x1bP7;1;0q\"1;1;2;7#5;2;0;0;100#5A_$#180;2;100;0;0#180|-#180@\x1b\\\x1b8"
    );
}

#[test]
fn draw_splits_long_runs_and_advances_only_to_visible_bands() {
    let mut image = RgbaImage::new(265, 18);
    for x in 6..265 {
        for y in 6..12 {
            image.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let mut out = Vec::new();
    draw(&mut out, Rect::new(0, 0, 27, 1), &image, (0, 0, 265, 18)).unwrap();
    assert_eq!(
        out,
        b"\x1b7\x1b[1;1H\x1bP7;1;0q\"1;1;265;18-#0;2;0;0;0#0!6?!255~!4~\x1b\\\x1b8"
    );
}

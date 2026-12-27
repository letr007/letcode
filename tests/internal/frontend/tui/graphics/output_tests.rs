use super::*;
use crate::frontend::tui::Paint;
use crate::projection::user_content::UserAttachment;
use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
use ratatui::{Terminal, backend::TestBackend};
use std::time::{Duration, Instant};

#[test]
fn clipped_preview_reuses_uploaded_image_and_removal_restores_background() {
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&[255; 4 * 4 * 3], 4, 3, ColorType::Rgba8.into())
        .unwrap();
    let attachment = UserAttachment::from_bytes("image.png", "image/png", &png);
    for protocol in [Protocol::Kitty, Protocol::Sixel] {
        let mut graphics = Graphics::new(&std::env::current_dir().unwrap());
        graphics.protocol = Some(protocol);
        graphics.cache.begin_frame((10, 20));
        let mut terminal = Terminal::new(TestBackend::new(20, 8)).unwrap();
        let mut composition = FrameComposition::default();
        let frame = terminal
            .draw(|frame| {
                let mut paint = Paint::new(frame, &mut composition).with_cache(&mut graphics.cache);
                paint.image(&attachment, Rect::new(2, 1, 8, 3), (8, 3), (0, 0));
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while graphics.cache.find(&attachment.id, (8, 3)).is_none() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
            graphics.cache.begin_frame((10, 20));
        }
        let mut bytes = Vec::new();
        graphics
            .commit(&mut bytes, graphics.plan(&composition, frame.buffer))
            .unwrap();
        assert!(!bytes.is_empty());
        bytes.clear();
        graphics
            .commit(&mut bytes, graphics.plan(&composition, frame.buffer))
            .unwrap();
        assert!(bytes.is_empty());
        let frame = terminal
            .draw(|frame| {
                let mut paint = Paint::new(frame, &mut composition);
                paint.image(&attachment, Rect::new(2, 1, 8, 2), (8, 3), (0, 1));
                paint.clear(Rect::new(2, 1, 2, 2));
            })
            .unwrap();
        let cropped = graphics.plan(&composition, frame.buffer);
        assert_eq!(cropped.tiles[0].source, (20, 20, 60, 40));
        graphics.commit(&mut bytes, cropped).unwrap();
        let output = String::from_utf8(bytes).unwrap();
        if protocol == Protocol::Kitty {
            assert!(output.contains("a=p,"));
            assert!(!output.contains("a=t,"));
        } else {
            assert!(output.contains("\"1;1;60;40"));
        }
        let empty = FrameComposition::default();
        let plan = graphics.plan(&empty, frame.buffer);
        if protocol == Protocol::Sixel {
            assert_eq!(plan.restore.len(), 12);
        }
        let mut removed = Vec::new();
        graphics.commit(&mut removed, plan).unwrap();
        if protocol == Protocol::Kitty {
            assert!(String::from_utf8(removed).unwrap().contains("a=d,d=i"));
        }
    }
}

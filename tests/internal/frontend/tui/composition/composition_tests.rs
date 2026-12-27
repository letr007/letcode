use super::*;
use crate::frontend::tui::{
    transcript_ratatui::collect_hyperlink_cells,
    transcript_render::{Interaction, Line, Span},
};
use ratatui::{Terminal, backend::TestBackend, style::Style};

#[test]
fn nested_opaque_areas_preserve_visible_source_coordinates_without_overlap() {
    let mut composition = FrameComposition::default();
    let mut terminal = Terminal::new(TestBackend::new(12, 8)).unwrap();
    let image = UserAttachment::from_bytes("screen", "image/png", &[]);
    let covers = [Rect::new(3, 2, 5, 2), Rect::new(6, 1, 3, 4)];
    terminal
        .draw(|frame| {
            let mut paint = Paint::new(frame, &mut composition);
            paint.image(&image, Rect::new(1, 0, 11, 6), (11, 10), (0, 4));
            for area in covers {
                paint.clear(area);
            }
        })
        .unwrap();
    for y in 0..6 {
        for x in 1..12 {
            let point = (x, y).into();
            let mut images = composition
                .images
                .iter()
                .filter(|image| image.area.contains(point));
            if !covers.iter().any(|area| area.contains(point)) {
                let tile = images.next().unwrap();
                assert_eq!(tile.offset, (tile.area.x - 1, tile.area.y + 4));
                assert_eq!(tile.size, (11, 10));
            }
            assert!(images.next().is_none());
        }
    }
    terminal
        .draw(|frame| {
            let mut paint = Paint::new(frame, &mut composition);
            paint.image(&image, Rect::new(1, 0, 11, 6), (11, 10), (0, 4));
        })
        .unwrap();
    assert_eq!(composition.images.len(), 1);
}

#[test]
fn identical_overpaint_removes_link_including_partial_wide_grapheme() {
    let mut composition = FrameComposition::default();
    let mut terminal = Terminal::new(TestBackend::new(8, 2)).unwrap();
    terminal
        .draw(|frame| {
            let mut paint = Paint::new(frame, &mut composition);
            let mut span = Span::decoration("a中b", Style::default());
            span.interaction = Some(Interaction::OpenUrl("https://example.org".into()));
            let line = Line { spans: vec![span] };
            let area = paint.area();
            paint.render_widget("a中b", area);
            let links = collect_hyperlink_cells(paint.buffer_mut(), area, &[Some(&line)]);
            paint.links(links);
            paint.clear(Rect::new(2, 0, 2, 1));
            paint.render_widget("a中b", area);
        })
        .unwrap();
    assert_eq!(composition.links.len(), 1);
    assert_eq!(composition.links[0].area(), Rect::new(0, 0, 1, 1));
}

use super::*;
use crate::frontend::tui::i18n::Language;
use crate::frontend::tui::state::{DialogKind, DialogState};
use crate::frontend::tui::theme::{FrameStyle, SeparatorStyle};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn usage_stats_respects_frame_style_and_separator_style() {
    let mut state = TuiState::default();
    state.set_language(Some(Language::En));
    let mut dialog = DialogState::new(DialogKind::UsageStats, "Usage", None, Vec::new());
    dialog.usage_stats = Some(Box::new(UsageReport {
        all: UsageStats::default(),
        workspace: Some(UsageStats::default()),
        today: 20_000,
    }));
    dialog.session_scope = SessionPickerScope::All;
    state.open_dialog(dialog);

    let mut theme = Theme::wireframe();
    theme.skin.frame_style = FrameStyle::Rounded;
    theme.skin.separator_style = SeparatorStyle::Space;

    let area = Rect::new(0, 0, 100, 28);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).expect("term");
    terminal
        .draw(crate::frontend::tui::paint_test(|frame| {
            render_usage_stats(frame, &state, area, theme)
        }))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let panel = panel_area(area);
    assert_eq!(buffer[(panel.x, panel.y)].symbol(), "╭");
    assert_eq!(buffer[(panel.right() - 1, panel.y)].symbol(), "╮");

    let rendered: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("←/→"), "{rendered}");
    assert!(rendered.contains("Esc"), "{rendered}");
    assert!(
        !rendered.contains('·'),
        "SeparatorStyle::Space should remove dot separators from header and footer: {rendered}"
    );
}

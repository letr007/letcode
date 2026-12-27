use super::*;
use crate::frontend::tui::{FrameComposition, paint_test, theme::FrameStyle};
use crate::session::{PermissionRequestEvent, SessionEvent};
use ratatui::style::Color;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn test_attachment(id: &str, label: &str) -> UserAttachment {
    UserAttachment {
        id: id.into(),
        label: label.into(),
        mime: "image/png".into(),
        data_url: "data:image/png;base64,AAAA".into(),
    }
}

fn draw_to_string(state: &mut TuiState, width: u16, height: u16) -> String {
    if state.language.is_none() {
        state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    }
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");

    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, width, height);
            render_composer(frame, state, area, Theme::dark());
        }))
        .expect("draw");

    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn draw_rows(state: &mut TuiState, width: u16, height: u16) -> Vec<String> {
    if state.language.is_none() {
        state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    }
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");

    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, width, height);
            render_composer(frame, state, area, Theme::dark());
        }))
        .expect("draw");

    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()))
                .collect::<String>()
        })
        .collect()
}

fn leading_bar_color(state: &mut TuiState, width: u16, height: u16) -> Option<Color> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");

    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, width, height);
            render_composer(frame, state, area, Theme::dark());
        }))
        .expect("draw");

    terminal.backend().buffer().cell((0, 0)).map(|cell| cell.fg)
}

fn composer_cell_style(
    state: &mut TuiState,
    width: u16,
    height: u16,
    x: u16,
    y: u16,
) -> Option<(String, Color, Color)> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");

    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, width, height);
            render_composer(frame, state, area, Theme::dark());
        }))
        .expect("draw");

    terminal
        .backend()
        .buffer()
        .cell((x, y))
        .map(|cell| (cell.symbol().to_string(), cell.fg, cell.bg))
}

#[test]
fn composer_cursor_never_returns_column_equal_to_width() {
    let width = 4;
    let cursor = composer_cursor_position("abcd", width, 4);
    assert!(cursor.column < width, "{cursor:?}");

    let cursor = composer_cursor_position("你", 2, "你".len());
    assert!(cursor.column < 2, "{cursor:?}");
}

#[test]
fn composer_cursor_pulses_in_every_theme() {
    for theme in [Theme::dark(), Theme::plain_for(None)] {
        let colors = cursor_backgrounds(theme);

        assert!(colors.len() > 2, "光标应该会脉动: {colors:?}");
        assert!(!colors.contains(&Color::Reset), "有面板时光标始终有底色");
    }

    let colors = cursor_backgrounds(Theme::glass());

    assert!(
        colors.contains(&Color::Reset),
        "空拍要交给终端背景: {colors:?}"
    );
    assert!(
        colors.iter().any(|color| *color != Color::Reset),
        "亮拍要画出来: {colors:?}"
    );
}

fn cursor_backgrounds(theme: Theme) -> Vec<Color> {
    let mut colors = Vec::new();
    for frame in 0..64 {
        let bg = composer_cursor_pulse(theme, frame).bg;
        if !colors.contains(&bg) {
            colors.push(bg);
        }
    }
    colors
}

#[test]
fn long_single_line_cjk_wraps_into_multiple_rows() {
    // Each CJK char is width 2.
    // width 6 => 3 chars per row.
    let input = "你好世界你好"; // 6 chars => 2 wrapped rows.
    let metrics = composer_metrics(input, 6, input.len());
    // Exact-fill on the final row advances the cursor to a new empty visual row.
    assert_eq!(metrics.row_count, 3);
    assert_eq!(metrics.cursor, ComposerCursor { row: 2, column: 0 });

    // Mixed widths.
    let mixed = "ab你cd你ef"; // widths: 1+1+2+1+1+2+1+1 = 10
    let metrics = composer_metrics(mixed, 4, mixed.len());
    assert!(metrics.row_count >= 3, "{metrics:?}");
}

#[test]
fn composer_inline_lines_wrap_wide_char_before_overflow() {
    let mut state = TuiState::default();
    state.set_input("abc你d");

    let lines = composer_inline_lines(&ComposerView::from(&state), 4, Theme::dark())
        .into_iter()
        .map(|line| {
            line.spans
                .into_iter()
                .map(|span| span.content.into_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>();

    assert_eq!(lines, vec!["abc", "你d"]);
}

#[test]
fn pasted_text_token_renders_as_a_compact_chip() {
    let mut state = TuiState::default();
    state.add_composer_pasted_text("one\ntwo\nthree".into());

    let rendered = composer_inline_lines(&ComposerView::from(&state), 80, Theme::dark())
        .into_iter()
        .flat_map(|line| line.spans)
        .map(|span| span.content.into_owned())
        .collect::<String>();

    assert_eq!(rendered, "[Pasted ~3 lines]");
    assert_eq!(state.composer_content().text, "one\ntwo\nthree");
}

#[test]
fn measured_height_keeps_exact_fills_and_following_newlines_on_the_same_row() {
    let mut state = TuiState::default();
    let mut theme = Theme::dark();
    theme.skin.composer_layout = ComposerLayout::Compact;
    let area = Rect::new(0, 0, 6, 16);
    for input in ["abcd", "abcd\n", "abcde", "abcd\u{301}\n"] {
        state.set_input(input);
        assert_eq!(measure(&state, area, theme), 4, "{input:?}");
    }
}

#[test]
fn compact_input_stays_frameless_but_approval_keeps_its_frame() {
    let mut state = TuiState::default();
    let mut theme = Theme::dark();
    let area = Rect::new(0, 0, 80, 16);
    assert_eq!(measure(&state, area, theme), 5);
    for frame in [FrameStyle::Square, FrameStyle::Rounded] {
        theme.skin.frame_style = frame;
        assert_eq!(measure(&state, area, theme), 6);
    }
    theme.skin.composer_layout = ComposerLayout::Compact;
    assert_eq!(measure(&state, area, theme), 3);
    state.set_input("line 1\nline 2\nline 3");
    assert_eq!(measure(&state, area, theme), 5);

    let request = PermissionRequestEvent::new("call-1", "shell__exec", "cargo test");
    state.apply_event(SessionEvent::PermissionRequested(request));
    state.pending_queue = "queued".into();
    assert_eq!(measure(&state, area, theme), 8);
    theme.skin.frame_style = FrameStyle::None;
    assert_eq!(measure(&state, area, theme), 7);
}

#[test]
fn queued_settings_leave_a_transcript_row_only_in_the_workspace() {
    let mut state = TuiState::default();
    state.pending_queue = "one\ntwo\nthree".into();
    let theme = Theme::dark();
    let area = Rect::new(0, 0, 80, 9);
    assert_eq!(measure(&state, area, theme), 6);
    assert_eq!(measure_dashboard(&state, area.width, area.height, theme), 8);

    state.set_input("/per");
    assert!(state.slash_panel_is_open());
    assert_eq!(measure(&state, area, theme), 5);
}

#[test]
fn question_height_tracks_content_and_reserves_the_gap_and_footer() {
    assert_eq!(question_height(30, 5, false), 9);
    assert_eq!(question_height(30, 13, false), 17);
    assert_eq!(question_height(30, 13, true), 18);
    assert_eq!(question_height(28, 80, true), 28);
    assert_eq!(question_height(5, 2, false), 5);
}

#[test]
fn narrow_attachment_tokens_reserve_the_same_rows_as_the_renderer() {
    let attachment = test_attachment("img-1", "clipboard");
    let mut state = TuiState::default();
    state.set_input("ab");
    state.input_cursor = 2;
    state.add_composer_attachment(attachment.clone());

    let view = ComposerView::from(&state);
    assert_eq!(composer_inline_lines(&view, 5, Theme::dark()).len(), 3);
    assert_eq!(composer_metrics_with_attachments(&view, 5).row_count, 3);
    assert_eq!(measure(&state, Rect::new(0, 0, 9, 16), Theme::dark()), 7);
}

#[test]
fn composer_metrics_keep_cursor_at_the_inline_attachment_boundary() {
    let mut state = TuiState::default();
    state.set_input("测试");
    state.add_composer_attachment(test_attachment("img-1", "clipboard"));
    state.input_cursor = "测试".len();

    let metrics = composer_metrics_with_attachments(&ComposerView::from(&state), 80);
    assert_eq!(metrics.cursor.row, 0);
    assert_eq!(metrics.cursor.column, display_width("测试"));
}

#[test]
fn composer_metrics_wrap_attachment_tokens_atomically() {
    let mut state = TuiState::default();
    state.set_input("ab");
    state.add_composer_attachment(test_attachment("img-1", "clipboard"));
    state.add_composer_attachment(test_attachment("img-2", "clipboard"));
    state.input_cursor = "ab".len();

    let metrics = composer_metrics_with_attachments(&ComposerView::from(&state), 14);
    assert!(metrics.row_count >= 2, "{metrics:?}");
    assert_eq!(metrics.cursor, ComposerCursor { row: 0, column: 2 });
}

fn draw_preview_rows(
    state: &mut TuiState,
    area: Rect,
    theme: Theme,
) -> (Vec<Rect>, Vec<String>, Buffer) {
    let mut terminal =
        Terminal::new(TestBackend::new(area.right(), area.bottom())).expect("terminal");
    let mut composition = FrameComposition::default();
    terminal
        .draw(|frame| {
            let mut paint = Paint::new(frame, &mut composition);
            render_composer(&mut paint, state, area, theme);
        })
        .expect("draw");
    let images = composition.images.iter().map(|image| image.area).collect();
    let buffer = terminal.backend().buffer();
    let rows = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()))
                .collect::<String>()
        })
        .collect();
    (images, rows, buffer.clone())
}

#[test]
fn previews_leave_inline_chips_cursor_and_queue_aligned_across_layouts() {
    let mut state = TuiState::default();
    state.set_input("first\n界");
    state.add_composer_attachment(test_attachment("img-1", "one"));
    state.add_composer_pasted_text("a\nb".into());
    state.add_composer_attachment(test_attachment("img-2", "two"));
    state.pending_queue = "queued".into();
    let workspace = Rect::new(4, 2, 60, 24);
    for (layout, style) in [
        (ComposerLayout::Standard, FrameStyle::None),
        (ComposerLayout::Standard, FrameStyle::Rounded),
        (ComposerLayout::Compact, FrameStyle::Square),
    ] {
        let mut theme = Theme::dark();
        theme.skin.composer_layout = layout;
        theme.skin.frame_style = style;
        state.graphics_enabled = false;
        let plain = Rect {
            height: measure(&state, workspace, theme),
            ..workspace
        };
        let (images, original, _) = draw_preview_rows(&mut state, plain, theme);
        assert!(images.is_empty());
        let (x, y) = state.composer_cursor_position.expect("input cursor");
        state.graphics_enabled = true;
        let area = Rect {
            height: measure(&state, workspace, theme),
            ..workspace
        };
        assert_eq!(
            measure_dashboard(&state, workspace.width, workspace.height, theme),
            area.height
        );
        let (images, rows, buffer) = draw_preview_rows(&mut state, area, theme);
        assert_eq!(images.len(), 2);
        let first = original
            .iter()
            .position(|row| row.contains("first"))
            .unwrap();
        let inset = original[first].chars().position(|ch| ch == 'f').unwrap();
        assert_eq!(images[0].x, area.x + inset as u16);
        assert_eq!(images[0].y, area.y + first as u16);
        assert_eq!(images[1].y, images[0].y);
        assert!(images[0].right() < images[1].x && images[1].right() <= area.right());
        let extra = area.height - plain.height;
        assert_eq!(extra, images[0].height);
        assert_eq!(state.composer_cursor_position, Some((x, y + extra)));
        assert_eq!(rows[..first], original[..first]);
        assert_eq!(rows[first + usize::from(extra)..], original[first..]);
        let bg = buffer[(images[0].x, images[0].bottom())].bg;
        for row in images[0].y..images[0].bottom() {
            assert_eq!(buffer[(images[0].x, row)].bg, bg);
            assert_eq!(buffer[(images[0].right(), row)].bg, bg);
            if layout == ComposerLayout::Standard {
                for col in [area.x, area.right() - 1] {
                    assert_eq!(buffer[(col, row)], buffer[(col, images[0].bottom())]);
                }
            }
        }
        let line = &rows[usize::from(y + extra - area.y)];
        assert!(line.contains("[Image 1]") && line.contains("[Image 2]"));
        assert!(rows.iter().any(|row| row.contains("queued")));
    }
}

#[test]
fn text_and_files_keep_the_same_geometry_with_graphics_enabled() {
    let mut state = TuiState::default();
    let theme = Theme::dark();
    let workspace = Rect::new(0, 0, 44, 18);
    state.set_input("hello\n界");
    for with_file in [false, true] {
        if with_file {
            state.add_composer_attachment(UserAttachment {
                mime: "text/plain".into(),
                data_url: "data:text/plain;base64,YQ==".into(),
                ..test_attachment("file", "a.txt")
            });
        }
        state.graphics_enabled = false;
        let height = measure(&state, workspace, theme);
        let plain = draw_preview_rows(&mut state, workspace, theme);
        let cursor = state.composer_cursor_position;
        state.graphics_enabled = true;
        assert_eq!(measure(&state, workspace, theme), height);
        assert_eq!(draw_preview_rows(&mut state, workspace, theme), plain);
        assert_eq!(state.composer_cursor_position, cursor);
    }
}

#[test]
fn previews_yield_to_input_rows_and_only_use_complete_slots() {
    let mut state = TuiState::default();
    state.set_input("one\ntwo\nthree\n");
    state.add_composer_attachment(test_attachment("img-1", "one"));
    state.add_composer_attachment(test_attachment("img-2", "two"));
    let theme = Theme::dark();
    let workspace = Rect::new(3, 1, 20, 14);
    state.graphics_enabled = false;
    let plain = Rect {
        height: measure(&state, workspace, theme),
        ..workspace
    };
    let (_, original, _) = draw_preview_rows(&mut state, plain, theme);
    let cursor = state.composer_cursor_position;
    state.graphics_enabled = true;
    assert_eq!(measure(&state, workspace, theme), plain.height);
    let (images, rows, _) = draw_preview_rows(&mut state, plain, theme);
    assert!(images.is_empty());
    assert_eq!(rows, original);
    assert_eq!(state.composer_cursor_position, cursor);

    let taller = Rect {
        height: 24,
        ..workspace
    };
    let area = Rect {
        height: measure(&state, taller, theme),
        ..taller
    };
    let (images, rows, _) = draw_preview_rows(&mut state, area, theme);
    assert_eq!(images.len(), 1);
    assert!(images[0].x >= area.x && images[0].right() <= area.right());
    let first = usize::from(images[0].y - area.y);
    assert_eq!(
        rows[first + usize::from(images[0].height)..],
        original[first..]
    );

    state.add_composer_attachment(test_attachment("img-3", "three"));
    let mut framed = theme;
    framed.skin.frame_style = FrameStyle::Square;
    for (width, slots) in [(36, 2), (37, 3)] {
        let area = Rect {
            width,
            height: measure_dashboard(&state, width, taller.height, framed),
            ..taller
        };
        let (images, rows, _) = draw_preview_rows(&mut state, area, framed);
        assert_eq!(images.len(), slots);
        assert!(images.last().unwrap().right() <= area.right() - 2);
        assert!(rows.iter().any(|row| row.contains("[Image 3]")));
    }
}

#[test]
fn composer_view_returns_the_screen_cursor_to_the_caller() {
    let mut state = TuiState::default();
    state.set_input("界");
    let mut view = ComposerView::from(&state);
    let mut theme = Theme::dark();
    theme.skin.composer_layout = ComposerLayout::Compact;
    let area = Rect::new(5, 2, 40, 3);
    let mut terminal = Terminal::new(TestBackend::new(50, 6)).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            assert_eq!(render_view(frame, &view, area, theme), Some((9, 2)));
            view.dialog_open = true;
            assert_eq!(render_view(frame, &view, area, theme), None);
        }))
        .expect("draw");
    assert_eq!(state.composer_cursor_position, None);
}

#[test]
fn render_composer_tiny_does_not_panic_on_minuscule_areas() {
    let backend = TestBackend::new(2, 1);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut state = TuiState::default();
    state.input_buffer = "你".into();

    terminal
        .draw(paint_test(|frame| {
            let area = Rect::new(0, 0, 2, 1);
            render_composer(frame, &mut state, area, Theme::dark());
        }))
        .expect("draw");
}

#[test]
fn pending_permission_takes_over_composer_surface() {
    let mut state = TuiState::default();
    let mut request =
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test --workspace");
    request.arguments = Some("cargo test --workspace".into());
    state.apply_event(SessionEvent::PermissionRequested(request));

    let rendered = draw_to_string(&mut state, 80, 8);

    assert!(
        rendered.contains("Approve tool") || rendered.contains("Run command"),
        "{rendered}"
    );
    assert!(
        rendered.contains('允')
            || rendered.contains("Allow once")
            || rendered.contains("allow once"),
        "{rendered}"
    );
    assert!(
        rendered.contains('拒') || rendered.contains("Reject") || rendered.contains("reject"),
        "{rendered}"
    );
    assert!(!rendered.contains("message letcode"), "{rendered}");
    assert!(!rendered.contains("args"), "{rendered}");
    assert!(
        state.composer_cursor_position.is_some(),
        "接管输入区的审批面板必须给出 IME 锚点"
    );
}

#[test]
fn pending_permission_footer_uses_connected_action_row() {
    let mut state = TuiState::default();
    let mut request =
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test --workspace");
    request.arguments = Some(r#"{"command":"cargo test --workspace"}"#.into());
    request.rationale = Some("project tests require approval".into());
    state.apply_event(SessionEvent::PermissionRequested(request));

    let rendered = draw_to_string(&mut state, 100, 10);

    assert!(
        rendered.contains('模') || rendered.contains("Patterns"),
        "{rendered}"
    );
    assert!(
        rendered.contains('参') || rendered.contains("Values"),
        "{rendered}"
    );
    assert!(
        rendered.contains('允') || rendered.contains("Allow once"),
        "{rendered}"
    );
    assert!(
        rendered.contains('拒') || rendered.contains("Reject"),
        "{rendered}"
    );
    assert!(!rendered.contains("Allow always"), "{rendered}");
    assert!(rendered.contains("y/o"), "{rendered}");
    assert!(rendered.contains("n/d"), "{rendered}");
    assert!(rendered.contains("esc"), "{rendered}");
    assert!(!rendered.contains("fullscreen"), "{rendered}");
}

#[test]
fn pending_permission_highlight_follows_the_selected_choice() {
    let mut state = TuiState::default();
    let mut request =
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test --workspace");
    request.arguments = Some(r#"{"command":"cargo test --workspace"}"#.into());
    request.can_allow_always = true;
    state.apply_event(SessionEvent::PermissionRequested(request));
    state.move_permission_choice_next();

    let rendered = draw_to_string(&mut state, 100, 10);

    assert!(rendered.contains("› Allow always"), "{rendered}");
    assert!(!rendered.contains("› Allow once"), "{rendered}");
    assert!(rendered.contains("←→"), "{rendered}");
    assert!(rendered.contains("enter"), "{rendered}");
}

#[test]
fn pending_permission_shows_subagent_origin_when_present() {
    let mut state = TuiState::default();
    let mut request =
        PermissionRequestEvent::new("call-1", "shell__exec", "cargo test --workspace");
    request.arguments = Some(r#"{"command":"cargo test --workspace"}"#.into());
    request.origin_label = Some("fixer".into());
    state.apply_event(SessionEvent::PermissionRequested(request));

    let rendered = draw_to_string(&mut state, 80, 8);

    assert!(rendered.contains("fixer"), "{rendered}");
    assert!(rendered.contains("cargo test --workspace"), "{rendered}");
}

fn color_distance(a: Color, b: Color) -> u32 {
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            u32::from(ar.abs_diff(br)) + u32::from(ag.abs_diff(bg)) + u32::from(ab.abs_diff(bb))
        }
        _ => u32::MAX,
    }
}

#[test]
fn child_view_renders_read_only_status_bar_instead_of_input_composer() {
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.set_provider_label("CLI Proxy API");
    state.replace_child_timeline_from_records(
        &[crate::event_store::TranscriptRecord {
            session_id: "child-session".into(),
            sequence: 1,
            timestamp_ms: 0,
            context_branch_id: None,
            event: crate::event_store::TranscriptEvent::SessionStarted {
                model: "gpt-5.5-mini".into(),
            },
        }],
        "parent-session",
        "child-session-1234567890",
        "fixer",
        1,
        3,
        1,
    );

    let rendered = draw_to_string(&mut state, 100, 8);

    assert!(rendered.contains("fixer"), "{rendered}");
    assert!(rendered.contains("2/3"), "{rendered}");
    assert!(rendered.contains("gpt-5.5-mini"), "{rendered}");
    assert!(rendered.contains("Parent"), "{rendered}");
    assert!(rendered.contains("Prev"), "{rendered}");
    assert!(rendered.contains("Next"), "{rendered}");
    assert!(!rendered.contains("Read-only child view"), "{rendered}");
    assert!(!rendered.contains("child-session-1234567890"), "{rendered}");
    assert!(!rendered.contains("model gpt-5.5-mini"), "{rendered}");
    assert!(!rendered.contains("parent-session"), "{rendered}");
    assert!(!rendered.contains("message letcode"), "{rendered}");
}

#[test]
fn wireframe_composer_uses_a_continuous_box() {
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    let backend = TestBackend::new(60, 6);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            render_composer(
                frame,
                &mut state,
                Rect::new(0, 0, 60, 6),
                Theme::wireframe(),
            );
        }))
        .expect("draw");

    let buffer = terminal.backend().buffer();
    let rows = (0..6)
        .map(|y| {
            (0..60)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()))
                .collect::<String>()
        })
        .collect::<Vec<_>>();

    assert!(
        rows[0].starts_with("┌") && rows[0].ends_with("┐"),
        "{rows:?}"
    );
    assert!(
        rows[1].starts_with("│") && rows[1].ends_with("│") && !rows[1].contains("message"),
        "{rows:?}"
    );
    assert!(
        rows[2].starts_with("│") && rows[2].ends_with("│") && rows[2].contains("message"),
        "{rows:?}"
    );
    assert!(
        rows[5].starts_with("└") && rows[5].ends_with("┘"),
        "{rows:?}"
    );
}

#[test]
fn prompt_cap_bands_need_painted_panels() {
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));

    let cap_glyphs = |state: &mut TuiState, theme: Theme| {
        let backend = TestBackend::new(60, 5);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(paint_test(|frame| {
                render_composer(frame, state, Rect::new(0, 0, 60, 5), theme)
            }))
            .expect("draw");
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };

    assert!(
        cap_glyphs(&mut state, Theme::plain_for(None)).contains(surface::PROMPT_BOTTOM_CAP_GLYPH),
        "有面板填充的主题继续用半块字形描盒子边缘"
    );

    let glass = cap_glyphs(&mut state, Theme::glass());
    assert!(!glass.contains(surface::PROMPT_BOTTOM_CAP_GLYPH), "{glass}");
    assert!(glass.contains(surface::PROMPT_BOTTOM_LEFT_GLYPH), "{glass}");
}

#[test]
fn child_read_only_panel_centers_status_between_top_and_cap() {
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );

    for (height, expected) in [(7, 4), (8, 5)] {
        let area = Rect::new(0, 0, 100, height);
        assert_eq!(measure(&state, area, Theme::dark()), expected);
    }
    let rows = draw_rows(&mut state, 100, 5);

    assert!(
        rows[0].contains(surface::PROMPT_TOP_LEFT_GLYPH)
            || rows[0].contains(surface::PROMPT_TOP_CAP_GLYPH),
        "{rows:?}"
    );
    assert!(!rows[1].contains("explorer"), "{rows:?}");
    assert!(rows[2].contains("explorer"), "{rows:?}");
    assert!(rows[2].contains("Parent"), "{rows:?}");
    assert!(!rows[3].contains("explorer"), "{rows:?}");
    assert!(
        rows[4].contains(surface::PROMPT_BOTTOM_LEFT_GLYPH)
            || rows[4].contains(surface::PROMPT_BOTTOM_CAP_GLYPH),
        "{rows:?}"
    );
}

#[test]
fn child_view_with_command_input_renders_composer_instead_of_read_only_panel() {
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.replace_child_timeline_from_records(
        &[],
        "parent-session",
        "child-session",
        "explorer",
        0,
        1,
        1,
    );
    state.set_input("/display".to_string());

    let rendered = draw_to_string(&mut state, 100, 8);

    assert!(rendered.contains("/display"), "{rendered}");
    assert!(!rendered.contains("Read-only child view"), "{rendered}");
}

#[test]
fn pending_settings_appear_dimmed_below_the_current_values() {
    let mut state = TuiState::new("old/model", "Old", "default");
    state.set_provider_label("provider");
    state.set_reasoning_effort_label(Some("medium".into()));
    state.pending_queue = "queued · /model New → /reasoning high → /permission safe".into();

    for (layout, queue_row) in [(ComposerLayout::Standard, 6), (ComposerLayout::Compact, 7)] {
        let mut theme = Theme::dark();
        theme.skin.composer_layout = layout;
        let backend = TestBackend::new(100, 8);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(paint_test(|frame| {
                render_composer(frame, &mut state, Rect::new(0, 0, 100, 8), theme);
            }))
            .expect("draw");

        let buffer = terminal.backend().buffer();
        let row_cells = (0..100)
            .filter_map(|x| buffer.cell((x, queue_row)))
            .collect::<Vec<_>>();
        let row = row_cells
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let current = (0..100)
            .filter_map(|x| buffer.cell((x, queue_row - 1)))
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            current.contains("Old · provider · medium · default"),
            "{current}"
        );
        assert!(row.contains(&state.pending_queue), "{row}");

        for value in ["New", "high", "safe"] {
            let start = row_cells
                .windows(value.chars().count())
                .position(|cells| {
                    cells.iter().map(|cell| cell.symbol()).collect::<String>() == value
                })
                .expect("pending value is visible");
            let cell = row_cells[start];
            assert_eq!(cell.fg, Theme::dark().dim_text, "{value}");
            assert!(cell.modifier.contains(Modifier::DIM), "{value}");
        }
    }
}

#[test]
fn slash_panel_is_hidden_while_permission_prompt_is_pending() {
    let mut state = TuiState::default();
    state.set_input("/per");
    let request = PermissionRequestEvent::new("call-1", "shell__exec", "cargo test --workspace");
    state.apply_event(SessionEvent::PermissionRequested(request));

    let rendered = draw_to_string(&mut state, 100, 12);
    assert!(
        !rendered.contains("Show current permission mode"),
        "{rendered}"
    );
}

#[test]
fn compact_composer_renders_frameless_prompt_localized_placeholder_and_aligned_cursor() {
    let mut theme = Theme::dark();
    theme.skin.composer_layout = crate::frontend::tui::theme::ComposerLayout::Compact;
    theme.skin.separator_style = crate::frontend::tui::theme::SeparatorStyle::Space;
    theme.skin.frame_style = crate::frontend::tui::theme::FrameStyle::Rounded;

    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "safe");
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));
    state.set_provider_label("openai");
    state.set_reasoning_effort_label(Some("high".into()));

    let area = Rect::new(0, 0, 80, 3);
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            render_composer(frame, &mut state, area, theme)
        }))
        .expect("draw");
    let rows = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    assert!(rows[0].starts_with("❯ "), "{rows:?}");
    assert!(
        rows[0].contains(&state.t("ui.message_placeholder")),
        "{rows:?}"
    );
    assert!(
        !rows[0].contains("╭") && !rows[2].contains("╰"),
        "compact composer stays frameless even with FrameStyle::Rounded: {rows:?}"
    );
    assert!(rows[2].contains("GPT-5.5  openai  high  safe"), "{rows:?}");
    assert!(!rows[2].contains('·'), "{rows:?}");
    assert_eq!(state.composer_cursor_position, Some((2, 0)));

    // Compact layout shares the exact same metadata semantic foreground colors as standard
    // and sidebar (no layout-specific palette divergence).
    let buf = terminal.backend().buffer();
    assert_eq!(buf[(0, 0)].fg, theme.user);
    let openai_col = rows[2].find("openai").expect("provider") as u16;
    assert_eq!(buf[(openai_col, 2)].fg, theme.text);
    let high_col = rows[2].find("high").expect("reasoning") as u16;
    assert_eq!(buf[(high_col, 2)].fg, theme.warning);
    let safe_col = rows[2].find("safe").expect("permission") as u16;
    assert_eq!(buf[(safe_col, 2)].fg, theme.permission_color("safe"));
    assert!(buf[(safe_col, 2)].modifier.contains(Modifier::BOLD));

    // Multiline input wraps and keeps cursor inside shared textarea geometry.
    state.set_input("first line\nsecond");
    let multi_area = Rect::new(0, 0, 80, 4);
    let backend = TestBackend::new(multi_area.width, multi_area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            render_composer(frame, &mut state, multi_area, theme)
        }))
        .expect("draw");
    let geom = compact_composer_geometry(multi_area, false);
    assert_eq!(geom.textarea_area, Rect::new(2, 0, 78, 2));
    assert_eq!(state.composer_cursor_position, Some((2 + 6, 1)));

    // Narrow fallback (width < 16) still uses compact arrow and stays within bounds.
    let tiny_area = Rect::new(0, 0, 12, 1);
    let backend = TestBackend::new(tiny_area.width, tiny_area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            render_composer(frame, &mut state, tiny_area, theme)
        }))
        .expect("draw");
    let (cx, cy) = state.composer_cursor_position.expect("tiny cursor");
    assert!(cx >= 2 && cx < tiny_area.width && cy == 0);
}

#[test]
fn rounded_standard_composer_draws_rounded_corners_orthogonally() {
    let mut theme = Theme::wireframe();
    theme.skin.frame_style = crate::frontend::tui::theme::FrameStyle::Rounded;
    let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "default");
    state.set_language(Some(crate::frontend::tui::i18n::Language::En));

    let backend = TestBackend::new(60, 6);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(paint_test(|frame| {
            render_composer(frame, &mut state, Rect::new(0, 0, 60, 6), theme)
        }))
        .expect("draw");
    let rows = (0..6)
        .map(|y| {
            (0..60)
                .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    assert!(
        rows[0].starts_with('╭') && rows[0].ends_with('╮'),
        "{rows:?}"
    );
    assert!(
        rows[5].starts_with('╰') && rows[5].ends_with('╯'),
        "{rows:?}"
    );
}

#[test]
fn composer_and_theme_share_permission_and_reasoning_semantic_colors() {
    for base_theme in [Theme::dark(), Theme::wireframe(), Theme::light()] {
        assert_eq!(base_theme.permission_color("safe"), base_theme.success);
        assert_eq!(base_theme.permission_color("default"), base_theme.user);
        assert_eq!(base_theme.permission_color("auto"), base_theme.fake);
        assert_eq!(base_theme.permission_color("yolo"), base_theme.error);
        assert_eq!(base_theme.permission_color("solo"), base_theme.error);

        let expected_efforts = [
            ("off", base_theme.dim_text, false),
            ("minimal", base_theme.muted_text, false),
            ("low", base_theme.user, false),
            ("medium", base_theme.accent, false),
            ("high", base_theme.warning, false),
            (
                "xhigh",
                mix_color(base_theme.warning, base_theme.error, 50),
                false,
            ),
            ("max", base_theme.error, true),
        ];

        for layout in [
            crate::frontend::tui::theme::ComposerLayout::Standard,
            crate::frontend::tui::theme::ComposerLayout::Compact,
        ] {
            let mut theme = base_theme;
            theme.skin.composer_layout = layout;
            let (area, metadata_row) = match layout {
                crate::frontend::tui::theme::ComposerLayout::Standard => {
                    (Rect::new(0, 0, 90, 6), 4u16)
                }
                crate::frontend::tui::theme::ComposerLayout::Compact => {
                    (Rect::new(0, 0, 90, 3), 2u16)
                }
            };
            for (effort, expected_fg, expected_bold) in expected_efforts {
                let mut state = TuiState::new("gpt-5.5", "GPT-5.5", "yolo");
                state.set_language(Some(crate::frontend::tui::i18n::Language::En));
                state.set_provider_label("openai");
                state.set_reasoning_effort_label(Some(effort.into()));

                let mut terminal =
                    Terminal::new(TestBackend::new(area.width, area.height)).expect("terminal");
                terminal
                    .draw(paint_test(|frame| {
                        render_composer(frame, &mut state, area, theme)
                    }))
                    .expect("draw");
                let buf = terminal.backend().buffer();
                let row: String = (0..area.width)
                    .map(|x| buf[(x, metadata_row)].symbol())
                    .collect();

                let effort_col = row[..row.find(effort).expect("effort label")]
                    .chars()
                    .count() as u16;
                assert_eq!(buf[(effort_col, metadata_row)].fg, expected_fg, "{effort}");
                assert_eq!(
                    buf[(effort_col, metadata_row)]
                        .modifier
                        .contains(Modifier::BOLD),
                    expected_bold,
                    "{effort}"
                );

                let perm_col = row[..row.find("yolo").expect("permission label")]
                    .chars()
                    .count() as u16;
                assert_eq!(
                    buf[(perm_col, metadata_row)].fg,
                    theme.permission_color("yolo")
                );
                assert!(
                    buf[(perm_col, metadata_row)]
                        .modifier
                        .contains(Modifier::BOLD)
                );
            }
        }
    }
}

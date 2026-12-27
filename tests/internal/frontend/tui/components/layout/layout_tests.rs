use super::*;

#[test]
fn sidebar_layout_splits_wide_and_overlays_narrow_workspaces() {
    let wide = split_sidebar_layout(Rect::new(0, 0, 160, 30), SIDEBAR_WIDTH, SidebarSide::Right);
    assert_eq!(wide.main.width, 118);
    assert_eq!(wide.sidebar.expect("sidebar").width, 42);
    assert!(!wide.overlay);

    let narrow = split_sidebar_layout(Rect::new(0, 0, 100, 30), SIDEBAR_WIDTH, SidebarSide::Right);
    assert_eq!(narrow.main.width, 100);
    assert_eq!(narrow.sidebar.expect("sidebar").x, 58);
    assert!(narrow.overlay);
}

#[test]
fn workspace_reserves_measured_panels_between_transcript_and_footer() {
    let area = Rect::new(2, 3, 80, 24);
    let metrics = workspace_metrics(area, 9, 4);
    let [transcript, gap, slash, composer, footer] =
        split_workspace_layout(area, metrics, StatusPosition::Bottom);

    assert_eq!(transcript, Rect::new(2, 3, 80, 9));
    assert_eq!(gap.height, surface::CONTENT_GAP);
    assert_eq!(slash, Rect::new(2, 13, 80, 4));
    assert_eq!(composer, Rect::new(2, 17, 80, 9));
    assert_eq!(footer, Rect::new(2, 26, 80, 1));
}

#[test]
fn short_workspaces_reserve_the_footer_and_slash_panel_before_the_composer() {
    for height in 0..=10 {
        let area = Rect::new(0, 0, 80, height);
        let metrics = workspace_metrics(area, 8, 4);
        let [transcript, gap, slash, composer, footer] =
            split_workspace_layout(area, metrics, StatusPosition::Bottom);

        assert_eq!(transcript.height, 0);
        assert_eq!(gap.height, u16::from(height >= 7));
        assert_eq!(slash.height, height.saturating_sub(1).min(4));
        assert_eq!(composer.bottom(), footer.y);
        assert_eq!(footer.height, u16::from(height > 0));
        assert_eq!(footer.bottom(), area.bottom());
    }
}

#[test]
fn height_seven_terminal_keeps_the_composer_above_the_global_footer() {
    let workspace = workspace_area(Rect::new(0, 0, 80, 7));
    let metrics = workspace_metrics(workspace, 6, 0);
    let [_transcript, _gap, _slash, composer, footer] =
        split_workspace_layout(workspace, metrics, StatusPosition::Bottom);

    assert_eq!(workspace.height, 6);
    assert_eq!(composer.height, 5);
    assert_eq!(composer.bottom(), footer.y);
}

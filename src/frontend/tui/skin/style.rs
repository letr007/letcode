use super::side::SideStyle;
use crate::frontend::tui::components::layout::{SidebarSide, StatusPosition};

/// Box border style for framed cards, pickers, dialogs, and connected prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameStyle {
    #[default]
    None,
    Square,
    Rounded,
}

impl FrameStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "square" => Some(Self::Square),
            "rounded" => Some(Self::Rounded),
            _ => None,
        }
    }

    pub const fn is_framed(self) -> bool {
        !matches!(self, Self::None)
    }

    pub const fn corners(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Rounded => ("╭", "╮", "╰", "╯"),
            Self::None | Self::Square => ("┌", "┐", "└", "┘"),
        }
    }
}

/// Delimiter style between adjacent metadata items and hint entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SeparatorStyle {
    #[default]
    Dot,
    Space,
}

impl SeparatorStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dot" => Some(Self::Dot),
            "space" => Some(Self::Space),
            _ => None,
        }
    }

    pub const fn inline(self) -> &'static str {
        match self {
            Self::Dot => " · ",
            Self::Space => "  ",
        }
    }

    pub const fn wide(self) -> &'static str {
        match self {
            Self::Dot => "  ·  ",
            Self::Space => "   ",
        }
    }

    pub const fn bullet(self) -> &'static str {
        match self {
            Self::Dot => "  •  ",
            Self::Space => "   ",
        }
    }
}

/// Visual style for progress meters, context bars, and scrollbars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MeterStyle {
    #[default]
    Block,
    Hairline,
}

impl MeterStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "block" => Some(Self::Block),
            "hairline" => Some(Self::Hairline),
            _ => None,
        }
    }
}

/// Layout variant for the interactive text composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerLayout {
    #[default]
    Standard,
    Compact,
}

impl ComposerLayout {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::Standard),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }
}

/// Pure-frame running indicator animation style in the footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpinnerStyle {
    #[default]
    Scanner,
    Ripple,
}

impl SpinnerStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "scanner" => Some(Self::Scanner),
            "ripple" => Some(Self::Ripple),
            _ => None,
        }
    }
}

/// Presentation style for transcript messages, reasoning blocks, and status cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptStyle {
    #[default]
    Classic,
    Cards,
}

impl TranscriptStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(Self::Classic),
            "cards" => Some(Self::Cards),
            _ => None,
        }
    }

    pub const fn is_cards(self) -> bool {
        matches!(self, Self::Cards)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Skin {
    pub workspace: Workspace,
    pub frame_style: FrameStyle,
    pub transcript_style: TranscriptStyle,
    pub separator_style: SeparatorStyle,
    pub meter_style: MeterStyle,
    pub composer_layout: ComposerLayout,
    pub spinner_style: SpinnerStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Workspace {
    pub page: Page,
    pub sidebar: SidebarSide,
    pub status: StatusPosition,
    pub side: SideStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Standard,
    Folio,
}

impl Skin {
    pub const DEFAULT: Self = Self {
        workspace: Workspace {
            page: Page::Standard,
            sidebar: SidebarSide::Right,
            status: StatusPosition::Bottom,
            side: SideStyle::DEFAULT,
        },
        frame_style: FrameStyle::None,
        transcript_style: TranscriptStyle::Classic,
        separator_style: SeparatorStyle::Dot,
        meter_style: MeterStyle::Block,
        composer_layout: ComposerLayout::Standard,
        spinner_style: SpinnerStyle::Scanner,
    };

    pub const WIREFRAME: Self = Self {
        frame_style: FrameStyle::Square,
        ..Self::DEFAULT
    };

    pub const TIDY: Self = Self {
        frame_style: FrameStyle::Rounded,
        transcript_style: TranscriptStyle::Cards,
        separator_style: SeparatorStyle::Space,
        meter_style: MeterStyle::Hairline,
        composer_layout: ComposerLayout::Compact,
        spinner_style: SpinnerStyle::Ripple,
        ..Self::DEFAULT
    };

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "default" => Some(Self::DEFAULT),
            "wireframe" => Some(Self::WIREFRAME),
            "tidy" => Some(Self::TIDY),
            "folio" => Some(super::folio::SKIN),
            "stacked" => Some(Self {
                workspace: Workspace {
                    side: SideStyle::STACKED,
                    ..Self::DEFAULT.workspace
                },
                ..Self::DEFAULT
            }),
            "left-sidebar" => Some(Self {
                workspace: Workspace {
                    sidebar: SidebarSide::Left,
                    ..Self::DEFAULT.workspace
                },
                ..Self::DEFAULT
            }),
            "top-status" => Some(Self {
                workspace: Workspace {
                    status: StatusPosition::Top,
                    ..Self::DEFAULT.workspace
                },
                ..Self::DEFAULT
            }),
            _ => None,
        }
    }
}

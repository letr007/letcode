pub use super::skin::{
    ComposerLayout, FrameStyle, MeterStyle, SeparatorStyle, SpinnerStyle, TranscriptStyle,
};
use super::{palette::Palette, skin::Skin, terminal_bg::Rgb};
pub use crate::frontend::command::ThemeName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub skin: Skin,
    pub palette: Palette,
    pub(super) effect: PaletteEffect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaletteEffect {
    Static,
    Plain {
        surface: bool,
        element: bool,
        elevated: bool,
    },
    Rainbow {
        accent: bool,
        user: bool,
        assistant: bool,
        approval: bool,
        notice: bool,
        border: bool,
    },
}

impl std::ops::Deref for Theme {
    type Target = Palette;
    fn deref(&self) -> &Palette {
        &self.palette
    }
}

impl Theme {
    pub const fn new(skin: Skin, palette: Palette) -> Self {
        Self {
            skin,
            palette,
            effect: PaletteEffect::Static,
        }
    }
    pub const fn dark() -> Self {
        Self::new(Skin::DEFAULT, Palette::dark())
    }
    pub const fn glass() -> Self {
        Self::new(Skin::DEFAULT, Palette::glass())
    }
    pub const fn light() -> Self {
        Self::new(Skin::DEFAULT, Palette::light())
    }
    pub const fn wireframe() -> Self {
        Self::new(Skin::WIREFRAME, Palette::wireframe())
    }
    pub fn plain_for(terminal_bg: Option<Rgb>) -> Self {
        Self::new(Skin::DEFAULT, Palette::plain_for(terminal_bg))
    }

    pub(super) fn preset(name: ThemeName) -> Self {
        match name {
            ThemeName::Dark => Self::dark(),
            ThemeName::Plain => Self {
                effect: PaletteEffect::Plain {
                    surface: true,
                    element: true,
                    elevated: true,
                },
                ..Self::plain_for(None)
            },
            ThemeName::Glass => Self::glass(),
            ThemeName::Wireframe => Self::wireframe(),
            ThemeName::Rainbow => Self {
                effect: PaletteEffect::Rainbow {
                    accent: true,
                    user: true,
                    assistant: true,
                    approval: true,
                    notice: true,
                    border: true,
                },
                ..Self::dark()
            },
            ThemeName::Light => Self::light(),
        }
    }
    pub fn for_name(name: ThemeName, frame: usize, terminal_bg: Option<Rgb>) -> Self {
        Self::preset(name).resolve(frame, terminal_bg)
    }
    pub(super) fn resolve(self, frame: usize, terminal_bg: Option<Rgb>) -> Self {
        let mut palette = self.palette;
        match self.effect {
            PaletteEffect::Static => (),
            PaletteEffect::Rainbow {
                accent,
                user,
                assistant,
                approval,
                notice,
                border,
            } => {
                let animated = palette.with_rainbow_accent(frame);
                if accent {
                    palette.accent = animated.accent;
                }
                if user {
                    palette.user = animated.user;
                }
                if assistant {
                    palette.assistant = animated.assistant;
                }
                if approval {
                    palette.approval = animated.approval;
                }
                if notice {
                    palette.notice = animated.notice;
                }
                if border {
                    palette.border = animated.border;
                }
            }
            PaletteEffect::Plain {
                surface,
                element,
                elevated,
            } => {
                let plain = Palette::plain_for(terminal_bg);
                if surface {
                    palette.surface_bg = plain.surface_bg;
                }
                if element {
                    palette.element_bg = plain.element_bg;
                }
                if elevated {
                    palette.elevated_bg = plain.elevated_bg;
                }
            }
        }
        Self::new(self.skin, palette)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/frontend/tui/theme/theme_tests.rs"]
mod tests;

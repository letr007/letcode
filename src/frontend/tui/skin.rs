mod folio;
mod interaction;
pub(crate) mod panel;
pub(crate) mod side;
mod style;
mod workspace;

pub use interaction::{SkinAction, SkinState, mouse_action};
pub use style::{
    ComposerLayout, FrameStyle, MeterStyle, SeparatorStyle, Skin, SpinnerStyle, TranscriptStyle,
    Workspace,
};

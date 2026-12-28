//! What a pane shows, as it is sent: see `lines::screen`.
use crate::copying::Shown;
use serde::{Deserialize, Serialize};

pub type Screen = crate::lines::screen::Screen<More>;
pub type Change = crate::lines::screen::Change<More>;

/// What is known of a pane's screen but for how it looks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct More {
    pub modes: Modes,
    /// With this it is not what the terminal shows, but a copy of its rows.
    pub copy: Option<Shown>,
}

/// What its program asked of the terminal that whoever draws it goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    /// The alternate screen, which has no history.
    pub alternate: bool,
    /// It is told of the mouse.
    pub mouse: bool,
    /// Something is selected, which need not be in view.
    pub selected: bool,
}

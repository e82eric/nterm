//! Pickers a program in a shell opens. The session daemon that runs the
//! shell runs them (see `nterm-daemon`'s `picker`); the window only shows
//! them over the pane, and the configuration says whether it does.
use serde::Deserialize;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Policy {
    /// Whether a picker a program in a shell asks the session daemon for
    /// is shown. Off, the daemon is told it is refused.
    pub enabled: bool,
}

/// What the session daemon tells a pane of the pickers it runs.
pub(crate) enum Event {
    /// The session daemon runs a picker for a program in the pane's shell,
    /// or for the pane, and asks for it to be shown.
    Shown(std::sync::Arc<crate::session::Shown>),
    /// The session daemon will not run the picker the pane asked it for
    /// with the number `ask`.
    Refused { ask: u64, message: String },
    /// The session daemon has a note to show over the pane: what a
    /// function of its file asked to be said, or, with `error`, what it
    /// could not do for one.
    Note { title: Option<String>, message: String, duration_ms: Option<u64>, error: bool },
}

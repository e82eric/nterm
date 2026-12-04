//! The pane's held copy of the terminal: taken, waited for, and let go here,
//! and nowhere else.
use crate::actions::AppAction;
use crate::ghostty_ffi::Host;
use std::time::Instant;

// Only `Snapshot` begins and ends a held copy.
unsafe extern "C" {
    fn nterm_host_snapshot_begin(host: *mut Host, snapshot_generation: *mut u64) -> bool;
    fn nterm_host_snapshot_begin_from(
        host: *mut Host,
        snapshot: *const u8,
        len: usize,
        snapshot_generation: *mut u64,
    ) -> bool;
    fn nterm_host_snapshot_end(host: *mut Host, snapshot_generation: u64) -> bool;
}

/// How long copy mode waits for the held copy before it says that it does:
/// one that comes sooner shows nothing of the wait.
pub(super) const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// What the held copy is, or why it could not be had, and what was to be
/// done once it was.
pub(super) type Had = (Result<u64, String>, Option<AppAction>);

/// The pane's held copy of the terminal, which copy mode, and the search
/// bar, quick select and history pickers over it, show or read.
#[derive(Default)]
pub(super) enum Snapshot {
    /// None is held: the pane shows its live terminal.
    #[default]
    Live,
    /// Asked of the session daemon at `since`; it comes to `came`.
    Asked {
        ask: u64,
        since: Instant,
        /// What to do once it comes.
        then: Option<AppAction>,
    },
    /// Held, as this generation.
    At(u64),
}

impl Snapshot {
    pub(super) fn generation(&self) -> Option<u64> {
        match self {
            Self::At(generation) => Some(*generation),
            _ => None,
        }
    }

    /// The pane's number for the ask, while it is asked for.
    pub(super) fn asked(&self) -> Option<u64> {
        match self {
            Self::Asked { ask, .. } => Some(*ask),
            _ => None,
        }
    }

    /// How long it has been asked for, while it is.
    pub(super) fn waited(&self) -> Option<std::time::Duration> {
        match self {
            Self::Asked { since, .. } => Some(since.elapsed()),
            _ => None,
        }
    }

    /// Take the held copy of `host`'s terminal, to do `then` once it is had.
    /// A pane whose shell runs in the session daemon keeps only its screen,
    /// so the daemon's terminal, which holds the history, is asked for, and
    /// comes to `came`: None meanwhile. Before the shell has started there
    /// is no history, and the surface's own terminal is held at once.
    pub(super) fn freeze(
        &mut self,
        host: *mut Host,
        session: &std::sync::Arc<crate::session::Link>,
        then: Option<AppAction>,
    ) -> Option<Had> {
        let generation = match session.ask_snapshot() {
            Some(Ok(ask)) => {
                *self = Self::Asked { ask, since: Instant::now(), then };
                return None;
            }
            Some(Err(why)) => Err(why.to_owned()),
            None => {
                let mut generation = 0;
                unsafe { nterm_host_snapshot_begin(host, &mut generation) }
                    .then_some(generation)
                    .ok_or_else(|| "Unable to freeze the terminal".to_owned())
            }
        };
        *self = generation.as_ref().map_or(Self::Live, |generation| Self::At(*generation));
        Some((generation, then))
    }

    /// The held copy asked for with `ask` has come, `bytes`, or will not,
    /// and why. None if it is no longer asked for: it is dropped unread.
    pub(super) fn came(&mut self, host: *mut Host, ask: u64, bytes: Result<Vec<u8>, String>) -> Option<Had> {
        let then = match self {
            Self::Asked { ask: asked, then, .. } if *asked == ask => then.take(),
            _ => return None,
        };
        let generation = bytes.and_then(|bytes| {
            let mut generation = 0;
            unsafe { nterm_host_snapshot_begin_from(host, bytes.as_ptr(), bytes.len(), &mut generation) }
                .then_some(generation)
                .ok_or_else(|| "Unable to read the session daemon's terminal".to_owned())
        });
        *self = generation.as_ref().map_or(Self::Live, |generation| Self::At(*generation));
        Some((generation, then))
    }

    /// Let go of the held copy of `host`'s terminal, or of asking for it:
    /// one that comes then is dropped.
    pub(super) fn release(&mut self, host: *mut Host) {
        if let Self::At(generation) = std::mem::take(self) {
            unsafe { nterm_host_snapshot_end(host, generation) };
        }
    }
}

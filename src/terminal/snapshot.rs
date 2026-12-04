//! The pane's held copy of the terminal: taken, waited for, and let go here.
use super::*;

/// How long copy mode waits for the held copy before it says that it does:
/// one that comes sooner shows nothing of the wait.
pub(super) const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// The pane's held copy of the terminal, which copy mode, and the search
/// bar, quick select and history pickers over it, show or read. Copy mode
/// takes it (`freeze`) and lets it go when it leaves (`thaw`).
#[derive(Default)]
pub(super) enum Snapshot {
    /// None is held: the pane shows its live terminal.
    #[default]
    Live,
    /// Asked of the session daemon at `since`; it comes to `frozen_came`.
    Asked {
        ask: u64,
        since: Instant,
        /// The action that entered copy mode, done in it once it comes.
        then: Option<crate::actions::AppAction>,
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
}

impl TerminalPane {
    /// Whether copy mode waits for the held copy. It takes the keys, clicks
    /// and the wheel meanwhile, and gives the shell none of them.
    pub(super) fn copy_waits(&self) -> bool {
        self.snapshot.asked().is_some()
    }

    /// Take the held copy for copy mode, which then does `then`. A pane
    /// whose shell runs in the session daemon keeps only its screen, so the
    /// daemon's terminal, which holds the history, is asked for, and comes
    /// to `frozen_came`. Before the shell has started there is no history,
    /// and the surface's own terminal is held at once. A picker still waited
    /// for is not wanted now.
    pub(super) fn freeze(&mut self, then: Option<crate::actions::AppAction>) {
        self.pending = None;
        match self.session.ask_snapshot() {
            Some(Ok(ask)) => self.snapshot = Snapshot::Asked { ask, since: Instant::now(), then },
            Some(Err(why)) => self.arrived(Err(why.to_owned()), then),
            None => {
                let mut generation = 0;
                let begun = unsafe { ghostty_ffi::nterm_host_snapshot_begin(self.host, &mut generation) };
                let generation = begun.then_some(generation).ok_or_else(|| "Unable to freeze the terminal".to_owned());
                self.arrived(generation, then);
            }
        }
    }

    /// The held copy asked for with `ask` has come, `bytes`, or will not,
    /// and why. One no longer asked for is dropped unread.
    pub(super) fn frozen_came(&mut self, ask: u64, bytes: Result<Vec<u8>, String>) {
        let then = match &mut self.snapshot {
            Snapshot::Asked { ask: asked, then, .. } if *asked == ask => then.take(),
            _ => return,
        };
        let generation = bytes.and_then(|bytes| {
            let mut generation = 0;
            let begun = unsafe {
                ghostty_ffi::nterm_host_snapshot_begin_from(self.host, bytes.as_ptr(), bytes.len(), &mut generation)
            };
            begun.then_some(generation).ok_or_else(|| "Unable to read the session daemon's terminal".to_owned())
        });
        self.arrived(generation, then);
        self.wake.context.request_repaint();
    }

    /// The held copy is `generation`, or could not be had, and why. Copy
    /// mode starts over it and does `then`, and what was opened over copy
    /// mode meanwhile opens over it: a quick select, the pickers, or the
    /// search bar. If it could not, they leave, and a picker says why, or
    /// else a toast.
    fn arrived(&mut self, generation: Result<u64, String>, then: Option<crate::actions::AppAction>) {
        self.snapshot = generation.as_ref().map_or(Snapshot::Live, |generation| Snapshot::At(*generation));
        let quick = self.quick_wait.take();
        let title = if quick.is_some() {
            "Quick select unavailable"
        } else if self.search.active {
            "Search unavailable"
        } else {
            "Copy mode failed"
        };
        match generation.and_then(|generation| self.copy_mode_at(generation).map(|()| generation)) {
            Ok(generation) => {
                if let Some(action) = then {
                    self.execute_action(&action, &self.wake.context.clone());
                }
                if let Some(QuickWait { definition, from_copy }) = quick {
                    self.quick_select_at(definition, generation, from_copy);
                }
                self.give_pickers(Ok(generation));
                if self.search.active {
                    self.search_at(generation);
                }
            }
            Err(why) => {
                self.end_copy_view();
                if !self.give_pickers(Err(why.clone())) {
                    self.show_error(title, why);
                }
            }
        }
    }

    /// Let go of the held copy, or of asking for it. Copy mode leaving calls
    /// this: nothing else holds it.
    pub(super) fn thaw(&mut self) {
        if let Snapshot::At(generation) = std::mem::take(&mut self.snapshot) {
            unsafe { ghostty_ffi::nterm_host_snapshot_end(self.host, generation) };
        }
    }

    /// Give the pickers that wait for the held copy `generation`, or why it
    /// did not come. Whether any waited.
    pub(super) fn give_pickers(&mut self, generation: Result<u64, String>) -> bool {
        let copy = generation.and_then(|generation| {
            let mut view = SnapshotView::default();
            unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) }
                .then_some(crate::picker::TerminalCopy { generation, rows: view.total_rows })
                .ok_or_else(|| "Unable to read the scrollback snapshot".to_owned())
        });
        let mut given = false;
        for picker in self.pages.iter_mut().filter_map(crate::picker::Page::picker_mut) {
            given |= picker.give(copy.clone());
        }
        given
    }
}

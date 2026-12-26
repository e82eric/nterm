//! The terminal's held copy of itself: taken, waited for, drawn on and let
//! go here, and nowhere else.
use super::Terminal;
use crate::ghostty_ffi::{
    self, Host, SnapshotCell, SnapshotCellText, SnapshotDecorationLayer, SnapshotView, SnapshotViewportOptions,
};
use crate::terminal::rows::{Held, HeldRows};
use nterm_session::lines::History;
use std::cell::Cell;
use std::sync::Arc;
use std::time::Instant;

// Only the terminal begins and ends a held copy.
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

/// How long the held copy is waited for before the wait is said: one that
/// comes sooner shows nothing of it.
pub(in crate::terminal) const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// The terminal's held copy of itself, which copy mode, and the search
/// bar, quick select and history pickers, show or read.
#[derive(Default)]
pub(super) enum Snapshot {
    /// None is held: the terminal shows itself live.
    #[default]
    Live,
    /// Asked of the session daemon at `since`; it comes to `held_came`.
    Asked { ask: u64, since: Instant },
    /// Held, and the view, its top and rows, that its decorations were last
    /// drawn for: they cover only that view.
    At(Held, Cell<Option<(u64, u32)>>),
    /// It could not be had, and why: each that reads it is told, and it is
    /// not asked for again until it is let go.
    Failed(String),
}

impl Terminal {
    /// The held copy, while there is one.
    pub(in crate::terminal) fn held_copy(&self) -> Option<&Held> {
        match &self.snapshot {
            Snapshot::At(held, _) => Some(held),
            _ => None,
        }
    }

    /// The held copy's generation, while one is held.
    pub(in crate::terminal) fn held(&self) -> Option<u64> {
        self.held_copy().map(|held| held.generation)
    }

    /// The rows of the held copy `generation`. None once it has gone.
    pub(in crate::terminal) fn rows(&self, generation: u64) -> Option<&Arc<HeldRows>> {
        self.held_copy().filter(|held| held.generation == generation).map(|held| &held.rows)
    }

    /// The held copy `generation`: its size and where it is scrolled to. None
    /// once it has gone.
    pub(in crate::terminal) fn view(&self, generation: u64) -> Option<SnapshotView> {
        view(self.host, generation)
    }

    /// The terminal's number for the ask, while the held copy is asked for.
    pub(in crate::terminal) fn asked(&self) -> Option<u64> {
        match self.snapshot {
            Snapshot::Asked { ask, .. } => Some(ask),
            _ => None,
        }
    }

    /// How long the held copy has been asked for, while it is.
    pub(in crate::terminal) fn waited(&self) -> Option<std::time::Duration> {
        match &self.snapshot {
            Snapshot::Asked { since, .. } => Some(since.elapsed()),
            _ => None,
        }
    }

    /// Read the held copy: its generation, or why it could not be had; None
    /// while it is asked for. Whoever reads it first takes it, and the rest
    /// are given the same. A terminal whose shell runs in the session daemon
    /// keeps only its screen, so the daemon's terminal, which holds the
    /// history, is asked for, and comes to `held_came`. Before the shell has
    /// started there is no history, and the surface's own terminal is held
    /// at once.
    pub(in crate::terminal) fn read_held(&mut self) -> Option<Result<u64, String>> {
        if let Snapshot::Live = self.snapshot {
            self.snapshot = match self.session.ask_snapshot() {
                Some(Ok(ask)) => Snapshot::Asked { ask, since: Instant::now() },
                Some(Err(why)) => Snapshot::Failed(why.to_owned()),
                None => {
                    // Its rows are those it shows.
                    let history = self.page().and_then(|mut page| {
                        Some(History { colors: page.colors.take()?, pages: vec![page] })
                    });
                    let mut generation = 0;
                    let held = history
                        .filter(|_| unsafe { nterm_host_snapshot_begin(self.host, &mut generation) })
                        .ok_or_else(|| "Unable to freeze the terminal".to_owned());
                    self.held_from(held.map(|history| (generation, history)))
                }
            };
        }
        match &self.snapshot {
            Snapshot::At(held, _) => Some(Ok(held.generation)),
            Snapshot::Failed(why) => Some(Err(why.clone())),
            Snapshot::Live | Snapshot::Asked { .. } => None,
        }
    }

    /// The held copy asked for with `ask` has come, `bytes` and its `rows`,
    /// or will not, and why: it is read when next it is. One no longer asked
    /// for is dropped unread.
    pub(in crate::terminal) fn held_came(&mut self, ask: u64, copy: Result<(Vec<u8>, Vec<u8>), String>) {
        if self.asked() != Some(ask) {
            return;
        }
        let held = copy.and_then(|(bytes, rows)| {
            let history = History::decode(&rows)?;
            let mut generation = 0;
            unsafe { nterm_host_snapshot_begin_from(self.host, bytes.as_ptr(), bytes.len(), &mut generation) }
                .then_some((generation, history))
                .ok_or_else(|| "Unable to read the session daemon's terminal".to_owned())
        });
        self.snapshot = self.held_from(held);
        self.context().request_repaint();
    }

    /// What is held once the surface shows a copy, as this generation, of
    /// which these are the rows. It shows it at its own size, which may not
    /// be the daemon's yet.
    fn held_from(&self, held: Result<(u64, History), String>) -> Snapshot {
        match held {
            Ok((generation, history)) => {
                let rows = HeldRows::new(&history);
                let rows = view(self.host, generation).map(|view| laid_out(&rows, view)).unwrap_or(rows);
                Snapshot::At(Held { generation, rows: Arc::new(rows) }, Cell::default())
            }
            Err(why) => Snapshot::Failed(why),
        }
    }

    /// Let go of the held copy, of asking for it, or of why it could not be
    /// had: one that comes then is dropped.
    pub(in crate::terminal) fn release_held(&mut self) {
        if let Snapshot::At(held, _) = std::mem::take(&mut self.snapshot) {
            unsafe { nterm_host_snapshot_end(self.host, held.generation) };
        }
    }

    /// Draw on the held copy its one set of decorations: `layers`, the
    /// earlier over the later, and `text` written over cells, with the view
    /// scrolled as `viewport` asks, or left where it is if null. Whether it
    /// could be drawn.
    pub(in crate::terminal) fn draw_held(
        &self,
        layers: &[SnapshotDecorationLayer],
        text: &[SnapshotCellText],
        viewport: *const SnapshotViewportOptions,
    ) -> bool {
        let Snapshot::At(held, drawn) = &self.snapshot else {
            return false;
        };
        // The natives are handed nothing, not an empty list.
        let layer_list = if layers.is_empty() { std::ptr::null() } else { layers.as_ptr() };
        let text_list = if text.is_empty() { std::ptr::null() } else { text.as_ptr() };
        let applied = unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_cell_text(
                self.host,
                held.generation,
                layer_list,
                layers.len(),
                text_list,
                text.len(),
                viewport,
            )
        };
        if applied {
            drawn.set(top_and_rows(self.view(held.generation)));
        }
        applied
    }

    /// Take every decoration off the held copy.
    pub(in crate::terminal) fn clear_held(&self) {
        self.draw_held(&[], &[], std::ptr::null());
    }

    /// Whether the held copy's view has moved since it was last drawn on,
    /// which its decorations then no longer cover.
    pub(in crate::terminal) fn held_stale(&self) -> bool {
        match &self.snapshot {
            Snapshot::At(held, drawn) => top_and_rows(self.view(held.generation)) != drawn.get(),
            _ => false,
        }
    }

    /// Lay the held copy out again at the terminal's new size, carrying
    /// `cells` along to where their text went. Its decorations are gone.
    pub(in crate::terminal) fn reflow_held(&mut self, cells: &mut [SnapshotCell]) -> bool {
        let host = self.host;
        let Snapshot::At(held, drawn) = &mut self.snapshot else {
            return false;
        };
        drawn.set(None);
        if !unsafe { ghostty_ffi::nterm_host_snapshot_resize(host, held.generation, std::ptr::null_mut(), 0) } {
            return false;
        }
        let Some(view) = view(host, held.generation) else {
            return false;
        };
        let rows = laid_out(&held.rows, view);
        let carried = cells.iter_mut().all(|cell| match rows.carried(&held.rows, *cell) {
            Some(now) => {
                *cell = now;
                true
            }
            None => false,
        });
        held.rows = Arc::new(rows);
        carried
    }
}

/// `rows` as the surface wraps the copy it shows. How many blank ones there
/// are at the end is its decision while it draws them.
fn laid_out(rows: &HeldRows, view: SnapshotView) -> HeldRows {
    rows.rewrapped(view.columns, view.total_rows as usize)
}

fn view(host: *mut Host, generation: u64) -> Option<SnapshotView> {
    let mut view = SnapshotView::default();
    unsafe { ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view) }.then_some(view)
}

fn top_and_rows(view: Option<SnapshotView>) -> Option<(u64, u32)> {
    view.map(|view| (view.viewport_top, view.viewport_rows))
}

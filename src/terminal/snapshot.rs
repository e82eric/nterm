//! The pane's held copy of the terminal: taken, waited for, and let go here,
//! and nowhere else.
use crate::actions::AppAction;
use crate::ghostty_ffi::{
    self, Host, SnapshotCell, SnapshotCellText, SnapshotDecorationLayer, SnapshotViewportOptions,
};
use std::cell::Cell;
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

/// How long the held copy is waited for before the wait is said: one that
/// comes sooner shows nothing of it.
pub(super) const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// What the held copy is, or why it could not be had; whether copy mode
/// wanted it; and what copy mode was to do once it was had.
pub(super) type Had = (Result<u64, String>, bool, Option<AppAction>);

/// The pane's held copy of the terminal, which copy mode, and the search
/// bar, quick select and history pickers, show or read.
#[derive(Default)]
pub(super) enum Snapshot {
    /// None is held: the pane shows its live terminal.
    #[default]
    Live,
    /// Asked of the session daemon at `since`; it comes to `came`.
    Asked {
        ask: u64,
        since: Instant,
        /// Copy mode waits for it, and does `then` once it comes.
        copy: bool,
        then: Option<AppAction>,
    },
    /// Held, as this generation, and the view, its top and rows, that its
    /// decorations were last drawn for: they cover only that view.
    At(u64, Cell<Option<(u64, u32)>>),
}

impl Snapshot {
    pub(super) fn generation(&self) -> Option<u64> {
        match self {
            Self::At(generation, _) => Some(*generation),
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

    /// Whether copy mode waits for it.
    pub(super) fn copy_waits(&self) -> bool {
        matches!(self, Self::Asked { copy: true, .. })
    }

    /// How long it has been asked for, while it is.
    pub(super) fn waited(&self) -> Option<std::time::Duration> {
        match self {
            Self::Asked { since, .. } => Some(since.elapsed()),
            _ => None,
        }
    }

    /// Read the held copy of `host`'s terminal: for copy mode if `copy`,
    /// which does `then` once it is had, or else for what is shown over the
    /// terminal. One held is shared, and one asked for is waited for: None
    /// meanwhile. Otherwise it is taken. A pane whose shell runs in the
    /// session daemon keeps only its screen, so the daemon's terminal, which
    /// holds the history, is asked for, and comes to `came`. Before the shell
    /// has started there is no history, and the surface's own terminal is
    /// held at once.
    pub(super) fn read(
        &mut self,
        host: *mut Host,
        session: &std::sync::Arc<crate::session::Link>,
        copy: bool,
        then: Option<AppAction>,
    ) -> Option<Had> {
        match self {
            Self::At(generation, _) => return Some((Ok(*generation), copy, then)),
            Self::Asked { copy: waits, then: wanted, .. } => {
                if copy {
                    (*waits, *wanted) = (true, then);
                }
                return None;
            }
            Self::Live => {}
        }
        let generation = match session.ask_snapshot() {
            Some(Ok(ask)) => {
                *self = Self::Asked { ask, since: Instant::now(), copy, then };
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
        *self = generation.as_ref().map_or(Self::Live, |generation| Self::At(*generation, Cell::default()));
        Some((generation, copy, then))
    }

    /// The held copy asked for with `ask` has come, `bytes`, or will not,
    /// and why. None if it is no longer asked for: it is dropped unread.
    pub(super) fn came(&mut self, host: *mut Host, ask: u64, bytes: Result<Vec<u8>, String>) -> Option<Had> {
        let (copy, then) = match self {
            Self::Asked { ask: asked, copy, then, .. } if *asked == ask => (*copy, then.take()),
            _ => return None,
        };
        let generation = bytes.and_then(|bytes| {
            let mut generation = 0;
            unsafe { nterm_host_snapshot_begin_from(host, bytes.as_ptr(), bytes.len(), &mut generation) }
                .then_some(generation)
                .ok_or_else(|| "Unable to read the session daemon's terminal".to_owned())
        });
        *self = generation.as_ref().map_or(Self::Live, |generation| Self::At(*generation, Cell::default()));
        Some((generation, copy, then))
    }

    /// Let go of the held copy of `host`'s terminal, or of asking for it:
    /// one that comes then is dropped.
    pub(super) fn release(&mut self, host: *mut Host) {
        if let Self::At(generation, _) = std::mem::take(self) {
            unsafe { nterm_host_snapshot_end(host, generation) };
        }
    }

    /// Draw on the held copy its one set of decorations: `layers`, the
    /// earlier over the later, and `text` written over cells, with the view
    /// scrolled as `viewport` asks, or left where it is if null. Whether it
    /// could be drawn.
    pub(super) fn apply(
        &self,
        host: *mut Host,
        layers: &[SnapshotDecorationLayer],
        text: &[SnapshotCellText],
        viewport: *const SnapshotViewportOptions,
    ) -> bool {
        let Self::At(generation, drawn) = self else {
            return false;
        };
        // The natives are handed nothing, not an empty list.
        let layer_list = if layers.is_empty() { std::ptr::null() } else { layers.as_ptr() };
        let text_list = if text.is_empty() { std::ptr::null() } else { text.as_ptr() };
        let applied = unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_cell_text(
                host,
                *generation,
                layer_list,
                layers.len(),
                text_list,
                text.len(),
                viewport,
            )
        };
        if applied {
            drawn.set(view(host, *generation));
        }
        applied
    }

    /// Take every decoration off the held copy.
    pub(super) fn clear(&self, host: *mut Host) {
        self.apply(host, &[], &[], std::ptr::null());
    }

    /// Whether the held copy's view has moved since it was last drawn on,
    /// which its decorations then no longer cover.
    pub(super) fn stale(&self, host: *mut Host) -> bool {
        match self {
            Self::At(generation, drawn) => view(host, *generation) != drawn.get(),
            _ => false,
        }
    }

    /// Lay the held copy out again at the terminal's new size, carrying
    /// `cells` along to where their text went. Its decorations are gone.
    pub(super) fn reflow(&self, host: *mut Host, cells: &mut [SnapshotCell]) -> bool {
        let Self::At(generation, drawn) = self else {
            return false;
        };
        drawn.set(None);
        unsafe {
            ghostty_ffi::nterm_host_snapshot_resize(host, *generation, cells.as_mut_ptr(), cells.len())
        }
    }
}

/// The held copy `generation`'s view: its top and rows.
fn view(host: *mut Host, generation: u64) -> Option<(u64, u32)> {
    ghostty_ffi::snapshot_view(host, generation).map(|view| (view.viewport_top, view.viewport_rows))
}

/// Row `row` of the held copy `generation`, as copy mode and quick select
/// read text.
pub(super) fn read_row(
    host: *mut Host,
    generation: u64,
    row: u64,
) -> Option<nfm_egui::copy_mode::TextRow> {
    let data = crate::ghostty_ffi::read_snapshot_row(host, generation, row, false)?;
    Some(nfm_egui::copy_mode::TextRow {
        text: String::from_utf8(data.text).ok()?,
        columns: data.columns,
        wraps_to_next: data.wraps_to_next,
    })
}

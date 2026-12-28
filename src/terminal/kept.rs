//! The copy that the pane has the daemon keep of its rows, which copy mode and
//! quick select are on: see `nterm_session::copying`. The daemon does with it
//! what is typed, and sends what is seen of it in place of the shell's screen.
use super::Terminal;
use crate::terminal::marks::{Labels, Marks};
use nfm_egui::keys;
use nterm_session::copying::{Copying, Shown, Start};
use nterm_session::input::{Input, ROWS_A_NOTCH};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the copy is waited for before the wait is said: one that comes
/// sooner shows nothing of it.
pub(in crate::terminal) const WAIT_SHOWN: Duration = Duration::from_millis(200);

/// How many of the keys last typed for copy mode are kept, for what one of them
/// may open: more than are ever on their way.
const TYPED: usize = 256;

/// The copy as it is laid out in so many columns: what the cells chosen in it
/// are of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CopyAt {
    pub(crate) number: u32,
    pub(crate) columns: u16,
}

pub(super) struct Kept {
    number: u32,
    /// The columns and rows it was last laid out in.
    size: [u16; 2],
    since: Instant,
    /// The number of what was typed last, or of the start of copy mode after it,
    /// and of the last start: see `copying::Said`.
    last: u32,
    started: u32,
    /// The last that were typed, by their numbers, and what each was made of.
    typed: VecDeque<(u32, Vec<egui::Event>)>,
    /// How far the wheel has been turned over it that is less than a row.
    unscrolled: f64,
}

impl Terminal {
    /// Have the daemon keep a copy of the rows, if it does not.
    pub(in crate::terminal) fn keep(&mut self) -> CopyAt {
        if let Some(copy) = self.kept() {
            return copy;
        }
        self.copies += 1;
        let (columns, rows) = self.grid_size();
        let (number, size) = (self.copies, [columns, rows]);
        self.kept = Some(Kept { number, size, since: Instant::now(), last: 0, started: 0, typed: VecDeque::new(), unscrolled: 0.0 });
        self.copying(Copying::Open { number, size });
        CopyAt { number, columns }
    }

    /// The copy, while there is one.
    pub(in crate::terminal) fn kept(&self) -> Option<CopyAt> {
        self.kept.as_ref().map(|kept| CopyAt { number: kept.number, columns: kept.size[0] })
    }

    /// Nothing reads the copy any more.
    pub(in crate::terminal) fn let_go(&mut self) {
        if self.kept.take().is_some() {
            self.copying(Copying::Close);
        }
    }

    /// Have the daemon do something with the copy.
    pub(in crate::terminal) fn copying(&self, what: Copying) {
        self.session.done(&Input::Copying(what));
    }

    /// Have copy mode start on the copy there is, or a new one. Nothing if it is
    /// on: it may have ended without that being known here yet, and what is done
    /// after this is then done in a new one.
    pub(in crate::terminal) fn start_copy(&mut self, wheel: bool, padding: u32, words: Vec<String>) {
        self.keep();
        let kept = self.kept.as_mut().expect("a copy");
        kept.last += 1;
        kept.started = kept.last;
        let number = kept.last;
        self.copying(Copying::Start(Start { number, wheel, padding, words }));
    }

    /// Whether copy mode is over, which the daemon says it is after what has the
    /// number `after`: not if it was started again since.
    pub(in crate::terminal) fn is_over(&self, after: u32) -> bool {
        self.kept.as_ref().is_none_or(|kept| kept.started <= after)
    }

    /// What is seen of the copy, once it is.
    pub(in crate::terminal) fn shown(&self) -> Option<Arc<Shown>> {
        let kept = self.kept.as_ref()?;
        self.watched.live.shows().copy.filter(|copy| copy.number == kept.number)
    }

    /// Have these drawn on the copy's screen that has these hints.
    pub(in crate::terminal) fn label(&self, hints: u32, marks: Marks) {
        if let Some(copy) = self.kept() {
            self.watched.live.label(Labels { copy: copy.number, hints, marks });
        }
    }

    /// How long the copy has been waited for, while nothing is seen of it.
    pub(in crate::terminal) fn waited(&self) -> Option<Duration> {
        self.kept.as_ref().filter(|_| self.shown().is_none()).map(|kept| kept.since.elapsed())
    }

    /// Have the copy laid out for the pane as large as it is now. Whether it was
    /// not.
    pub(in crate::terminal) fn fit_copy(&mut self) -> bool {
        let (columns, rows) = self.grid_size();
        let Some(kept) = &mut self.kept else { return false };
        if std::mem::replace(&mut kept.size, [columns, rows]) == [columns, rows] {
            return false;
        }
        self.copying(Copying::Resize([columns, rows]));
        true
    }

    /// This was typed for copy mode, which is on: see `input::Event::Typed`.
    pub(super) fn typed(&mut self, keys: Vec<keys::Event>, or: Vec<Input>, from: Vec<egui::Event>) {
        let Some(kept) = &mut self.kept else { return };
        kept.last += 1;
        kept.typed.push_back((kept.last, from));
        if kept.typed.len() > TYPED {
            kept.typed.pop_front();
        }
        let number = kept.last;
        self.session.done(&Input::Typed { number, keys, or });
    }

    /// What was typed after what has the number `after`: for what that opened.
    pub(in crate::terminal) fn typed_after(&self, after: u32) -> Vec<egui::Event> {
        let typed = self.kept.iter().flat_map(|kept| &kept.typed);
        typed.filter(|(number, _)| *number > after).flat_map(|(_, from)| from).cloned().collect()
    }

    /// A turn of the wheel by `y` pixels, or notches unless `pixels`, scrolls
    /// the copy as it does a terminal of Ghostty's: see
    /// `Surface.scrollCallback`.
    pub(super) fn wheel_copy(&mut self, y: f64, pixels: bool) {
        let cell = f64::from(self.cells().1);
        let Some(kept) = &mut self.kept else { return };
        kept.unscrolled += if pixels {
            y
        } else if cfg!(target_os = "macos") && y != 0.0 {
            y.signum() * y.abs().max(1.0) * cell * ROWS_A_NOTCH
        } else {
            y * cell * ROWS_A_NOTCH
        };
        let rows = (kept.unscrolled / cell).trunc();
        kept.unscrolled -= rows * cell;
        self.copying(Copying::Scroll { rows: -rows as i64, down: y < 0.0 });
    }
}

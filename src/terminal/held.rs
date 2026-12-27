//! The terminal's held copy of itself: taken, waited for, drawn on and let
//! go here, and nowhere else.
use super::Terminal;
use nfm_egui::copy_mode::{CellPosition, View as CopyView};
use crate::grid::lines::pictures::Pictures;
use crate::grid::{Album, Painter, Rows};
use crate::terminal::rows::{Held, HeldRows, Marks};
use std::sync::Arc;
use std::time::Instant;

/// How long the held copy is waited for before the wait is said: one that
/// comes sooner shows nothing of it.
pub(in crate::terminal) const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// How long the picture of a held copy that is gone stays for want of another.
const LEFT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// The terminal's held copy of itself, which copy mode, and the search
/// bar, quick select and history pickers, show or read.
#[derive(Default)]
pub(super) enum Holding {
    /// None is held: the terminal shows itself live.
    #[default]
    Live,
    /// Asked of the session daemon at `since`; it comes to `held_came`.
    Asked { ask: u64, since: Instant },
    At(Copied),
    /// It could not be had, and why: each that reads it is told, and it is
    /// not asked for again until it is let go.
    Failed(String),
}

/// The held copy, and what is seen of it.
pub(super) struct Copied {
    held: Held,
    /// The first row in view, and how many there are.
    top: u64,
    height: u32,
    marks: Marks,
    /// The rows in view with the marks on them, once they have been drawn.
    page: Option<Arc<Rows>>,
    /// The pictures of the rows that have come, which the terminal may have no
    /// more.
    album: Arc<Album>,
}

/// Where the view of a held copy goes.
#[derive(Clone, Copy)]
pub(in crate::terminal) enum Scroll {
    Stay,
    /// No further than it takes to have the cell's row in view, with this many
    /// rows around it.
    Reveal(CellPosition, u32),
    /// To this row as the first.
    Top(u64),
}

impl Copied {
    /// Keep those of its pictures that are in `album`.
    fn take_pictures(&mut self, album: &Album) {
        for placed in &self.held.rows.pictures().placed {
            if let Some(image) = album.get(&placed.pixels).filter(|_| !self.album.contains_key(&placed.pixels)) {
                Arc::make_mut(&mut self.album).insert(placed.pixels, image.clone());
                self.page = None;
            }
        }
    }

    fn view(&self) -> CopyView {
        let rows = &self.held.rows;
        CopyView {
            cursor: rows.cursor(),
            viewport_top: self.top,
            total_rows: rows.len(),
            viewport_rows: self.height,
            columns: rows.columns(),
        }
    }

    /// The last row that can be the first in view.
    fn last_top(&self) -> u64 {
        self.held.rows.len() - u64::from(self.height)
    }

    fn scroll(&mut self, scroll: Scroll) {
        let top = match scroll {
            Scroll::Stay => self.top,
            Scroll::Reveal(cell, padding) => revealed(self.top, self.height, cell.y, padding),
            Scroll::Top(top) => top,
        };
        let top = top.min(self.last_top());
        if top != std::mem::replace(&mut self.top, top) {
            self.page = None;
        }
    }
}

/// The first row of a view of `height` rows once `row` is in it with `padding`
/// rows around it, or as many as there is room for.
fn revealed(top: u64, height: u32, row: u64, padding: u32) -> u64 {
    let last = u64::from(height) - 1;
    let padding = u64::from(padding).min(last / 2);
    top.min(row.saturating_sub(padding)).max((row + padding).saturating_sub(last))
}

impl Terminal {
    /// The held copy, while there is one.
    pub(in crate::terminal) fn held_copy(&self) -> Option<&Held> {
        match &self.holding {
            Holding::At(copied) => Some(&copied.held),
            _ => None,
        }
    }

    fn copied(&mut self) -> Option<&mut Copied> {
        match &mut self.holding {
            Holding::At(copied) => Some(copied),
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
    pub(in crate::terminal) fn view(&self, generation: u64) -> Option<CopyView> {
        match &self.holding {
            Holding::At(copied) if copied.held.generation == generation => Some(copied.view()),
            _ => None,
        }
    }

    /// The terminal's number for the ask, while the held copy is asked for.
    pub(in crate::terminal) fn asked(&self) -> Option<u64> {
        match self.holding {
            Holding::Asked { ask, .. } => Some(ask),
            _ => None,
        }
    }

    /// How long the held copy has been asked for, while it is.
    pub(in crate::terminal) fn waited(&self) -> Option<std::time::Duration> {
        match &self.holding {
            Holding::Asked { since, .. } => Some(since.elapsed()),
            _ => None,
        }
    }

    /// Read the held copy: its generation, or why it could not be had; None
    /// while it is asked for. Whoever reads it first takes it, and the rest
    /// are given the same. A terminal whose shell runs in the session daemon
    /// keeps only its screen, so the daemon's terminal, which holds the
    /// history, is asked for, and comes to `held_came`. Before the shell has
    /// started there is no history, and the rows the surface shows are held at
    /// once.
    pub(in crate::terminal) fn read_held(&mut self) -> Option<Result<u64, String>> {
        if let Holding::Live = self.holding {
            self.holding = match self.session.ask_history() {
                Some(Ok(ask)) => Holding::Asked { ask, since: Instant::now() },
                Some(Err(why)) => Holding::Failed(why.to_owned()),
                None => {
                    let rows = self.page().and_then(|mut page| {
                        HeldRows::new(&page.colors.take()?, Pictures::default(), std::iter::once(Ok(page))).ok()
                    });
                    self.held_from(rows.ok_or_else(|| "Unable to read the terminal's rows".to_owned()))
                }
            };
        }
        match &self.holding {
            Holding::At(copied) => Some(Ok(copied.held.generation)),
            Holding::Failed(why) => Some(Err(why.clone())),
            Holding::Live | Holding::Asked { .. } => None,
        }
    }

    /// The held copy asked for with `ask` has come, or will not, and why: it
    /// is read when next it is. One no longer asked for is dropped unread.
    pub(in crate::terminal) fn held_came(&mut self, ask: u64, rows: Result<HeldRows, String>) {
        if self.asked() == Some(ask) {
            self.holding = self.held_from(rows);
            self.context().request_repaint();
        }
    }

    /// What is held once there are `rows`, the last of them in view. They are
    /// laid out at the surface's size, which may not be the daemon's yet.
    fn held_from(&mut self, rows: Result<HeldRows, String>) -> Holding {
        let rows = match rows {
            Ok(rows) => rows,
            Err(why) => return Holding::Failed(why),
        };
        self.copies += 1;
        let (columns, height) = self.grid_size();
        let rows = rows.rewrapped(columns.into()).ending(rows.blank(), height.into());
        let mut copied = Copied {
            held: Held { generation: self.copies, rows: Arc::new(rows) },
            top: 0,
            height: height.into(),
            marks: Marks::default(),
            page: None,
            album: Arc::default(),
        };
        copied.top = copied.last_top();
        Holding::At(copied)
    }

    /// Let go of the held copy, of asking for it, or of why it could not be
    /// had: one that comes then is dropped.
    pub(in crate::terminal) fn release_held(&mut self) {
        if let Holding::At(_) = std::mem::take(&mut self.holding)
            && let Some(painter) = &self.copy_painter
        {
            // The shell is watched again from now on.
            self.see();
            if painter.shows_rows() && self.awaits_picture() {
                self.left = Some(Instant::now());
                self.wake.context.request_repaint_after(LEFT_SHOWN);
            } else {
                painter.leave();
            }
        }
    }

    /// What draws a held copy that is gone, while there is nothing to show in
    /// its place.
    pub(super) fn left_painter(&self) -> Option<&Painter> {
        let shown = self.awaits_picture() && self.left.is_some_and(|since| since.elapsed() < LEFT_SHOWN);
        self.copy_painter.as_ref().filter(|_| shown)
    }

    /// Scroll the held copy.
    pub(in crate::terminal) fn scroll_held(&mut self, scroll: Scroll) {
        if let Some(copied) = self.copied() {
            copied.scroll(scroll);
        }
    }

    /// Have these marks on the held copy, and no others. They have to be those
    /// of the rows in view alone.
    pub(in crate::terminal) fn mark_held(&mut self, marks: Marks) {
        if let Some(copied) = self.copied()
            && copied.marks != marks
        {
            (copied.marks, copied.page) = (marks, None);
        }
    }

    /// A turn of the wheel by `y` pixels, or notches unless `pixels`, scrolls
    /// the held copy as it does a terminal of Ghostty's: see
    /// `Surface.scrollCallback`.
    pub(super) fn wheel_held(&mut self, y: f64, pixels: bool) {
        let cell = f64::from(self.cells().1);
        let [precise, notch] = self.app.scroll_multiplier();
        self.unscrolled += if pixels {
            y * precise
        } else if cfg!(target_os = "macos") && y != 0.0 {
            y.signum() * y.abs().max(1.0) * cell * notch
        } else {
            y * cell * notch
        };
        let rows = (self.unscrolled / cell).trunc();
        self.unscrolled -= rows * cell;
        if let Some(copied) = self.copied() {
            copied.scroll(Scroll::Top(copied.top.saturating_add_signed(-rows as i64)));
        }
    }

    /// Lay the held copy out again at the terminal's new size, carrying
    /// `cells` along to where their text went. Its marks are gone.
    pub(in crate::terminal) fn reflow_held(&mut self, cells: &mut [CellPosition]) {
        let (columns, height) = self.grid_size();
        let Some(copied) = self.copied() else { return };
        let (before, height) = (copied.held.rows.clone(), u32::from(height));
        let rows = before.resized(columns.into(), copied.height as usize, height as usize);
        let first = rows.carried(&before, CellPosition { x: 0, y: copied.top }).expect("a row of the copy");
        for cell in cells {
            *cell = rows.carried(&before, *cell).expect("a cell of the copy");
        }
        copied.held.rows = Arc::new(rows);
        (copied.height, copied.marks, copied.page) = (height, Marks::default(), None);
        copied.scroll(Scroll::Top(first.y));
    }

    /// Have what is seen of the held copy drawn, if there is one, unless it is.
    /// The window is woken once it has been.
    pub(in crate::terminal) fn draw_held(&mut self) {
        let (size, scale) = (self.size, self.scale);
        let Holding::At(copied) = &mut self.holding else { return };
        copied.take_pictures(&self.session.album());
        let page = copied.page.get_or_insert_with(|| {
            let (rows, album) = (&copied.held.rows, copied.album.clone());
            let (page, pictures) = (rows.page(copied.top, copied.height, &copied.marks), rows.pictures_from(copied.top, copied.height));
            Arc::new(Rows { page, pictures, album })
        });
        let painter = self.copy_painter
            .get_or_insert_with(|| Painter::new(self.app.clone(), &self.gpu));
        painter.ask_rows(&self.wake.context, page.clone(), size, scale);
    }

    /// Whether a picture of the held copy is being drawn.
    pub(in crate::terminal) fn awaits_held(&self) -> bool {
        self.copy_painter.as_ref().is_some_and(|painter| painter.awaits_rows())
    }

    /// Let go of what drew a held copy that is gone. Not before the frame it
    /// was last in is on the screen, so this is called as another begins.
    pub(super) fn drop_painter(&mut self) {
        if !matches!(self.holding, Holding::At(_)) && self.left_painter().is_none() {
            self.copy_painter = None;
        }
    }

    /// What draws the held copy, once a picture of it is there to show in
    /// place of the terminal's.
    pub(super) fn held_painter(&self) -> Option<&Painter> {
        let painter = self.copy_painter.as_ref().filter(|_| matches!(self.holding, Holding::At(_)))?;
        painter.take_rows(&self.wake.context).then_some(painter)
    }

    /// Whether a picture of the held copy covers the terminal's own.
    pub(super) fn covered(&self) -> bool {
        matches!(self.holding, Holding::At(_)) && self.copy_painter.as_ref().is_some_and(Painter::shows_rows)
    }
}

#[cfg(test)]
mod tests {
    use super::revealed;

    #[test]
    fn a_row_is_revealed_with_rows_around_it_and_no_further() {
        let top = |row, padding| revealed(40, 20, row, padding);
        assert_eq!([43, 56, 42, 57, 10, 90, 0].map(|row| top(row, 3)), [40, 40, 39, 41, 7, 74, 0]);
        assert_eq!([39, 40, 59, 60].map(|row| top(row, 0)), [39, 40, 40, 41]);
        // In a low view there is less around it, and the row is in it.
        for height in 1..8 {
            for row in [0, 9, 10, 11, 50, 99] {
                let top = revealed(10, height, row, 3);
                assert!((top..top + u64::from(height)).contains(&row), "{height}, {row}");
            }
        }
    }
}

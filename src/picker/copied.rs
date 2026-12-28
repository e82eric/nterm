//! What a scrollback picker lists: rows of the copy that the session daemon keeps
//! of the pane's. The daemon finds them, and says what is around the selected
//! one. The page is open before the daemon has said that it runs the picker, and
//! what is typed meanwhile is asked of it then.
use super::source::Snapshot;
use crate::session::{Previewed, Shown};
use crate::terminal::HeldRows;
use nfm_egui::Cancellation;
use nfm_egui::copy_mode::CellRange;
use nfm_egui::fed::{Asked, Feed, Found, Rows};
use nfm_egui::styled_document::{DocumentBuilder, StyledDocument};
use nterm_session::held::Part;
use nterm_session::protocol::PreviewKind;
use std::ops::Range;
use std::sync::{Arc, Mutex};

/// The rows had around one show for another too that is no further away than
/// this. The daemon sends more than that.
const NEAR: u64 = 125;

#[derive(Default)]
pub(super) struct Copied {
    /// The pane's number for the picker, which the daemon says as it opens it.
    ask: Option<u64>,
    state: Mutex<State>,
    /// The rows last had, around this one.
    around: Mutex<Option<(u64, Around)>>,
}

/// Rows of the copy as a preview has them, and the last of them.
pub(super) type Around = (Arc<StyledDocument>, u64);

#[derive(Default)]
struct State {
    /// The picker, once the daemon runs it.
    shown: Option<Arc<Shown>>,
    /// What the page asked last, and how many times it has asked: that is what
    /// the daemon has as the revision, as the page counts anew when it is given
    /// the rows of a line that is split and these again.
    asked: Option<Asked>,
    asks: u64,
    feed: Option<Feed<Snapshot>>,
    /// Found before there was one.
    early: Option<Found<Snapshot>>,
}

impl Copied {
    pub(super) fn new(ask: Option<u64>) -> Self {
        Self { ask, ..Self::default() }
    }

    /// Whether it is the one the pane asked for with this number, and is not
    /// open.
    pub(super) fn awaits(&self, ask: u64) -> bool {
        self.ask == Some(ask) && self.state.lock().unwrap().shown.is_none()
    }

    /// Have what `make` makes, with what it is to ask with, shown the rows.
    pub(super) fn feed<T>(self: &Arc<Self>, make: impl FnOnce(Box<dyn Fn(Asked) + Send + Sync>) -> (T, Feed<Snapshot>)) -> T {
        self.state.lock().unwrap().feed = None;
        let asks = self.clone();
        let (made, feed) = make(Box::new(move |asked| asks.ask(asked)));
        let mut state = self.state.lock().unwrap();
        if let Some(found) = state.early.take() {
            feed.found(found);
        }
        state.feed = Some(feed);
        made
    }

    fn ask(&self, asked: Asked) {
        let mut state = self.state.lock().unwrap();
        state.asks += 1;
        state.early = None;
        state.asked = Some(asked);
        state.say();
    }

    /// The daemon runs the picker: `shown`.
    pub(super) fn open(self: &Arc<Self>, shown: Arc<Shown>) {
        let fed = Arc::downgrade(self);
        shown.feed(move |found, ranges| {
            if let Some(fed) = fed.upgrade() {
                fed.found(found, ranges);
            }
        });
        let mut state = self.state.lock().unwrap();
        state.shown = Some(shown);
        state.say();
    }

    fn found(&self, found: Found<Rows>, ranges: Vec<CellRange>) {
        let mut state = self.state.lock().unwrap();
        let Some(asked) = state.asked.clone().filter(|_| found.revision == state.asks) else { return };
        let ranges = found.results.iter().map(|result| result.node_index).zip(ranges).collect();
        state.give(Found {
            revision: asked.revision,
            query: found.query,
            source: Arc::new(Snapshot::Copied(found.source, ranges)),
            epoch: found.epoch,
            append_only: found.append_only,
            results: found.results,
            matched: found.matched,
            total: found.total,
            skipped: found.skipped,
            done: found.done,
        });
    }

    /// There will be no rows.
    pub(super) fn give_none(&self) {
        let mut state = self.state.lock().unwrap();
        let Some(asked) = state.asked.clone() else { return };
        state.give(Found {
            revision: asked.revision,
            query: asked.query,
            source: Arc::new(Snapshot::Copied(Arc::default(), Default::default())),
            epoch: 0,
            append_only: true,
            results: Vec::new(),
            matched: 0,
            total: 0,
            skipped: 0,
            done: true,
        });
    }

    /// The rows around row `row` of `searched`: asked of the daemon and waited for.
    pub(super) fn part(&self, searched: &Snapshot, row: usize, cancelled: &dyn Fn() -> bool) -> Result<Part, String> {
        let Snapshot::Copied(rows, _) = searched else { return Err("The rows have changed".into()) };
        let shown = self.state.lock().unwrap().shown.clone().ok_or("The picker is not open")?;
        match shown.preview_of(rows, row, cancelled)? {
            Previewed { bytes: Some((PreviewKind::Rows, bytes)), .. } => Part::decode(&bytes),
            _ => Err("The session daemon sent no rows".into()),
        }
    }

    /// What shows for row `row` of `searched`, whose cells are `range`.
    pub(super) fn around(&self, searched: &Snapshot, row: usize, range: CellRange, cancel: &Cancellation) -> Result<Around, String> {
        let y = range.start.y;
        let last = self.around.lock().unwrap().clone();
        if let Some((_, around)) = last.filter(|(at, _)| at.abs_diff(y) <= NEAR) {
            return Ok(around);
        }
        let part = self.part(searched, row, &|| cancel.is_cancelled())?;
        let (first, [before, lines]) = (part.first, part.lines);
        let builder = DocumentBuilder::default().with_source_origin(first as usize).with_lines_among(before as usize, lines as usize);
        let rows = part.rows()?;
        let around = (document(builder, &rows, 0..rows.len())?, first + rows.len() - 1);
        *self.around.lock().unwrap() = Some((y, around.clone()));
        Ok(around)
    }

    /// The page has gone, or is to show nothing of it any more.
    pub(super) fn close(&self) {
        if let Some(shown) = &self.state.lock().unwrap().shown {
            shown.close(None);
        }
    }
}

impl State {
    /// Ask the daemon what was asked last, if it runs the picker.
    fn say(&self) {
        if let (Some(shown), Some(asked)) = (&self.shown, &self.asked) {
            shown.ask(Asked { revision: self.asks, ..asked.clone() });
        }
    }

    fn give(&mut self, found: Found<Snapshot>) {
        match &self.feed {
            Some(feed) => feed.found(found),
            None => self.early = Some(found),
        }
    }
}

/// `builder` with these of the rows.
pub(super) fn document(mut builder: DocumentBuilder, rows: &HeldRows, these: Range<u64>) -> Result<Arc<StyledDocument>, String> {
    for y in these {
        let row = rows.trimmed_row(y).expect("one of its rows");
        builder.push_row(&row.text, &row.columns, row.wraps_to_next, &crate::terminal::rows::styles(rows, y))?;
    }
    Ok(builder.finish())
}

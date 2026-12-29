//! The picture of a shell's screen, drawn by a thread of its own from what the
//! shell's daemon sends of it.
//!
//! The daemon sends what is different from the screen it sent before, and the
//! next once that was taken. The thread takes one when the picture before it is
//! in the window, or none is awaited, and draws it. So nothing is drawn that is
//! never seen, what the shell showed in between is skipped by the daemon, and
//! what it shows last is always drawn. The window waits for none of it.
use super::lines::{Page, Text};
use super::TerminalStyle;
use super::links::link_at;
use super::{Album, Drawer, Drawings, Image, LinkCells, Look, Scene};
use crate::graphics::{Context, Frame};
use crate::terminal::marks::{Labels, Marks};
use nterm_session::copying::Shown;
use nterm_session::arrange::Cells;
use nfm_line_renderer::{Figures, completes};
use nterm_session::screen::{Change, Modes, Screen};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a blinking cursor is seen, and then not: as in Ghostty's own
/// terminals.
const BLINK: Duration = Duration::from_millis(600);
/// How long a cursor that was made to be seen is left so by what the shell
/// writes, which makes it so again after that.
const SEEN: Duration = Duration::from_millis(500);
/// How large the pixels of a figure are made: one that is drawn larger is drawn from these.
const WIDEST: f32 = 8192.0;
const LARGEST: f32 = (32 << 20) as f32;
/// When there are more than so many pixels of figures, those out of view go.
const KEPT: usize = 32 << 20;

/// The window's end of it.
pub(crate) struct Live {
    shared: Arc<Shared>,
    style: Rc<TerminalStyle>,
    context: Context,
    /// The scale and the settings that the thread's renderer was made for.
    made: Cell<Option<(f32, u64)>>,
}

/// Where what the daemon sends goes in: from the whole screen on, as it began to
/// be sent with this turn of being watched.
#[derive(Clone)]
pub(crate) struct Feeder(Arc<Shared>, u64);

/// What a change is sent with: it is called once the change is taken.
pub(crate) type Took = Box<dyn FnOnce() + Send>;

/// How large the picture is, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    Size([u32; 2]),
    /// As large as the shell's rows are, with cells of this size.
    Cells(Cells),
}

/// What the screen last taken says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Shows {
    pub(crate) modes: Modes,
    /// The cursor's column and row, if it is in view.
    pub(crate) cursor: Option<[u16; 2]>,
    /// How far the first cell is from the left and the top of its picture.
    pub(crate) edges: [u32; 2],
    /// If it is of a copy of the rows.
    pub(crate) copy: Option<Arc<Shown>>,
    /// Of a page whose lines are not all a cell high: where each is, in hundredths of a
    /// cell from the page's top, and how large its text is.
    pub(crate) lines: Option<Arc<[(i64, u16)]>>,
}

/// The mouse is over the pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pointed {
    pub(crate) cell: [u16; 2],
    /// A click there opens a link.
    pub(crate) opens: bool,
}

/// The link that was found where the mouse is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Link {
    pub(crate) at: Pointed,
    pub(crate) to: To,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum To {
    /// The program said so (OSC 8).
    Said(String),
    /// Text that reads as one, from its first cell to its last.
    Read { text: String, cells: [[u16; 2]; 2] },
}

struct Shared {
    slot: Mutex<Slot>,
    asked: Condvar,
}

struct Slot {
    /// How often the pane has begun to be watched.
    turn: u64,
    /// The least time from one picture to the next.
    pace: Duration,
    /// Whether the picture drawn last is of a screen that was sent since.
    current: bool,
    /// Nobody looks at it: see `Live::rest`.
    rests: bool,
    /// What was sent and not yet taken, of that turn.
    change: Option<(Vec<u8>, Took)>,
    /// The pictures that have come.
    album: Arc<Album>,
    /// And the figures.
    drawings: Arc<Drawings>,
    drawn_as: DrawnAs,
    pointed: Option<Pointed>,
    link: Option<Link>,
    /// What to draw with from now on.
    renderer: Option<Drawer>,
    /// The picture that the window has yet to take.
    drawn: Option<Frame>,
    shows: Shows,
    /// Since when a blinking cursor is seen.
    blinks: Instant,
    closing: bool,
}

/// How the screen is drawn.
#[derive(Clone, PartialEq)]
struct DrawnAs {
    /// None until the window has said.
    fit: Option<Fit>,
    focused: bool,
    /// What an input method is composing.
    composed: String,
    /// What a screen with hints is marked with.
    labels: Option<Arc<Labels>>,
}

impl Shared {
    fn new() -> Arc<Self> {
        let slot = Slot {
            turn: 0,
            pace: Duration::ZERO,
            current: false,
            rests: false,
            change: None,
            album: Arc::default(),
            drawings: Arc::default(),
            drawn_as: DrawnAs { fit: None, focused: false, composed: String::new(), labels: None },
            pointed: None,
            link: None,
            renderer: None,
            drawn: None,
            shows: Shows::default(),
            blinks: Instant::now(),
            closing: false,
        };
        Arc::new(Self { slot: Mutex::new(slot), asked: Condvar::new() })
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Feeder {
    /// Have `change` drawn, and `took` called once the next can be sent. It is
    /// of the screen that the ones before it made.
    pub(crate) fn feed(&self, change: Vec<u8>, took: Took) {
        let mut slot = self.0.slot();
        // Of one watched before there may still be one on its way.
        if slot.turn == self.1 {
            slot.change = Some((change, took));
        }
        drop(slot);
        self.0.asked.notify_one();
    }

    /// These are the pictures and the figures that have come by now.
    pub(crate) fn show(&self, album: Arc<Album>, drawings: Arc<Drawings>) {
        let mut slot = self.0.slot();
        (slot.album, slot.drawings) = (album, drawings);
        drop(slot);
        self.0.asked.notify_one();
    }
}

#[cfg(test)]
impl Feeder {
    /// Keeps what it is fed.
    pub(crate) fn to_nobody() -> Self {
        Self(Shared::new(), 0)
    }

    /// Take what came last, and say so.
    pub(crate) fn taken(&self) -> Option<Change> {
        let (bytes, took) = self.0.slot().change.take()?;
        took();
        Some(Change::decode(&bytes).unwrap())
    }
}

impl Live {
    /// `wake` is called whenever there is a picture to `take`.
    pub(crate) fn new(style: Rc<TerminalStyle>, context: &Context, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let shared = Shared::new();
        let theirs = shared.clone();
        style.threads.start("pane", move || run(&theirs, &wake))?;
        Ok(Self { shared, style, context: context.clone(), made: Cell::new(None) })
    }

    /// For what is sent from now on, which begins with the whole screen. The
    /// picture stays as it is until there is one of that.
    pub(crate) fn feeder(&self) -> Feeder {
        let mut slot = self.shared.slot();
        slot.turn += 1;
        slot.current = false;
        slot.rests = false;
        let unused = (slot.change.take(), slot.drawn.take());
        let turn = slot.turn;
        drop(slot);
        drop(unused);
        Feeder(self.shared.clone(), turn)
    }

    /// Nobody looks at it until the next `feeder` is asked for: no texture is kept
    /// but those of the pictures that were drawn. To be said again once one of these
    /// is let go.
    pub(crate) fn rest(&self) {
        self.shared.slot().rests = true;
        self.shared.asked.notify_one();
    }

    /// Whether a picture was drawn since the last `feeder` was asked for.
    pub(crate) fn is_current(&self) -> bool {
        self.shared.slot().current
    }

    /// Have it drawn as large as `fit` says at `scale`, with the font and the
    /// configuration there are now.
    pub(crate) fn fit(&self, fit: Fit, scale: f32) {
        let made = (scale, self.style.settings());
        let renderer = (self.made.get() != Some(made))
            .then(|| self.style.drawer(&self.context, scale))
            .transpose()
            .unwrap_or_else(|error| {
                say("A pane cannot be drawn", &error);
                None
            });
        self.made.set(Some(made));
        let mut slot = self.shared.slot();
        if renderer.is_none() && slot.drawn_as.fit == Some(fit) {
            return;
        }
        slot.drawn_as.fit = Some(fit);
        let unused = renderer.and_then(|renderer| slot.renderer.replace(renderer));
        drop(slot);
        self.shared.asked.notify_one();
        // One that was never taken is freed here, where it was made.
        drop(unused);
    }

    /// The same, as large as the shell is.
    pub(crate) fn fit_shell(&self, scale: f32) {
        if let Some(cells) = self.style.cells(scale, 0.0) {
            self.fit(Fit::Cells(cells), scale);
        }
    }

    /// Have no picture drawn sooner than this after the one before.
    pub(crate) fn pace(&self, pace: Duration) {
        self.shared.slot().pace = pace;
    }

    pub(crate) fn focus(&self, focused: bool) {
        let mut slot = self.shared.slot();
        slot.drawn_as.focused = focused;
        slot.blinks = Instant::now();
        drop(slot);
        self.shared.asked.notify_one();
    }

    /// An input method is composing `text`, or no longer if it is empty.
    pub(crate) fn compose(&self, text: &str) {
        self.shared.slot().drawn_as.composed = text.to_owned();
        self.shared.asked.notify_one();
    }

    /// Have the screen that has their hints marked with these.
    pub(crate) fn label(&self, labels: Labels) {
        self.shared.slot().drawn_as.labels = Some(Arc::new(labels));
        self.shared.asked.notify_one();
    }

    /// The mouse is there, or no longer over the pane.
    pub(crate) fn point(&self, at: Option<Pointed>) {
        let mut slot = self.shared.slot();
        if slot.pointed != at {
            slot.pointed = at;
            drop(slot);
            self.shared.asked.notify_one();
        }
    }

    /// The link where the mouse was said to be, if it has been looked for.
    pub(crate) fn link(&self) -> Option<Link> {
        let slot = self.shared.slot();
        slot.link.clone().filter(|link| Some(link.at) == slot.pointed)
    }

    /// A key was pressed: a blinking cursor is seen.
    pub(crate) fn typed(&self) {
        self.shared.slot().see();
        self.shared.asked.notify_one();
    }

    /// The picture drawn since the last, if there is one.
    pub(crate) fn take(&self) -> Option<Frame> {
        let drawn = self.shared.slot().drawn.take();
        if drawn.is_some() {
            self.shared.asked.notify_one();
        }
        drawn
    }

    pub(crate) fn shows(&self) -> Shows {
        self.shared.slot().shows.clone()
    }
}

impl Drop for Live {
    /// The thread is not waited for.
    fn drop(&mut self) {
        let mut slot = self.shared.slot();
        slot.closing = true;
        let unused = (slot.change.take(), slot.drawn.take());
        drop(slot);
        drop(unused);
        self.shared.asked.notify_one();
    }
}

impl Slot {
    fn see(&mut self) {
        if self.blinks.elapsed() >= SEEN {
            self.blinks = Instant::now();
        }
    }

    /// Whether a cursor that `blinks` is seen now, and until when.
    fn blink(&self, blinks: bool) -> (bool, Option<Instant>) {
        if !blinks {
            return (true, None);
        }
        let turns = (self.blinks.elapsed().as_millis() / BLINK.as_millis()) as u32;
        (turns.is_multiple_of(2), Some(self.blinks + BLINK * (turns + 1)))
    }
}

fn say(what: &str, error: &str) {
    crate::error_log::error("pane", what, error);
}

/// What the thread keeps of what it draws.
struct Drawing {
    screen: Screen,
    /// What it says of the copy that it is of.
    copy: Option<Arc<Shown>>,
    /// The rows that were drawn with marks on them.
    marked: Vec<u16>,
    /// The pictures it was last drawn with.
    album: Arc<Album>,
    drawings: Arc<Drawings>,
    /// The pixels of those, and the size that each was last made at, also if it could not be.
    figures: Figures,
    made: HashMap<u64, [u32; 2]>,
    /// The rows that were not drawn as they are now.
    changed: Vec<u16>,
    renderer: Option<Drawer>,
    /// When it was last drawn.
    drawn: Option<Instant>,
    /// How it was last drawn, with a blinking cursor seen or not, and these
    /// links underlined.
    last: Option<(DrawnAs, bool, Vec<LinkCells>)>,
    /// The turn of being watched that the screen is of: none is before any of
    /// the shell's has come.
    turn: u64,
    pointed: Option<Pointed>,
    link: Option<Link>,
    /// What of it is underlined.
    underlined: Vec<LinkCells>,
}

impl Drawing {
    fn new() -> Self {
        Self {
            screen: Screen::blank(),
            copy: None,
            marked: Vec::new(),
            album: Arc::default(),
            drawings: Arc::default(),
            figures: Figures::default(),
            made: HashMap::new(),
            changed: Vec::new(),
            renderer: None,
            drawn: None,
            last: None,
            turn: 0,
            pointed: None,
            link: None,
            underlined: Vec::new(),
        }
    }

    fn shows(&self) -> Shows {
        let edges = self.renderer.as_ref().map_or([0, 0], Drawer::edges);
        let page = &self.screen.page;
        let size = |y: usize| page.lines.get(y).and_then(|line| line.form).unwrap_or_default().size;
        let lines = (!page.is_even()).then(|| page.tops().enumerate().map(|(y, top)| (top, size(y))).collect());
        Shows { modes: self.screen.modes, cursor: page.cursor.at, edges, copy: self.copy.clone(), lines }
    }

    /// Look for the link where the mouse is. There is none if that panics: the
    /// pane is drawn without one, and it is looked for again with what comes next.
    fn find_link(&mut self) {
        (self.link, self.underlined) = (None, Vec::new());
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.look_for_link())) {
            (self.link, self.underlined) = (None, Vec::new());
            say("The link under the mouse could not be looked for", &crate::native_error::panic_detail(panic.as_ref()));
        }
    }

    fn look_for_link(&mut self) {
        let page = &self.screen.page;
        let Some(at) = self.pointed.filter(|at| at.cell[0] < page.columns && at.cell[1] < page.rows) else { return };
        let said = if at.opens { said_link(page, at.cell) } else { 0 };
        if said != 0 {
            self.underlined = cells_of_link(page, said);
            self.link = Some(Link { at, to: To::Said(page.links[usize::from(said) - 1].clone()) });
            return;
        }
        let Some(cells) = link_at(page, at.cell) else { return };
        if at.opens {
            let [first, last] = cells;
            self.underlined = (first[1]..=last[1])
                .map(|y| LinkCells {
                    y,
                    first: if y == first[1] { first[0] } else { page.lines.get(usize::from(y)).map_or(0, |line| line.hang) },
                    last: if y == last[1] { last[0] } else { page.columns - 1 },
                })
                .collect();
        }
        self.link = Some(Link { at, to: To::Read { text: text_of(page, cells), cells } });
    }

    /// A figure of what is shown that has no pixels at the size it is drawn at.
    fn unmade(&self) -> Option<(u64, [u32; 2])> {
        let figures = self.renderer.as_ref()?.figures(&self.screen.page);
        let sized = figures.into_iter().map(|(number, size)| (number, made_at(size)));
        sized.filter(|(number, _)| self.drawings.contains_key(number)).find(|(number, size)| self.made.get(number) != Some(size))
    }

    /// Make its pixels, and have it drawn with them.
    fn make(&mut self, number: u64, size: [u32; 2]) {
        self.made.insert(number, size);
        let Some(figure) = self.drawings.get(&number) else { return };
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| figure.draw(size)))
            .unwrap_or_else(|panic| Err(crate::native_error::panic_detail(panic.as_ref())))
            .and_then(|pixels| Image::new(0, size, pixels));
        let pixels = |size: &[u32; 2]| size[0] as usize * size[1] as usize;
        if self.made.values().map(pixels).sum::<usize>() > KEPT {
            let page = &self.screen.page;
            let is_seen = |number: &u64| page.lines.iter().any(|line| line.form.and_then(|form| form.figure).is_some_and(|figure| figure.number == *number));
            self.made.retain(|number, _| is_seen(number));
            self.figures.retain(|number, _| is_seen(number));
        }
        let shown = made.or_else(|error| {
            say("A figure cannot be drawn", &error);
            figure.refused(&error).draw(size).and_then(|pixels| Image::new(0, size, pixels))
        });
        if let Ok(image) = shown {
            self.figures.insert(number, Arc::new(image));
        }
        self.last = None;
    }

    /// Whether the cursor blinks, where there is one to be seen.
    fn blinks(&self) -> bool {
        let cursor = &self.screen.page.cursor;
        cursor.at.is_some() && cursor.visible && cursor.blinking && !cursor.password_input
    }

    /// Whether it is known what to draw: before the shell's first screen that
    /// is a pane with nothing in it, which has to have a size.
    fn has_what_to_draw(&self, drawn_as: &DrawnAs) -> bool {
        drawn_as.fit.is_some_and(|fit| self.turn != 0 || matches!(fit, Fit::Size(_)))
    }

    fn draw(&mut self, drawn_as: &DrawnAs, seen: bool) -> Result<Frame, String> {
        self.find_link();
        let page = &self.screen.page;
        let size = match drawn_as.fit.ok_or("a pane that has no size")? {
            Fit::Size(size) => size,
            Fit::Cells(cells) => cells.size(page.columns, page.rows),
        };
        let renderer = self.renderer.as_mut().ok_or("nothing to draw with")?;
        // The renderer has a cursor at its place only where each line is a cell high.
        let hollow = !drawn_as.focused && page.is_even();
        // Of rows with marks on them others are given, now and as they go.
        let marks = self.screen.copy.as_ref().map(|copy| (copy.top, marks_of(copy, drawn_as.labels.as_deref(), hollow)));
        self.changed.append(&mut self.marked);
        self.marked.extend(marks.iter().flat_map(|(top, marks)| marks.rows(*top, page.rows)));
        self.changed.extend(&self.marked);
        let marked = marks.filter(|_| !self.marked.is_empty()).map(|(top, marks)| {
            let mut page = page.clone();
            marks.put_on(&mut page, top);
            page
        });
        let page = marked.as_ref().unwrap_or(page);
        let look = Look {
            focused: drawn_as.focused,
            blink_visible: seen,
            composed: &drawn_as.composed,
            links: &self.underlined,
        };
        let (pictures, album) = (&self.screen.pictures, &self.album);
        let figures = &self.figures;
        let frame = renderer.draw(&Scene { page, changed: &self.changed, pictures, album, figures, look: &look, size })?;
        self.changed.clear();
        Ok(frame)
    }
}

/// The size that the pixels of a figure are made at that is drawn as large as `size`.
fn made_at(size: [u32; 2]) -> [u32; 2] {
    let [width, height] = size.map(|side| side.max(1) as f32);
    let shown = (WIDEST / width.max(height)).min((LARGEST / (width * height)).sqrt()).min(1.0);
    [width, height].map(|side| ((side * shown).round() as u32).max(1))
}

/// What is marked on a copy's rows: what a quick select does if it is over that.
/// Copy mode's cursor is `hollow` or not.
fn marks_of(copy: &Shown, labels: Option<&Labels>, hollow: bool) -> Marks {
    match copy.hints {
        Some(hints) => labels.filter(|labels| (labels.copy, labels.hints) == (copy.number, hints)).map_or_else(Marks::default, |labels| labels.marks.clone()),
        None => Marks::of(copy, hollow),
    }
}

/// The cells of each span of row `y`: the first, how many, and its link.
fn spans(page: &Page, y: u16) -> impl Iterator<Item = (u16, u16, u16)> {
    let mut next = 0;
    page.lines.get(usize::from(y)).into_iter().flat_map(|line| &line.spans).map(move |span| {
        let cells = span.text.cells() as u16;
        next += cells;
        (next - cells, cells, span.link)
    })
}

/// The link that the program gave a cell, or zero.
fn said_link(page: &Page, [x, y]: [u16; 2]) -> u16 {
    spans(page, y).find(|(first, cells, _)| (*first..first + cells).contains(&x)).map_or(0, |(_, _, link)| link)
}

/// Every cell with that link.
fn cells_of_link(page: &Page, link: u16) -> Vec<LinkCells> {
    let of = |y| spans(page, y).filter(|(_, _, of)| *of == link).map(move |(first, cells, _)| LinkCells { y, first, last: first + cells - 1 });
    (0..page.rows).flat_map(of).collect()
}

/// The text from one cell to another, whose rows go on in each other.
pub(super) fn text_of(page: &Page, [first, last]: [[u16; 2]; 2]) -> String {
    let mut text = String::new();
    for (y, line) in (first[1]..=last[1]).zip(page.lines.iter().skip(first[1].into())) {
        let mut x = 0;
        let mut add = |cells: u16, part: &str| {
            if x >= line.hang && ([first[1], first[0]]..=[last[1], last[0]]).contains(&[y, x]) {
                text.push_str(part);
            }
            x += cells;
        };
        for span in &line.spans {
            match &span.text {
                Text::Narrow(of) => of.chars().for_each(|c| add(1, c.encode_utf8(&mut [0; 4]))),
                Text::Wide(of) => of.chars().for_each(|c| add(2, c.encode_utf8(&mut [0; 4]))),
                Text::Cluster { text, cells } => add((*cells).into(), text),
                Text::Blank(cells) => (0..*cells).for_each(|_| add(1, " ")),
                Text::Filler => add(1, ""),
            }
        }
    }
    text
}

fn run(shared: &Shared, wake: &impl Fn()) {
    let mut drawing = Drawing::new();
    while let Some(next) = next(shared, &mut drawing) {
        let (change, drawn_as) = match next {
            Next::Draw(change, drawn_as) => (change, drawn_as),
            Next::Point(at) => {
                drawing.pointed = at;
                drawing.find_link();
                shared.slot().link = drawing.link.clone();
                continue;
            }
            Next::Make(number, size) => {
                drawing.make(number, size);
                continue;
            }
        };
        if let Some((turn, bytes, took)) = change {
            match Change::decode(&bytes).and_then(|change| drawing.screen.take(change)) {
                Ok(rows) => {
                    drawing.changed.extend(rows);
                    drawing.copy = drawing.screen.copy.clone().map(Arc::new);
                    drawing.turn = turn;
                }
                Err(error) => say("What a shell shows cannot be read", &error),
            }
            shared.slot().shows = drawing.shows();
            // The next is on its way while this is drawn.
            took();
        }
        let (seen, _) = shared.slot().blink(drawn_as.focused && drawing.blinks());
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drawing.draw(&drawn_as, seen)))
            .unwrap_or_else(|panic| Err(crate::native_error::panic_detail(panic.as_ref())));
        drawing.last = Some((drawn_as, seen, drawing.underlined.clone()));
        match drawn {
            Ok(frame) => {
                drawing.drawn = Some(Instant::now());
                let mut slot = shared.slot();
                slot.current = drawing.turn == slot.turn;
                slot.link = drawing.link.clone();
                slot.shows = drawing.shows();
                // One that nobody takes is released here: no frame of the
                // window's has sampled it.
                if !slot.closing {
                    slot.drawn = Some(frame);
                }
                drop(slot);
                wake();
            }
            Err(error) => {
                // Some of the rows may have been built and others not.
                drawing.changed = (0..drawing.screen.page.rows).collect();
                say("What a shell shows could not be drawn", &error);
            }
        }
    }
}

enum Next {
    /// What has come, with its turn, and how it is to be drawn.
    Draw(Option<(u64, Vec<u8>, Took)>, DrawnAs),
    /// The mouse is somewhere else.
    Point(Option<Pointed>),
    /// There is time to make this figure's pixels, at this size.
    Make(u64, [u32; 2]),
}

/// Wait until there is something else to draw and the window has taken what was
/// drawn. None once the pane is closed.
fn next(shared: &Shared, drawing: &mut Drawing) -> Option<Next> {
    let mut slot = shared.slot();
    loop {
        if slot.closing {
            return None;
        }
        if let Some(renderer) = slot.renderer.take() {
            drawing.changed = (0..drawing.screen.page.rows).collect();
            drawing.last = None;
            drawing.renderer = Some(renderer);
        }
        if !Arc::ptr_eq(&slot.album, &drawing.album) {
            if completes(&slot.album, &drawing.album, &drawing.screen.pictures) {
                drawing.last = None;
            }
            drawing.album = slot.album.clone();
        }
        if !Arc::ptr_eq(&slot.drawings, &drawing.drawings) {
            drawing.drawings = slot.drawings.clone();
            let Drawing { drawings, figures, made, .. } = drawing;
            figures.retain(|number, _| drawings.contains_key(number));
            made.retain(|number, _| drawings.contains_key(number));
        }
        if slot.pointed != drawing.pointed && drawing.renderer.is_some() && drawing.changed.is_empty() {
            return Some(Next::Point(slot.pointed));
        }
        let (seen, until) = slot.blink(slot.drawn_as.focused && drawing.blinks());
        let taken = slot.drawn.is_none() && drawing.renderer.is_some() && slot.drawn_as.fit.is_some();
        // Too soon after the last until then.
        let soon = drawing.drawn.map(|drawn| drawn + slot.pace).filter(|due| *due > Instant::now());
        let can = taken && soon.is_none();
        if can && let Some((bytes, took)) = slot.change.take() {
            slot.see();
            // Whether it blinks is for what has come to say.
            return Some(Next::Draw(Some((slot.turn, bytes, took)), slot.drawn_as.clone()));
        }
        let looks_as = |(drawn_as, was, underlined): &(DrawnAs, bool, Vec<LinkCells>)| {
            (drawn_as, *was, underlined) == (&slot.drawn_as, seen, &drawing.underlined)
        };
        if can && drawing.has_what_to_draw(&slot.drawn_as) && !drawing.last.as_ref().is_some_and(looks_as) {
            return Some(Next::Draw(None, slot.drawn_as.clone()));
        }
        if let Some((number, size)) = drawing.unmade() {
            return Some(Next::Make(number, size));
        }
        if slot.rests && let Some(renderer) = &mut drawing.renderer {
            renderer.rest();
        }
        slot = match soon.or(until).filter(|_| taken) {
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                shared.asked.wait_timeout(slot, left).unwrap_or_else(|error| error.into_inner()).0
            }
            None => shared.asked.wait(slot).unwrap_or_else(|error| error.into_inner()),
        };
    }
}

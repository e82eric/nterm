//! The picture of a shell's screen, drawn by a thread of its own from what the
//! shell's daemon sends of it.
//!
//! The daemon sends what is different from the screen it sent before, and the
//! next once that was taken. The thread takes one when the picture before it is
//! in the window, or none is awaited, and draws it. So nothing is drawn that is
//! never seen, what the shell showed in between is skipped by the daemon, and
//! what it shows last is always drawn. The window waits for none of it.
use super::page::Library;
use super::thread::Returned;
use super::Renderer;
use crate::graphics::Context;
use crate::painter::Frame;
use nterm_session::arrange::Cells;
use nterm_session::lines::screen::{Change, Modes, Screen};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a blinking cursor is seen, and then not: as in Ghostty's own
/// terminals.
const BLINK: Duration = Duration::from_millis(600);
/// How long a cursor that was made to be seen is left so by what the shell
/// writes, which makes it so again after that.
const SEEN: Duration = Duration::from_millis(500);

/// The window's end of it.
pub(crate) struct Live {
    shared: Arc<Shared>,
    library: Rc<dyn Library>,
    context: Context,
    /// The scale and the settings the thread's grid was made for.
    made: Cell<Option<(f32, u64)>>,
}

/// Where what the daemon sends goes in.
#[derive(Clone)]
pub(crate) struct Feeder(Arc<Shared>);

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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Shows {
    pub(crate) modes: Modes,
    /// The cursor's row, if it is in view.
    pub(crate) cursor_row: Option<u16>,
}

struct Shared {
    slot: Mutex<Slot>,
    asked: Condvar,
}

struct Slot {
    /// What was sent and not yet taken.
    change: Option<(Vec<u8>, Took)>,
    look: Look,
    /// What to draw with from now on.
    renderer: Option<Renderer>,
    /// The picture that the window has yet to take.
    drawn: Option<Frame>,
    shows: Shows,
    /// Since when a blinking cursor is seen.
    blinks: Instant,
    closing: bool,
}

/// How the screen is drawn.
#[derive(Clone, PartialEq)]
struct Look {
    /// None until the window has said.
    fit: Option<Fit>,
    focused: bool,
}

impl Shared {
    fn new() -> Arc<Self> {
        let slot = Slot {
            change: None,
            look: Look { fit: None, focused: false },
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
        self.0.slot().change = Some((change, took));
        self.0.asked.notify_one();
    }
}

#[cfg(test)]
impl Feeder {
    /// Keeps what it is fed.
    pub(crate) fn to_nobody() -> Self {
        Self(Shared::new())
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
    pub(crate) fn new(library: Rc<dyn Library>, context: &Context, ctx: &egui::Context, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let shared = Shared::new();
        let theirs = shared.clone();
        library.threads().start("pane", ctx, move |returned| run(&theirs, returned, &wake))?;
        Ok(Self { shared, library, context: context.clone(), made: Cell::new(None) })
    }

    pub(crate) fn feeder(&self) -> Feeder {
        Feeder(self.shared.clone())
    }

    /// Have it drawn as large as `fit` says at `scale`, with the font and the
    /// configuration there are now.
    pub(crate) fn fit(&self, fit: Fit, scale: f32) {
        let made = (scale, self.library.settings());
        let renderer = (self.made.get() != Some(made))
            .then(|| Renderer::new(self.library.app(), &self.context, scale.into(), None, [1, 1]))
            .transpose()
            .unwrap_or_else(|error| {
                say("A pane cannot be drawn", &error);
                None
            });
        self.made.set(Some(made));
        let mut slot = self.shared.slot();
        if renderer.is_none() && slot.look.fit == Some(fit) {
            return;
        }
        slot.look.fit = Some(fit);
        let unused = renderer.and_then(|renderer| slot.renderer.replace(renderer));
        drop(slot);
        self.shared.asked.notify_one();
        // One that was never taken is freed here, where it was made.
        drop(unused);
    }

    pub(crate) fn focus(&self, focused: bool) {
        let mut slot = self.shared.slot();
        slot.look.focused = focused;
        slot.blinks = Instant::now();
        drop(slot);
        self.shared.asked.notify_one();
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
        self.shared.slot().shows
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
    /// The rows that its grid does not have as they are now.
    changed: Vec<u16>,
    renderer: Option<Renderer>,
    /// How it was last drawn, and whether a blinking cursor was seen then.
    last: Option<(Look, bool)>,
    /// None of the shell's has come yet.
    blank: bool,
}

impl Drawing {
    fn shows(&self) -> Shows {
        Shows { modes: self.screen.modes, cursor_row: self.screen.page.cursor.at.map(|[_, y]| y) }
    }

    /// Whether the cursor blinks, where there is one to be seen.
    fn blinks(&self) -> bool {
        let cursor = &self.screen.page.cursor;
        cursor.at.is_some() && cursor.visible && cursor.blinking && !cursor.password_input
    }

    /// Whether it is known what to draw: before the shell's first screen that
    /// is a pane with nothing in it, which has to have a size.
    fn has_what_to_draw(&self, look: &Look) -> bool {
        look.fit.is_some_and(|fit| !self.blank || matches!(fit, Fit::Size(_)))
    }

    fn draw(&mut self, look: &Look, seen: bool) -> Result<Frame, String> {
        let page = &self.screen.page;
        let size = match look.fit.ok_or("a pane that has no size")? {
            Fit::Size(size) => size,
            Fit::Cells(cells) => cells.size(page.columns, page.rows),
        };
        let renderer = self.renderer.as_mut().ok_or("nothing to draw with")?;
        renderer.context.fits(size)?;
        renderer.resize(size);
        self.changed.retain(|y| *y < page.rows);
        renderer.give(page, &self.changed)?;
        self.changed.clear();
        renderer.draw(look.focused, seen)
    }
}

fn run(shared: &Shared, returned: &Returned, wake: &impl Fn()) {
    let mut drawing = Drawing { screen: Screen::blank(), changed: Vec::new(), renderer: None, last: None, blank: true };
    while let Some((change, look)) = next(shared, returned, &mut drawing) {
        if let Some((bytes, took)) = change {
            match Change::decode(&bytes).and_then(|change| drawing.screen.take(change)) {
                Ok(rows) => {
                    drawing.changed.extend(rows);
                    drawing.blank = false;
                }
                Err(error) => say("What a shell shows cannot be read", &error),
            }
            shared.slot().shows = drawing.shows();
            // The next is on its way while this is drawn.
            took();
        }
        let (seen, _) = shared.slot().blink(look.focused && drawing.blinks());
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drawing.draw(&look, seen)))
            .unwrap_or_else(|panic| Err(crate::native_error::panic_detail(panic.as_ref())));
        drawing.last = Some((look, seen));
        match drawn {
            Ok(frame) => {
                let mut slot = shared.slot();
                // One that nobody takes is released here: no frame of the
                // window's has sampled it.
                if !slot.closing {
                    slot.drawn = Some(frame);
                }
                drop(slot);
                wake();
            }
            Err(error) => {
                // Its grid may have some of the rows and not others.
                drawing.changed = (0..drawing.screen.page.rows).collect();
                say("What a shell shows could not be drawn", &error);
            }
        }
    }
}

/// Wait until there is something else to draw and the window has taken what was
/// drawn: what has come, and how it is to be drawn. None once the pane is
/// closed.
fn next(shared: &Shared, returned: &Returned, drawing: &mut Drawing) -> Option<(Option<(Vec<u8>, Took)>, Look)> {
    let mut slot = shared.slot();
    loop {
        if slot.closing {
            let unused = slot.renderer.take();
            drop(slot);
            drawing.renderer.take().into_iter().chain(unused).for_each(|renderer| returned.give_back(renderer));
            return None;
        }
        if let Some(renderer) = slot.renderer.take() {
            drawing.changed = (0..drawing.screen.page.rows).collect();
            drawing.last = None;
            if let Some(old) = drawing.renderer.replace(renderer) {
                returned.give_back(old);
            }
        }
        let (seen, until) = slot.blink(slot.look.focused && drawing.blinks());
        let can = slot.drawn.is_none() && drawing.renderer.is_some() && slot.look.fit.is_some();
        if can && slot.change.is_some() {
            slot.see();
            // Whether it blinks is for what has come to say.
            return Some((slot.change.take(), slot.look.clone()));
        }
        let looks_as = |(look, was): &(Look, bool)| *look == slot.look && *was == seen;
        if can && drawing.has_what_to_draw(&slot.look) && !drawing.last.as_ref().is_some_and(looks_as) {
            return Some((None, slot.look.clone()));
        }
        slot = match until.filter(|_| can) {
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                shared.asked.wait_timeout(slot, left).unwrap_or_else(|error| error.into_inner()).0
            }
            None => shared.asked.wait(slot).unwrap_or_else(|error| error.into_inner()),
        };
    }
}

//! Draws one of npicker's pages with a grid, as the page's host: see
//! `nfm_egui::PagePainter`. And small, the rows a terminal elsewhere shows: see
//! `Painter::small`.
//!
//! npicker asks for the page every pass. One that is as it was is neither
//! made into rows nor drawn again, and is painted by the same callback, by
//! which the window knows that nothing changed. Any other is drawn by a
//! thread of the page's own (`thread`). It mostly has it in the same pass,
//! which waits for it a little. If not, the last frame shows on, and the window
//! is woken once there is another.
use super::thread::{Drawing, Job, Threads};
use super::{App, Picture, Renderer, lines};
use crate::graphics::Context;
use crate::painter::{PaintCallback, Shrunk};
use nfm_egui::GridPage;
use nterm_session::arrange::Cells;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long one pass of a window's UI waits, for all its pages together, for
/// the frames it has asked for. A page that differs by a line or by all of its
/// text takes 1 to 3 ms, up to the size of a whole screen, and one with many
/// characters that nothing has drawn before takes tens of them, which is not
/// worth waiting for: see `tests::page_timing`.
pub(crate) const WAIT: Duration = Duration::from_millis(4);

/// What a painter has of the app, and keeps for as long as it has a grid.
pub(crate) trait Library {
    fn app(&self) -> App;
    /// Another number once the font or the configuration is another.
    fn settings(&self) -> u64;
    /// How a terminal fits cells, at `scale` pixels to a point.
    fn cells(&self, scale: f32) -> Option<Cells>;
    /// The threads that draw with this app: it waits for them before it goes.
    fn threads(&self) -> &Threads;
}

/// Makes the painter of each page, which are all made of the same.
#[derive(Clone)]
pub(crate) struct PainterFactory {
    library: Rc<dyn Library>,
    context: Context,
}

impl PainterFactory {
    pub(crate) fn new(library: Rc<dyn Library>, context: &Context) -> Self {
        Self { library, context: context.clone() }
    }

    /// One for a page that has none yet. It has a thread and a grid from the
    /// first time it is asked to draw.
    pub(crate) fn painter(&self) -> Rc<Painter> {
        Rc::new(Painter::new(self.library.clone(), &self.context))
    }
}

/// Draws one page. Another page needs one of its own.
pub(crate) struct Painter {
    // Let go of before the app.
    state: RefCell<State>,
    context: Context,
    library: Rc<dyn Library>,
}

struct State {
    /// From the first page on.
    drawing: Option<Drawing>,
    /// The scale and the settings of the grid that the thread was last given,
    /// unless it could not draw with it.
    made: Option<(f32, u64)>,
    /// The page last asked for.
    asked: Option<Asked>,
    /// The number of times the thread was asked for one, which is that page's.
    turn: u64,
    /// The thread has yet to answer that.
    waits: bool,
    /// The window's pass in which a page was last asked for.
    pass: u64,
    /// What the frame in `picture` was made from.
    shown: Option<Asked>,
    picture: Picture,
    /// The last page that was tried could not be drawn: npicker draws until
    /// there is a frame again.
    failed: bool,
    /// The error last logged.
    said: String,
}

/// What there is to draw.
#[derive(Clone)]
pub(super) enum Source {
    /// A page of npicker's, in a place of its own.
    Page(Arc<GridPage>),
    /// What a terminal elsewhere shows, as a pane without focus draws it.
    Rows(Arc<lines::Page>),
}

/// A page, and what else its looks depend on.
#[derive(Clone)]
pub(super) struct Asked {
    pub(super) source: Source,
    /// In pixels.
    pub(super) size: [u32; 2],
    scale: f32,
    settings: u64,
}

impl Asked {
    /// Whether it is drawn as `other` is.
    fn looks_as(&self, other: &Self) -> bool {
        (self.size, self.scale, self.settings) == (other.size, other.scale, other.settings)
            && match (&self.source, &other.source) {
                (Source::Page(page), Source::Page(other)) => {
                    (page.columns, page.rows, page.cell) == (other.columns, other.rows, other.cell)
                        && (page.background, page.foreground) == (other.background, other.foreground)
                        && page.cells == other.cells
                }
                (Source::Rows(rows), Source::Rows(other)) => Arc::ptr_eq(rows, other),
                _ => false,
            }
    }
}

impl State {
    /// Wait no more for what was asked of the thread.
    fn forget(&mut self) {
        if let Some(drawing) = self.drawing.as_ref().filter(|_| self.waits) {
            drawing.forget(self.turn);
        }
        self.waits = false;
    }
}

impl Painter {
    pub(crate) fn new(library: Rc<dyn Library>, context: &Context) -> Self {
        let state = State {
            drawing: None,
            made: None,
            asked: None,
            turn: 0,
            waits: false,
            pass: 0,
            shown: None,
            picture: Picture::new(context),
            failed: false,
            said: String::new(),
        };
        Self { state: RefCell::new(state), context: context.clone(), library }
    }

    /// The size of a cell in points, of as many whole pixels as a terminal's
    /// at `scale`.
    pub(crate) fn cell(&self, scale: f32) -> Option<egui::Vec2> {
        let cells = self.library.cells(scale)?;
        Some(egui::vec2(cells.cell_width as f32, cells.cell_height as f32) / scale)
    }

    /// Ask the thread for a page. It wakes the window for it if `wake`, and
    /// otherwise once `take` has found that it is not there.
    fn ask(&self, state: &mut State, ctx: &egui::Context, asked: Asked, wake: bool) -> Result<(), String> {
        // wgpu only logs one that is too large, and then nothing in the window
        // is drawn.
        let limit = self.context.device().limits().max_texture_dimension_2d;
        let [width, height] = asked.size;
        if width.max(height) > limit {
            return Err(format!("{width} by {height} pixels, of {limit} at the most"));
        }
        let drawing = match &mut state.drawing {
            Some(drawing) => drawing,
            none => none.insert(Drawing::start(self.library.threads(), ctx)?),
        };
        // A grid has the font and the settings that there were when it was made.
        let made = (asked.scale, asked.settings);
        let (app, scale) = (self.library.app(), asked.scale.into());
        let renderer = match asked.source {
            _ if state.made == Some(made) => None,
            Source::Page(_) => Some(Renderer::bare(app, &self.context, scale, asked.size)?),
            Source::Rows(_) => Some(Renderer::new(app, &self.context, scale, None, asked.size)?),
        };
        state.made = Some(made);
        state.turn += 1;
        state.waits = true;
        drawing.ask(Job { turn: state.turn, asked }, renderer, wake);
        Ok(())
    }

    /// Take what the thread has drawn. `waits` for what it was just asked for,
    /// which it was if `asks`.
    fn take(&self, state: &mut State, ctx: &egui::Context, asks: bool, waits: bool) -> Result<(), String> {
        let mut waits_for_it = asks && waits;
        while state.waits {
            let Some(drawing) = &state.drawing else { break };
            let limit = if waits_for_it { left_to_wait(ctx) } else { Duration::ZERO };
            let start = Instant::now();
            let answer = drawing.answer(state.turn, limit);
            if !limit.is_zero() {
                waited(ctx, start.elapsed());
            }
            if let Some(drawn) = answer.drawn {
                state.picture.show(drawn.frame);
                if let Source::Page(page) = &drawn.asked.source {
                    state.picture.set_fill(page.background);
                }
                state.waits = drawn.turn < state.turn;
                state.shown = Some(drawn.asked);
                state.failed = false;
            }
            let Some((turn, error)) = answer.failed else { break };
            state.made = None;
            if turn == state.turn {
                return Err(error);
            }
            // It was an earlier page. This one has yet to be tried, with
            // another grid.
            self.say(state, &error);
            let asked = state.asked.clone().expect("it waits for a page");
            self.ask(state, ctx, asked, false)?;
            waits_for_it = waits;
        }
        Ok(())
    }

    /// Have `now` drawn unless it is, and take what there is. `waits` for it a
    /// little.
    fn update(&self, state: &mut State, ctx: &egui::Context, now: Asked, waits: bool) {
        let same = |other: &Option<Asked>| other.as_ref().is_some_and(|other| other.looks_as(&now));
        let pass = ctx.cumulative_pass_nr();
        if pass > std::mem::replace(&mut state.pass, pass) + 1 && !same(&state.shown) {
            // Something else was in its place since, as an error is among the
            // previews of a picker. The page before that is not to be seen
            // after it: whoever looks has left it.
            state.forget();
            state.picture.clear();
            (state.asked, state.shown) = (None, None);
        }
        let mut result = Ok(());
        let mut asks = false;
        if !same(&state.asked) {
            state.asked = Some(now.clone());
            if !state.failed && same(&state.shown) {
                // It is as it was before what is being drawn.
                state.forget();
            } else {
                asks = true;
                result = self.ask(state, ctx, now, false);
            }
        }
        if let Err(error) = result.and_then(|()| self.take(state, ctx, asks, waits)) {
            self.failed(state, &error);
        }
    }

    fn failed(&self, state: &mut State, error: &str) {
        self.say(state, error);
        state.forget();
        state.picture.clear();
        (state.shown, state.failed) = (None, true);
    }

    /// Have `rows` drawn, which a pane is to show in place of its terminal and
    /// at its size, unless they are what was last asked for. Nothing waits for
    /// them: the window is woken once there is a frame, which `take_rows` takes.
    pub(crate) fn ask_rows(&self, ctx: &egui::Context, rows: Arc<lines::Page>, size: [u32; 2], scale: f32) {
        let state = &mut *self.state.borrow_mut();
        let now = Asked { source: Source::Rows(rows), size, scale, settings: self.library.settings() };
        if state.asked.as_ref().is_some_and(|asked| asked.looks_as(&now)) {
            return;
        }
        state.asked = Some(now.clone());
        if let Err(error) = self.ask(state, ctx, now, true) {
            self.failed(state, &error);
        }
    }

    /// Have `callback` paint the newest frame there is of such rows. Whether
    /// there is one.
    pub(crate) fn take_rows(&self, ctx: &egui::Context) -> bool {
        let state = &mut *self.state.borrow_mut();
        if let Err(error) = self.take(state, ctx, false, false) {
            self.failed(state, &error);
        }
        state.shown.is_some()
    }

    /// Whether `callback` paints a frame of such rows.
    pub(crate) fn shows_rows(&self) -> bool {
        self.state.borrow().shown.is_some()
    }

    /// Whether rows are being drawn that were asked for.
    pub(crate) fn awaits_rows(&self) -> bool {
        self.state.borrow().waits
    }

    /// The rows are not shown any more, nor any that are being drawn. The frame
    /// stays until there is one of others: the window may have yet to draw it.
    pub(crate) fn leave(&self) {
        let state = &mut *self.state.borrow_mut();
        state.forget();
        (state.asked, state.shown) = (None, None);
    }

    /// What paints the frame last taken.
    pub(crate) fn callback(&self) -> PaintCallback {
        self.state.borrow().picture.callback()
    }

    /// As `callback`, in a miniature of the pane, which is painted as well.
    pub(crate) fn also_small(&self, pane: Shrunk) -> PaintCallback {
        crate::painter::miniature(self.state.borrow().picture.painter.clone(), pane)
    }

    /// As `TerminalPainter::set_corner_radius`.
    pub(crate) fn set_corner_radius(&self, radius: f32) {
        self.state.borrow().picture.painter.lock().set_corner_radius(radius);
    }

    /// Draw `rows`, which a terminal elsewhere shows, as its pane here would be
    /// drawn without focus. Whether there is a frame of them, which `miniature`
    /// paints. The thread is not waited for: it wakes the window.
    pub(crate) fn small(&self, ctx: &egui::Context, rows: Arc<lines::Page>) -> bool {
        let state = &mut *self.state.borrow_mut();
        let scale = ctx.pixels_per_point();
        let Some(cells) = self.library.cells(scale) else { return false };
        let size = [
            u32::from(rows.columns) * cells.cell_width + cells.edge_x,
            u32::from(rows.rows) * cells.cell_height + cells.edge_y,
        ];
        self.update(state, ctx, Asked { source: Source::Rows(rows), size, scale, settings: self.library.settings() }, false);
        state.shown.is_some()
    }

    /// What paints `pane`, with the frame last drawn in it, scaled to the place
    /// it is given: the same until the frame or the pane is another.
    pub(crate) fn miniature(&self, pane: Shrunk) -> PaintCallback {
        self.state.borrow_mut().picture.small(pane)
    }

    /// Log `error` unless it was the last one that was.
    fn say(&self, state: &mut State, error: &str) {
        if state.said != error {
            crate::error_log::error("page", "A page's text is not drawn as a terminal's", error);
            state.said = error.to_owned();
        }
    }
}

/// What is left of `WAIT` in this pass of the window's.
fn left_to_wait(ctx: &egui::Context) -> Duration {
    WAIT.saturating_sub(spent(ctx))
}

fn wait_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("waited for pages").with(ctx.viewport_id())
}

/// How long this pass has waited.
pub(crate) fn spent(ctx: &egui::Context) -> Duration {
    // Asked before the context is locked for its data: one that is locked twice
    // waits forever once another thread wants to change it in between.
    let (pass, id) = (ctx.cumulative_pass_nr(), wait_id(ctx));
    let known: Option<(u64, Duration)> = ctx.data(|data| data.get_temp(id));
    known.filter(|(of, _)| *of == pass).map_or(Duration::ZERO, |(_, spent)| spent)
}

fn waited(ctx: &egui::Context, time: Duration) {
    let now = (ctx.cumulative_pass_nr(), spent(ctx) + time);
    let id = wait_id(ctx);
    ctx.data_mut(|data| data.insert_temp(id, now));
}

impl nfm_egui::PagePainter for Painter {
    fn paint(&self, ctx: &egui::Context, rect: egui::Rect, page: Arc<GridPage>) -> Option<egui::Shape> {
        let state = &mut *self.state.borrow_mut();
        let background = page.background;
        let size = page.size;
        let now = Asked { source: Source::Page(page), size, scale: ctx.pixels_per_point(), settings: self.library.settings() };
        self.update(state, ctx, now, true);
        if state.failed {
            return None;
        }
        if state.shown.is_none() {
            // Nothing is drawn yet: only what is behind the page is seen, and
            // not npicker's drawing for a moment.
            return Some(egui::Shape::rect_filled(rect, 0.0, background));
        }
        let callback = state.picture.callback();
        Some(egui::PaintCallback { rect, callback }.into())
    }
}

#[cfg(test)]
impl Asked {
    fn page(&self) -> Arc<GridPage> {
        let Source::Page(page) = &self.source else { panic!("a page of npicker's") };
        page.clone()
    }
}

#[cfg(test)]
impl Painter {
    /// How many pages were made into rows and drawn.
    pub(crate) fn drawn(&self) -> usize {
        self.state.borrow().drawing.as_ref().map_or(0, Drawing::drawn)
    }

    /// Have it fail from the next page on, or no longer.
    pub(crate) fn fail(&self, fails: bool) {
        self.state.borrow().drawing.as_ref().unwrap().fail(fails.then(|| "a test has it fail".into()));
    }

    /// Have it fail with `error` from the next page on.
    pub(crate) fn fail_with(&self, error: &str) {
        self.state.borrow().drawing.as_ref().unwrap().fail(Some(error.into()));
    }

    pub(crate) fn has_failed(&self) -> bool {
        self.state.borrow().drawing.as_ref().unwrap().has_failed()
    }

    /// Start the thread before there is a page.
    pub(crate) fn start(&self, ctx: &egui::Context) {
        self.state.borrow_mut().drawing = Some(Drawing::start(self.library.threads(), ctx).unwrap());
    }

    /// Have the thread wait before it draws, until what this gives is dropped.
    pub(crate) fn hold(&self) -> super::thread::Holder {
        self.state.borrow().drawing.as_ref().unwrap().holder()
    }

    /// Wait for the page last asked for. True if there was one to wait for,
    /// which the next pass then shows.
    pub(crate) fn settle(&self) -> bool {
        let state = self.state.borrow();
        if let Some(drawing) = state.drawing.as_ref().filter(|_| state.waits) {
            drawing.settle(state.turn);
        }
        state.waits
    }

    /// Whether the frame painted now is of the page last asked for.
    pub(crate) fn is_shown(&self) -> bool {
        !self.state.borrow().waits
    }

    /// The frame that is painted now.
    pub(crate) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.state.borrow().picture.read()
    }

    /// The page last asked for.
    pub(crate) fn page(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().asked.as_ref().map(Asked::page)
    }

    /// The page that the frame painted now was made from.
    pub(crate) fn shown(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().shown.as_ref().map(Asked::page)
    }

    /// The error last logged.
    pub(crate) fn said(&self) -> String {
        self.state.borrow().said.clone()
    }
}

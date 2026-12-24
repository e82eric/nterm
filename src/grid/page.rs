//! Draws the cells of one of npicker's pages with a grid, as the page's host:
//! see `nfm_egui::PagePainter`.
//!
//! npicker asks for the page every pass. One that is as it was is neither
//! made into rows nor drawn again, and is painted by the same callback, by
//! which the window knows that nothing changed. Any other is drawn by a
//! thread of the page's own (`thread`). It mostly has it in the same pass,
//! which waits for it a little. If not, the last frame shows on, with the
//! page that it was made from, so that diagrams and the lines under headings
//! go with the text; the window is woken once there is another.
use super::thread::{Drawing, Job, Threads};
use super::{App, Picture, Renderer};
use crate::graphics::Context;
use nfm_egui::{GridPage, PaintedPage};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long one pass of a window's UI waits, for all its pages together, for
/// the frames it has asked for. A page that differs by a line or by all of its
/// text takes 1 to 3 ms, up to the size of a whole screen, and one with many
/// characters that nothing has drawn before takes tens of them, which is not
/// worth waiting for: see `markdown::tests::timing`.
pub(crate) const WAIT: Duration = Duration::from_millis(4);

/// What a painter has of the app, and keeps for as long as it has a grid.
pub(crate) trait Library {
    fn app(&self) -> App;
    /// Another number once the font or the configuration is another.
    fn settings(&self) -> u64;
    /// The pixels of a cell, across and down, at `scale` pixels to a point.
    fn cell(&self, scale: f32) -> Option<[u32; 2]>;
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

/// A page, and what else its cells look like depends on.
#[derive(Clone)]
pub(super) struct Asked {
    pub(super) page: Arc<GridPage>,
    scale: f32,
    settings: u64,
}

impl Asked {
    /// Whether the cells are drawn as those of `other` are. What is drawn
    /// around them, the page has with it.
    fn looks_as(&self, other: &Self) -> bool {
        let (page, other_page) = (&*self.page, &*other.page);
        (self.scale, self.settings) == (other.scale, other.settings)
            && (page.columns, page.rows, page.cell) == (other_page.columns, other_page.rows, other_page.cell)
            && (page.background, page.foreground) == (other_page.background, other_page.foreground)
            && page.cells == other_page.cells
    }

    /// Its size in pixels.
    fn size(&self) -> [u32; 2] {
        let pixels = |cells: usize, points: f32| cells as u32 * (points * self.scale).round() as u32;
        [pixels(self.page.columns, self.page.cell.x), pixels(self.page.rows, self.page.cell.y)]
    }

    /// The page as large in points as its frame is at another `scale`: a
    /// frame is shown pixel for pixel.
    fn page_at(&self, scale: f32) -> Arc<GridPage> {
        if self.scale == scale {
            return self.page.clone();
        }
        let by = self.scale / scale;
        let mut page = GridPage::clone(&self.page);
        page.cell *= by;
        for (rect, _) in &mut page.fills {
            *rect = egui::Rect::from_min_max((rect.min.to_vec2() * by).to_pos2(), (rect.max.to_vec2() * by).to_pos2());
        }
        Arc::new(page)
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
        let [width, height] = self.library.cell(scale)?;
        Some(egui::vec2(width as f32, height as f32) / scale)
    }

    /// Ask the thread for a page.
    fn ask(&self, state: &mut State, ctx: &egui::Context, asked: Asked) -> Result<(), String> {
        let drawing = match &mut state.drawing {
            Some(drawing) => drawing,
            none => none.insert(Drawing::start(self.library.threads(), ctx)?),
        };
        // A grid has the font and the settings that there were when it was made.
        let made = (asked.scale, asked.settings);
        let size = asked.size();
        let renderer = if state.made == Some(made) {
            None
        } else {
            Some(Renderer::bare(self.library.app(), &self.context, asked.scale.into(), size)?)
        };
        state.made = Some(made);
        state.turn += 1;
        state.waits = true;
        drawing.ask(Job { turn: state.turn, asked, size }, renderer);
        Ok(())
    }

    /// Take what the thread has drawn, waiting for what it was just asked for.
    fn take(&self, state: &mut State, ctx: &egui::Context, mut waits_for_it: bool) -> Result<(), String> {
        while state.waits {
            let Some(drawing) = &state.drawing else { break };
            let limit = if waits_for_it { left_to_wait(ctx) } else { Duration::ZERO };
            let start = Instant::now();
            let answer = drawing.answer(state.turn, limit);
            if !limit.is_zero() {
                waited(ctx, start.elapsed());
            }
            if let Some(drawn) = answer.drawn {
                state.picture.set_fill(drawn.asked.page.background);
                state.picture.show(drawn.frame);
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
            self.ask(state, ctx, asked)?;
            waits_for_it = true;
        }
        Ok(())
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

impl Painter {
    /// A callback that draws the frame shown last fitted to a smaller
    /// rectangle, and the frame's pixels. `None` before the first.
    pub(crate) fn miniature(&self) -> Option<(crate::painter::PaintCallback, [u32; 2])> {
        let state = self.state.borrow();
        let size = state.shown.as_ref()?.size();
        Some((crate::painter::miniature(state.picture.painter.clone(), size), size))
    }
}

impl nfm_egui::PagePainter for Painter {
    fn paint(&self, ctx: &egui::Context, rect: egui::Rect, page: Arc<GridPage>) -> Option<PaintedPage> {
        let state = &mut *self.state.borrow_mut();
        let now = Asked { page: page.clone(), scale: ctx.pixels_per_point(), settings: self.library.settings() };
        let same = |other: &Option<Asked>| other.as_ref().is_some_and(|other| other.looks_as(&now));
        let pass = ctx.cumulative_pass_nr();
        if pass > std::mem::replace(&mut state.pass, pass) + 1 && !same(&state.shown) {
            // Something else was in its place since, as a picture is among the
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
                result = self.ask(state, ctx, now.clone());
            }
        }
        if let Err(error) = result.and_then(|()| self.take(state, ctx, asks)) {
            self.say(state, &error);
            state.forget();
            state.picture.clear();
            (state.shown, state.failed) = (None, true);
        }
        if state.failed {
            return None;
        }
        let Some(shown) = &state.shown else {
            // Nothing is drawn yet: only what is behind the page is seen, and
            // not npicker's drawing for a moment.
            let shape = egui::Shape::rect_filled(rect, 0.0, page.background);
            return Some(PaintedPage { shape, page: Arc::default() });
        };
        // Once nothing is waited for, the frame has the cells of `page`, whose
        // diagrams may have become ready since.
        let page = if state.waits { shown.page_at(now.scale) } else { page };
        let callback = state.picture.callback();
        Some(PaintedPage { shape: egui::PaintCallback { rect, callback }.into(), page })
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

    /// The frame that is painted now.
    pub(crate) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.state.borrow().picture.read()
    }

    /// The page last asked for.
    pub(crate) fn page(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().asked.as_ref().map(|asked| asked.page.clone())
    }

    /// The page that the frame painted now was made from.
    pub(crate) fn shown(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().shown.as_ref().map(|asked| asked.page.clone())
    }

    /// The error last logged.
    pub(crate) fn said(&self) -> String {
        self.state.borrow().said.clone()
    }
}

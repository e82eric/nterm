//! Draws the cells of one of npicker's pages with a grid, as the page's host:
//! see `nfm_egui::PagePainter`.
//!
//! npicker asks for the page every pass. One that is as it was is neither
//! made into rows nor drawn again, and is painted by the same callback, by
//! which the window knows that nothing changed.
use super::{App, Grid, cells};
use crate::graphics::Context;
use nfm_egui::{GridPage, PaintedPage};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// What a painter has of the app, and keeps for as long as it has a grid.
pub(crate) trait Library {
    fn app(&self) -> App;
    /// Another number once the font or the configuration is another.
    fn settings(&self) -> u64;
    /// The pixels of a cell, across and down, at `scale` pixels to a point.
    fn cell(&self, scale: f32) -> Option<[u32; 2]>;
}

/// Draws one page. Another page needs one of its own.
pub(crate) struct Painter {
    // Let go of before the app.
    state: RefCell<State>,
    context: Context,
    library: Rc<dyn Library>,
}

#[derive(Default)]
struct State {
    made: Option<Made>,
    /// What was last asked for, and whether it could be drawn.
    last: Option<(Asked, bool)>,
    /// The error last logged.
    said: String,
    /// How many pages were made into rows and drawn.
    #[cfg(test)]
    drawn: usize,
    #[cfg(test)]
    fails: bool,
}

/// A grid, and what it was made for.
struct Made {
    grid: Grid,
    scale: f32,
    settings: u64,
    size: [u32; 2],
}

struct Asked {
    page: Arc<GridPage>,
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
}

impl Painter {
    pub(crate) fn new(library: Rc<dyn Library>, context: &Context) -> Self {
        Self { state: RefCell::default(), context: context.clone(), library }
    }

    /// The size of a cell in points, of as many whole pixels as a terminal's
    /// at `scale`.
    pub(crate) fn cell(&self, scale: f32) -> Option<egui::Vec2> {
        let [width, height] = self.library.cell(scale)?;
        Some(egui::vec2(width as f32, height as f32) / scale)
    }

    fn draw(&self, state: &mut State, asked: &Asked) -> Result<(), String> {
        #[cfg(test)]
        {
            state.drawn += 1;
            if state.fails {
                return Err("a test has it fail".into());
            }
        }
        let page = &asked.page;
        let pixels = |cells: usize, points: f32| cells as u32 * (points * asked.scale).round() as u32;
        let size = [pixels(page.columns, page.cell.x), pixels(page.rows, page.cell.y)];
        // A grid has the font and the settings that there were when it was made.
        let old = state.made.take().filter(|old| (old.scale, old.settings) == (asked.scale, asked.settings));
        let mut made = match old {
            Some(old) => old,
            None => Made {
                grid: Grid::bare(self.library.app(), &self.context, asked.scale.into(), size)?,
                scale: asked.scale,
                settings: asked.settings,
                size,
            },
        };
        if made.size != size {
            made.grid.resize(size);
            made.size = size;
        }
        made.grid.set_fill(page.background);
        made.grid.show(cells::rows(page))?;
        made.grid.draw(true, true)?;
        // One that could not draw is let go, and another is made.
        state.made = Some(made);
        Ok(())
    }
}

impl nfm_egui::PagePainter for Painter {
    fn paint(&self, ctx: &egui::Context, rect: egui::Rect, page: Arc<GridPage>) -> Option<PaintedPage> {
        let state = &mut *self.state.borrow_mut();
        let asked = Asked { page: page.clone(), scale: ctx.pixels_per_point(), settings: self.library.settings() };
        let done = match &state.last {
            Some((last, done)) if last.looks_as(&asked) => *done,
            _ => {
                let drawn = self.draw(state, &asked);
                if let Err(error) = &drawn
                    && state.said != *error
                {
                    crate::error_log::error("page", "A page's text is not drawn as a terminal's", error);
                    state.said.clone_from(error);
                }
                state.last = Some((asked, drawn.is_ok()));
                drawn.is_ok()
            }
        };
        let made = state.made.as_ref().filter(|_| done)?;
        let callback = made.grid.paint_callback();
        Some(PaintedPage { shape: egui::PaintCallback { rect, callback }.into(), page })
    }
}

#[cfg(test)]
impl Painter {
    pub(crate) fn drawn(&self) -> usize {
        self.state.borrow().drawn
    }

    /// Have it fail from the next page on, or no longer.
    pub(crate) fn fail(&self, fails: bool) {
        self.state.borrow_mut().fails = fails;
    }

    /// The frame that is painted now.
    pub(crate) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.state.borrow().made.as_ref()?.grid.read_frame()
    }

    /// The page last asked for.
    pub(crate) fn page(&self) -> Option<Arc<GridPage>> {
        self.state.borrow().last.as_ref().map(|(asked, _)| asked.page.clone())
    }
}

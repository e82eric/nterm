//! Styled rows drawn in the terminals' font, with no terminal behind them.
//!
//! See `lines` for the rows, and the crate `nfm-line-renderer` for what draws them, which
//! `fonts` and `style` give the terminals' font and colors to. `Live` draws what a shell
//! shows, on a thread of its own, and also the rows of a terminal in a daemon small, for a
//! miniature. The `Painter` of the crate `nfm-page-renderer` draws a page of npicker's, a
//! preview or an output page, and that crate paints the frames of both. `tests` compares what is drawn with pictures that are saved.
mod fonts;
mod links;
pub(crate) mod live;
mod pictures;
mod style;
pub(crate) use nfm_line_renderer::{Album, Image, Theme};
use nfm_line_renderer::{Drawer, LinkCells, Look, Scene, Sheet};
pub(crate) use nfm_page_renderer::{Painter, Picture};
pub(crate) use nterm_session::lines;
pub(crate) use pictures::unpack;
pub(crate) use style::TerminalStyle;
#[cfg(test)]
pub(crate) mod tests;

use crate::graphics::Context;
use live::Live;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// The figures of a page, by the numbers its lines have for them. Their pixels are made
/// here, for the size they are drawn at.
pub(crate) type Drawings = HashMap<u64, Arc<nfm_figure::Figure>>;

/// Makes what draws the pages and the panes of all windows, which all draw alike.
#[derive(Clone)]
pub(crate) struct PainterFactory {
    style: Rc<TerminalStyle>,
    context: Context,
}

impl PainterFactory {
    pub(crate) fn new(style: Rc<TerminalStyle>, context: &Context) -> Self {
        Self { style, context: context.clone() }
    }

    /// The picture of a shell's screen, for a window of `ctx`'s: `wake` is
    /// called whenever there is one to take.
    pub(crate) fn live(&self, wake: impl Fn() + Send + 'static) -> Result<Live, String> {
        Live::new(self.style.clone(), &self.context, wake)
    }

    /// Nothing yet, for such a picture.
    pub(crate) fn picture(&self) -> Picture {
        Picture::new(&self.context)
    }

    /// How a terminal fits cells, at `scale` pixels to a point.
    pub(crate) fn cells(&self, scale: f32) -> Option<nterm_session::arrange::Cells> {
        self.style.cells(scale, 0.0)
    }

    /// One for a page that has none yet.
    pub(crate) fn painter(&self) -> Rc<Painter> {
        Rc::new(Painter::new(self.style.clone(), &self.context))
    }
}

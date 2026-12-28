//! Styled rows drawn in the terminals' font, with no terminal behind them.
//!
//! See `lines` for the rows, `cells` for the rows of a page of npicker's, and the crate
//! `nfm-line-renderer` for what draws them, which `fonts` and `style` give the terminals'
//! font and colors to. `Live` draws what a shell shows, and `Painter` a page
//! of npicker's, a preview or an output page, on a thread of its own: see
//! `thread`. It also draws the rows of a terminal in a daemon small, for a
//! miniature. `tests` compares what is drawn with pictures that are saved.
pub(crate) mod cells;
mod fonts;
mod links;
pub(crate) mod live;
mod page;
mod pictures;
mod style;
mod thread;
pub(crate) use nfm_line_renderer::{Album, Image, Theme};
use nfm_line_renderer::{Drawer, LinkCells, Look, Scene, Sheet};
pub(crate) use nterm_session::lines;
pub(crate) use page::{Painter, PainterFactory};
pub(crate) use pictures::unpack;
pub(crate) use style::TerminalStyle;
#[cfg(test)]
pub(crate) use page::{WAIT, spent};
use thread::Threads;
#[cfg(test)]
pub(crate) mod tests;

use crate::graphics::{Context, Frame};
use crate::painter::{PaintCallback, Shrunk, TerminalPainter};
use std::collections::HashMap;
use std::sync::Arc;

/// The figures of a page, by the numbers its lines have for them. Their pixels are made
/// here, for the size they are drawn at.
pub(crate) type Drawings = HashMap<u64, Arc<nfm_figure::Figure>>;

/// The frame that is shown, and what paints it. It is the main thread's: a
/// frame that is replaced is released at once, which is only right once the
/// egui frame that last sampled it has been submitted.
pub(crate) struct Picture {
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    /// Another for every frame, and the same until there is one.
    callback: PaintCallback,
    /// The pane that `callback` paints small, if it does.
    shrunk: Option<Shrunk>,
}

impl Picture {
    fn new(context: &Context) -> Self {
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(context)));
        Self { callback: crate::painter::callback(painter.clone()), shrunk: None, painter }
    }

    pub(crate) fn show(&mut self, frame: Frame) {
        self.painter.lock().show(frame);
        // The window presents what it shows again only once a shape in it is
        // another, and it does not look at frames.
        self.callback = crate::painter::callback(self.painter.clone());
        self.shrunk = None;
    }

    fn callback(&self) -> PaintCallback {
        self.callback.clone()
    }

    /// As `TerminalPainter::set_fill`.
    fn set_fill(&self, color: egui::Color32) {
        self.painter.lock().set_fill(color);
    }

    /// What paints `pane`, with the frame in it, scaled to its place.
    pub(crate) fn small(&mut self, pane: Shrunk) -> PaintCallback {
        if self.shrunk != Some(pane) {
            self.callback = crate::painter::miniature(self.painter.clone(), pane);
            self.shrunk = Some(pane);
        }
        self.callback()
    }

    /// Show nothing.
    fn clear(&self) {
        self.painter.lock().destroy();
    }

    #[cfg(test)]
    fn read(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.painter.lock().read()
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // A callback that has yet to run may still hold the painter.
        self.clear();
    }
}

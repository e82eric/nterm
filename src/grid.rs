//! Styled rows drawn in the terminals' font, with no terminal behind them.
//!
//! See `lines` for the rows, `cells` for the rows of a page of npicker's, and
//! `draw` for what draws them. `Live` draws what a shell shows, and `Painter` a page
//! of npicker's, a preview or an output page, on a thread of its own: see
//! `thread`. It also draws the rows of a terminal in a daemon small, for a
//! miniature. `tests` compares what `draw` draws with the grids that Ghostty draws,
//! which are in `renderer`, and those with its terminals.
pub(crate) mod cells;
mod draw;
pub(crate) mod live;
#[cfg(test)]
mod native;
mod page;
mod pictures;
#[cfg(test)]
mod renderer;
mod thread;
pub(crate) use draw::{Sheets, Theme};
pub(crate) use nterm_session::lines;
pub(crate) use page::{Library, Painter, PainterFactory, Rows};
pub(crate) use pictures::{Album, Image, image_of};
#[cfg(test)]
pub(crate) use page::{WAIT, spent};
pub(crate) use thread::Threads;
#[cfg(test)]
pub(crate) mod tests;

use crate::graphics::Context;
use crate::painter::{Frame, PaintCallback, Shrunk, TerminalPainter};
#[cfg(test)]
use renderer::Renderer;
use std::ffi::c_void;
use std::sync::Arc;

/// `ghostty_app_t`, which is not nterm's own `ghostty_ffi::App`.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct App(*mut c_void);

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

/// Cells of a row that are underlined as a link is.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinkCells {
    pub(crate) y: u16,
    pub(crate) first: u16,
    pub(crate) last: u16,
}

/// How a page is drawn, other than what it shows.
struct Look<'a> {
    /// For the cursor: hollow without focus, and gone for half of a blink.
    focused: bool,
    blink_visible: bool,
    /// Text that an input method is composing, which is drawn at the cursor.
    composed: &'a str,
    /// What is underlined as a link under the mouse is.
    links: &'a [LinkCells],
}

impl Look<'_> {
    /// With nothing composed and nothing pointed at.
    fn plain(focused: bool, blink_visible: bool) -> Self {
        Self { focused, blink_visible, composed: "", links: &[] }
    }
}

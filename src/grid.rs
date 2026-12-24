//! Styled rows drawn by Ghostty's renderer, in the terminals' font
//! and to the pixel as a terminal draws them, with no terminal, surface or
//! thread behind them.
//!
//! See `lines` for the rows, `cells` for those of a page of npicker's, and
//! `Grid` for what draws them. `Painter` draws a page of npicker's with one,
//! as a markdown pane's is. `tests` compares a grid with a terminal that
//! Ghostty draws in its usual way, and `crate::terminal::trial` shows grids in
//! the panes of terminals, and compares them with those, when it is asked to.
pub(crate) mod cells;
pub(crate) mod lines;
mod native;
mod page;
pub(crate) use native::{App, Rows, take_rows};
pub(crate) use page::{Library, Painter};
#[cfg(test)]
pub(crate) mod tests;

use crate::ghostty_ffi::{GpuFrame, native_error};
use crate::graphics::Context;
use crate::painter::{PaintCallback, TerminalPainter};
use lines::Page;
use std::sync::Arc;

/// Draws one page at a time. Make, use and drop it on the app's thread, and
/// drop it before the app.
///
/// It has the font and configuration that the app had when it was made: make
/// another after they change.
pub(crate) struct Grid {
    raw: *mut native::Grid,
    /// What it draws with, which must outlive it.
    _context: Context,
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    /// What paints the frame last drawn: another for every frame, and the
    /// same until there is one.
    callback: PaintCallback,
    /// The page it was last given, to tell which rows of the next differ.
    /// None when Ghostty may not have all of it.
    shown: Option<Page>,
}

impl Grid {
    /// `font_size` is in points, or none for the configured size. `size` is
    /// in pixels and includes the configured padding.
    pub(crate) fn new(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Result<Self, String> {
        Self::make(app, context, scale, font_size, size, false)
    }

    /// One of cells alone, opaque and with no padding, whatever is
    /// configured: `size` is that of as many whole cells as its pages have.
    pub(crate) fn bare(app: native::App, context: &Context, scale: f64, size: [u32; 2]) -> Result<Self, String> {
        Self::make(app, context, scale, None, size, true)
    }

    fn make(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2], bare: bool) -> Result<Self, String> {
        let options = native::Options {
            driver: context.driver(),
            scale,
            font_size: font_size.unwrap_or(0.0),
            width: size[0],
            height: size[1],
            bare,
        };
        let raw = unsafe { native::ghostty_grid_new(app, &options) };
        if raw.is_null() {
            return Err(native_error("create a grid"));
        }
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(context)));
        Ok(Self {
            raw,
            _context: context.clone(),
            callback: crate::painter::callback(painter.clone()),
            painter,
            shown: None,
        })
    }

    pub(crate) fn resize(&mut self, size: [u32; 2]) {
        unsafe { native::ghostty_grid_set_size(self.raw, size[0], size[1]) };
    }

    /// Show `page` from the next frame on.
    pub(crate) fn show(&mut self, page: Page) -> Result<(), String> {
        let shown = self.shown.take().filter(|shown| (shown.columns, shown.rows) == (page.columns, page.rows));
        let changed: Vec<u16> = (0..page.rows)
            .filter(|y| shown.as_ref().is_none_or(|shown| !page.draws_as(shown, usize::from(*y))))
            .collect();
        if !unsafe { native::set(self.raw, &page, &changed) } {
            return Err(native_error("take the rows of a grid"));
        }
        self.shown = Some(page);
        Ok(())
    }

    /// Draw what it shows. `focused` and `blink_visible` are for the cursor:
    /// hollow without focus, and gone for half of a blink.
    pub(crate) fn draw(&mut self, focused: bool, blink_visible: bool) -> Result<(), String> {
        let frame = self.frame(focused, blink_visible)?;
        self.painter.lock().replace_frame(frame);
        // The window presents what it shows again only once a shape in it is
        // another, and it does not look at frames.
        self.callback = crate::painter::callback(self.painter.clone());
        Ok(())
    }

    /// Draw a frame, which is the caller's to release.
    fn frame(&mut self, focused: bool, blink_visible: bool) -> Result<GpuFrame, String> {
        let mut frame = GpuFrame::default();
        let drawn = unsafe {
            native::ghostty_grid_draw(self.raw, focused, blink_visible)
                && native::ghostty_grid_take_frame(self.raw, &mut frame)
        };
        if drawn { Ok(frame) } else { Err(native_error("draw a grid")) }
    }

    /// As `TerminalPainter::set_corner_radius`.
    pub(crate) fn set_corner_radius(&self, radius: f32) {
        self.painter.lock().set_corner_radius(radius);
    }

    /// As `TerminalPainter::read`.
    pub(crate) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.painter.lock().read()
    }

    /// As `TerminalPainter::set_fill`.
    pub(crate) fn set_fill(&self, color: egui::Color32) {
        self.painter.lock().set_fill(color);
    }

    /// What paints the frame last drawn, the same for each time it is asked.
    pub(crate) fn paint_callback(&self) -> PaintCallback {
        self.callback.clone()
    }
}

impl Drop for Grid {
    fn drop(&mut self) {
        // A callback that has yet to run may still hold the painter.
        self.painter.lock().destroy();
        unsafe { native::ghostty_grid_free(self.raw) };
    }
}

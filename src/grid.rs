//! Styled rows drawn by Ghostty's renderer, in the terminals' font
//! and to the pixel as a terminal draws them, with no terminal, surface or
//! thread behind them.
//!
//! See `lines` for the rows, `cells` for the rows of a page of npicker's, and
//! `Grid` for what draws them. `Painter` draws a page of npicker's, a preview or
//! an output page, on a thread of its own: see `thread`. It also draws the rows
//! of a terminal in a daemon small, for a miniature. `tests` compares a grid
//! with a terminal that Ghostty draws in its usual way, and
//! `crate::terminal::trial` shows grids in the panes of terminals, and compares
//! them with those, when it is asked to.
pub(crate) mod cells;
pub(crate) mod live;
mod native;
mod page;
mod pictures;
mod thread;
pub(crate) use native::{App, take_rows};
pub(crate) use nterm_session::lines;
pub(crate) use page::{Library, Painter, PainterFactory, Rows};
pub(crate) use pictures::{Album, Image};
#[cfg(test)]
pub(crate) use page::{WAIT, spent};
pub(crate) use thread::Threads;
#[cfg(test)]
pub(crate) mod tests;

use crate::ghostty_ffi::{GpuFrame, native_error};
use crate::graphics::Context;
use crate::painter::{Frame, PaintCallback, Shrunk, TerminalPainter};
use lines::Page;
use std::sync::Arc;

/// Draws one page at a time, and keeps the frame last drawn. Make, use and
/// drop it on the app's thread, and drop it before the app.
pub(crate) struct Grid {
    renderer: Renderer,
    picture: Picture,
}

impl Grid {
    /// As `Renderer::new`.
    pub(crate) fn new(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Result<Self, String> {
        Ok(Self { renderer: Renderer::new(app, context, scale, font_size, size)?, picture: Picture::new(context) })
    }

    pub(crate) fn resize(&mut self, size: [u32; 2]) {
        self.renderer.resize(size);
    }

    /// Show `page` from the next frame on.
    pub(crate) fn show(&mut self, page: Page) -> Result<(), String> {
        self.renderer.show(page)
    }

    /// As `Renderer::draw`.
    pub(crate) fn draw(&mut self, focused: bool, blink_visible: bool) -> Result<(), String> {
        self.picture.show(self.renderer.draw(&Look::plain(focused, blink_visible))?);
        Ok(())
    }

    /// As `TerminalPainter::set_corner_radius`.
    pub(crate) fn set_corner_radius(&self, radius: f32) {
        self.picture.painter.lock().set_corner_radius(radius);
    }

    /// As `TerminalPainter::read`.
    pub(crate) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.picture.read()
    }

    /// What paints the frame last drawn, the same for each time it is asked.
    pub(crate) fn paint_callback(&self) -> PaintCallback {
        self.picture.callback()
    }
}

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

/// Ghostty's grid: it draws frames, and keeps none of them. Make and drop it
/// on the app's thread, and drop it before the app. In between, one thread at
/// a time may use it, and that need not be the app's.
///
/// It has the font and configuration that the app had when it was made: make
/// another after they change.
struct Renderer {
    raw: *mut native::Grid,
    /// What it draws with, which must outlive it.
    context: Context,
    /// The size of its cells, in pixels.
    cell: [u32; 2],
    /// The page it was last given, to tell which rows of the next differ.
    /// None when Ghostty may not have all of it.
    shown: Option<Page>,
    #[cfg(debug_assertions)]
    made_on: std::thread::ThreadId,
}

// Ghostty draws a surface on a thread of the surface's with the same code. What
// a grid has of the app is a font, which all of them share behind its own
// lock, and a copy of the configuration. What it asks of the GPU goes through
// `Context`, which any thread may use. Two things in Ghostty are a thread's
// own: what it draws with, which every frame sets as it begins, and the last
// error, which is read on the thread it happened on. Making and freeing a grid
// also change what is the app's, so those are left to the app's thread.
unsafe impl Send for Renderer {}

impl Renderer {
    /// `font_size` is in points, or none for the configured size. `size` is
    /// in pixels and includes the configured padding.
    fn new(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Result<Self, String> {
        Self::make(app, context, scale, font_size, size, false)
    }

    /// One for a page in a place of its own: opaque and with no padding,
    /// whatever is configured. What `size` has past the last cell is the
    /// background.
    fn bare(app: native::App, context: &Context, scale: f64, size: [u32; 2]) -> Result<Self, String> {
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
        Ok(Self {
            raw,
            context: context.clone(),
            cell: [1, 1],
            shown: None,
            #[cfg(debug_assertions)]
            made_on: std::thread::current().id(),
        })
    }

    /// One for the rows of a terminal elsewhere, in the terminals' font.
    fn terminal(library: &dyn page::Library, context: &Context, scale: f32) -> Result<Self, String> {
        let mut renderer = Self::new(library.app(), context, scale.into(), None, [1, 1])?;
        let cells = library.cells(scale).ok_or("the font has no cells")?;
        renderer.cell = [cells.cell_width, cells.cell_height];
        Ok(renderer)
    }

    fn resize(&mut self, size: [u32; 2]) {
        unsafe { native::ghostty_grid_set_size(self.raw, size[0], size[1]) };
    }

    /// Show `page` from the next frame on.
    fn show(&mut self, page: Page) -> Result<(), String> {
        let shown = self.shown.take().filter(|shown| (shown.columns, shown.rows) == (page.columns, page.rows));
        let changed: Vec<u16> = (0..page.rows)
            .filter(|y| shown.as_ref().is_none_or(|shown| !page.draws_as(shown, usize::from(*y))))
            .collect();
        self.give(&page, &changed)?;
        self.shown = Some(page);
        Ok(())
    }

    /// As `show`, by who knows that no other rows of `page` than `changed` are
    /// drawn otherwise than those it was last given.
    fn give(&mut self, page: &Page, changed: &[u16]) -> Result<(), String> {
        if unsafe { native::set(self.raw, page, changed) } { Ok(()) } else { Err(native_error("take the rows of a grid")) }
    }

    /// Draw what it shows.
    fn draw(&mut self, look: &Look<'_>) -> Result<Frame, String> {
        let frame = self.frame(look)?;
        Ok(unsafe { Frame::new(&self.context, frame) })
    }

    /// Draw a frame, which is the caller's to release.
    fn frame(&mut self, look: &Look<'_>) -> Result<GpuFrame, String> {
        let mut frame = GpuFrame::default();
        let drawn = unsafe {
            native::ghostty_grid_draw(self.raw, &look.into()) && native::ghostty_grid_take_frame(self.raw, &mut frame)
        };
        if drawn { Ok(frame) } else { Err(native_error("draw a grid")) }
    }

    /// How far its first cell is from the left and the top, in pixels, as last
    /// drawn.
    fn edges(&self) -> [u32; 2] {
        let [mut left, mut top] = [0; 2];
        unsafe { native::ghostty_grid_edges(self.raw, &mut left, &mut top) };
        [left, top]
    }

    /// The first and the last cell of the link that a cell of its rows is in, of
    /// those that Ghostty is configured to find in text.
    fn link_at(&self, [x, y]: [u16; 2]) -> Option<[[u16; 2]; 2]> {
        let mut cells = [0; 4];
        let found = unsafe { native::ghostty_grid_link_at(self.raw, x, y, &mut cells) };
        let [x, y, last_x, last_y] = cells;
        found.then_some([[x, y], [last_x, last_y]])
    }
}

/// How a grid is drawn, other than what it shows.
struct Look<'a> {
    /// For the cursor: hollow without focus, and gone for half of a blink.
    focused: bool,
    blink_visible: bool,
    /// Text that an input method is composing, which is drawn at the cursor.
    composed: &'a str,
    /// What is underlined as a link under the mouse is.
    links: &'a [native::LinkCells],
}

impl Look<'_> {
    /// With nothing composed and nothing pointed at.
    fn plain(focused: bool, blink_visible: bool) -> Self {
        Self { focused, blink_visible, composed: "", links: &[] }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        debug_assert_eq!(self.made_on, std::thread::current().id(), "a grid is freed where it was made");
        unsafe { native::ghostty_grid_free(self.raw) };
    }
}

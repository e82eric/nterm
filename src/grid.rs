//! Styled rows drawn by Ghostty's renderer, in the terminals' font
//! and to the pixel as a terminal draws them, with no terminal, surface or
//! thread behind them.
//!
//! See `lines` for the rows, `images` for what is drawn besides, `cells` for
//! the rows of a page of npicker's, and `Grid` for what draws them. `Painter`
//! draws a page of npicker's, a preview or an output page, on a thread of its
//! own: see `thread`. `tests` compares a grid with a terminal that Ghostty draws
//! in its usual way, and `crate::terminal::trial` shows grids in the panes of
//! terminals, and compares them with those, when it is asked to.
pub(crate) mod cells;
mod images;
pub(crate) mod lines;
mod native;
mod page;
mod thread;
pub(crate) use native::{App, Rows, take_rows};
pub(crate) use page::{Library, Painter, PainterFactory};
#[cfg(test)]
pub(crate) use page::{WAIT, spent};
pub(crate) use thread::Threads;
#[cfg(test)]
pub(crate) mod tests;

use crate::ghostty_ffi::{GpuFrame, native_error};
use crate::graphics::Context;
use crate::painter::{Frame, PaintCallback, TerminalPainter};
use images::Images;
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
        self.picture.show(self.renderer.draw(focused, blink_visible)?);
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
struct Picture {
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    /// Another for every frame, and the same until there is one.
    callback: PaintCallback,
}

impl Picture {
    fn new(context: &Context) -> Self {
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(context)));
        Self { callback: crate::painter::callback(painter.clone()), painter }
    }

    fn show(&mut self, frame: Frame) {
        self.painter.lock().show(frame);
        // The window presents what it shows again only once a shape in it is
        // another, and it does not look at frames.
        self.callback = crate::painter::callback(self.painter.clone());
    }

    fn callback(&self) -> PaintCallback {
        self.callback.clone()
    }

    /// As `TerminalPainter::set_fill`.
    fn set_fill(&self, color: egui::Color32) {
        self.painter.lock().set_fill(color);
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
            shown: None,
            #[cfg(debug_assertions)]
            made_on: std::thread::current().id(),
        })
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
        if !unsafe { native::set(self.raw, &page, &changed) } {
            return Err(native_error("take the rows of a grid"));
        }
        self.shown = Some(page);
        Ok(())
    }

    /// Show `images` from the next frame on, in place of those it had.
    fn set_images(&mut self, images: &Images) -> Result<(), String> {
        images.check(self.largest_side())?;
        if unsafe { native::set_images(self.raw, images) } { Ok(()) } else { Err(native_error("take the images of a grid")) }
    }

    /// The most pixels an image can have along a side.
    fn largest_side(&self) -> u32 {
        self.context.device().limits().max_texture_dimension_2d
    }

    /// The image for which the last draw failed, if it was one.
    fn missing_image(&self) -> Option<u64> {
        unsafe { native::missing_image(self.raw) }
    }

    /// Draw what it shows. `focused` and `blink_visible` are for the cursor:
    /// hollow without focus, and gone for half of a blink.
    fn draw(&mut self, focused: bool, blink_visible: bool) -> Result<Frame, String> {
        let frame = self.frame(focused, blink_visible)?;
        Ok(unsafe { Frame::new(&self.context, frame) })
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
}

impl Drop for Renderer {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        debug_assert_eq!(self.made_on, std::thread::current().id(), "a grid is freed where it was made");
        unsafe { native::ghostty_grid_free(self.raw) };
    }
}

//! The renderer that nterm drew with before: grids of Ghostty's. Only the
//! comparison screens draw with it, to compare `draw` with.
use super::lines::{Page, pictures::Pictures};
use super::{Album, Library, Look, image_of, native};
use crate::ghostty_ffi::{GpuFrame, native_error};
use crate::graphics::Context;
use crate::painter::Frame;
use std::sync::atomic::Ordering;

/// Ghostty's grid: it draws frames, and keeps none of them. Make and drop it
/// on the app's thread, and drop it before the app. In between, one thread at
/// a time may use it, and that need not be the app's.
///
/// It has the font and configuration that the app had when it was made: make
/// another after they change.
pub(super) struct Renderer {
    pub(super) raw: *mut native::Grid,
    /// What it draws with, which must outlive it.
    pub(super) context: Context,
    /// The size of its cells, in pixels.
    pub(super) cell: [u32; 2],
    /// The page it was last given, to tell which rows of the next differ.
    /// None when Ghostty may not have all of it.
    pub(super) shown: Option<Page>,
    #[cfg(debug_assertions)]
    made_on: std::thread::ThreadId,
}

// Ghostty itself draws every surface on a thread of its own with this code. What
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
    pub(super) fn new(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Result<Self, String> {
        Self::make(app, context, scale, font_size, size, false)
    }

    /// One for a page in a place of its own: opaque and with no padding,
    /// whatever is configured. What `size` has past the last cell is the
    /// background.
    pub(super) fn bare(app: native::App, context: &Context, scale: f64, size: [u32; 2]) -> Result<Self, String> {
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
    pub(super) fn terminal(library: &dyn Library, context: &Context, scale: f32) -> Result<Self, String> {
        let mut renderer = Self::new(library.app(), context, scale.into(), None, [1, 1])?;
        let cells = library.cells(scale).ok_or("the font has no cells")?;
        renderer.cell = [cells.cell_width, cells.cell_height];
        Ok(renderer)
    }

    pub(super) fn resize(&mut self, size: [u32; 2]) {
        unsafe { native::ghostty_grid_set_size(self.raw, size[0], size[1]) };
    }

    /// Show `page` from the next frame on.
    pub(super) fn show(&mut self, page: Page) -> Result<(), String> {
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
    pub(super) fn give(&mut self, page: &Page, changed: &[u16]) -> Result<(), String> {
        if unsafe { native::set(self.raw, page, changed) } { Ok(()) } else { Err(native_error("take the rows of a grid")) }
    }

    /// Draw what it shows.
    pub(super) fn draw(&mut self, look: &Look<'_>) -> Result<Frame, String> {
        let frame = self.frame(look)?;
        Ok(unsafe { Frame::new(&self.context, frame) })
    }

    /// Draw a frame, which is the caller's to release.
    pub(super) fn frame(&mut self, look: &Look<'_>) -> Result<GpuFrame, String> {
        let mut frame = GpuFrame::default();
        let drawn = unsafe {
            native::ghostty_grid_draw(self.raw, &look.into()) && native::ghostty_grid_take_frame(self.raw, &mut frame)
        };
        if drawn { Ok(frame) } else { Err(native_error("draw a grid")) }
    }

    /// Draw `pictures` from the next frame on, and no others: those that are in
    /// `album`.
    pub(super) fn place(&mut self, pictures: &Pictures, album: &Album) -> Result<(), String> {
        let mut images: Vec<native::Image> = Vec::new();
        let mut placements = Vec::new();
        // The sizes are for the cells that the terminal has where it is.
        let scaled = |[x, y]: [u32; 2]| {
            let side = |value: u32, i: usize| match pictures.cell[i] {
                0 => value,
                theirs => (u64::from(value) * u64::from(self.cell[i])).div_ceil(theirs.into()) as u32,
            };
            [side(x, 0), side(y, 1)]
        };
        for placed in &pictures.placed {
            let Some((pixels, image)) = image_of(album, placed).filter(|(_, image)| image.has(placed.source)) else { continue };
            if let Err(error) = self.context.fits(image.size) {
                if !image.refused.swap(true, Ordering::Relaxed) {
                    crate::error_log::error("pane", "A picture is too large to be drawn", &error);
                }
                continue;
            }
            let id = placed.image.into();
            if images.iter().all(|other| other.id != id) {
                images.push(native::Image {
                    id,
                    generation: pixels,
                    rgba: image.rgba.as_ptr(),
                    rgba_len: image.rgba.len(),
                    width: image.size[0],
                    height: image.size[1],
                });
            }
            placements.push(native::Placement {
                image: id,
                cell: placed.cell,
                offset: scaled(placed.offset),
                size: scaled(placed.size),
                source: placed.source,
                layer: placed.layer as u8,
            });
        }
        let taken = unsafe {
            native::ghostty_grid_set_images(self.raw, images.as_ptr(), images.len(), placements.as_ptr(), placements.len())
        };
        if taken { Ok(()) } else { Err(native_error("take the pictures of a grid")) }
    }

    /// How far its first cell is from the left and the top, in pixels, as last
    /// drawn.
    pub(super) fn edges(&self) -> [u32; 2] {
        let [mut left, mut top] = [0; 2];
        unsafe { native::ghostty_grid_edges(self.raw, &mut left, &mut top) };
        [left, top]
    }

    /// The first and the last cell of the link that a cell of its rows is in, of
    /// those that Ghostty is configured to find in text.
    pub(super) fn link_at(&self, [x, y]: [u16; 2]) -> Option<[[u16; 2]; 2]> {
        let mut cells = [0; 4];
        let found = unsafe { native::ghostty_grid_link_at(self.raw, x, y, &mut cells) };
        let [x, y, last_x, last_y] = cells;
        found.then_some([[x, y], [last_x, last_y]])
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        debug_assert_eq!(self.made_on, std::thread::current().id(), "a grid is freed where it was made");
        unsafe { native::ghostty_grid_free(self.raw) };
    }
}

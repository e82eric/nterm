//! `Fonts` as Ghostty has them: see ghostty_fonts_open in ghostty_host.h.
use super::fonts::{Char, Face, Fit, Fonts, Glyph, Mark, Placed, Shaped};
use crate::ghostty_ffi::native_error;
use crate::grid::App;
use std::ffi::c_void;
use std::sync::Mutex;

#[repr(C)]
struct Raw(c_void);

unsafe extern "C" {
    fn ghostty_fonts_open(app: App, scale: f64) -> *mut Raw;
    fn ghostty_fonts_close(fonts: *mut Raw);
    fn ghostty_fonts_cell(fonts: *mut Raw, size: *mut [u32; 2]);
    fn ghostty_fonts_shape(fonts: *mut Raw, text: *const Char, len: usize, bold: bool, italic: bool, shaped: *mut *const Shaped, count: *mut usize) -> bool;
    fn ghostty_fonts_width(codepoint: u32) -> u8;
    fn ghostty_fonts_find(fonts: *mut Raw, codepoint: u32, glyph: *mut Glyph) -> bool;
    fn ghostty_fonts_place(fonts: *mut Raw, glyph: *const Glyph, fit: *const Fit, placed: *mut Placed) -> bool;
    fn ghostty_fonts_mark(fonts: *mut Raw, mark: u8, cells: u8, placed: *mut Placed) -> bool;
    fn ghostty_fonts_texture(fonts: *mut Raw, colored: bool, userdata: *mut c_void, read: extern "C" fn(*mut c_void, u32, *const u8, usize));
}

/// The font that an app is configured with. All of one scale share what they
/// load. Open and drop it on the app's thread, and drop it before the app.
pub(crate) struct Ghostty {
    raw: *mut Raw,
    #[cfg(debug_assertions)]
    opened_on: std::thread::ThreadId,
    /// One text is shaped at a time. Several at once wait for each other all the
    /// same, for a lock that Ghostty takes for every character, and that takes longer.
    shaping: Mutex<()>,
}

// All that it shares is behind a lock of Ghostty's, or behind `shaping`.
unsafe impl Send for Ghostty {}
unsafe impl Sync for Ghostty {}

impl Ghostty {
    /// At `scale` pixels to a point.
    pub(crate) fn open(app: App, scale: f64) -> Result<Self, String> {
        let raw = unsafe { ghostty_fonts_open(app, scale) };
        if raw.is_null() {
            Err(native_error("open the font"))
        } else {
            Ok(Self {
                raw,
                #[cfg(debug_assertions)]
                opened_on: std::thread::current().id(),
                shaping: Mutex::new(()),
            })
        }
    }
}

impl Drop for Ghostty {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        debug_assert_eq!(self.opened_on, std::thread::current().id(), "a font is closed where it was opened");
        unsafe { ghostty_fonts_close(self.raw) };
    }
}

impl Fonts for Ghostty {
    fn cell(&self) -> [u32; 2] {
        let mut size = [0; 2];
        unsafe { ghostty_fonts_cell(self.raw, &mut size) };
        size
    }

    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String> {
        let _shaping = self.shaping.lock().unwrap_or_else(|error| error.into_inner());
        let (mut shaped, mut count) = (std::ptr::null(), 0);
        if !unsafe { ghostty_fonts_shape(self.raw, text.as_ptr(), text.len(), face.bold, face.italic, &mut shaped, &mut count) } {
            return Err(native_error("shape text"));
        }
        // A pointer to nothing need not be one that a slice can have.
        Ok(if count == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(shaped, count) }.to_vec() })
    }

    fn width(&self, character: char) -> u8 {
        unsafe { ghostty_fonts_width(character.into()) }
    }

    fn find(&self, character: char) -> Option<Glyph> {
        let mut glyph = Glyph { number: 0, font: 0 };
        unsafe { ghostty_fonts_find(self.raw, character.into(), &mut glyph) }.then_some(glyph)
    }

    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String> {
        let mut placed = Placed::default();
        if unsafe { ghostty_fonts_place(self.raw, &glyph, &fit, &mut placed) } { Ok(placed) } else { Err(native_error("draw a glyph")) }
    }

    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String> {
        let mut placed = Placed::default();
        // Ghostty has them in the same order.
        if unsafe { ghostty_fonts_mark(self.raw, mark as u8, cells, &mut placed) } { Ok(placed) } else { Err(native_error("draw a line")) }
    }

    fn texture(&self, colored: bool, mut read: &mut dyn FnMut(u32, &[u8])) {
        extern "C" fn call(userdata: *mut c_void, side: u32, pixels: *const u8, len: usize) {
            crate::native_error::ffi_boundary("read a texture of glyphs", || {
                let read = unsafe { &mut *userdata.cast::<&mut dyn FnMut(u32, &[u8])>() };
                read(side, unsafe { std::slice::from_raw_parts(pixels, len) });
            });
        }
        unsafe { ghostty_fonts_texture(self.raw, colored, std::ptr::from_mut(&mut read).cast(), call) };
    }
}

#[cfg(test)]
#[test]
fn types_have_the_native_layout() {
    use std::mem::{offset_of, size_of};
    assert_eq!([size_of::<Char>(), size_of::<Glyph>(), size_of::<Shaped>(), size_of::<Fit>(), size_of::<Placed>()], [8, 8, 16, 8, 28]);
    assert_eq!([offset_of!(Char, cell), offset_of!(Glyph, font), offset_of!(Shaped, cell), offset_of!(Fit, cells), offset_of!(Placed, colored)], [4, 4, 8, 4, 24]);
}

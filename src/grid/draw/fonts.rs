//! What drawing asks of a font. A `Fonts` of Ghostty's answers it, or a test.
pub(crate) use ghostty_fonts::{Char, Face, Fit, Glyph, Mark, Placed, Shaped};

/// See `ghostty_fonts::Fonts`, whose functions these are.
pub(crate) trait Fonts: Send + Sync {
    fn cell(&self) -> [u32; 2];
    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String>;
    fn width(&self, character: char) -> u8;
    fn find(&self, character: char) -> Option<Glyph>;
    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String>;
    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String>;
    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8]));
}

impl Fonts for ghostty_fonts::Fonts {
    fn cell(&self) -> [u32; 2] {
        self.cell()
    }

    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String> {
        self.shape(text, face).map_err(|error| error.to_string())
    }

    fn width(&self, character: char) -> u8 {
        ghostty_fonts::width(character)
    }

    fn find(&self, character: char) -> Option<Glyph> {
        self.find(character)
    }

    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String> {
        self.place(glyph, fit).map_err(|error| error.to_string())
    }

    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String> {
        self.mark(mark, cells).map_err(|error| error.to_string())
    }

    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8])) {
        // Nothing may unwind through Ghostty.
        self.texture(colored, &mut |side, pixels| crate::native_error::ffi_boundary("read a texture of glyphs", || read(side, pixels)));
    }
}

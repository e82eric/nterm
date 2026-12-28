//! Ghostty's fonts as those that rows are drawn in.
use super::style::Font;
use nfm_line_renderer::{Char, Face, Fit, Fonts, Glyph, Mark, Placed, Shaped};
use nterm_session::lines::CELL;

pub(super) struct Ghostty {
    fonts: ghostty_fonts::Fonts,
    /// What they were opened from, and at how many pixels to a point.
    font: Font,
    scale: f32,
}

impl Ghostty {
    pub(super) fn open(font: Font, scale: f32) -> Result<Self, String> {
        Ok(Self { fonts: font.open(scale)?, font, scale })
    }
}

impl Fonts for Ghostty {
    fn sized(&self, size: u16) -> Result<Box<dyn Fonts>, String> {
        Ok(Box::new(Self::open(self.font.clone(), self.scale * f32::from(size) / CELL as f32)?))
    }

    fn cell(&self) -> [u32; 2] {
        self.fonts.cell()
    }

    fn shape(&self, text: &[Char], Face { bold, italic }: Face) -> Result<Vec<Shaped>, String> {
        let text: Vec<_> = text.iter().map(|Char { codepoint, cell }| ghostty_fonts::Char { codepoint: *codepoint, cell: *cell }).collect();
        let shaped = self.fonts.shape(&text, ghostty_fonts::Face { bold, italic }).map_err(|error| error.to_string())?;
        Ok(shaped.iter().map(|shaped| Shaped { glyph: glyph(shaped.glyph), cell: shaped.cell, offset: shaped.offset }).collect())
    }

    fn width(&self, character: char) -> u8 {
        ghostty_fonts::width(character)
    }

    fn find(&self, character: char) -> Option<Glyph> {
        self.fonts.find(character).map(glyph)
    }

    fn place(&self, Glyph { number, font }: Glyph, Fit { codepoint, cells, room }: Fit) -> Result<Placed, String> {
        placed(self.fonts.place(ghostty_fonts::Glyph { number, font }, ghostty_fonts::Fit { codepoint, cells, room }))
    }

    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String> {
        use ghostty_fonts::Mark as Theirs;
        let mark = match mark {
            Mark::Underline => Theirs::Underline,
            Mark::DoubleUnderline => Theirs::DoubleUnderline,
            Mark::CurlyUnderline => Theirs::CurlyUnderline,
            Mark::DottedUnderline => Theirs::DottedUnderline,
            Mark::DashedUnderline => Theirs::DashedUnderline,
            Mark::Strikethrough => Theirs::Strikethrough,
            Mark::Overline => Theirs::Overline,
            Mark::BlockCursor => Theirs::BlockCursor,
            Mark::HollowCursor => Theirs::HollowCursor,
            Mark::BarCursor => Theirs::BarCursor,
            Mark::UnderlineCursor => Theirs::UnderlineCursor,
        };
        placed(self.fonts.mark(mark, cells))
    }

    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8])) {
        // Nothing may unwind through Ghostty.
        self.fonts.texture(colored, &mut |side, pixels| crate::native_error::ffi_boundary("read a texture of glyphs", || read(side, pixels)));
    }
}

fn glyph(ghostty_fonts::Glyph { number, font }: ghostty_fonts::Glyph) -> Glyph {
    Glyph { number, font }
}

fn placed(placed: Result<ghostty_fonts::Placed, ghostty_fonts::Error>) -> Result<Placed, String> {
    let ghostty_fonts::Placed { at, size, offset, colored } = placed.map_err(|error| error.to_string())?;
    Ok(Placed { at, size, offset, colored })
}

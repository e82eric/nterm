//! What drawing asks of a font. Nothing here says who answers: `ghostty` does.

/// A font at the size that it is drawn in, with all it falls back to. Any thread
/// may use it. The first use of a character can take long, as fonts are searched
/// for it; which one is found can depend on what was asked for before.
pub(crate) trait Fonts: Send + Sync {
    /// The width and the height of a cell, in pixels.
    fn cell(&self) -> [u32; 2];

    /// The glyphs of a text, from the left. It is of one face, and what joins in
    /// it may be joined: whoever asks takes it apart where that must not be.
    fn shape(&self, text: &[Char], face: Face) -> Result<Vec<Shaped>, String>;

    /// How many cells a terminal gives a character alone: none for one that goes
    /// on another, and at most two.
    fn width(&self, character: char) -> u8;

    /// The glyph of a character alone, as text and not as an emoji.
    fn find(&self, character: char) -> Option<Glyph>;

    /// Where a glyph is in its texture, which it is put in if it is not there. It
    /// stays there: a texture grows, and what is in it keeps its place.
    fn place(&self, glyph: Glyph, fit: Fit) -> Result<Placed, String>;

    /// As `place`, for a line or a cursor over so many cells.
    fn mark(&self, mark: Mark, cells: u8) -> Result<Placed, String>;

    /// Give `read` the pixels of a texture, and how many its side has. Of the one
    /// for glyphs of one color each is a byte, and of the one for those that have
    /// their own it is four: blue, green, red and alpha, in sRGB, with the colors
    /// multiplied by the alpha.
    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8]));
}

/// A codepoint of a text.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Char {
    /// A space for a cell with nothing in it.
    pub(crate) codepoint: u32,
    /// Counted from where the text starts. The codepoints of one character have
    /// the same, and after a character of two cells one is left out.
    pub(crate) cell: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Face {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

/// A glyph, by its number in a font and the font's own.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Glyph {
    pub(crate) number: u32,
    pub(crate) font: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shaped {
    pub(crate) glyph: Glyph,
    /// The cell that it is drawn at, counted as in the text.
    pub(crate) cell: u16,
    /// How far from its place there, in pixels to the right and up.
    pub(crate) offset: [i16; 2],
}

/// How a glyph is fitted into its cells.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Fit {
    /// What it is of: symbols are made as large as they can be. Zero to leave it
    /// as the font has it.
    pub(crate) codepoint: u32,
    /// The cells that the character takes, or zero if that is not known.
    pub(crate) cells: u8,
    /// The cells that it may be drawn over.
    pub(crate) room: u8,
}

/// In pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Placed {
    pub(crate) at: [u32; 2],
    /// Zero for a glyph that has no pixels.
    pub(crate) size: [u32; 2],
    /// From the left of its cell, and from the bottom of it up to its own top.
    pub(crate) offset: [i32; 2],
    /// In the texture of those with colors of their own.
    pub(crate) colored: bool,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Mark {
    Underline,
    DoubleUnderline,
    CurlyUnderline,
    DottedUnderline,
    DashedUnderline,
    Strikethrough,
    Overline,
    BlockCursor,
    HollowCursor,
    BarCursor,
    UnderlineCursor,
}

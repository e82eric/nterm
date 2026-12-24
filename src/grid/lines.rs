//! Styled rows of text as plain data: what a terminal shows, or anything
//! else drawn as one. Colors are left unresolved, so that the palette can
//! change without the rows. How many cells a character takes is said by
//! whoever made the rows, and is never worked out from the text again.

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Page {
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    /// From the top. Rows past the last are blank.
    pub(crate) lines: Vec<Line>,
    /// What `Span::style` and `Span::link` are indices into.
    pub(crate) styles: Vec<Style>,
    pub(crate) links: Vec<String>,
    pub(crate) colors: Colors,
    pub(crate) cursor: Cursor,
}

/// One row. Blank cells at its end that have no style are left out; spaces
/// that were printed are text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Line {
    pub(crate) spans: Vec<Span>,
    /// Whether the next row goes on with this one's text.
    pub(crate) wraps: bool,
    pub(crate) prompt: Prompt,
    /// The first cell of what was typed at a prompt.
    pub(crate) input_column: Option<u16>,
}

/// Text of one style. Its style and link are indices into the page's tables,
/// counted from one: zero is none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Span {
    pub(crate) style: u16,
    pub(crate) link: u16,
    pub(crate) text: Text,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Text {
    /// One codepoint to a cell.
    Narrow(String),
    /// One codepoint to two cells.
    Wide(String),
    /// One character of several codepoints, which takes one cell or two.
    Cluster { text: String, cells: u8 },
    /// Cells that nothing was printed in.
    Blank(u16),
    /// The last cell of a row, left as a wide character did not fit there.
    Filler,
}

/// The mark OSC 133 left on the row. It is Ghostty's own, which decides
/// whether the row's background is drawn on into the padding, and it can be
/// on a row that has no cell of a prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Prompt {
    #[default]
    None,
    Primary,
    Continuation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Style {
    pub(crate) foreground: Color,
    pub(crate) background: Color,
    pub(crate) underline_color: Color,
    pub(crate) underline: Underline,
    /// `Style::BOLD` and so on.
    pub(crate) flags: u8,
}

impl Style {
    pub(crate) const BOLD: u8 = 1 << 0;
    pub(crate) const ITALIC: u8 = 1 << 1;
    pub(crate) const FAINT: u8 = 1 << 2;
    pub(crate) const BLINK: u8 = 1 << 3;
    pub(crate) const INVERSE: u8 = 1 << 4;
    pub(crate) const INVISIBLE: u8 = 1 << 5;
    pub(crate) const STRIKETHROUGH: u8 = 1 << 6;
    pub(crate) const OVERLINE: u8 = 1 << 7;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Color {
    #[default]
    Default,
    Palette(u8),
    Rgb([u8; 3]),
}

/// What the unresolved colors stand for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Colors {
    pub(crate) foreground: [u8; 3],
    pub(crate) background: [u8; 3],
    pub(crate) palette: [[u8; 3]; 256],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    /// Its column and row, or none when it is out of view. It is given for a
    /// hidden cursor too: text is shaped apart around it.
    pub(crate) at: Option<[u16; 2]>,
    pub(crate) shape: CursorShape,
    pub(crate) visible: bool,
    pub(crate) blinking: bool,
    /// Whether a password is being typed, which is shown in its place.
    pub(crate) password_input: bool,
    /// The color the program gave it (OSC 12).
    pub(crate) color: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CursorShape {
    Bar,
    #[default]
    Block,
    Underline,
    HollowBlock,
}

impl Page {
    /// Whether row `y` is drawn as it is in `other`, whose tables may have
    /// the same styles in other places.
    pub(crate) fn draws_as(&self, other: &Page, y: usize) -> bool {
        let empty = Line::default();
        let ours = self.lines.get(y).unwrap_or(&empty);
        let theirs = other.lines.get(y).unwrap_or(&empty);
        ours.prompt == theirs.prompt
            && ours.spans.len() == theirs.spans.len()
            && ours.spans.iter().zip(&theirs.spans).all(|(a, b)| a.text == b.text && self.style(a) == other.style(b))
    }

    pub(crate) fn style(&self, span: &Span) -> Option<&Style> {
        self.styles.get(usize::from(span.style).checked_sub(1)?)
    }
}

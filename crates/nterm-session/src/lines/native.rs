//! Ghostty's side of rows: `ghostty_rows_s` in ghostty_host.h, which these
//! types match. Whoever links a library that gives such rows reads them here
//! and frees them there.
use super as lines;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Color {
    tag: u8,
    rgb: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Style {
    foreground: Color,
    background: Color,
    underline_color: Color,
    flags: u8,
    underline: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Cursor {
    x: u16,
    y: u16,
    in_view: bool,
    visible: bool,
    blinking: bool,
    password_input: bool,
    shape: u8,
    has_color: bool,
    color: [u8; 3],
}

#[repr(C)]
struct Cell {
    codepoint: u32,
    extra_start: u32,
    extra_len: u16,
    style: u16,
    link: u16,
    width: u8,
    content: u8,
}

const WIDE: u8 = 1;
const TAIL: u8 = 2;
const FILLER: u8 = 3;
/// A cell's `content` for what was typed at a prompt, and for the prompt.
const INPUT: u8 = 1;
const PROMPT: u8 = 2;

#[repr(C)]
struct RowInfo {
    cells: u16,
    wraps: bool,
    prompt: u8,
    selected: Selected,
}

/// The first cell that is selected and the last: none if that is before it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Selected {
    first: u16,
    last: u16,
}

impl From<Option<[u16; 2]>> for Selected {
    fn from(cells: Option<[u16; 2]>) -> Self {
        let [first, last] = cells.unwrap_or([1, 0]);
        Self { first, last }
    }
}

#[repr(C)]
struct Link {
    uri: *const u8,
    len: usize,
}

/// `ghostty_rows_s`.
#[repr(C)]
pub struct Rows {
    columns: u16,
    rows: u16,
    cells: *const Cell,
    row_info: *const RowInfo,
    extra: *const u32,
    extra_len: usize,
    styles: *const Style,
    style_count: usize,
    links: *const Link,
    link_count: usize,
    colors: lines::Colors,
    cursor: Cursor,
}

impl From<lines::Color> for Color {
    fn from(color: lines::Color) -> Self {
        match color {
            lines::Color::Default => Self::default(),
            lines::Color::Palette(index) => Self { tag: 1, rgb: [index, 0, 0] },
            lines::Color::Rgb(rgb) => Self { tag: 2, rgb },
        }
    }
}

impl From<Color> for lines::Color {
    fn from(color: Color) -> Self {
        match color.tag {
            1 => Self::Palette(color.rgb[0]),
            2 => Self::Rgb(color.rgb),
            _ => Self::Default,
        }
    }
}

impl From<&lines::Style> for Style {
    fn from(style: &lines::Style) -> Self {
        Self {
            foreground: style.foreground.into(),
            background: style.background.into(),
            underline_color: style.underline_color.into(),
            flags: style.flags,
            underline: style.underline as u8,
        }
    }
}

impl From<&lines::Cursor> for Cursor {
    fn from(cursor: &lines::Cursor) -> Self {
        let [x, y] = cursor.at.unwrap_or_default();
        Self {
            x,
            y,
            in_view: cursor.at.is_some(),
            visible: cursor.visible,
            blinking: cursor.blinking,
            password_input: cursor.password_input,
            shape: cursor.shape as u8,
            has_color: cursor.color.is_some(),
            color: cursor.color.unwrap_or_default(),
        }
    }
}

impl From<&Style> for lines::Style {
    fn from(style: &Style) -> Self {
        use lines::Underline;
        Self {
            foreground: style.foreground.into(),
            background: style.background.into(),
            underline_color: style.underline_color.into(),
            underline: match style.underline {
                1 => Underline::Single,
                2 => Underline::Double,
                3 => Underline::Curly,
                4 => Underline::Dotted,
                5 => Underline::Dashed,
                _ => Underline::None,
            },
            flags: style.flags,
        }
    }
}

unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(ptr, len) } }
}

/// The page that `rows` are: see `Taken`. None for null rows.
///
/// # Safety
/// As for `Taken::new`.
pub unsafe fn take(rows: *const Rows, free: unsafe extern "C" fn(*const Rows)) -> Option<lines::Page> {
    unsafe { Taken::new(rows, free) }.map(Taken::page)
}

/// Rows that no page was made of yet.
pub struct Taken {
    rows: *const Rows,
    free: unsafe extern "C" fn(*const Rows),
}

// Nothing else has them, and they have no part in the terminal they are of.
unsafe impl Send for Taken {}

impl Taken {
    /// `rows`, which are freed with `free`, the `ghostty_rows_free` of the
    /// library they are of. None for null rows.
    ///
    /// # Safety
    /// `rows` must be null or have come from that library and not been freed.
    pub unsafe fn new(rows: *const Rows, free: unsafe extern "C" fn(*const Rows)) -> Option<Self> {
        (!rows.is_null()).then_some(Self { rows, free })
    }

    /// How many there are.
    pub fn count(&self) -> u16 {
        unsafe { (*self.rows).rows }
    }

    pub fn page(self) -> lines::Page {
        page(unsafe { &*self.rows })
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        unsafe { (self.free)(self.rows) };
    }
}

fn page(raw: &Rows) -> lines::Page {
    let info = unsafe { slice(raw.row_info, usize::from(raw.rows)) };
    let mut cells = unsafe { slice(raw.cells, info.iter().map(|row| usize::from(row.cells)).sum()) };
    let extra = unsafe { slice(raw.extra, raw.extra_len) };
    lines::Page {
        columns: raw.columns,
        rows: raw.rows,
        lines: info
            .iter()
            .map(|info| line(cells.split_off(..usize::from(info.cells)).unwrap_or_default(), info, extra))
            .collect(),
        styles: unsafe { slice(raw.styles, raw.style_count) }.iter().map(Into::into).collect(),
        links: unsafe { slice(raw.links, raw.link_count) }
            .iter()
            .map(|link| String::from_utf8_lossy(unsafe { slice(link.uri, link.len) }).into_owned())
            .collect(),
        colors: Some(raw.colors.clone()),
        cursor: lines::Cursor {
            at: raw.cursor.in_view.then_some([raw.cursor.x, raw.cursor.y]),
            shape: match raw.cursor.shape {
                0 => lines::CursorShape::Bar,
                2 => lines::CursorShape::Underline,
                3 => lines::CursorShape::HollowBlock,
                _ => lines::CursorShape::Block,
            },
            visible: raw.cursor.visible,
            blinking: raw.cursor.blinking,
            password_input: raw.cursor.password_input,
            color: raw.cursor.has_color.then_some(raw.cursor.color),
        },
    }
}

fn line(cells: &[Cell], info: &RowInfo, extra: &[u32]) -> lines::Line {
    use lines::{Span, Text};
    let character = |cell: &Cell| char::from_u32(cell.codepoint).unwrap_or(char::REPLACEMENT_CHARACTER);
    // What makes cells next to each other one span, but for a character of
    // several codepoints, which is one alone.
    let kind = |cell: &Cell| (cell.style, cell.link, cell.width, cell.codepoint == 0, cell.extra_len > 0);
    // The second cell of a wide character is part of its text.
    let mut rest = cells.iter().filter(|cell| cell.width != TAIL).peekable();
    let mut spans: Vec<Span> = Vec::new();
    while let Some(cell) = rest.next() {
        let mut alike = std::iter::from_fn(|| rest.next_if(|next| kind(next) == kind(cell)));
        let text = if cell.width == FILLER {
            Text::Filler
        } else if cell.codepoint == 0 {
            Text::Blank(1 + alike.count() as u16)
        } else if cell.extra_len > 0 {
            let start = cell.extra_start as usize;
            let more = &extra[start..start + usize::from(cell.extra_len)];
            Text::Cluster {
                text: std::iter::once(cell.codepoint)
                    .chain(more.iter().copied())
                    .map(|codepoint| char::from_u32(codepoint).unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
                cells: if cell.width == WIDE { 2 } else { 1 },
            }
        } else {
            let mut text = String::with_capacity(16);
            text.push(character(cell));
            text.extend(alike.by_ref().map(character));
            if cell.width == WIDE { Text::Wide(text) } else { Text::Narrow(text) }
        };
        spans.push(Span { style: cell.style, link: cell.link, text });
    }
    if let Some(Span { style: 0, text: Text::Blank(_), .. }) = spans.last() {
        spans.pop();
    }
    lines::Line {
        spans,
        wraps: info.wraps,
        prompt: match info.prompt {
            1 => lines::Prompt::Primary,
            2 => lines::Prompt::Continuation,
            _ => lines::Prompt::None,
        },
        prompt_cells: cells.iter().any(|cell| cell.content == PROMPT),
        input_column: cells.iter().position(|cell| cell.content == INPUT).map(|x| x as u16),
        selected: (info.selected.first <= info.selected.last).then_some([info.selected.first, info.selected.last]),
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use std::mem::{offset_of, size_of};

    #[test]
    fn types_have_the_native_layout() {
        assert_eq!(size_of::<super::Color>(), 4);
        assert_eq!(size_of::<super::Style>(), 14);
        assert_eq!(size_of::<super::lines::Colors>(), 774);
        assert_eq!(size_of::<super::Cursor>(), 14);
        assert_eq!(size_of::<super::Cell>(), 16);
        assert_eq!(size_of::<super::RowInfo>(), 8);
        assert_eq!(offset_of!(super::Rows, colors), 72);
        assert_eq!(offset_of!(super::Rows, cursor), 846);
    }
}

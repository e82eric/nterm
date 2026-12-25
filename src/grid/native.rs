//! Ghostty's side of a grid: see `ghostty_grid_new` and `ghostty_rows_s` in
//! ghostty_host.h, which these types match.
use super::lines;
use crate::ghostty_ffi::GpuFrame;
use std::ffi::c_void;

/// `ghostty_app_t`, which is not nterm's own `ghostty_ffi::App`.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct App(pub(super) *mut c_void);

#[repr(C)]
pub(crate) struct Grid(c_void);

#[repr(C)]
pub(crate) struct Options {
    pub(crate) driver: *const c_void,
    pub(crate) scale: f64,
    pub(crate) font_size: f32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bare: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Color {
    tag: u8,
    rgb: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Style {
    foreground: Color,
    background: Color,
    underline_color: Color,
    flags: u8,
    underline: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Cursor {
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
/// A cell's `content` for what was typed at a prompt.
const INPUT: u8 = 1;

#[repr(C)]
struct RowInfo {
    wraps: bool,
    prompt: u8,
}

#[repr(C)]
struct Link {
    uri: *const u8,
    len: usize,
}

#[repr(C)]
struct Colors {
    foreground: [u8; 3],
    background: [u8; 3],
    palette: [[u8; 3]; 256],
}

/// `ghostty_rows_s`.
#[repr(C)]
pub(crate) struct Rows {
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
    colors: Colors,
    cursor: Cursor,
}

#[repr(C)]
struct Span {
    text: *const u8,
    text_len: u32,
    cells: u16,
    style: u16,
    kind: u8,
}

#[repr(C)]
struct Row {
    spans: *const Span,
    span_count: usize,
    y: u16,
    wraps: bool,
    prompt: u8,
}

#[repr(C)]
struct Content {
    columns: u16,
    rows: u16,
    changed: *const Row,
    changed_count: usize,
    styles: *const Style,
    style_count: usize,
    colors: *const Colors,
    cursor: Cursor,
}

/// `ghostty_grid_image_s`.
#[repr(C)]
pub(super) struct Image {
    pub(super) id: u64,
    pub(super) generation: u64,
    pub(super) rgba: *const u8,
    pub(super) rgba_len: usize,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// `ghostty_grid_placement_s`.
#[repr(C)]
pub(super) struct Placement {
    pub(super) image: u64,
    pub(super) cell: [i32; 2],
    pub(super) offset: [u32; 2],
    pub(super) size: [u32; 2],
    pub(super) source: [[u32; 2]; 2],
    pub(super) layer: u8,
}

unsafe extern "C" {
    pub(crate) fn ghostty_grid_new(app: App, options: *const Options) -> *mut Grid;
    pub(crate) fn ghostty_grid_free(grid: *mut Grid);
    pub(crate) fn ghostty_grid_set_size(grid: *mut Grid, width: u32, height: u32);
    fn ghostty_grid_set(grid: *mut Grid, content: *const Content) -> bool;
    fn ghostty_grid_set_images(
        grid: *mut Grid,
        images: *const Image,
        count: usize,
        placements: *const Placement,
        placement_count: usize,
    ) -> bool;
    fn ghostty_grid_missing_image(grid: *mut Grid, id: *mut u64) -> bool;
    pub(crate) fn ghostty_grid_draw(grid: *mut Grid, focused: bool, blink_visible: bool) -> bool;
    pub(crate) fn ghostty_grid_take_frame(grid: *mut Grid, frame: *mut GpuFrame) -> bool;
    fn ghostty_rows_free(rows: *const Rows);
}

/// Give `grid` the rows `changed` of `page`. After false, some of them may
/// have been taken.
///
/// # Safety
/// `grid` must be a live grid.
pub(crate) unsafe fn set(grid: *mut Grid, page: &lines::Page, changed: &[u16]) -> bool {
    let empty = lines::Line::default();
    let line = |y: u16| page.lines.get(usize::from(y)).unwrap_or(&empty);
    let spans: Vec<Vec<Span>> = changed.iter().map(|y| line(*y).spans.iter().map(span).collect()).collect();
    let rows: Vec<Row> = changed
        .iter()
        .zip(&spans)
        .map(|(y, spans)| Row {
            spans: spans.as_ptr(),
            span_count: spans.len(),
            y: *y,
            wraps: line(*y).wraps,
            prompt: line(*y).prompt as u8,
        })
        .collect();
    let styles: Vec<Style> = page.styles.iter().map(Style::from).collect();
    let colors = Colors {
        foreground: page.colors.foreground,
        background: page.colors.background,
        palette: page.colors.palette,
    };
    let [x, y] = page.cursor.at.unwrap_or_default();
    let content = Content {
        columns: page.columns,
        rows: page.rows,
        changed: rows.as_ptr(),
        changed_count: rows.len(),
        styles: styles.as_ptr(),
        style_count: styles.len(),
        colors: &colors,
        cursor: Cursor {
            x,
            y,
            in_view: page.cursor.at.is_some(),
            visible: page.cursor.visible,
            blinking: page.cursor.blinking,
            password_input: page.cursor.password_input,
            shape: page.cursor.shape as u8,
            has_color: page.cursor.color.is_some(),
            color: page.cursor.color.unwrap_or_default(),
        },
    };
    unsafe { ghostty_grid_set(grid, &content) }
}

/// Give `grid` the images there are from now on. After false it may have
/// none.
///
/// # Safety
/// `grid` must be a live grid.
pub(super) unsafe fn set_images(grid: *mut Grid, images: &super::Images) -> bool {
    let list: Vec<Image> = images.images.iter().map(Into::into).collect();
    let placements: Vec<Placement> = images.placements.iter().map(Into::into).collect();
    unsafe { ghostty_grid_set_images(grid, list.as_ptr(), list.len(), placements.as_ptr(), placements.len()) }
}

/// An image that `grid` was given and has not uploaded.
///
/// # Safety
/// `grid` must be a live grid.
pub(super) unsafe fn missing_image(grid: *mut Grid) -> Option<u64> {
    let mut id = 0;
    unsafe { ghostty_grid_missing_image(grid, &mut id) }.then_some(id)
}

fn span(span: &lines::Span) -> Span {
    use lines::Text;
    let (kind, text, cells) = match &span.text {
        Text::Narrow(text) => (0, text.as_str(), 0),
        Text::Wide(text) => (1, text.as_str(), 0),
        Text::Cluster { text, cells } => (2, text.as_str(), u16::from(*cells)),
        Text::Blank(cells) => (3, "", *cells),
        Text::Filler => (4, "", 1),
    };
    Span { text: text.as_ptr(), text_len: text.len() as u32, cells, style: span.style, kind }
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

/// The page that `rows` are, which are freed. None for null rows.
///
/// # Safety
/// `rows` must be null or have come from Ghostty and not been freed.
pub(crate) unsafe fn take_rows(rows: *const Rows) -> Option<lines::Page> {
    let raw = unsafe { rows.as_ref() }?;
    let columns = usize::from(raw.columns);
    let cells = unsafe { slice(raw.cells, columns * usize::from(raw.rows)) };
    let info = unsafe { slice(raw.row_info, usize::from(raw.rows)) };
    let extra = unsafe { slice(raw.extra, raw.extra_len) };
    let page = lines::Page {
        columns: raw.columns,
        rows: raw.rows,
        lines: cells.chunks_exact(columns).zip(info).map(|(cells, info)| line(cells, info, extra)).collect(),
        styles: unsafe { slice(raw.styles, raw.style_count) }.iter().map(Into::into).collect(),
        links: unsafe { slice(raw.links, raw.link_count) }
            .iter()
            .map(|link| String::from_utf8_lossy(unsafe { slice(link.uri, link.len) }).into_owned())
            .collect(),
        colors: lines::Colors {
            foreground: raw.colors.foreground,
            background: raw.colors.background,
            palette: raw.colors.palette,
        },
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
    };
    unsafe { ghostty_rows_free(rows) };
    Some(page)
}

fn line(cells: &[Cell], info: &RowInfo, extra: &[u32]) -> lines::Line {
    use lines::{Span, Text};
    let character = |codepoint| char::from_u32(codepoint).unwrap_or(char::REPLACEMENT_CHARACTER);
    let mut spans: Vec<Span> = Vec::new();
    for cell in cells {
        // The second cell of a wide character is part of its text.
        if cell.width == TAIL {
            continue;
        }
        let last = spans.last_mut().filter(|span| (span.style, span.link) == (cell.style, cell.link)).map(|span| &mut span.text);
        let text = if cell.width == FILLER {
            Text::Filler
        } else if cell.codepoint == 0 {
            if let Some(Text::Blank(count)) = last {
                *count += 1;
                continue;
            }
            Text::Blank(1)
        } else if cell.extra_len > 0 {
            let start = cell.extra_start as usize;
            let rest = &extra[start..start + usize::from(cell.extra_len)];
            Text::Cluster {
                text: std::iter::once(&cell.codepoint).chain(rest).map(|cp| character(*cp)).collect(),
                cells: if cell.width == WIDE { 2 } else { 1 },
            }
        } else {
            let c = character(cell.codepoint);
            match (last, cell.width == WIDE) {
                (Some(Text::Narrow(text)), false) | (Some(Text::Wide(text)), true) => {
                    text.push(c);
                    continue;
                }
                (_, false) => Text::Narrow(c.into()),
                (_, true) => Text::Wide(c.into()),
            }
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
        input_column: cells.iter().position(|cell| cell.content == INPUT).map(|x| x as u16),
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod abi_tests {
    use std::mem::{offset_of, size_of};

    #[test]
    fn types_have_the_native_layout() {
        assert_eq!(size_of::<super::Color>(), 4);
        assert_eq!(size_of::<super::Style>(), 14);
        assert_eq!(size_of::<super::Colors>(), 774);
        assert_eq!(size_of::<super::Cursor>(), 14);
        assert_eq!(size_of::<super::Cell>(), 16);
        assert_eq!(size_of::<super::RowInfo>(), 2);
        assert_eq!(size_of::<super::Span>(), 24);
        assert_eq!(size_of::<super::Row>(), 24);
        assert_eq!(size_of::<super::Image>(), 40);
        assert_eq!(size_of::<super::Placement>(), 56);
        assert_eq!(offset_of!(super::Placement, layer), 48);
        assert_eq!(offset_of!(super::Content, cursor), 48);
        assert_eq!(offset_of!(super::Rows, colors), 72);
        assert_eq!(offset_of!(super::Rows, cursor), 846);
    }
}

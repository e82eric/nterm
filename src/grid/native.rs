//! Ghostty's side of a grid: see `ghostty_grid_new` in ghostty_host.h, which
//! these types match. Those of rows are in `nterm_session::lines::native`.
use super::lines::{self, native};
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
    selected: native::Selected,
}

/// Cells of a row that are underlined as a link is.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinkCells {
    pub(crate) y: u16,
    pub(crate) first: u16,
    pub(crate) last: u16,
}

#[repr(C)]
pub(crate) struct Look {
    focused: bool,
    blink_visible: bool,
    composed: *const u8,
    composed_len: usize,
    links: *const LinkCells,
    link_count: usize,
}

impl From<&super::Look<'_>> for Look {
    fn from(look: &super::Look<'_>) -> Self {
        Self {
            focused: look.focused,
            blink_visible: look.blink_visible,
            composed: look.composed.as_ptr(),
            composed_len: look.composed.len(),
            links: look.links.as_ptr(),
            link_count: look.links.len(),
        }
    }
}

#[repr(C)]
struct Content {
    columns: u16,
    rows: u16,
    changed: *const Row,
    changed_count: usize,
    styles: *const native::Style,
    style_count: usize,
    colors: *const lines::Colors,
    cursor: native::Cursor,
}

#[repr(C)]
pub(crate) struct Image {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    pub(crate) rgba: *const u8,
    pub(crate) rgba_len: usize,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[repr(C)]
pub(crate) struct Placement {
    pub(crate) image: u64,
    pub(crate) cell: [i32; 2],
    pub(crate) offset: [u32; 2],
    pub(crate) size: [u32; 2],
    pub(crate) source: [[u32; 2]; 2],
    pub(crate) layer: u8,
}

unsafe extern "C" {
    pub(crate) fn ghostty_grid_new(app: App, options: *const Options) -> *mut Grid;
    pub(crate) fn ghostty_grid_free(grid: *mut Grid);
    pub(crate) fn ghostty_grid_set_size(grid: *mut Grid, width: u32, height: u32);
    fn ghostty_grid_set(grid: *mut Grid, content: *const Content) -> bool;
    pub(crate) fn ghostty_grid_set_images(grid: *mut Grid, images: *const Image, image_count: usize, placements: *const Placement, placement_count: usize) -> bool;
    pub(crate) fn ghostty_grid_draw(grid: *mut Grid, look: *const Look) -> bool;
    pub(crate) fn ghostty_grid_edges(grid: *mut Grid, left: *mut u32, top: *mut u32);
    pub(crate) fn ghostty_grid_link_at(grid: *mut Grid, x: u16, y: u16, cells: *mut [u16; 4]) -> bool;
    pub(crate) fn ghostty_grid_take_frame(grid: *mut Grid, frame: *mut GpuFrame) -> bool;
    fn ghostty_rows_free(rows: *const native::Rows);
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
            selected: line(*y).selected.into(),
        })
        .collect();
    let styles: Vec<native::Style> = page.styles.iter().map(Into::into).collect();
    let content = Content {
        columns: page.columns,
        rows: page.rows,
        changed: rows.as_ptr(),
        changed_count: rows.len(),
        styles: styles.as_ptr(),
        style_count: styles.len(),
        colors: page.colors.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
        cursor: (&page.cursor).into(),
    };
    unsafe { ghostty_grid_set(grid, &content) }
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

/// The page that `rows` are, which are freed. None for null rows.
///
/// # Safety
/// `rows` must be null or have come from Ghostty and not been freed.
pub(crate) unsafe fn take_rows(rows: *const native::Rows) -> Option<lines::Page> {
    unsafe { native::take(rows, ghostty_rows_free) }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod abi_tests {
    use std::mem::{offset_of, size_of};

    #[test]
    fn types_have_the_native_layout() {
        assert_eq!(size_of::<super::Span>(), 24);
        assert_eq!(size_of::<super::Row>(), 24);
        assert_eq!(size_of::<super::Look>(), 40);
        assert_eq!(size_of::<super::LinkCells>(), 6);
        assert_eq!(size_of::<super::Image>(), 40);
        assert_eq!(size_of::<super::Placement>(), 56);
        assert_eq!(offset_of!(super::Placement, layer), 48);
        assert_eq!(offset_of!(super::Content, cursor), 48);
    }
}

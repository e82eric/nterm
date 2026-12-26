use std::ffi::{c_char, c_void};

unsafe extern "C" {
    pub(crate) fn nterm_app_create(
        argc: usize,
        argv: *mut *mut c_char,
        userdata: *mut c_void,
        error_buffer: *mut c_char,
        error_capacity: usize,
    ) -> *mut App;
    pub(crate) fn nterm_app_destroy(app: *mut App);
    pub(crate) fn nterm_app_cells(app: *mut App, scale: f64, result: *mut AppCells) -> bool;
    pub(crate) fn nterm_app_library(app: *mut App) -> crate::grid::App;
    pub(crate) fn nterm_app_tick(app: *mut App);
    pub(crate) fn nterm_app_apply_settings(
        app: *mut App,
        name: *const c_char,
        family: *const c_char,
        size: f32,
        error: *mut c_char,
        capacity: usize,
    ) -> bool;
    fn ghostty_last_error() -> *const c_char;
    pub(crate) fn ghostty_config_theme_directories(
        userdata: *mut c_void,
        callback: extern "C" fn(*mut c_void, *const c_char),
    ) -> bool;
}

/// The shim's `NtermApp`: the one ghostty application.
#[repr(C)]
pub(crate) struct App(c_void);

/// The shim's `NtermHostOptions`: what a terminal is created with.
/// `command` and `cwd` may be null, for the configured ones; `backend` makes
/// the surface a mirror of a shell in the session daemon.
#[repr(C)]
pub(crate) struct HostOptions {
    pub(crate) userdata: *mut c_void,
    pub(crate) window: *mut c_void,
    pub(crate) driver: *const c_void,
    pub(crate) scale: f64,
    pub(crate) command: *const c_char,
    pub(crate) cwd: *const c_char,
    pub(crate) backend: *const HostBackend,
}

pub(crate) fn native_error(operation: &str) -> String {
    let cause = unsafe { ghostty_last_error() };
    if cause.is_null() {
        operation.into()
    } else {
        format!(
            "{operation}: {}",
            unsafe { std::ffi::CStr::from_ptr(cause) }.to_string_lossy()
        )
    }
}

#[repr(C)]
pub(crate) struct Host(c_void);

#[repr(C)]
#[derive(Default)]
pub(crate) struct FontVariation {
    pub(crate) tag: u32,
    pub(crate) value: f32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct FontData {
    pub(crate) data: *mut u8,
    pub(crate) len: usize,
    pub(crate) face_index: u32,
    pub(crate) variation_count: u32,
    pub(crate) variations: [FontVariation; 32],
}

/// ghostty_host_backend_s: what makes a surface one its host drives.
#[repr(C)]
pub(crate) struct HostBackend {
    pub(crate) userdata: *mut c_void,
    pub(crate) write: extern "C" fn(*mut c_void, *const u8, usize),
    pub(crate) resize: extern "C" fn(*mut c_void, u16, u16, u32, u32),
    /// What the surface would have run is not asked for, and so not
    /// worked out: nterm says what a shell is started with.
    pub(crate) spawn: Option<extern "C" fn(*mut c_void, *const c_void)>,
    pub(crate) settings: extern "C" fn(*mut c_void, *const HostSettings),
    /// The host says when the surface's terminal changes size, with
    /// `nterm_host_resized`; the surface never reflows on its own.
    pub(crate) ordered: bool,
}

/// ghostty_host_settings_s: what a surface's terminal is configured with.
#[repr(C)]
pub(crate) struct HostSettings {
    pub(crate) palette: [[u8; 3]; 256],
    pub(crate) foreground: [u8; 3],
    pub(crate) background: [u8; 3],
    pub(crate) cursor: [u8; 3],
    pub(crate) has_cursor: bool,
    pub(crate) cursor_style: u8,
    pub(crate) cursor_blink: i8,
    pub(crate) dark: bool,
    pub(crate) image_storage_limit: u64,
    pub(crate) has_creation: bool,
    pub(crate) grapheme_cluster: bool,
    pub(crate) scrollback_bytes: u64,
    pub(crate) scrollback_lines: u64,
    pub(crate) xtversion: [u8; 96],
    pub(crate) enquiry: [u8; 128],
    pub(crate) da_conformance: u16,
    pub(crate) da_features: [u16; 4],
    pub(crate) da_features_len: u16,
    pub(crate) da_secondary: [u16; 3],
}

#[repr(C)]
pub(crate) struct SurfaceSize {
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    pub(crate) width_px: u32,
    pub(crate) height_px: u32,
    pub(crate) cell_width_px: u32,
    pub(crate) cell_height_px: u32,
}

/// The pixels a surface keeps clear of cells at each edge: see
/// `ghostty_app_host_cells`.
#[repr(C)]
#[derive(Default)]
pub(crate) struct Edges {
    pub(crate) left: u32,
    pub(crate) right: u32,
    pub(crate) top: u32,
    pub(crate) bottom: u32,
}

/// The pixels of a cell and the edges of a terminal the app would make
/// now, as `ghostty_app_host_cells` gives them.
#[repr(C)]
#[derive(Default)]
pub(crate) struct AppCells {
    pub(crate) cell_width: u32,
    pub(crate) cell_height: u32,
    pub(crate) edges: Edges,
}

/// A finished terminal frame. `texture` is an exported frame of our own
/// dispatch table (gpu::bridge), which we release there.
#[repr(C)]
#[derive(Default)]
pub(crate) struct GpuFrame {
    pub(crate) texture: usize,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

// Shared copy-mode types have a C layout matching the native snapshot ABI.
pub(crate) use nfm_egui::copy_mode::{
    CellPosition as SnapshotCell, CellRange as SnapshotCellRange, View as SnapshotView,
};

/// Stable snapshot text position, independent of presentation width.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SnapshotLogicalPosition {
    pub line: u64,
    pub byte: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SnapshotLogicalRange {
    pub start: SnapshotLogicalPosition,
    pub end: SnapshotLogicalPosition,
}

#[cfg(all(test, target_pointer_width = "64"))]
mod copy_mode_abi_tests {
    use super::{SnapshotCell, SnapshotCellRange, SnapshotView};
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn shared_copy_types_match_native_snapshot_layout() {
        assert_eq!(size_of::<SnapshotCell>(), 16);
        assert_eq!(align_of::<SnapshotCell>(), 8);
        assert_eq!(offset_of!(SnapshotCell, x), 0);
        assert_eq!(offset_of!(SnapshotCell, y), 8);
        assert_eq!(size_of::<SnapshotCellRange>(), 32);
        assert_eq!(offset_of!(SnapshotCellRange, end), 16);
        assert_eq!(size_of::<super::SnapshotLogicalPosition>(), 16);
        assert_eq!(size_of::<super::SnapshotLogicalRange>(), 32);
        assert_eq!(offset_of!(super::SnapshotLogicalRange, end), 16);
        assert_eq!(size_of::<SnapshotView>(), 40);
        assert_eq!(offset_of!(SnapshotView, cursor), 0);
        assert_eq!(offset_of!(SnapshotView, viewport_top), 16);
        assert_eq!(offset_of!(SnapshotView, total_rows), 24);
        assert_eq!(offset_of!(SnapshotView, viewport_rows), 32);
        assert_eq!(offset_of!(SnapshotView, columns), 36);
        assert_eq!(size_of::<super::SnapshotStyleRun>(), 24);
        assert_eq!(offset_of!(super::SnapshotStyleRun, flags), 20);
        assert_eq!(size_of::<super::SnapshotRow>(), 64);
        assert_eq!(offset_of!(super::SnapshotRow, widths), 24);
        assert_eq!(offset_of!(super::SnapshotRow, cell_count), 32);
        assert_eq!(offset_of!(super::SnapshotRow, style_runs), 40);
        assert_eq!(offset_of!(super::SnapshotRow, wraps_to_next), 56);
        assert_eq!(offset_of!(super::SnapshotRow, semantic_prompt), 57);
        assert_eq!(offset_of!(super::SnapshotRow, input_column), 60);
        assert_eq!(size_of::<super::LiveCursor>(), 8);
        assert_eq!(offset_of!(super::LiveCursor, in_viewport), 4);
    }

    #[test]
    fn resolve_cell_snaps_off_the_second_half_of_wide_characters() {
        use super::resolve_cell_in_row;
        let widths = [1, 2, 0, 1];
        let cell = |x| SnapshotCell { x, y: 4 };
        assert_eq!(resolve_cell_in_row(&widths, cell(0), false), Some(cell(0)));
        assert_eq!(resolve_cell_in_row(&widths, cell(2), false), Some(cell(1)));
        assert_eq!(resolve_cell_in_row(&widths, cell(2), true), Some(cell(3)));
        assert_eq!(resolve_cell_in_row(&widths, cell(4), false), None);
        assert_eq!(resolve_cell_in_row(&[2, 0], cell(1), true), Some(cell(0)));
    }
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct SnapshotSelectionText {
    pub(crate) text: *const u8,
    pub(crate) len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SnapshotDecorationStyle {
    pub(crate) foreground_rgb: u32,
    pub(crate) background_rgb: u32,
    pub(crate) flags: u32,
}

#[repr(C)]
pub(crate) struct SnapshotDecorationLayer {
    pub(crate) ranges: *const SnapshotCellRange,
    pub(crate) range_count: usize,
    pub(crate) style: SnapshotDecorationStyle,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct SnapshotViewportOptions {
    pub(crate) reveal: *const SnapshotCell,
    pub(crate) padding_rows: u32,
    pub(crate) top_row: *const u64,
}

#[repr(C)]
pub(crate) struct SnapshotCellText {
    pub(crate) cell: SnapshotCell,
    pub(crate) codepoint: u32,
    pub(crate) style: SnapshotDecorationStyle,
    pub(crate) bold: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct SnapshotTextPoint {
    pub(crate) x: u16,
    pub(crate) y: u32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct SnapshotTextChunk {
    pub(crate) text: *const u8,
    pub(crate) points: *const SnapshotTextPoint,
    pub(crate) len: usize,
    pub(crate) row_base: u64,
    pub(crate) start_y: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct SnapshotStyleRun {
    pub start: u32,
    pub end: u32,
    pub foreground: u32,
    pub background: u32,
    pub underline_color: u32,
    pub flags: u8,
    pub underline: u8,
    pub reserved: u16,
}

#[repr(C)]
pub(crate) struct SnapshotRow {
    pub(crate) text: *const u8,
    pub(crate) columns: *const u32,
    pub(crate) len: usize,
    pub(crate) widths: *const u8,
    pub(crate) cell_count: u32,
    pub(crate) style_runs: *const SnapshotStyleRun,
    pub(crate) style_run_count: usize,
    pub(crate) wraps_to_next: bool,
    /// OSC 133 state: 0 none, 1 primary prompt, 2 prompt continuation.
    pub(crate) semantic_prompt: u8,
    /// First cell marked as input by OSC 133, or u32::MAX.
    pub(crate) input_column: u32,
}

impl Default for SnapshotRow {
    fn default() -> Self {
        Self {
            text: std::ptr::null(),
            columns: std::ptr::null(),
            len: 0,
            widths: std::ptr::null(),
            cell_count: 0,
            style_runs: std::ptr::null(),
            style_run_count: 0,
            wraps_to_next: false,
            semantic_prompt: 0,
            input_column: u32::MAX,
        }
    }
}

/// What OSC 133 shell integration marks say about a snapshot row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowPrompt {
    /// The row starts a prompt (OSC 133;A), not a continuation line.
    pub(crate) primary: bool,
    /// The row has prompt cells, primary or continuation.
    pub(crate) marked: bool,
    /// First cell of the command typed at the prompt (after OSC 133;B).
    pub(crate) input_column: Option<u32>,
}

/// An owned copy of one frozen snapshot row.
pub(crate) struct SnapshotRowData {
    pub(crate) text: Vec<u8>,
    pub(crate) columns: Vec<u32>,
    /// Display width of each cell: 2 for a wide character, 0 for the cell it
    /// covers, and 1 otherwise.
    pub(crate) widths: Vec<u8>,
    pub(crate) style_runs: Vec<SnapshotStyleRun>,
    pub(crate) wraps_to_next: bool,
    pub(crate) prompt: RowPrompt,
}

/// Read one row of a frozen snapshot, optionally with its style runs.
pub(crate) fn read_snapshot_row(
    host: *mut Host,
    generation: u64,
    row: u64,
    styles: bool,
) -> Option<SnapshotRowData> {
    let mut result = SnapshotRow::default();
    if !unsafe { nterm_host_snapshot_row(host, generation, row, styles, &mut result) } {
        return None;
    }
    // Every buffer is owned by the native result until it is freed below.
    let copy = |ptr: *const u8, len: usize| {
        if len == 0 || ptr.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
        }
    };
    let data = SnapshotRowData {
        text: copy(result.text, result.len),
        columns: if result.len == 0 || result.columns.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.columns, result.len) }.to_vec()
        },
        widths: copy(result.widths, result.cell_count as usize),
        style_runs: if result.style_run_count == 0 || result.style_runs.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.style_runs, result.style_run_count) }
                .to_vec()
        },
        wraps_to_next: result.wraps_to_next,
        prompt: RowPrompt {
            primary: result.semantic_prompt == 1,
            marked: result.semantic_prompt != 0,
            input_column: (result.input_column != u32::MAX).then_some(result.input_column),
        },
    };
    unsafe { nterm_host_snapshot_row_free(&mut result) };
    Some(data)
}

/// The held copy `generation`: its size and where it is scrolled to. None
/// once it has gone.
pub(crate) fn snapshot_view(host: *mut Host, generation: u64) -> Option<SnapshotView> {
    let mut view = SnapshotView::default();
    unsafe { nterm_host_snapshot_view(host, generation, &mut view) }.then_some(view)
}

/// The text selected on the live terminal, as Ghostty formats a selection.
/// None when nothing is selected.
pub(crate) fn selection_text(host: *mut Host) -> Option<Vec<u8>> {
    let mut result = SnapshotSelectionText::default();
    let copied = unsafe { nterm_host_selection_text(host, &mut result) };
    take_text(copied, result, nterm_host_selection_text_free).ok()
}

/// The text of `range` in the held copy `generation`, as Ghostty formats a
/// selection: trimmed and as a rectangle if asked.
pub(crate) fn snapshot_selection_text(
    host: *mut Host,
    generation: u64,
    range: SnapshotCellRange,
    trim: bool,
    rectangle: bool,
) -> Result<Vec<u8>, &'static str> {
    let mut result = SnapshotSelectionText::default();
    let copied = unsafe {
        nterm_host_snapshot_selection_text(host, generation, range, trim, rectangle, &mut result)
    };
    take_text(copied, result, nterm_host_snapshot_selection_text_free)
}

/// The text Ghostty copied into `result`, if it did, owned here; the
/// native buffer is freed with `free`.
fn take_text(
    copied: bool,
    mut result: SnapshotSelectionText,
    free: unsafe extern "C" fn(*mut SnapshotSelectionText),
) -> Result<Vec<u8>, &'static str> {
    if !copied {
        return Err("The selected text is no longer available");
    }
    let text = if result.len == 0 {
        Ok(Vec::new())
    } else if result.text.is_null() {
        Err("Unable to read selected text")
    } else {
        Ok(unsafe { std::slice::from_raw_parts(result.text, result.len) }.to_vec())
    };
    unsafe { free(&mut result) };
    text
}

/// Ghostty's cursor over the held copy, which a search reads it with;
/// freed when dropped. Its worker must have stopped by then.
pub(crate) struct SnapshotCursor(std::ptr::NonNull<c_void>);

impl SnapshotCursor {
    pub(crate) fn new(host: *mut Host, generation: u64) -> Option<Self> {
        std::ptr::NonNull::new(unsafe { nterm_host_snapshot_cursor_new(host, generation) }).map(Self)
    }

    /// What a search worker reads with.
    pub(crate) fn raw(&self) -> usize {
        self.0.as_ptr() as usize
    }
}

impl Drop for SnapshotCursor {
    fn drop(&mut self) {
        unsafe { nterm_host_snapshot_cursor_free(self.0.as_ptr()) };
    }
}

/// Move a cell that lands on the second half of a wide character to the
/// character's first cell, or to the cell after it when moving right.
pub(crate) fn resolve_snapshot_cell(
    host: *mut Host,
    generation: u64,
    cell: SnapshotCell,
    snap_right: bool,
) -> Option<SnapshotCell> {
    let row = read_snapshot_row(host, generation, cell.y, false)?;
    resolve_cell_in_row(&row.widths, cell, snap_right)
}

fn resolve_cell_in_row(
    widths: &[u8],
    cell: SnapshotCell,
    snap_right: bool,
) -> Option<SnapshotCell> {
    let x = usize::try_from(cell.x).ok()?;
    if *widths.get(x)? != 0 {
        return Some(cell);
    }
    let x = if snap_right && x + 1 < widths.len() {
        x + 1
    } else {
        x.saturating_sub(1)
    };
    Some(SnapshotCell {
        x: x as u32,
        y: cell.y,
    })
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct LiveCursor {
    pub(crate) row: u32,
    pub(crate) in_viewport: bool,
}

unsafe extern "C" {
    pub(crate) fn nterm_host_read_font(host: *mut Host, bold: bool, result: *mut FontData) -> bool;
    pub(crate) fn ghostty_font_data_free(result: *mut FontData);
    pub(crate) fn nterm_host_surface_size(host: *mut Host) -> SurfaceSize;
    pub(crate) fn nterm_host_rows(host: *mut Host) -> *const nterm_session::lines::native::Rows;

    pub(crate) fn nterm_host_create(
        app: *mut App,
        options: *const HostOptions,
        error_buffer: *mut c_char,
        error_capacity: usize,
    ) -> *mut Host;
    pub(crate) fn nterm_host_destroy(host: *mut Host);
    pub(crate) fn nterm_host_output(host: *mut Host, bytes: *const u8, len: usize);
    pub(crate) fn nterm_host_resized(host: *mut Host, cols: u16, rows: u16);
    pub(crate) fn nterm_host_resync(host: *mut Host, snapshot: *const u8, len: usize);
    /// The version of the snapshot format the library reads: what a
    /// daemon's must be for its snapshots to be passed to the library.
    pub(crate) fn ghostty_snapshot_format_version() -> u16;
    pub(crate) fn nterm_window_attach(window: *mut c_void);
    pub(crate) fn nterm_window_detach(window: *mut c_void);
    pub(crate) fn nterm_host_resize(host: *mut Host, width: u32, height: u32, scale: f64);
    pub(crate) fn nterm_host_focus(host: *mut Host, focused: bool);
    pub(crate) fn nterm_host_take_frame(host: *mut Host, frame: *mut GpuFrame) -> bool;
    pub(crate) fn nterm_host_key(
        host: *mut Host,
        action: i32,
        mods: i32,
        usb: u32,
        unshifted: u32,
        text: *const c_char,
    ) -> bool;
    pub(crate) fn nterm_host_wheel_wants_history(host: *mut Host) -> bool;
    fn nterm_host_selection_text(
        host: *mut Host,
        result: *mut SnapshotSelectionText,
    ) -> bool;
    fn nterm_host_selection_text_free(result: *mut SnapshotSelectionText);
    pub(crate) fn nterm_host_snapshot_view(
        host: *mut Host,
        generation: u64,
        view: *mut SnapshotView,
    ) -> bool;
    pub(crate) fn nterm_host_snapshot_resize(
        host: *mut Host,
        generation: u64,
        cells: *mut SnapshotCell,
        count: usize,
    ) -> bool;
    fn nterm_host_snapshot_selection_text(
        host: *mut Host,
        generation: u64,
        range: SnapshotCellRange,
        trim: bool,
        rectangle: bool,
        result: *mut SnapshotSelectionText,
    ) -> bool;
    fn nterm_host_snapshot_selection_text_free(result: *mut SnapshotSelectionText);
    fn nterm_host_snapshot_cursor_new(host: *mut Host, generation: u64) -> *mut c_void;
    fn nterm_host_snapshot_cursor_free(cursor: *mut c_void);
    pub(crate) fn nterm_host_snapshot_cursor_reset(cursor: *mut c_void) -> bool;
    pub(crate) fn nterm_host_snapshot_cursor_next(
        cursor: *mut c_void,
        chunk: *mut SnapshotTextChunk,
    ) -> i32;
    fn nterm_host_snapshot_row(
        host: *mut Host,
        generation: u64,
        row: u64,
        styles: bool,
        result: *mut SnapshotRow,
    ) -> bool;
    fn nterm_host_snapshot_row_free(result: *mut SnapshotRow);
    pub(crate) fn nterm_host_snapshot_logical_position(
        host: *mut Host,
        generation: u64,
        cell: SnapshotCell,
        result: *mut SnapshotLogicalPosition,
    ) -> bool;
    pub(crate) fn nterm_host_snapshot_resolve_logical_range(
        host: *mut Host,
        generation: u64,
        range: SnapshotLogicalRange,
        result: *mut SnapshotCellRange,
    ) -> bool;
    pub(crate) fn nterm_host_live_cursor(host: *mut Host, result: *mut LiveCursor);
    pub(crate) fn nterm_host_snapshot_apply_cell_text(
        host: *mut Host,
        generation: u64,
        layers: *const SnapshotDecorationLayer,
        count: usize,
        text: *const SnapshotCellText,
        text_count: usize,
        viewport: *const SnapshotViewportOptions,
    ) -> bool;
    pub(crate) fn nterm_host_text(host: *mut Host, text: *const c_char, len: usize);
    pub(crate) fn nterm_host_preedit(host: *mut Host, text: *const c_char, len: usize);
    pub(crate) fn nterm_host_mouse_pos(host: *mut Host, x: f64, y: f64, mods: i32);
    pub(crate) fn nterm_host_mouse_button(host: *mut Host, state: i32, button: i32, mods: i32);
    pub(crate) fn nterm_host_mouse_scroll(host: *mut Host, x: f64, y: f64, mods: i32);
}

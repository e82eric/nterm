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
        assert_eq!(size_of::<SnapshotView>(), 40);
        assert_eq!(offset_of!(SnapshotView, cursor), 0);
        assert_eq!(offset_of!(SnapshotView, viewport_top), 16);
        assert_eq!(offset_of!(SnapshotView, total_rows), 24);
        assert_eq!(offset_of!(SnapshotView, viewport_rows), 32);
        assert_eq!(offset_of!(SnapshotView, columns), 36);
        assert_eq!(size_of::<super::LiveCursor>(), 8);
        assert_eq!(offset_of!(super::LiveCursor, in_viewport), 4);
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

/// The text selected on the live terminal, as Ghostty formats a selection.
/// None when nothing is selected.
pub(crate) fn selection_text(host: *mut Host) -> Option<Vec<u8>> {
    let mut result = SnapshotSelectionText::default();
    let copied = unsafe { nterm_host_selection_text(host, &mut result) };
    take_text(copied, result, nterm_host_selection_text_free).ok()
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

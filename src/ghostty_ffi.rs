use std::ffi::{c_char, c_int, c_void};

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
    pub(crate) fn ghostty_app_host_scroll_multiplier(app: crate::grid::App, precision: *mut f64, discrete: *mut f64);
    pub(crate) fn ghostty_app_host_settings(app: crate::grid::App, result: *mut HostSettings) -> bool;
    pub(crate) fn ghostty_app_host_binding(
        app: crate::grid::App,
        key: c_int,
        mods: c_int,
        unshifted: u32,
        text: *const u8,
        text_len: usize,
        result: *mut HostBinding,
    ) -> bool;
    pub(crate) fn ghostty_app_host_read_font(app: crate::grid::App, scale: f64, bold: bool, result: *mut FontData) -> bool;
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
    pub(crate) mouse_reporting: bool,
    pub(crate) mouse_shift_capture: u8,
    pub(crate) cursor_click_to_move: bool,
    pub(crate) clipboard_write: bool,
    pub(crate) clipboard_trim: bool,
    pub(crate) click_interval_ns: u64,
    pub(crate) scroll_precision: f64,
    pub(crate) scroll_discrete: f64,
    pub(crate) word_boundaries: [u32; 64],
    pub(crate) word_boundary_count: u16,
}

/// ghostty_host_binding_s: what the configuration has bound to a key.
#[repr(C)]
pub(crate) struct HostBinding {
    pub(crate) action: u8,
    pub(crate) adjust: u8,
    pub(crate) performable: bool,
    pub(crate) consumed: bool,
    pub(crate) len: u16,
    pub(crate) bytes: [u8; 256],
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

#[repr(C)]
#[derive(Default)]
struct Text {
    top_left: [f64; 2],
    offset_start: u32,
    offset_len: u32,
    text: *const u8,
    text_len: usize,
}

/// The text selected on the live terminal, as Ghostty formats a selection.
/// None when nothing is selected.
pub(crate) fn selection_text(host: *mut Host) -> Option<Vec<u8>> {
    let mut result = Text::default();
    if !unsafe { nterm_host_read_selection(host, &mut result) } {
        return None;
    }
    // Its bytes are there, and a zero after them, also when it is empty.
    let text = unsafe { std::slice::from_raw_parts(result.text, result.text_len) }.to_vec();
    unsafe { nterm_host_free_text(host, &mut result) };
    Some(text)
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
    fn nterm_host_read_selection(host: *mut Host, result: *mut Text) -> bool;
    fn nterm_host_free_text(host: *mut Host, text: *mut Text);
    pub(crate) fn nterm_host_live_cursor(host: *mut Host, result: *mut LiveCursor);
    pub(crate) fn nterm_host_text(host: *mut Host, text: *const c_char, len: usize);
    pub(crate) fn nterm_host_preedit(host: *mut Host, text: *const c_char, len: usize);
    pub(crate) fn nterm_host_mouse_pos(host: *mut Host, x: f64, y: f64, mods: i32);
    pub(crate) fn nterm_host_mouse_button(host: *mut Host, state: i32, button: i32, mods: i32);
    pub(crate) fn nterm_host_mouse_scroll(host: *mut Host, x: f64, y: f64, mods: i32);
}

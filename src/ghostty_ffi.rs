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
    pub(crate) fn ghostty_app_host_read_font(app: crate::grid::App, scale: f64, bold: bool, result: *mut FontData) -> bool;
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

/// The pixels a terminal keeps clear of cells at each edge: see
/// `ghostty_app_host_cells`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Edges {
    pub(crate) left: u32,
    pub(crate) right: u32,
    pub(crate) top: u32,
    pub(crate) bottom: u32,
}

/// The pixels of a cell and the edges of a terminal the app would make
/// now, as `ghostty_app_host_cells` gives them.
#[repr(C)]
#[derive(Clone, Copy, Default)]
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

unsafe extern "C" {
    pub(crate) fn ghostty_font_data_free(result: *mut FontData);
    pub(crate) fn nterm_window_attach(window: *mut c_void);
    pub(crate) fn nterm_window_detach(window: *mut c_void);
}

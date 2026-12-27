//! The one ghostty application of the process.
//!
//! It holds the configuration and the fonts, and every window holds the same
//! one. No terminal is in it: those are the session daemon's.

use crate::ghostty_ffi;
use crate::native_error::FatalError;
use nterm_session::protocol::TerminalSettings;
use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Mutex};

pub(crate) struct GhosttyApp {
    raw: *mut ghostty_ffi::App,
    /// What the native callbacks are given. Boxed so that it does not move.
    state: Box<State>,
    /// The arguments, which ghostty reads its configuration from
    /// and keeps pointers into.
    _args: Vec<CString>,
    _argv: Vec<*mut c_char>,
    /// What `fit` has found, by the scale it found it for: the same
    /// until the settings change. Windows are not all at one scale, and
    /// each asks every frame.
    fits: std::cell::RefCell<Vec<(f32, ghostty_ffi::AppCells)>>,
    settings: std::cell::Cell<u64>,
    /// What draws pages with this app, and what they share.
    threads: crate::grid::Threads,
    sheets: crate::grid::Sheets,
}

/// How many scales `GhosttyApp::fit` remembers what it found for: more
/// than there are windows at scales of their own.
const SCALES_KEPT: usize = 16;

struct State {
    /// The UI every window draws with: a theme's colours are set on it.
    context: egui::Context,
    config_issues: Mutex<Vec<String>>,
    /// What a terminal is told of the theme.
    colors: Mutex<TerminalSettings>,
    /// What panes are drawn with of it. None before it is loaded.
    theme: Mutex<Option<Arc<crate::grid::Theme>>>,
}

impl GhosttyApp {
    /// `ctx` is the UI all windows share, which is told the theme's
    /// colours as the configuration loads and whenever they change.
    pub(crate) fn new(ctx: &egui::Context, args: Vec<CString>) -> Result<Self, FatalError> {
        let state = Box::new(State {
            context: ctx.clone(),
            config_issues: Mutex::default(),
            colors: Mutex::default(),
            theme: Mutex::default(),
        });
        let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
        let mut error = [0 as c_char; 2048];
        let raw = unsafe {
            ghostty_ffi::nterm_app_create(
                argv.len(),
                argv.as_mut_ptr(),
                std::ptr::from_ref::<State>(&state).cast_mut().cast(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if raw.is_null() {
            let detail = unsafe { std::ffi::CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
            return Err(FatalError::new("initialize the terminal", detail));
        }
        Ok(Self {
            raw,
            state,
            _args: args,
            _argv: argv,
            fits: Default::default(),
            settings: Default::default(),
            threads: Default::default(),
            sheets: Default::default(),
        })
    }

    /// Ghostty's own app, for its fonts.
    pub(super) fn library(&self) -> crate::grid::App {
        unsafe { ghostty_ffi::nterm_app_library(self.raw) }
    }

    /// How a terminal fits cells into its space, at `scale` pixels to a
    /// point and with `padding` points of frame around it: for a daemon to
    /// go by. Every terminal fits them alike, one there is and one that is
    /// yet to be made: each has the configured font, at the size
    /// configured. A window's own zoom is of everything in it, and is its
    /// scale. The library is asked once for a scale, and again when the
    /// settings have changed.
    pub(crate) fn cells(&self, scale: f32, padding: f32) -> Option<nterm_session::arrange::Cells> {
        let ghostty_ffi::AppCells { cell_width, cell_height, edges } = self.fit(scale)?;
        let (edge_x, edge_y) = (edges.left + edges.right, edges.top + edges.bottom);
        let cells = nterm_session::arrange::Cells { scale, cell_width, cell_height, edge_x, edge_y, padding };
        cells.sound().then_some(cells)
    }

    fn fit(&self, scale: f32) -> Option<ghostty_ffi::AppCells> {
        let known = self.fits.borrow().iter().find(|(of, _)| *of == scale).map(|(_, fits)| *fits);
        known.or_else(|| {
            let mut fits = ghostty_ffi::AppCells::default();
            if !unsafe { ghostty_ffi::nterm_app_cells(self.raw, scale.into(), &mut fits) } {
                return None;
            }
            let mut kept = self.fits.borrow_mut();
            if kept.len() == SCALES_KEPT {
                kept.remove(0);
            }
            kept.push((scale, fits));
            Some(fits)
        })
    }

    /// A number that is another whenever the settings have been changed.
    pub(crate) fn settings(&self) -> u64 {
        self.settings.get()
    }

    /// How a terminal of the app's is configured.
    pub(super) fn terminal_settings(&self) -> TerminalSettings {
        self.state.colors.lock().unwrap().clone()
    }

    /// The configured font, or its bold one, for text drawn to match it. None
    /// if Ghostty could not give it.
    pub(super) fn font(&self, scale: f32, bold: bool) -> Option<egui::FontData> {
        let mut data = ghostty_ffi::FontData::default();
        let read = unsafe { ghostty_ffi::ghostty_app_host_read_font(self.library(), scale.into(), bold, &mut data) };
        read.then(|| unsafe { super::surface::font_data(data) })
    }

    /// The configuration's issues found while it loaded, once.
    pub(crate) fn take_config_issues(&self) -> Vec<String> {
        std::mem::take(&mut *self.state.config_issues.lock().unwrap())
    }

    pub(crate) fn apply_theme(&self, name: &str) -> Result<(), String> {
        self.apply(Some(name), None, 0.0)
    }

    pub(crate) fn apply_settings(&self, config: &crate::config::ReloadedConfig) -> Result<(), String> {
        self.apply(
            config.theme.as_deref(),
            config.font_family.as_deref(),
            config.font_size.unwrap_or(0.0),
        )
    }

    /// A theme of `None` keeps the theme; a family of `None` and a size of
    /// zero keep the font.
    fn apply(&self, theme: Option<&str>, family: Option<&str>, size: f32) -> Result<(), String> {
        let theme = theme
            .map(CString::new)
            .transpose()
            .map_err(|_| "Theme contains NUL")?;
        let family = family
            .map(CString::new)
            .transpose()
            .map_err(|_| "Font contains NUL")?;
        let mut error = [0u8; 4096];
        // A font of another size has cells of another.
        self.fits.borrow_mut().clear();
        self.settings.set(self.settings.get() + 1);
        if unsafe {
            ghostty_ffi::nterm_app_apply_settings(
                self.raw,
                theme.as_ref().map_or(std::ptr::null(), |value| value.as_ptr()),
                family.as_ref().map_or(std::ptr::null(), |value| value.as_ptr()),
                size,
                error.as_mut_ptr().cast(),
                error.len(),
            )
        } {
            Ok(())
        } else {
            Err(
                String::from_utf8_lossy(error.split(|byte| *byte == 0).next().unwrap_or_default())
                    .into_owned(),
            )
        }
    }
}

impl crate::grid::Library for GhosttyApp {
    fn app(&self) -> crate::grid::App {
        self.library()
    }

    fn settings(&self) -> u64 {
        self.settings()
    }

    fn cells(&self, scale: f32) -> Option<nterm_session::arrange::Cells> {
        self.cells(scale, 0.0)
    }

    fn edges(&self, scale: f32) -> Option<[u32; 2]> {
        self.fit(scale).map(|fits| [fits.edges.left, fits.edges.top])
    }

    fn theme(&self) -> Arc<crate::grid::Theme> {
        self.state.theme.lock().unwrap().clone().expect("the colors that were loaded as the app was made")
    }

    fn sheets(&self) -> &crate::grid::Sheets {
        &self.sheets
    }

    fn threads(&self) -> &crate::grid::Threads {
        &self.threads
    }
}

impl Drop for GhosttyApp {
    fn drop(&mut self) {
        self.threads.finish();
        unsafe { ghostty_ffi::nterm_app_destroy(self.raw) };
    }
}

fn state<'a>(userdata: *mut c_void) -> &'a State {
    unsafe { &*userdata.cast::<State>() }
}

fn text(value: *const c_char) -> String {
    unsafe { std::ffi::CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned()
}

#[unsafe(no_mangle)]
extern "C" fn nterm_config_issue(userdata: *mut c_void, message: *const c_char) {
    crate::native_error::ffi_boundary("handle native callback nterm_config_issue", || {
        if message.is_null() {
            return;
        }
        let message = text(message);
        state(userdata).config_issues.lock().unwrap().push(format!("Configuration issue. Invalid settings were ignored.\nFix the configuration and restart the app.\n\n{message}"));
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_theme_colors(
    userdata: *mut c_void,
    colors: *const crate::colors::ThemeColors,
    name: *const u8,
    name_len: usize,
) {
    crate::native_error::ffi_boundary("handle native callback nterm_theme_colors", || {
        if colors.is_null() {
            return;
        }
        let name = if name.is_null() {
            None
        } else {
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(name, name_len) }).ok()
        };
        let (state, colors) = (state(userdata), unsafe { &*colors });
        *state.colors.lock().unwrap() = colors.settings();
        *state.theme.lock().unwrap() = Some(Arc::new(colors.theme()));
        crate::colors::COLORS.apply_theme(&state.context, colors, name);
    });
}

//! The terminal a pane shows: its surface, the shell's link to the session
//! daemon, how it is drawn, the held copy of it, and the toasts said over
//! it. Nothing here knows what is shown over the terminal.
#[path = "snapshot.rs"]
mod held;
pub(super) use held::WAIT_SHOWN;
use held::Snapshot;

use crate::app::UserEvent;
use crate::ghostty_ffi::{self, GpuFrame, Host, SnapshotCell, SnapshotCellRange, SnapshotView};
use nfm_egui::copy_mode::TextRow;
use crate::graphics as glow;
use crate::painter::TerminalPainter;
use std::ffi::{c_char, c_void};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct WakeState {
    context: egui::Context,
    proxy: egui_winit::winit::event_loop::EventLoopProxy<UserEvent>,
    /// The window the pane is in, which native threads wake.
    window_id: egui_winit::winit::window::WindowId,
    frame_ready_pending: AtomicBool,
    title: std::sync::Mutex<String>,
    /// The shell's working directory from OSC 7, if it reported one.
    pwd: std::sync::Mutex<Option<String>>,
    clipboard_text: std::sync::Mutex<Option<String>>,
    runtime_issues: std::sync::Mutex<Vec<(String, String)>>,
}

#[unsafe(no_mangle)]
extern "C" fn nterm_title(userdata: *mut c_void, title: *const c_char) {
    crate::native_error::ffi_boundary("handle terminal title", || {
        if userdata.is_null() || title.is_null() {
            return;
        }
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        *state.title.lock().unwrap() = unsafe { std::ffi::CStr::from_ptr(title) }
            .to_string_lossy()
            .into_owned();
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_pwd(userdata: *mut c_void, pwd: *const c_char) {
    crate::native_error::ffi_boundary("handle terminal pwd", || {
        if userdata.is_null() || pwd.is_null() {
            return;
        }
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        // An empty path means the shell no longer knows its directory.
        let pwd = unsafe { std::ffi::CStr::from_ptr(pwd) }.to_string_lossy();
        let pwd = shell_path(&pwd);
        *state.pwd.lock().unwrap() = (!pwd.is_empty()).then(|| pwd.to_owned());
    });
}

/// An OSC 7 URL path for a Windows drive is `/C:/dir`; drop the leading slash
/// so it names `C:/dir`.
fn shell_path(pwd: &str) -> &str {
    let bytes = pwd.as_bytes();
    if cfg!(windows)
        && bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        &pwd[1..]
    } else {
        pwd
    }
}

#[unsafe(no_mangle)]
extern "C" fn nterm_frame_ready(userdata: *mut c_void) {
    crate::native_error::ffi_boundary("handle native callback nterm_frame_ready", || {
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        if !state.frame_ready_pending.swap(true, Ordering::AcqRel)
            && state
                .proxy
                .send_event(UserEvent::FrameReady(state.window_id))
                .is_err()
        {
            state.frame_ready_pending.store(false, Ordering::Release);
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_close(userdata: *mut c_void) {
    crate::native_error::ffi_boundary("handle native callback nterm_close", || {
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        // Asked by the terminal library, which closes no pane here: a
        // pane goes when its daemon says its workspace is without it.
        crate::app::wake(&state.context);
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_write_clipboard(userdata: *mut c_void, bytes: *const u8, len: usize) {
    crate::native_error::ffi_boundary("handle native callback nterm_write_clipboard", || {
        if bytes.is_null() {
            return;
        }
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        let text =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, len) }).into_owned();
        *state.clipboard_text.lock().unwrap() = Some(text);
        crate::app::wake(&state.context);
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_runtime_issue(
    userdata: *mut c_void,
    operation: *const c_char,
    cause: *const c_char,
) {
    crate::native_error::ffi_boundary("report a native operational failure", || {
        if operation.is_null() || cause.is_null() {
            return;
        }
        let state = unsafe { &*(userdata.cast::<WakeState>()) };
        let operation = unsafe { std::ffi::CStr::from_ptr(operation) }
            .to_string_lossy()
            .into_owned();
        let cause = unsafe { std::ffi::CStr::from_ptr(cause) }
            .to_string_lossy()
            .into_owned();
        crate::error_log::error("libghostty", &operation, &cause);
        let mut issues = state
            .runtime_issues
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if issues.len() < 32
            && !issues
                .iter()
                .any(|issue| issue == &(operation.clone(), cause.clone()))
        {
            issues.push((operation, cause));
        }
        crate::app::wake(&state.context);
    });
}

/// Have a pane's window draw. `wake` is the pane's `WakeState`. From the
/// session thread, where asking the egui context would not be heard.
pub(crate) fn wake_from_session(wake: *mut c_void) {
    let state = unsafe { &*(wake.cast::<WakeState>()) };
    let _ = state.proxy.send_event(UserEvent::PickerWake { window_id: state.window_id });
}

/// A terminal's held copies, to read: what a picker, and the threads that
/// read for it, are given of the terminal. Nothing through it begins, ends,
/// draws on, reflows or scrolls a held copy, or writes to the terminal. A
/// read of a copy that has gone answers None, as Ghostty does.
#[derive(Clone, Copy)]
pub(crate) struct HeldCopies(*mut Host);

// Ghostty reads a held copy under its own lock, from any thread: what a
// picker's reader thread does with it.
unsafe impl Send for HeldCopies {}

impl HeldCopies {
    /// The held copy `generation`: its size and where it is scrolled to.
    pub(crate) fn view(self, generation: u64) -> Option<SnapshotView> {
        ghostty_ffi::snapshot_view(self.0, generation)
    }

    /// Row `row` of the held copy `generation`, with its styles if `styles`.
    pub(crate) fn row(self, generation: u64, row: u64, styles: bool) -> Option<ghostty_ffi::SnapshotRowData> {
        ghostty_ffi::read_snapshot_row(self.0, generation, row, styles)
    }

    /// `cell` of the held copy `generation`, moved off the second half of a
    /// wide character: to its first half, or past it if `snap_right`.
    pub(crate) fn resolve(self, generation: u64, cell: SnapshotCell, snap_right: bool) -> Option<SnapshotCell> {
        ghostty_ffi::resolve_snapshot_cell(self.0, generation, cell, snap_right)
    }

    /// Where `cell` of the held copy `generation` is in its lines of text.
    pub(crate) fn logical_position(
        self,
        generation: u64,
        cell: SnapshotCell,
    ) -> Option<ghostty_ffi::SnapshotLogicalPosition> {
        let mut position = ghostty_ffi::SnapshotLogicalPosition::default();
        unsafe { ghostty_ffi::nterm_host_snapshot_logical_position(self.0, generation, cell, &mut position) }
            .then_some(position)
    }

    /// The cells of the held copy `generation` that `range` of its lines of
    /// text covers.
    pub(crate) fn resolve_logical_range(
        self,
        generation: u64,
        range: ghostty_ffi::SnapshotLogicalRange,
    ) -> Option<SnapshotCellRange> {
        let mut resolved = SnapshotCellRange::default();
        unsafe { ghostty_ffi::nterm_host_snapshot_resolve_logical_range(self.0, generation, range, &mut resolved) }
            .then_some(resolved)
    }
}

/// A terminal: its surface, the shell in the session daemon it mirrors,
/// and what is drawn and said over it. A terminal is let go only by
/// `destroy`, after the frame whose paint may still draw it.
pub(super) struct Terminal {
    host: *mut Host,
    wake: Box<WakeState>,
    /// The shell in the session daemon that this surface mirrors.
    session: Arc<crate::session::Link>,
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    paint_callback: crate::painter::PaintCallback,
    size: [u32; 2],
    /// The pixels of the frame the painter holds; zero before the first.
    frame_size: [u32; 2],
    scale: f32,
    focused: bool,
    /// The held copy of the terminal: see `Snapshot`.
    snapshot: Snapshot,
    toasts: crate::toast::Toasts,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        debug_assert!(self.host.is_null() || std::thread::panicking(), "a terminal was dropped without being destroyed");
    }
}

impl Terminal {
    /// Creates a terminal of `app` in `window`, for the shell `start`
    /// says, which the daemon of `place` runs.
    ///
    /// The link is made first, because the surface
    /// is created with its callbacks; then the surface; then the link is
    /// told the surface. A failure in between drops the link.
    pub(super) fn create(
        app: &super::ghostty_app::GhosttyApp,
        ctx: &egui::Context,
        gl: &glow::Context,
        proxy: egui_winit::winit::event_loop::EventLoopProxy<UserEvent>,
        window: crate::graphics::PaneWindow,
        start: &crate::session::Start,
        place: &crate::session::Place,
    ) -> Result<Self, crate::native_error::FatalError> {
        use crate::native_error::FatalError;
        let mut wake = Box::new(WakeState {
            context: ctx.clone(),
            proxy,
            window_id: window.id,
            frame_ready_pending: AtomicBool::new(false),
            title: std::sync::Mutex::new(String::new()),
            // Not known until the shell reports it.
            pwd: std::sync::Mutex::new(None),
            runtime_issues: std::sync::Mutex::new(Vec::new()),
            clipboard_text: std::sync::Mutex::new(None),
        });

        let userdata: *mut c_void = (&mut *wake as *mut WakeState).cast();
        let session = crate::session::Link::prepare(userdata, start, place)
            .map_err(|e| FatalError::new("show a running shell", e))?;
        let backend = session.backend();
        let asked = ghostty_ffi::HostOptions {
            userdata,
            window: window.native,
            driver: gl.driver(),
            scale: ctx.pixels_per_point() as f64,
            // The terminal runs nothing: its daemon is asked to, by the link.
            command: std::ptr::null(),
            cwd: std::ptr::null(),
            backend: &backend,
        };
        let mut error_buffer = [0 as c_char; 2048];
        let host = unsafe {
            ghostty_ffi::nterm_host_create(
                app.raw(),
                &asked,
                error_buffer.as_mut_ptr(),
                error_buffer.len(),
            )
        };
        if host.is_null() {
            let detail =
                unsafe { std::ffi::CStr::from_ptr(error_buffer.as_ptr()) }.to_string_lossy();
            return Err(FatalError::new("create a terminal", detail));
        }
        session.attach(host);
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(gl)));
        let paint_callback = crate::painter::callback(Arc::clone(&painter));
        Ok(Self {
            host,
            wake,
            session,
            painter,
            paint_callback,
            size: [0, 0],
            frame_size: [0, 0],
            scale: 0.0,
            focused: false,
            snapshot: Snapshot::Live,
            toasts: crate::toast::Toasts::default(),
        })
    }

    /// The surface, for a picker, which holds it to read the held copy with
    /// as it goes, and for the picker font. Everything else reads the held
    /// copy through the methods below.
    /// The held copies, for a picker to read.
    pub(super) fn held_copies(&self) -> HeldCopies {
        HeldCopies(self.host)
    }

    /// The held copy `generation`: its size and where it is scrolled to. None
    /// once it has gone.
    pub(super) fn view(&self, generation: u64) -> Option<SnapshotView> {
        self.held_copies().view(generation)
    }

    /// Row `row` of the held copy `generation`.
    pub(super) fn row(&self, generation: u64, row: u64) -> Option<TextRow> {
        self.prompt_row(generation, row).map(|(row, _)| row)
    }

    /// Row `row` of the held copy `generation`, and what it says of a prompt.
    pub(super) fn prompt_row(&self, generation: u64, row: u64) -> Option<(TextRow, ghostty_ffi::RowPrompt)> {
        let data = self.held_copies().row(generation, row, false)?;
        let text = String::from_utf8(data.text).ok()?;
        Some((TextRow { text, columns: data.columns, wraps_to_next: data.wraps_to_next }, data.prompt))
    }

    /// `cell` of the held copy `generation`, moved off the second half of a
    /// wide character: to its first cell, or to the one after it if
    /// `snap_right`.
    pub(super) fn resolve(&self, generation: u64, cell: SnapshotCell, snap_right: bool) -> Option<SnapshotCell> {
        self.held_copies().resolve(generation, cell, snap_right)
    }

    /// The text of `range` in the held copy `generation`, as Ghostty formats
    /// a selection: trimmed and as a rectangle if asked.
    pub(super) fn copied_text(
        &self,
        generation: u64,
        range: SnapshotCellRange,
        trim: bool,
        rectangle: bool,
    ) -> Result<Vec<u8>, &'static str> {
        ghostty_ffi::snapshot_selection_text(self.host, generation, range, trim, rectangle)
    }

    /// A cursor over the held copy `generation` for a search to read it with.
    pub(super) fn search_cursor(&self, generation: u64) -> Option<ghostty_ffi::SnapshotCursor> {
        ghostty_ffi::SnapshotCursor::new(self.host, generation)
    }

    /// The window's context, which a frame is asked of.
    pub(super) fn context(&self) -> &egui::Context {
        &self.wake.context
    }

    /// The shell's link to its session daemon.
    pub(super) fn session(&self) -> &Arc<crate::session::Link> {
        &self.session
    }

    /// Stop the daemon feeding the surface, then let the surface go. The
    /// surface's callbacks borrow the link, so that is let go only once the
    /// surface can make no more of them.
    pub(super) fn destroy(&mut self) {
        self.painter.lock().destroy();
        self.session.detach();
        unsafe { ghostty_ffi::nterm_host_destroy(self.host) };
        self.host = std::ptr::null_mut();
    }

    /// Say what went wrong, `title`, and why, and log it.
    pub(super) fn show_error(&mut self, title: &str, error: String) {
        self.toasts.error(title, error);
    }

    /// Say `message`, titled, for `duration_ms`.
    pub(super) fn toast(&mut self, title: String, message: String, duration_ms: u64) {
        self.toasts.push(title, message, duration_ms);
    }

    /// A note the session daemon sent for this pane: see `Toasts::daemon_note`.
    pub(super) fn daemon_note(&mut self, note: crate::session::Note) {
        self.toasts.daemon_note(note);
        self.context().request_repaint();
    }

    pub(super) fn has_toasts(&self) -> bool {
        !self.toasts.is_empty()
    }

    pub(super) fn dismiss_toasts(&mut self) {
        self.toasts.clear();
    }

    /// Say what the terminal library reported going wrong since last asked.
    /// Whether the held copy is gone with it.
    pub(super) fn runtime_issues(&mut self) -> bool {
        let issues = std::mem::take(
            &mut *self
                .wake
                .runtime_issues
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        let mut expired = false;
        for (operation, cause) in issues {
            expired |= matches!(cause.as_str(), "SnapshotExpired" | "SnapshotUnavailable");
            self.toasts.push_error(
                "Terminal operation failed".into(),
                format!("{operation}: {cause}"),
                10000,
            );
        }
        expired
    }

    /// Show the toasts in `bounds`, clear of the cursor's row.
    pub(super) fn show_toasts(&mut self, ctx: &egui::Context, bounds: egui::Rect, cursor_row: Option<u32>) {
        if self.toasts.is_empty() {
            return;
        }
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        let row_height = (size.cell_height_px as f32 / ctx.pixels_per_point()).max(1.0);
        self.toasts.show(
            ctx,
            bounds,
            egui::Id::new(("terminal-toasts", self.host as usize)),
            cursor_row,
            row_height,
        );
    }

    pub(super) fn acquire_frame(&mut self) -> bool {
        // Clear before taking the mailbox so a concurrent publication cannot
        // lose its notification. The callback always draws the current frame.
        self.wake
            .frame_ready_pending
            .store(false, Ordering::Release);
        let mut frame = GpuFrame::default();
        if !unsafe { ghostty_ffi::nterm_host_take_frame(self.host, &mut frame) } {
            return false;
        }
        self.frame_size = [frame.width, frame.height];
        self.painter.lock().replace_frame(frame);
        true
    }

    /// A callback that draws the terminal's last frame fitted to a smaller
    /// rectangle, and the frame's pixels: it is the size the terminal had
    /// when it was drawn, which may not be the one it has now. `None` for
    /// one that has not drawn.
    pub(super) fn miniature(&self) -> Option<(crate::painter::PaintCallback, [u32; 2])> {
        let size = self.frame_size;
        (size[0] != 0 && size[1] != 0)
            .then(|| (crate::painter::miniature(Arc::clone(&self.painter), size), size))
    }

    /// The rows it shows now, which its last frame may be older than.
    pub(super) fn page(&self) -> Option<crate::grid::lines::Page> {
        unsafe { crate::grid::take_rows(ghostty_ffi::nterm_host_rows(self.host)) }
    }

    /// The bytes of its last frame, unless a newer one waits to be taken.
    pub(super) fn read_frame(&self) -> Option<([u32; 2], Vec<u8>)> {
        if self.wake.frame_ready_pending.load(Ordering::Acquire) {
            return None;
        }
        self.painter.lock().read()
    }

    /// The pixels and the scale its next frame is drawn at, and whether its
    /// cursor has focus in it.
    pub(super) fn drawn_for(&self) -> ([u32; 2], f32, bool) {
        (self.size, self.scale, self.focused)
    }

    /// Ask the daemon for the screen of the pane looked at again.
    pub(super) fn look_again(&self) {
        self.session.look_again();
    }

    /// Of the terminal's pixels at its last layout, those that are not
    /// cells: padding, and what is left over from a whole cell. With the
    /// size of a cell. `None` before the terminal has a grid.
    pub(super) fn pixel_metrics(&self) -> Option<([u32; 2], [u32; 2])> {
        let surface = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        let cell = [surface.cell_width_px, surface.cell_height_px];
        if surface.columns == 0 || surface.rows == 0 || cell[0] == 0 || cell[1] == 0 {
            return None;
        }
        let extra = [
            self.size[0].saturating_sub(u32::from(surface.columns) * cell[0]),
            self.size[1].saturating_sub(u32::from(surface.rows) * cell[1]),
        ];
        Some((extra, cell))
    }

    /// Where this terminal's shell runs.
    pub(super) fn place(&self) -> crate::session::Place {
        self.session.place()
    }

    /// The number its daemon knows this terminal's shell by, which is what
    /// its workspace keeps the pane by. None once the connection it was
    /// made on is lost: the number is not one the place's next connection
    /// knows this pane by. See `Workspaces::to_ask`.
    pub(super) fn session_pane(&self) -> Option<u32> {
        self.session.pane_id().filter(|_| !self.session.lost())
    }

    /// Whether the connection to the daemon this terminal's shell is in has
    /// been lost: see `Link::lost`. It has nothing more to show.
    pub(super) fn lost(&self) -> bool {
        self.session.lost()
    }

    pub(super) fn set_corner_radius(&self, radius: f32) {
        self.painter.lock().set_corner_radius(radius);
    }

    pub(super) fn title(&self) -> String {
        self.wake.title.lock().unwrap().clone()
    }

    pub(super) fn pwd(&self) -> Option<String> {
        self.wake.pwd.lock().unwrap().clone()
    }

    pub(super) fn paint_callback(&self) -> crate::painter::PaintCallback {
        self.paint_callback.clone()
    }

    /// Put what the shell wrote to the clipboard on the window's.
    pub(super) fn drain_clipboard(&self, ctx: &egui::Context) {
        if let Some(text) = self.wake.clipboard_text.lock().unwrap().take() {
            ctx.copy_text(text);
        }
    }

    /// The terminal's font, or its bold one, for text drawn to match it.
    /// None if Ghostty could not give it.
    pub(super) fn font(&self, bold: bool) -> Option<egui::FontData> {
        let mut data = ghostty_ffi::FontData::default();
        if !unsafe { ghostty_ffi::nterm_host_read_font(self.host, bold, &mut data) } {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data.data, data.len) }.to_vec();
        let mut font = egui::FontData::from_owned(bytes);
        font.index = data.face_index;
        font.tweak.coords = crate::picker::font::variation_coords(&data);
        unsafe { ghostty_ffi::ghostty_font_data_free(&mut data) };
        Some(font)
    }

    /// The size of one of the terminal's cells in pixels: across, then
    /// down. Nothing before it has a font.
    pub(super) fn cells(&self) -> (u32, u32) {
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        (size.cell_width_px, size.cell_height_px)
    }

    /// The terminal's size in cells: columns, then rows.
    pub(super) fn grid_size(&self) -> (u16, u16) {
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        (size.columns, size.rows)
    }

    /// Size the surface to `rect` at `scale`, and tell the session daemon
    /// the size it has. Whether that changed it.
    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) -> bool {
        let size = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        let changed = self.size != size || self.scale != scale;
        if changed {
            self.size = size;
            self.scale = scale;
            unsafe { ghostty_ffi::nterm_host_resize(self.host, size[0], size[1], scale as f64) };
        }
        self.layout_session();
        changed
    }

    /// The shell starts once the terminal's size has settled; see
    /// `session::Link::layout`.
    fn layout_session(&self) {
        if self.session.layout(unsafe { ghostty_ffi::nterm_host_surface_size(self.host) }) {
            // Come back even if nothing else asks for a frame.
            self.wake.context.request_repaint();
        }
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            unsafe { ghostty_ffi::nterm_host_focus(self.host, focused) };
        }
    }

    /// Give the shell the keys, clicks and turns of the wheel over `rect`;
    /// not the keys if `keyboard_blocked`. Whether the wheel scrolled.
    pub(super) fn forward(&mut self, ui: &egui::Ui, rect: egui::Rect, keyboard_blocked: bool) -> bool {
        crate::input::forward(self.host, self.size, ui, rect, self.scale, keyboard_blocked)
    }

    /// Whether a turn of the wheel up wants history the surface does not
    /// keep: a daemon pane's surface keeps only its screen.
    pub(super) fn wheel_wants_history(&self) -> bool {
        unsafe { ghostty_ffi::nterm_host_wheel_wants_history(self.host) }
    }

    /// Write `text` to the shell, as a paste.
    pub(super) fn paste(&mut self, text: &str) {
        unsafe { ghostty_ffi::nterm_host_text(self.host, text.as_ptr().cast(), text.len()) };
    }

    /// Type `text` into the shell: line breaks are Enter keys, never a
    /// bracketed paste.
    pub(super) fn type_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let enter_usb = crate::input::key_to_usb(egui::Key::Enter)
            .expect("Enter must have a USB key code")
            .0;
        for (index, chunk) in normalized.split('\n').enumerate() {
            if index > 0 {
                self.tap(enter_usb);
            }
            if !chunk.is_empty()
                && let Ok(text) = std::ffi::CString::new(chunk)
            {
                unsafe { ghostty_ffi::nterm_host_key(self.host, 1, 0, 0, 0, text.as_ptr()) };
            }
        }
    }

    /// Replace the shell prompt's text around its cursor, `before` and
    /// `after` it, with `text`.
    pub(super) fn replace_prompt(&mut self, text: &str, before: u32, after: u32) {
        for (key, count) in [(egui::Key::Delete, after), (egui::Key::Backspace, before)] {
            let usb = crate::input::key_to_usb(key)
                .expect("prompt editing key must have a USB code")
                .0;
            for _ in 0..count {
                self.tap(usb);
            }
        }
        self.paste(text);
    }

    /// Press and let go of the key `usb`.
    fn tap(&mut self, usb: u32) {
        unsafe {
            ghostty_ffi::nterm_host_key(self.host, 1, 0, usb, 0, std::ptr::null());
            ghostty_ffi::nterm_host_key(self.host, 0, 0, usb, 0, std::ptr::null());
        }
    }

    /// The live cursor's row in the view, if it is in it.
    pub(super) fn cursor_row(&self) -> Option<u32> {
        let mut cursor = ghostty_ffi::LiveCursor::default();
        unsafe { ghostty_ffi::nterm_host_live_cursor(self.host, &mut cursor) };
        cursor.in_viewport.then_some(cursor.row)
    }

    /// The text selected on the live terminal.
    pub(super) fn selected_text(&self) -> String {
        ghostty_ffi::selection_text(self.host)
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn osc7_drive_paths_drop_leading_slash_on_windows() {
        use super::shell_path;
        let expected = if cfg!(windows) {
            "C:/src/ghostty"
        } else {
            "/C:/src/ghostty"
        };
        assert_eq!(shell_path("/C:/src/ghostty"), expected);
        assert_eq!(shell_path("/home/user"), "/home/user");
        assert_eq!(shell_path(""), "");
    }
}

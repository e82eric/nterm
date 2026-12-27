//! The terminal a pane shows: its surface, the shell's link to the session
//! daemon, how it is drawn, the held copy of it, and the toasts said over
//! it. Nothing here knows what is shown over the terminal.
#[path = "held.rs"]
mod held;
pub(super) use held::WAIT_SHOWN;
use held::Holding;
pub(super) use held::Scroll;
#[path = "done.rs"]
mod done;
use done::Doing;

use crate::app::UserEvent;
use crate::ghostty_ffi::{self, GpuFrame, Host};
use nfm_egui::copy_mode::{CellPosition, TextRow};
use crate::graphics as glow;
use crate::grid::live::{Fit, Live};
use crate::grid::{Painter, PainterFactory};
use crate::input::Event;
use crate::painter::TerminalPainter;
use crate::terminal::ghostty_app::GhosttyApp;
use nterm_session::input::Input;
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

/// The pane's window, and what is told it of the pane from other threads.
pub(crate) struct Wake {
    context: egui::Context,
    /// The window the pane is in, which native threads wake.
    window_id: egui_winit::winit::window::WindowId,
    frame_ready_pending: AtomicBool,
    title: std::sync::Mutex<String>,
    /// The shell's working directory from OSC 7, if it reported one.
    pwd: std::sync::Mutex<Option<String>>,
    clipboard_text: std::sync::Mutex<Option<String>>,
    /// Whether programs may write there.
    programs_copy: AtomicBool,
    /// What the daemon said is selected, and the number it was asked with.
    selected: std::sync::Mutex<Option<(u32, String)>>,
    runtime_issues: std::sync::Mutex<Vec<(String, String)>>,
}

impl Wake {
    fn new(context: &egui::Context, window_id: egui_winit::winit::window::WindowId) -> Arc<Self> {
        Arc::new(Self {
            context: context.clone(),
            window_id,
            frame_ready_pending: AtomicBool::new(false),
            title: std::sync::Mutex::new(String::new()),
            // Not known until the shell reports it.
            pwd: std::sync::Mutex::new(None),
            runtime_issues: std::sync::Mutex::new(Vec::new()),
            clipboard_text: std::sync::Mutex::new(None),
            programs_copy: AtomicBool::new(false),
            selected: std::sync::Mutex::new(None),
        })
    }

    #[cfg(test)]
    pub(crate) fn nobody() -> Arc<Self> {
        Self::new(&Default::default(), egui_winit::winit::window::WindowId::dummy())
    }

    /// Have the pane's window draw. From the session thread, where asking the
    /// egui context would not be heard.
    pub(crate) fn draw(&self) {
        crate::app::tell(UserEvent::PickerWake { window_id: self.window_id });
    }

    /// There is a picture of the pane to take.
    fn frame_ready(&self) {
        if !self.frame_ready_pending.swap(true, Ordering::AcqRel) && !crate::app::tell(UserEvent::FrameReady(self.window_id)) {
            self.frame_ready_pending.store(false, Ordering::Release);
        }
    }

    /// The shell calls itself `title` and says that it is at the URL `pwd`, or
    /// has said neither. Without a title its folder is that. A folder on
    /// another machine than this is not one to go by.
    pub(crate) fn named(&self, title: Option<String>, pwd: Option<String>) {
        let mut folder = self.pwd.lock().unwrap();
        match pwd.as_deref().map(folder_here) {
            None => *folder = None,
            Some(Some(path)) => *folder = Some(path),
            Some(None) => {}
        }
        *self.title.lock().unwrap() = title.or_else(|| folder.clone()).unwrap_or_default();
        drop(folder);
        self.draw();
    }
}

/// The folder of this machine's in the URL a shell gives, if it is one's.
fn folder_here(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split('/').next()?;
    let ours = host == "localhost" || host == nterm_session::machine();
    (matches!(scheme, "file" | "kitty-shell-cwd") && ours).then(|| nterm_session::reported_folder(url)).filter(|path| !path.is_empty())
}

/// Whether panes are drawn from what their daemon sends of the screen, and
/// have no terminal here. For as long as there is the other way.
pub(super) fn live_panes() -> bool {
    static LIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LIVE.get_or_init(|| std::env::var_os("NTERM_LIVE").is_none_or(|value| value != "0"))
}

#[unsafe(no_mangle)]
extern "C" fn nterm_title(userdata: *mut c_void, title: *const c_char) {
    crate::native_error::ffi_boundary("handle terminal title", || {
        if userdata.is_null() || title.is_null() {
            return;
        }
        let state = unsafe { &*(userdata.cast::<Wake>()) };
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
        let state = unsafe { &*(userdata.cast::<Wake>()) };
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
        unsafe { &*(userdata.cast::<Wake>()) }.frame_ready();
    });
}

#[unsafe(no_mangle)]
extern "C" fn nterm_close(userdata: *mut c_void) {
    crate::native_error::ffi_boundary("handle native callback nterm_close", || {
        let state = unsafe { &*(userdata.cast::<Wake>()) };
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
        let state = unsafe { &*(userdata.cast::<Wake>()) };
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
        let state = unsafe { &*(userdata.cast::<Wake>()) };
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

/// The pane as its daemon sends it.
struct Watched {
    live: Live,
    /// While the pane is seen.
    watch: RefCell<Option<crate::session::Watch>>,
    /// It has been painted since the last frame began.
    seen: Cell<bool>,
    /// The settings its daemon was told.
    told: Cell<Option<u64>>,
}

/// A terminal: its surface, the shell in the session daemon it mirrors,
/// and what is drawn and said over it. A terminal is let go only by
/// `destroy`, after the frame whose paint may still draw it.
pub(super) struct Terminal {
    /// Null for one that has `watched`.
    host: *mut Host,
    watched: Option<Watched>,
    wake: Arc<Wake>,
    /// The shell in the session daemon that this surface mirrors.
    session: Arc<crate::session::Link>,
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    paint_callback: crate::painter::PaintCallback,
    size: [u32; 2],
    scale: f32,
    focused: bool,
    /// The held copy of the terminal: see `Holding`.
    holding: Holding,
    /// How many there have been.
    copies: u64,
    /// What draws it, from the first time on, and until it is gone.
    copy_painter: Option<Painter>,
    /// How far the wheel has been turned over it that is less than a row.
    unscrolled: f64,
    doing: Doing,
    /// Since when a held copy is gone whose picture stays until there is one of
    /// what the shell shows now.
    left: Option<Instant>,
    /// What that takes: let go of after it.
    app: Rc<GhosttyApp>,
    gpu: glow::Context,
    toasts: crate::toast::Toasts,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        debug_assert!(self.host.is_null() || std::thread::panicking(), "a terminal was dropped without being destroyed");
    }
}

impl Terminal {
    /// Creates a terminal of `app` in `window`, for `shell`,
    /// which the daemon of `place` runs.
    ///
    /// The link is made first, because the surface
    /// is created with its callbacks; then the surface; then the link is
    /// told the surface. A failure in between drops the link.
    pub(super) fn create(
        app: &Rc<GhosttyApp>,
        ctx: &egui::Context,
        gl: &glow::Context,
        window: crate::graphics::PaneWindow,
        shell: &crate::session::Adopt,
        place: &crate::session::Place,
    ) -> Result<Self, crate::native_error::FatalError> {
        use crate::native_error::FatalError;
        let wake = Wake::new(ctx, window.id);
        let userdata: *mut c_void = Arc::as_ptr(&wake).cast_mut().cast();
        let session = crate::session::Link::prepare(wake.clone(), shell, place)
            .map_err(|e| FatalError::new("show a running shell", e))?;
        if live_panes() {
            let ready = wake.clone();
            let live = PainterFactory::new(app.clone(), gl)
                .live(ctx, move || ready.frame_ready())
                .map_err(|e| FatalError::new("draw a pane", e))?;
            let watched = Watched { live, watch: RefCell::new(None), seen: Cell::new(false), told: Cell::new(None) };
            watched.configure(app, &session, &wake);
            session.attach(None);
            return Ok(Self::with(std::ptr::null_mut(), Some(watched), wake, session, app, gl));
        }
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
        session.attach(Some(host));
        Ok(Self::with(host, None, wake, session, app, gl))
    }

    fn with(
        host: *mut Host,
        watched: Option<Watched>,
        wake: Arc<Wake>,
        session: Arc<crate::session::Link>,
        app: &Rc<GhosttyApp>,
        gl: &glow::Context,
    ) -> Self {
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(gl)));
        let paint_callback = crate::painter::callback(Arc::clone(&painter));
        Self {
            host,
            watched,
            wake,
            session,
            painter,
            paint_callback,
            size: [0, 0],
            scale: 0.0,
            focused: false,
            holding: Holding::Live,
            copies: 0,
            copy_painter: None,
            unscrolled: 0.0,
            doing: Doing::default(),
            left: None,
            app: app.clone(),
            gpu: gl.clone(),
            toasts: crate::toast::Toasts::default(),
        }
    }

    /// Before the window draws a frame: let go of what drew a held copy that is
    /// gone, and stop watching the shell if the frame before did not show it.
    pub(super) fn before_frame(&mut self) {
        self.drop_painter();
        if let Some(watched) = &self.watched {
            if !watched.seen.take() {
                watched.watch.take();
            }
            watched.configure(&self.app, &self.session, &self.wake);
        }
    }

    /// The pane is painted, by its own picture: what its shell shows is sent
    /// from now on, if it is not.
    fn see(&self) {
        if let Some(Watched { live, watch, seen, .. }) = &self.watched {
            seen.set(true);
            watch.borrow_mut().get_or_insert_with(|| {
                // It may have been given the focus before the daemon could be
                // told.
                self.session.done(&Input::Focus(self.focused));
                self.session.watch(live.feeder())
            });
        }
    }

    /// Row `row` of the held copy `generation`.
    pub(super) fn row(&self, generation: u64, row: u64) -> Option<TextRow> {
        self.rows(generation)?.row(row)
    }

    /// `cell` of the held copy `generation`, moved off the second half of a
    /// wide character: to its first cell, or to the one after it if
    /// `snap_right`.
    pub(super) fn resolve(&self, generation: u64, cell: CellPosition, snap_right: bool) -> Option<CellPosition> {
        self.rows(generation)?.resolve(cell, snap_right)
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
        (self.copy_painter, self.watched) = (None, None);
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
    pub(super) fn runtime_issues(&mut self) {
        let issues = std::mem::take(
            &mut *self
                .wake
                .runtime_issues
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        for (operation, cause) in issues {
            self.toasts.push_error(
                "Terminal operation failed".into(),
                format!("{operation}: {cause}"),
                10000,
            );
        }
    }

    /// Show the toasts in `bounds`, clear of the cursor's row.
    pub(super) fn show_toasts(&mut self, ctx: &egui::Context, bounds: egui::Rect, cursor_row: Option<u32>) {
        if self.toasts.is_empty() {
            return;
        }
        let row_height = (self.cells().1 as f32 / ctx.pixels_per_point()).max(1.0);
        self.toasts.show(
            ctx,
            bounds,
            egui::Id::new(("terminal-toasts", Arc::as_ptr(&self.wake) as usize)),
            cursor_row,
            row_height,
        );
    }

    /// Take the terminal's newest frame. Whether there was one to show.
    pub(super) fn acquire_frame(&mut self) -> bool {
        // Nothing is seen of a terminal that its held copy covers. Its newest
        // frame waits, and says nothing of those after it: it is taken for the
        // first frame of the window without the copy.
        if self.covered() {
            return false;
        }
        // Clear before taking the mailbox so a concurrent publication cannot
        // lose its notification. The callback always draws the current frame.
        self.wake
            .frame_ready_pending
            .store(false, Ordering::Release);
        if let Some(watched) = &self.watched {
            let Some(frame) = watched.live.take() else { return false };
            self.painter.lock().show(frame);
            self.left.take_if(|_| watched.live.is_current());
            return true;
        }
        let mut frame = GpuFrame::default();
        if !unsafe { ghostty_ffi::nterm_host_take_frame(self.host, &mut frame) } {
            return false;
        }
        self.painter.lock().replace_frame(frame);
        true
    }

    /// Whether the picture of it that the window has is of before it was
    /// watched again, and another is on its way.
    pub(super) fn awaits_picture(&self) -> bool {
        self.watched.as_ref().is_some_and(|watched| watched.watch.borrow().is_some() && !watched.live.is_current())
    }

    /// A callback that draws `pane`, with what the terminal shows in it,
    /// fitted to a smaller rectangle. `laid_out` if it is on the screen too.
    pub(super) fn miniature(&self, pane: crate::painter::Shrunk, laid_out: bool) -> crate::painter::PaintCallback {
        match self.held_painter() {
            Some(painter) => painter.also_small(pane),
            None => {
                self.see();
                // One that is not on the screen is as large as its shell is.
                if let Some(watched) = self.watched.as_ref().filter(|_| !laid_out) {
                    let scale = self.context().pixels_per_point();
                    if let Some(cells) = self.app.cells(scale, 0.0) {
                        watched.live.fit(Fit::Cells(cells), scale);
                    }
                }
                crate::painter::miniature(Arc::clone(&self.painter), pane)
            }
        }
    }

    /// The rows it shows now, which its last frame may be older than.
    pub(super) fn page(&self) -> Option<crate::grid::lines::Page> {
        if self.watched.is_some() {
            return None;
        }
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

    /// Where this terminal's shell runs.
    pub(super) fn place(&self) -> crate::session::Place {
        self.session.place()
    }

    /// The number its daemon knows this terminal's shell by, which is what
    /// its workspace keeps the pane by. None once the connection it was
    /// made on is lost: the number is not one the place's next connection
    /// knows this pane by. See `Workspaces::to_ask`.
    pub(super) fn session_pane(&self) -> Option<u32> {
        (!self.session.lost()).then(|| self.session.pane_id())
    }

    /// Whether the connection to the daemon this terminal's shell is in has
    /// been lost: see `Link::lost`. It has nothing more to show.
    pub(super) fn lost(&self) -> bool {
        self.session.lost()
    }

    pub(super) fn set_corner_radius(&self, radius: f32) {
        self.painter.lock().set_corner_radius(radius);
        if let Some(painter) = &self.copy_painter {
            painter.set_corner_radius(radius);
        }
    }

    pub(super) fn title(&self) -> String {
        self.wake.title.lock().unwrap().clone()
    }

    pub(super) fn pwd(&self) -> Option<String> {
        self.wake.pwd.lock().unwrap().clone()
    }

    /// What draws the held copy, or else the terminal: it does until there is
    /// a picture of the copy, and again once that is gone. The terminal is not
    /// watched behind the copy, so the copy's picture stays then until there is
    /// one of the terminal as it is.
    pub(super) fn paint_callback(&self) -> crate::painter::PaintCallback {
        if let Some(painter) = self.held_painter() {
            return painter.callback();
        }
        self.see();
        self.left_painter().map_or_else(|| self.paint_callback.clone(), Painter::callback)
    }

    /// The terminal's font, or its bold one, for text drawn to match it.
    /// None if Ghostty could not give it.
    pub(super) fn font(&self, bold: bool) -> Option<egui::FontData> {
        if self.watched.is_some() {
            return self.app.font(self.context().pixels_per_point(), bold);
        }
        let mut data = ghostty_ffi::FontData::default();
        let read = unsafe { ghostty_ffi::nterm_host_read_font(self.host, bold, &mut data) };
        read.then(|| unsafe { font_data(data) })
    }

    /// How its cells fit into it.
    fn fit(&self) -> Option<nterm_session::arrange::Cells> {
        let scale = if self.scale > 0.0 { self.scale } else { self.context().pixels_per_point() };
        self.app.cells(scale, 0.0)
    }

    /// The size of one of the terminal's cells in pixels: across, then
    /// down. Nothing before it has a font.
    pub(super) fn cells(&self) -> (u32, u32) {
        if self.watched.is_some() {
            return self.fit().map_or((0, 0), |cells| (cells.cell_width, cells.cell_height));
        }
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        (size.cell_width_px, size.cell_height_px)
    }

    /// The terminal's size in cells: columns, then rows.
    pub(super) fn grid_size(&self) -> (u16, u16) {
        if self.watched.is_some() {
            return self.fit().map_or((1, 1), |cells| cells.grid(self.size[0], self.size[1]));
        }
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
        self.size = size;
        self.scale = scale;
        if let Some(watched) = &self.watched {
            // Also with another font, or another theme.
            watched.live.fit(Fit::Size(size), scale);
        } else if changed {
            unsafe { ghostty_ffi::nterm_host_resize(self.host, size[0], size[1], scale as f64) };
        }
        changed
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            let Some(watched) = &self.watched else {
                unsafe { ghostty_ffi::nterm_host_focus(self.host, focused) };
                return;
            };
            watched.live.focus(focused);
            if !focused {
                watched.live.point(None);
                self.end_composing();
            }
            self.done(vec![Event::Input(Input::Focus(focused))]);
        }
    }

    /// Give the shell the keys, clicks and turns of the wheel over `rect`;
    /// not the keys if `keyboard_blocked`. The wheel scrolls the held copy
    /// instead if there is one. Whether it was turned over one.
    pub(super) fn forward(&mut self, ui: &egui::Ui, rect: egui::Rect, keyboard_blocked: bool) -> bool {
        if self.watched.is_some() {
            return self.take_events(ui, rect, keyboard_blocked);
        }
        let held = self.held().is_some();
        let turns = crate::input::forward(self.host, self.size, ui, rect, self.scale, keyboard_blocked, held);
        for turn in &turns {
            self.wheel_held(turn.y, turn.pixels);
        }
        !turns.is_empty()
    }

    /// Whether a turn of the wheel up wants history the surface does not
    /// keep: a daemon pane's surface keeps only its screen.
    pub(super) fn wheel_wants_history(&self) -> bool {
        if let Some(watched) = &self.watched {
            let modes = watched.live.shows().modes;
            return !modes.alternate && !modes.mouse;
        }
        unsafe { ghostty_ffi::nterm_host_wheel_wants_history(self.host) }
    }

    /// Write `text` to the shell, as a paste.
    pub(super) fn paste(&mut self, text: &str) {
        if self.watched.is_some() {
            return self.session.done(&Input::Paste(text.to_owned()));
        }
        unsafe { ghostty_ffi::nterm_host_text(self.host, text.as_ptr().cast(), text.len()) };
    }

    /// Type `text` into the shell: line breaks are Enter keys, never a
    /// bracketed paste.
    pub(super) fn type_text(&mut self, text: &str) {
        if self.watched.is_some() {
            return self.session.done(&Input::Type(text.to_owned()));
        }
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
        if self.watched.is_some() {
            return self.session.done(&Input::Replace { text: text.to_owned(), before, after });
        }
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
        if let Some(watched) = &self.watched {
            return watched.live.shows().cursor.map(|[_, y]| y.into());
        }
        let mut cursor = ghostty_ffi::LiveCursor::default();
        unsafe { ghostty_ffi::nterm_host_live_cursor(self.host, &mut cursor) };
        cursor.in_viewport.then_some(cursor.row)
    }

    /// The text selected on its surface.
    fn surface_selected_text(&self) -> String {
        ghostty_ffi::selection_text(self.host)
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .unwrap_or_default()
    }
}

impl Watched {
    /// Tell the shell's daemon how the app's terminals are configured, if that
    /// is otherwise than when it was last told.
    fn configure(&self, app: &GhosttyApp, session: &crate::session::Link, wake: &Wake) {
        if self.told.replace(Some(app.settings())) != Some(app.settings())
            && let Some(settings) = app.terminal_settings()
        {
            wake.programs_copy.store(settings.clipboard_write, Ordering::Relaxed);
            session.configure(&settings);
        }
    }
}

/// The font that Ghostty gave.
///
/// # Safety
/// `data` must have come from Ghostty, which frees it.
pub(super) unsafe fn font_data(mut data: ghostty_ffi::FontData) -> egui::FontData {
    let bytes = unsafe { std::slice::from_raw_parts(data.data, data.len) }.to_vec();
    let mut font = egui::FontData::from_owned(bytes);
    font.index = data.face_index;
    font.tweak.coords = crate::picker::font::variation_coords(&data);
    unsafe { ghostty_ffi::ghostty_font_data_free(&mut data) };
    font
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shell_is_called_by_its_title_and_is_in_a_folder_of_this_machine() {
        use super::Wake;
        let wake = Wake::nobody();
        let name = |title: Option<&str>, pwd: Option<&str>| {
            wake.named(title.map(str::to_owned), pwd.map(str::to_owned));
            (wake.title.lock().unwrap().clone(), wake.pwd.lock().unwrap().clone())
        };
        let ours = |title: &str| (title.to_owned(), Some("/srv/a b".to_owned()));
        assert_eq!(name(None, None), (String::new(), None));
        assert_eq!(name(None, Some("file://localhost/srv/a%20b")), ours("/srv/a b"));
        assert_eq!(name(Some("vi"), Some("file://localhost/srv/a%20b")), ours("vi"));
        // One of another machine's is not taken, nor what is no URL.
        for pwd in ["file://elsewhere/home", "http://localhost/home", "/home"] {
            assert_eq!(name(Some("vi"), Some(pwd)), ours("vi"));
        }
        assert_eq!(name(None, Some(&format!("kitty-shell-cwd://{}/srv/a b", nterm_session::machine()))), ours("/srv/a b"));
        assert_eq!(name(None, None), (String::new(), None));
    }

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

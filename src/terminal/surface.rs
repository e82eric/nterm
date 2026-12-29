//! The terminal a pane shows: the shell's link to the session daemon, whose
//! terminal it is, how it is drawn, the daemon's copy of it, and the toasts said
//! over it. Nothing here knows what is shown over the terminal.
#[path = "kept.rs"]
mod kept;
use kept::Kept;
pub(crate) use kept::CopyAt;
pub(super) use kept::WAIT_SHOWN;
#[path = "done.rs"]
mod done;
use done::Doing;

use crate::app::UserEvent;
use crate::graphics as glow;
use crate::grid::live::{Fit, Live};
use crate::grid::{PainterFactory, TerminalStyle};
use crate::input::Event;
use nfm_page_renderer::{FramePainter, PaintCallback, Shrunk};
use nterm_session::input::Input;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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
    /// What the daemon said is selected, and the number it was asked with.
    selected: std::sync::Mutex<Option<(u32, String)>>,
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
            clipboard_text: std::sync::Mutex::new(None),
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

/// A terminal: the shell in the session daemon, what it shows, and what is
/// drawn and said over it. A terminal is let go only by `destroy`, after the
/// frame whose paint may still draw it.
pub(super) struct Terminal {
    watched: Watched,
    wake: Arc<Wake>,
    /// The shell in the session daemon.
    session: Arc<crate::session::Link>,
    painter: Arc<egui::mutex::Mutex<FramePainter>>,
    paint_callback: PaintCallback,
    size: [u32; 2],
    scale: f32,
    focused: bool,
    /// The copy that the daemon keeps of its rows, while something is on that.
    kept: Option<Kept>,
    /// How many there have been.
    copies: u32,
    doing: Doing,
    /// What that takes: let go of after it.
    style: Rc<TerminalStyle>,
    /// It shows a page, and no shell.
    page: bool,
    toasts: crate::toast::Toasts,
}

impl Terminal {
    /// Creates a terminal in `window`, for `shell`,
    /// which the daemon of `place` runs.
    pub(super) fn create(
        style: &Rc<TerminalStyle>,
        ctx: &egui::Context,
        gl: &glow::Context,
        window: egui_winit::winit::window::WindowId,
        shell: &crate::session::Adopt,
        place: &crate::session::Place,
    ) -> Result<Self, crate::native_error::FatalError> {
        use crate::native_error::FatalError;
        let wake = Wake::new(ctx, window);
        let session = crate::session::Link::prepare(wake.clone(), shell, place)
            .map_err(|e| FatalError::new("show a running shell", e))?;
        let ready = wake.clone();
        let live = PainterFactory::new(style.clone(), gl)
            .live(move || ready.frame_ready())
            .map_err(|e| FatalError::new("draw a pane", e))?;
        let watched = Watched { live, watch: RefCell::new(None), seen: Cell::new(false), told: Cell::new(None) };
        watched.configure(style, &session);
        session.attach();
        let painter = Arc::new(egui::mutex::Mutex::new(FramePainter::new(gl)));
        let paint_callback = nfm_page_renderer::callback(Arc::clone(&painter));
        Ok(Self {
            watched,
            wake,
            session,
            painter,
            paint_callback,
            size: [0, 0],
            scale: 0.0,
            focused: false,
            kept: None,
            copies: 0,
            doing: Doing::default(),
            style: style.clone(),
            toasts: crate::toast::Toasts::default(),
            page: shell.info.page,
        })
    }

    /// Before the window draws a frame: stop watching the shell if the frame
    /// before did not show it.
    pub(super) fn before_frame(&mut self) {
        if !self.watched.seen.take() && self.watched.watch.take().is_some() {
            self.watched.live.rest();
        }
        self.watched.configure(&self.style, &self.session);
    }

    /// The pane is painted, by its own picture: what its shell shows is sent
    /// from now on, if it is not.
    fn see(&self) {
        let Watched { live, watch, seen, .. } = &self.watched;
        seen.set(true);
        watch.borrow_mut().get_or_insert_with(|| {
            // It may have been given the focus before the daemon could be told.
            self.session.done(&Input::Focus(self.focused));
            self.session.watch(live.feeder())
        });
    }

    /// The window's context, which a frame is asked of.
    pub(super) fn context(&self) -> &egui::Context {
        &self.wake.context
    }

    /// Whether it shows a page in place of a shell, with copy mode always on.
    pub(super) fn is_page(&self) -> bool {
        self.page
    }

    /// The shell's link to its session daemon.
    pub(super) fn session(&self) -> &Arc<crate::session::Link> {
        &self.session
    }

    /// Let go of its pictures, and have what its daemon tells of it go nowhere.
    pub(super) fn destroy(&mut self) {
        self.painter.lock().destroy();
        self.watched.watch.take();
        self.session.detach();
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
        // Clear before taking the mailbox so a concurrent publication cannot
        // lose its notification. The callback always draws the current frame.
        self.wake
            .frame_ready_pending
            .store(false, Ordering::Release);
        let Some(frame) = self.watched.live.take() else { return false };
        self.painter.lock().show(frame);
        // One that was still drawn when it was no longer seen: that before it goes.
        if self.watched.watch.borrow().is_none() {
            self.watched.live.rest();
        }
        true
    }

    /// Whether the picture of it that the window has is of before it was
    /// watched again, and another is on its way.
    pub(super) fn awaits_picture(&self) -> bool {
        self.watched.watch.borrow().is_some() && !self.watched.live.is_current()
    }

    /// A callback that draws `pane`, with what the terminal shows in it,
    /// fitted to a smaller rectangle. `laid_out` if it is on the screen too.
    pub(super) fn miniature(&self, pane: Shrunk, laid_out: bool) -> PaintCallback {
        self.see();
        // One that is not on the screen is as large as its shell is.
        if !laid_out {
            let scale = self.context().pixels_per_point();
            if let Some(cells) = self.style.cells(scale, 0.0) {
                self.watched.live.fit(Fit::Cells(cells), scale);
            }
        }
        self.fill();
        nfm_page_renderer::miniature(Arc::clone(&self.painter), pane)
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
    }

    pub(super) fn title(&self) -> String {
        self.wake.title.lock().unwrap().clone()
    }

    pub(super) fn pwd(&self) -> Option<String> {
        self.wake.pwd.lock().unwrap().clone()
    }

    /// What draws what is shown of it: its shell's screen, or its copy's.
    pub(super) fn paint_callback(&self) -> PaintCallback {
        self.see();
        self.fill();
        self.paint_callback.clone()
    }

    /// Have the terminals' background where its frame is smaller than its place.
    fn fill(&self) {
        self.painter.lock().set_fill(crate::colors::palette().background);
    }

    /// The terminal's font, or its bold one, for text drawn to match it.
    /// None if it cannot be read.
    pub(super) fn font(&self, bold: bool) -> Option<egui::FontData> {
        self.style.font(self.context().pixels_per_point(), bold)
    }

    /// How its cells fit into it.
    fn fit(&self) -> Option<nterm_session::arrange::Cells> {
        let scale = if self.scale > 0.0 { self.scale } else { self.context().pixels_per_point() };
        self.style.cells(scale, 0.0)
    }

    /// The size of one of the terminal's cells in pixels: across, then
    /// down. Nothing before it has a font.
    pub(super) fn cells(&self) -> (u32, u32) {
        self.fit().map_or((0, 0), |cells| (cells.cell_width, cells.cell_height))
    }

    /// The terminal's size in cells: columns, then rows.
    pub(super) fn grid_size(&self) -> (u16, u16) {
        self.fit().map_or((1, 1), |cells| cells.grid(self.size[0], self.size[1]))
    }

    /// Draw it as large as `rect` at `scale`. Whether that is another size.
    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) -> bool {
        let size = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        let changed = self.size != size || self.scale != scale;
        self.size = size;
        self.scale = scale;
        // Also with another font, or another theme.
        self.watched.live.fit(Fit::Size(size), scale);
        changed
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            self.watched.live.focus(focused);
            if !focused {
                self.watched.live.point(None);
                self.end_composing();
            }
            self.done(vec![Event::Input(Input::Focus(focused))]);
        }
    }

    /// Whether a turn of the wheel up is for the history, and not for the
    /// program.
    pub(super) fn wheel_wants_history(&self) -> bool {
        let modes = self.watched.live.shows().modes;
        !modes.alternate && !modes.mouse
    }

    /// Write `text` to the shell, as a paste.
    pub(super) fn paste(&mut self, text: &str) {
        self.session.done(&Input::Paste(text.to_owned()));
    }

    /// Type `text` into the shell: line breaks are Enter keys, never a
    /// bracketed paste.
    pub(super) fn type_text(&mut self, text: &str) {
        self.session.done(&Input::Type(text.to_owned()));
    }

    /// Replace the shell prompt's text around its cursor, `before` and
    /// `after` it, with `text`.
    pub(super) fn replace_prompt(&mut self, text: &str, before: u32, after: u32) {
        self.session.done(&Input::Replace { text: text.to_owned(), before, after });
    }

    /// The live cursor's row in the view, if it is in it.
    pub(super) fn cursor_row(&self) -> Option<u32> {
        self.watched.live.shows().cursor.map(|[_, y]| y.into())
    }

    /// Where its lines are, if they are not all a cell high: see `Shows`.
    pub(super) fn lines(&self) -> Option<std::sync::Arc<[(i64, u16)]>> {
        self.watched.live.shows().lines
    }
}

impl Watched {
    /// Tell the shell's daemon how terminals are configured, if that
    /// is otherwise than when it was last told.
    fn configure(&self, style: &TerminalStyle, session: &crate::session::Link) {
        if self.told.replace(Some(style.settings())) != Some(style.settings()) {
            session.configure(style.terminal_settings());
        }
    }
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
}

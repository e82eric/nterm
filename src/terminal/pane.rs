use crate::app::UserEvent;
#[path = "command_blocks.rs"]
mod command_blocks;
#[path = "snapshot_resize.rs"]
mod snapshot_resize;

use crate::ghostty_ffi::{
    self, GpuFrame, Host, SnapshotCell, SnapshotCellRange, SnapshotDecorationLayer,
    SnapshotDecorationStyle, SnapshotView, SnapshotViewportOptions,
};
use crate::graphics as glow;
use crate::input;
use crate::painter::TerminalPainter;
use crate::search::{SearchUi, SnapshotSearchAdapter};
#[cfg(test)]
use nfm_egui::copy_mode::{
    CopyAction, CopyTextObject, ViewportPosition, copy_digit, copy_jump_prefix, copy_motion,
    copy_motion_with_prefix, copy_scroll_direction, copy_text_object_key,
    copy_viewport_position_key, is_copy_modifier_key,
};
use nfm_egui::copy_mode::{CopyMode, CopySelection, Motion, TextRow, VisualMode};
use nfm_egui::quick_select::{self, Purpose as QuickSelectPurpose, QuickSelect};
use nfm_egui::{Outcome, PageStack};
use std::ffi::{c_char, c_void};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

/// Synchronous copy-controller access; the pane keeps the snapshot alive for
/// this input call. Native pointers are never sent to an asynchronous worker.
struct SnapshotNavigationDocument<'a> {
    host: *mut Host,
    generation: u64,
    rows: u64,
    /// Present while handling copy input, where `ic`/`ac` select commands.
    commands: Option<command_blocks::Commands<'a>>,
}
impl nfm_egui::copy_controller::CopyNavigationDocument for SnapshotNavigationDocument<'_> {
    fn host_object(
        &self,
        key: char,
        object: nfm_egui::copy_mode::WordObject,
        count: u32,
        cursor: SnapshotCell,
    ) -> Result<Option<CopySelection>, String> {
        match (&self.commands, key) {
            (Some(commands), command_blocks::OBJECT_KEY) => commands.selection(
                self.host,
                self.generation,
                self.rows,
                object,
                count,
                cursor.y,
            ),
            _ => Ok(None),
        }
    }
    fn text_row(&self, row: u64) -> Result<Option<TextRow>, String> {
        if row >= self.rows {
            return Ok(None);
        }
        TerminalPane::read_snapshot_row_from(self.host, self.generation, row)
            .map(Some)
            .ok_or_else(|| "Unable to read copy-mode snapshot row".into())
    }
    fn resolve_cell(&self, cell: SnapshotCell, right: bool) -> Result<SnapshotCell, String> {
        ghostty_ffi::resolve_snapshot_cell(self.host, self.generation, cell, right)
            .ok_or_else(|| "Unable to resolve copy-mode snapshot cell".into())
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        let mut result = ghostty_ffi::SnapshotSelectionText::default();
        if !unsafe {
            ghostty_ffi::nterm_host_snapshot_selection_text(
                self.host,
                self.generation,
                selection.range,
                selection.trim,
                selection.rectangle,
                &mut result,
            )
        } {
            return Err("The selected text is no longer available".into());
        }
        let text = if result.len == 0 {
            Ok(String::new())
        } else if result.text.is_null() {
            Err("Unable to read selected text".into())
        } else {
            let bytes = unsafe { std::slice::from_raw_parts(result.text, result.len) };
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|error| error.to_string())
        };
        unsafe { ghostty_ffi::nterm_host_snapshot_selection_text_free(&mut result) };
        let mut text = text?;
        if selection.linewise {
            text.push('\n');
        }
        Ok(text)
    }
}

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

/// What a daemon is asked to start a shell with. Omitted fields use the
/// terminal defaults.
#[derive(Clone, Debug, Default)]
pub(crate) struct SpawnOptions {
    pub command: Option<String>,
    pub cwd: Option<String>,
    /// Where the shell runs. `None` is the current workspace's place, which
    /// the window fills in.
    pub place: Option<crate::session::Place>,
    /// On a remote, the folder there the shell starts in, as that remote's
    /// daemon listed it. Without it, the remote's `directory`.
    pub there: Option<String>,
    /// The daemon's pane, where the shell runs, whose folder the shell
    /// starts in: that daemon knows where that pane's shell is. Without
    /// it, or where that shell has reported no folder there, `cwd`.
    pub beside: Option<nterm_session::protocol::PaneId>,
}

/// `spawn` for a shell where `place` is, beside `pane`: started in the
/// folder `pane`'s shell is in, unless `spawn` names one. The shell is
/// started by its pane's number, and that daemon looks the folder up: a
/// window names no folder for a shell on another machine, and has not seen
/// one a shell it has just taken over reports until it next does. A pane
/// whose connection to its daemon is lost has no number there, and goes
/// with its workspace: nothing is named for a shell beside it.
pub(super) fn beside(
    pane: Option<&TerminalPane>,
    spawn: SpawnOptions,
    place: &crate::session::Place,
) -> SpawnOptions {
    let Some(pane) = pane else { return spawn };
    let daemon = pane.session_pane().map(|id| (id, pane.place()));
    start_beside(spawn, place, daemon)
}

/// `beside`, for a pane that is `daemon`'s pane and place, if its
/// connection is not lost.
fn start_beside(
    mut spawn: SpawnOptions,
    place: &crate::session::Place,
    daemon: Option<(nterm_session::protocol::PaneId, crate::session::Place)>,
) -> SpawnOptions {
    if spawn.cwd.is_some() || spawn.there.is_some() {
        return spawn;
    }
    // Another daemon's pane is not one of this one's.
    if let Some((id, _)) = daemon.filter(|(_, of)| of == place) {
        spawn.beside = Some(id);
    }
    spawn
}
impl SpawnOptions {
    pub fn validate(&self) -> Result<(), String> {
        for (label, value) in [("command", &self.command), ("cwd", &self.cwd)] {
            if value
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.contains('\0'))
            {
                return Err(format!("pane {label} must be nonempty and contain no NUL"));
            }
        }
        Ok(())
    }
}

/// What a pane waits on its session daemon for before a picker opens: one
/// at a time. Any picker opened after replaces it, and the answer to it is
/// then dropped; the pane going drops it too.
struct Pending {
    /// The pane's number for the ask, which the answer comes with.
    ask: u64,
    /// What was over the pane when it was asked for. The picker opens only
    /// if that is unchanged when the answer comes: see `refuses`.
    overlays: Overlays,
    waits: Waits,
}

enum Waits {
    /// The daemon runs the picker and says when it is open.
    Picker(Asked),
    /// The picker's definition is a function of what is at the cursor, which
    /// the daemon says: see `Link::ask_at_cursor`.
    AtCursor(AskedAtCursor),
}

/// Copy mode, entered, waiting for the pane's terminal, which the session
/// daemon sends: see `terminal_came`. It takes the keys, clicks and the
/// wheel meanwhile, and gives the shell none of them.
struct CopyWait {
    /// The pane's number for the ask, which the terminal comes with.
    ask: u64,
    /// When it was asked for: see `WAIT_SHOWN`.
    since: Instant,
    /// The action that entered copy mode, which moves in it once it has
    /// the terminal.
    then: Option<crate::actions::AppAction>,
}

/// Quick select, open, waiting for copy mode's copy of the pane's terminal,
/// which it is built over when that comes: see `copy_came`. Copy mode waits
/// beneath it meanwhile.
struct QuickWait {
    definition: std::rc::Rc<crate::config::quick_selects::Definition>,
    /// It was opened from copy mode: leaving it goes back there, not to the
    /// live terminal.
    from_copy: bool,
}

/// How the pane's terminal is frozen for copy mode or the search bar: see
/// `freeze_terminal`.
enum Freezing {
    /// Asked of the session daemon with this number: it comes to
    /// `terminal_came`.
    Asked(u64),
    /// Frozen at once as this generation, or not, and why.
    Done(Result<u64, String>),
}

/// How long copy mode waits for the pane's terminal before it says that it
/// does: a terminal that comes sooner shows nothing of the wait.
const WAIT_SHOWN: std::time::Duration = std::time::Duration::from_millis(200);

/// What is over a pane that a picker opens over, or in relation to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Overlays {
    /// How many pickers and pages are stacked over it.
    pages: usize,
    search: bool,
    quick_select: bool,
}

/// Why a picker may not open over a pane now: the pane is not the one in
/// use, or what is over it (`now`) is not what the picker opens with
/// (`expected`). None when it may.
fn refuses(interactive: bool, now: Overlays, expected: Overlays) -> Option<&'static str> {
    if !interactive {
        Some("the pane is not the one in use: a picker is shown over the pane that is")
    } else if now != expected {
        Some("another overlay is active")
    } else {
        None
    }
}

/// A picker the session daemon runs for the pane, and where it goes once
/// the daemon says it is open.
struct Asked {
    accept: crate::picker::Accept,
    /// Shown alone, and not on the page that asked for it.
    direct: bool,
    /// In place of the page that asked for it.
    replace: bool,
    /// Whether the directory to run it in was known.
    cwd: bool,
}

/// A picker that opens once the session daemon has said what is at the
/// cursor.
struct AskedAtCursor {
    entry: crate::picker::config::PickerEntry,
    params: Option<std::collections::BTreeMap<String, String>>,
    open: PickerOpen,
    /// What is at copy mode's cursor, the window's own, read when it was
    /// asked for: copy mode may have ended by the time the answer comes.
    copy_line: String,
    copy_line_before_cursor: String,
}

/// Who opens a picker, which decides where closing it returns to.
enum PickerOpen {
    /// The user, from the live terminal or from copy mode; closing returns
    /// there. Copy mode being active tells them apart, since nothing else can
    /// hold it open while the user opens a picker.
    Direct,
    /// A callback, in place of the picker or quick select that ran it, which
    /// it replaces. Closing returns where that one was opened. Copy mode being
    /// active says nothing here: a quick select holds its snapshot in copy mode
    /// even when opened from the live terminal.
    FromCallback { from_copy: bool },
    /// A callback, as a page on top of the picker that ran it, which stays
    /// beneath. Closing returns where that one was opened.
    Page { from_copy: bool },
}

/// A Lua action waiting for the window to run it this frame. The window
/// runs it, not the pane, since the action can ask things of the window.
pub(super) struct PendingCallback {
    pub(super) action: crate::picker::CustomAction,
    /// The terminal snapshot the page it came from read, if any.
    pub(super) generation: Option<u64>,
    /// That page was opened from copy mode.
    pub(super) from_copy: bool,
}

/// An open quick select and the definition its hints came from. Paging and
/// resizing rebuild the hints with its patterns; a label runs its action.
struct ActiveQuickSelect {
    state: QuickSelect,
    definition: std::rc::Rc<crate::config::quick_selects::Definition>,
}

pub(super) struct TerminalPane {
    pub(super) workspace_bounds: Option<egui::Rect>,
    host: *mut Host,
    wake: Box<WakeState>,
    /// The shell in the session daemon that this surface mirrors.
    session: Arc<crate::session::Link>,
    /// Copy mode was opened by the wheel, and scrolling back down to the end
    /// leaves it.
    wheel_copy: bool,

    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    paint_callback: crate::painter::PaintCallback,
    size: [u32; 2],
    /// The pixels of the frame the painter holds; zero before the first.
    frame_size: [u32; 2],
    scale: f32,
    focused: bool,
    active: bool,
    search: SearchUi,
    search_worker: SnapshotSearchAdapter,
    copy_mode: CopyMode,
    /// Copy mode entered, before it has the pane's terminal; `copy_mode`
    /// has none meanwhile.
    copy_wait: Option<CopyWait>,
    quick_select: Option<ActiveQuickSelect>,
    /// Quick select opened, before copy mode has the pane's terminal.
    quick_wait: Option<QuickWait>,

    /// The open picker and the pages beneath it: pickers whose action showed
    /// another on top with `app:push_picker`. The top one shows; Escape comes
    /// back to the one beneath, and closing any other way drops them all.
    pages: PageStack<crate::picker::Page>,
    picker_font: crate::picker::font::PickerFont,
    toasts: crate::toast::Toasts,
    copy_search_cursor: usize,
    copy_search_query: Option<(String, bool)>,
    copy_search_refresh: Option<u64>,
    /// The step of the current yank pulse; the copy mode holds its range and expiry.
    yank_pulse_step: Option<usize>,
    prompt_boundaries: command_blocks::Boundaries,
    /// Snapshot generation, viewport top and viewport rows when decorations
    /// were last applied. Decorations only cover that viewport, so they must
    /// be reapplied once it scrolls.
    decorated_viewport: std::cell::Cell<Option<(u64, u64, u32)>>,
    /// A picker or quick select action for the window to run, which the pane
    /// cannot: the action may ask for things only the window has. With it go
    /// the snapshot generation, whether it was opened from copy mode, and
    /// whether running it ends the picker: an accepted result does, unless
    /// the action shows a page or another picker, and a key's action or an
    /// argument's text does not.
    pub(super) pending_callback: Option<PendingCallback>,
    /// What its Lua functions asked for that answers later.
    later: super::later::Laters,
    /// What the pane waits on the session daemon for before a picker opens.
    pending: Option<Pending>,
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

impl TerminalPane {
    pub(super) fn show_error(&mut self, title: &str, error: String) {
        crate::error_log::error("terminal", title, &error);
        self.toasts.push_error(title.into(), error, 10000);
    }

    pub(super) fn has_toasts(&self) -> bool {
        !self.toasts.is_empty()
    }

    /// Whether Escape is free to dismiss toasts: an open picker or search
    /// closes on Escape first.
    pub(super) fn escape_dismisses_toasts(&self) -> bool {
        self.pages.is_empty() && !self.search.active
    }

    pub(super) fn dismiss_toasts(&mut self) {
        self.toasts.clear();
    }
    pub(super) fn refresh_picker_font(&mut self, ctx: &egui::Context) {
        self.picker_font = crate::picker::font::PickerFont::new(ctx, self.host);
    }
    fn new(
        host: *mut Host,
        wake: Box<WakeState>,
        session: Arc<crate::session::Link>,
        gl: &glow::Context,
    ) -> Self {
        let painter = Arc::new(egui::mutex::Mutex::new(TerminalPainter::new(gl)));
        let callback_painter = Arc::clone(&painter);

        let paint_callback = crate::painter::callback(callback_painter);
        let picker_font = crate::picker::font::PickerFont::new(&wake.context, host);
        let search_worker = SnapshotSearchAdapter::new(wake.context.clone());
        Self {
            workspace_bounds: None,
            host,
            wake,
            session,
            wheel_copy: false,

            painter,
            paint_callback,
            size: [0, 0],
            frame_size: [0, 0],
            scale: 0.0,
            focused: false,
            active: false,
            search: SearchUi::default(),
            search_worker,
            copy_mode: command_blocks::copy_mode(),
            copy_wait: None,
            quick_select: None,
            quick_wait: None,
            pages: PageStack::new(),
            picker_font,
            toasts: crate::toast::Toasts::default(),
            copy_search_cursor: 0,
            copy_search_query: None,
            copy_search_refresh: None,
            yank_pulse_step: None,
            prompt_boundaries: Default::default(),
            decorated_viewport: std::cell::Cell::new(None),
            pending_callback: None,
            later: Default::default(),
            pending: None,
        }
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

    /// A callback that draws the pane's last frame fitted to a smaller
    /// rectangle, and the frame's pixels: it is the size the pane had when
    /// it was drawn, which may not be the one it has now. `None` for a pane
    /// that has not drawn.
    pub(super) fn miniature(&self) -> Option<(crate::painter::PaintCallback, [u32; 2])> {
        let size = self.frame_size;
        (size[0] != 0 && size[1] != 0)
            .then(|| (crate::painter::miniature(Arc::clone(&self.painter), size), size))
    }

    /// Ask the daemon for the screen of the pane looked at again.
    pub(super) fn look_again(&self) {
        self.session.look_again();
    }

    /// Of the pane's pixels at its last layout, those that are not cells:
    /// padding, and what is left over from a whole cell. With the size of a
    /// cell. `None` before the terminal has a grid.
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

    /// Where this pane's shell runs.
    pub(super) fn place(&self) -> crate::session::Place {
        self.session.place()
    }

    /// The number its daemon knows this pane's shell by, which is what
    /// its workspace keeps the pane by. None once the connection it was
    /// made on is lost: the number is not one the place's next connection
    /// knows this pane by. See `TerminalView::to_ask`.
    pub(super) fn session_pane(&self) -> Option<u32> {
        self.session.pane_id().filter(|_| !self.session.lost())
    }

    pub(super) fn destroy(&mut self) {
        self.pages.apply(Outcome::Close);
        self.cancel_quick_select();
        self.close_search();
        self.close_copy_mode();
        self.painter.lock().destroy();
        // Stop the daemon feeding the surface before it goes. The surface's
        // callbacks borrow this pane's reference to the link, so that is
        // let go only once the surface can make no more of them.
        self.session.detach();
        unsafe { ghostty_ffi::nterm_host_destroy(self.host) };
        self.host = std::ptr::null_mut();
    }
}

/// A terminal is let go only by `destroy`, after the frame whose paint
/// may still draw it: one dropped without it would leave its surface, and
/// the shell it shows, with nothing to end them.
impl Drop for TerminalPane {
    fn drop(&mut self) {
        debug_assert!(self.host.is_null() || std::thread::panicking(), "a terminal was dropped without being destroyed");
    }
}

impl TerminalPane {

    pub(super) fn set_active(&mut self, ctx: &egui::Context, active: bool, window_focused: bool) {
        if self.active != active {
            if !active && (self.search.active || !self.pages.is_empty()) {
                ctx.memory_mut(|memory| {
                    if let Some(id) = memory.focused() {
                        memory.surrender_focus(id);
                    }
                });
            }
            if active && self.search.active {
                self.search.focus_requested = true;
            }
            self.active = active;
        }
        let focused = active && window_focused;
        if self.focused != focused {
            self.focused = focused;
            unsafe {
                ghostty_ffi::nterm_host_focus(self.host, focused);
            }
        }
    }

    /// The size of one of the terminal's cells in pixels: across, then
    /// down. Nothing before it has a font.
    pub(super) fn cells(&self) -> (u32, u32) {
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        (size.cell_width_px, size.cell_height_px)
    }

    /// Why a picker a program asks for is not shown over this pane now,
    /// if it is not: the pane is not the one in use (`interactive`), or
    /// something else is shown over it.
    fn refuses_picker(&self, interactive: bool) -> Option<&'static str> {
        refuses(interactive, self.overlays(), Overlays::default())
    }

    /// What is over the pane now.
    fn overlays(&self) -> Overlays {
        Overlays { pages: self.pages.len(), search: self.search.active, quick_select: self.quick_selecting() }
    }

    /// Whether quick select is open: with its hints, or waiting for the
    /// terminal to show them over.
    fn quick_selecting(&self) -> bool {
        self.quick_select.is_some() || self.quick_wait.is_some()
    }

    /// What the pane waited for with `ask`, now answered: taken, and given
    /// back if what waited may open, which it may when the pane is the one
    /// in use and what is over it is as it was when it was asked for.
    /// Anything else is dropped.
    fn take_pending(&mut self, ask: u64, interactive: bool) -> Option<Waits> {
        let pending = self.pending.take_if(|pending| pending.ask == ask)?;
        refuses(interactive, self.overlays(), pending.overlays).is_none().then_some(pending.waits)
    }

    /// Freeze the pane's terminal for copy mode or the search bar. A pane
    /// whose shell runs in the session daemon keeps only its screen, so the
    /// daemon's terminal, which holds the history, is the one frozen: it is
    /// asked for, and comes to `terminal_came`. Before the shell has started
    /// there is no history, and the surface's own terminal is frozen at
    /// once. A picker still waited for is not wanted now.
    fn freeze_terminal(&mut self) -> Freezing {
        self.pending = None;
        match self.session.ask_snapshot() {
            Some(Ok(ask)) => Freezing::Asked(ask),
            Some(Err(why)) => Freezing::Done(Err(why.to_owned())),
            None => {
                let mut generation = 0;
                let begun = unsafe { ghostty_ffi::nterm_host_snapshot_begin(self.host, &mut generation) };
                Freezing::Done(begun.then_some(generation).ok_or_else(|| "Unable to freeze the terminal".to_owned()))
            }
        }
    }

    /// Whether copy mode or the search bar waits for the pane's terminal
    /// asked for with `ask`.
    fn waits_for_terminal(&self, ask: u64) -> bool {
        self.copy_wait.as_ref().is_some_and(|wait| wait.ask == ask) || self.search.waiting_for == Some(ask)
    }

    /// The pane's terminal asked for with `ask` has come, `bytes`, or will
    /// not, and why: copy mode or the search bar, whichever waits for it,
    /// has it. Once what asked for it has closed nothing waits for it, and
    /// it is dropped unread.
    fn terminal_came(&mut self, ask: u64, bytes: Result<Vec<u8>, String>) {
        let copy = self.copy_wait.take_if(|wait| wait.ask == ask);
        let search = self.search.waiting_for.take_if(|waits| *waits == ask).is_some();
        if copy.is_none() && !search {
            return;
        }
        let generation = bytes.and_then(|bytes| {
            let mut generation = 0;
            let begun = unsafe {
                ghostty_ffi::nterm_host_snapshot_begin_from(self.host, bytes.as_ptr(), bytes.len(), &mut generation)
            };
            begun.then_some(generation).ok_or_else(|| "Unable to read the session daemon's terminal".to_owned())
        });
        match copy {
            Some(wait) => self.copy_came(wait.then, generation),
            None => self.search_at(generation),
        }
        self.wake.context.request_repaint();
    }

    /// Copy mode's copy of the pane's terminal has come, `generation`, or
    /// will not, and why. Copy mode starts over it, then does `then`, and
    /// what was opened over copy mode meanwhile opens over it: a quick
    /// select, and the pickers that wait for it. If it did not come, copy
    /// mode ends, and a picker that waited for it says why, or else a toast.
    fn copy_came(&mut self, then: Option<crate::actions::AppAction>, generation: Result<u64, String>) {
        let quick = self.quick_wait.take();
        let title = if quick.is_some() { "Quick select unavailable" } else { "Copy mode failed" };
        let started = generation.and_then(|generation| match quick {
            // Quick select opened over the live terminal starts copy mode
            // beneath it itself, and says why if it cannot.
            Some(QuickWait { definition, from_copy: false }) => {
                self.quick_select_at(definition, generation, false);
                Ok(())
            }
            quick => {
                self.start_copy_mode(generation, then)?;
                if let Some(QuickWait { definition, .. }) = quick {
                    self.quick_select_at(definition, generation, true);
                }
                Ok(())
            }
        });
        match started {
            Ok(()) => {
                let generation = self.copy_mode.generation.ok_or_else(|| "Copy mode has no terminal".to_owned());
                self.give_pickers(generation);
            }
            Err(why) => {
                self.end_copy_view();
                if !self.give_pickers(Err(why.clone())) {
                    self.show_error(title, why);
                }
            }
        }
    }

    /// Start copy mode over `generation` of the pane's terminal. Beneath a
    /// picker opened over the live terminal, which waits for it, it starts
    /// as that picker starts it: its cursor hidden by the picker. Else its
    /// cursor shows, and `then` is done in it.
    fn start_copy_mode(&mut self, generation: u64, then: Option<crate::actions::AppAction>) -> Result<(), String> {
        let beneath = self
            .pages
            .iter()
            .any(|page| !page.from_copy() && page.picker().is_some_and(crate::picker::Picker::waits));
        if beneath {
            let mut view = SnapshotView::default();
            if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) } {
                unsafe { ghostty_ffi::nterm_host_snapshot_end(self.host, generation) };
                return Err("Unable to read the scrollback snapshot".into());
            }
            self.copy_mode.start(generation, view);
            return Ok(());
        }
        self.copy_mode_at(generation)?;
        if let Some(action) = then {
            self.execute_action(&action, &self.wake.context.clone());
        }
        Ok(())
    }

    /// Give the pickers that wait for the pane's terminal copy mode's copy
    /// of it, `generation`, or why it did not come. Whether any waited.
    fn give_pickers(&mut self, generation: Result<u64, String>) -> bool {
        let copy = generation.and_then(|generation| {
            let mut view = SnapshotView::default();
            unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) }
                .then_some(crate::picker::TerminalCopy { generation, rows: view.total_rows })
                .ok_or_else(|| "Unable to read the scrollback snapshot".to_owned())
        });
        let mut given = false;
        for picker in self.pages.iter_mut().filter_map(crate::picker::Page::picker_mut) {
            given |= picker.give(copy.clone());
        }
        given
    }

    /// The terminal's size in cells: columns, then rows.
    pub(super) fn grid_size(&self) -> (u16, u16) {
        let size = unsafe { ghostty_ffi::nterm_host_surface_size(self.host) };
        (size.columns, size.rows)
    }

    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) -> bool {
        let size = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        if self.size == size && self.scale == scale {
            self.layout_session();
            return false;
        }
        // Resize the live surface, then coordinate frozen-terminal reflow.
        // Readers are stopped before any frozen pages change.
        self.size = size;
        self.scale = scale;
        unsafe { ghostty_ffi::nterm_host_resize(self.host, size[0], size[1], scale as f64) };
        if let Err(error) = self.resize_snapshot() {
            self.pages.apply(Outcome::Close);
            self.quick_select = None;
            self.close_search();
            self.close_copy_mode();
            self.show_error("Snapshot resize failed", error);
        }
        self.layout_session();
        true
    }

    /// The pane starts its shell once its size has settled; see
    /// `session::Link::layout`.
    fn layout_session(&self) {
        if self.session.layout(unsafe { ghostty_ffi::nterm_host_surface_size(self.host) }) {
            // Come back even if nothing else asks for a frame.
            self.wake.context.request_repaint();
        }
    }

    pub(super) fn update_modes(&mut self, ctx: &egui::Context) {
        // Font/scale changes can alter the native grid without changing pane pixels.
        if let Err(error) = self.resize_snapshot() {
            self.pages.apply(Outcome::Close);
            self.quick_select = None;
            self.close_search();
            self.close_copy_mode();
            self.show_error("Snapshot resize failed", error);
        }
        self.apply_search_result();
        // Native code invalidates decorations when their presentation changes,
        // including a reflow that leaves the viewport at the same row.
        self.refresh_decorations();
        if self.quick_select.is_none()
            && self.pages.is_empty()
            && let Some(generation) = self.copy_mode.generation
        {
            let now = Instant::now();
            if self.copy_mode.clear_expired_yank_highlight(now) {
                self.yank_pulse_step = None;
                self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
            } else if let Some(remaining) = self.copy_mode.yank_highlight_remaining(now) {
                let (step, next) = nfm_egui::copy_mode::yank_pulse_timing(remaining);
                if let Some(current) = &mut self.yank_pulse_step
                    && *current != step
                {
                    *current = step;
                    self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
                }
                ctx.request_repaint_after(next);
            }
        }
    }

    pub(super) fn refresh_decorations(&mut self) {
        let refresh = snapshot_decoration_refresh(
            self.quick_select
                .as_ref()
                .map(|quick| quick.state.generation),
            self.search.snapshot_generation,
            self.copy_mode.generation,
            |generation| {
                self.snapshot_viewport(generation)
                    .is_some_and(|viewport| self.decorated_viewport.get() != Some(viewport))
            },
        );
        match refresh {
            Some(SnapshotDecorationOwner::QuickSelect(_)) => {
                self.publish_quick_select();
            }
            Some(SnapshotDecorationOwner::Search(_)) => {
                self.publish_search_matches(false);
            }
            Some(SnapshotDecorationOwner::Copy(generation)) => {
                self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
            }
            None => {}
        }
    }

    fn snapshot_viewport(&self, generation: u64) -> Option<(u64, u64, u32)> {
        let mut view = SnapshotView::default();
        unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) }
            .then_some((generation, view.viewport_top, view.viewport_rows))
    }

    /// Whether the frozen view is scrolled all the way down.
    fn snapshot_at_end(&self, generation: u64) -> bool {
        let mut view = SnapshotView::default();
        let known =
            unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) };
        known && view.viewport_top + u64::from(view.viewport_rows) >= view.total_rows
    }

    /// Record the viewport that successfully applied decorations cover.
    fn decorations_applied(&self, generation: u64, applied: bool) -> bool {
        if applied {
            self.decorated_viewport
                .set(self.snapshot_viewport(generation));
        }
        applied
    }

    pub(super) fn forward_input(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        keyboard_blocked: bool,
        suppress_scroll: bool,
    ) {
        if suppress_scroll {
            return;
        }
        if !self.copying() {
            self.wheel_copy = false;
        }
        // A daemon pane's surface keeps no history, so the wheel has none to
        // scroll. Wheel-up enters copy mode on the daemon's instead, and the
        // scroll below moves that once the daemon has sent it. Turns of the
        // wheel meanwhile reach nothing, the one that entered it included:
        // see `handle_input`.
        let wheel = wheel_over(ui, rect);
        if wheel > 0.0
            && !self.copying()
            && unsafe { ghostty_ffi::nterm_host_wheel_wants_history(self.host) }
        {
            self.wheel_copy = true;
            self.enter_copy_mode(None);
            if self.copy_wait.is_some() {
                return;
            }
        }
        let scrolled = input::forward(self.host, self.size, ui, rect, self.scale, keyboard_blocked);
        if scrolled {
            self.refresh_decorations();
            // Scrolled back down to the end: leave, as the wheel alone
            // would have.
            if self.wheel_copy
                && wheel < 0.0
                && let Some(generation) = self.copy_mode.generation
                && self.snapshot_at_end(generation)
            {
                self.close_copy_mode();
            }
        }
    }

    pub(super) fn drain_clipboard(&self, ctx: &egui::Context) {
        if let Some(text) = self.wake.clipboard_text.lock().unwrap().take() {
            ctx.copy_text(text);
        }
    }
}

pub(super) struct PaneInput {
    pub(super) keyboard_blocked: bool,
    pub(super) suppress_forward: bool,
    pub(super) action: Option<crate::actions::AppAction>,
}

pub(super) struct PaneStatus<'a> {
    pub(super) label: &'a str,
    pub(super) accent: egui::Color32,
    pub(super) separator: egui::Color32,
    pub(super) detail: Option<String>,
}

/// Have a pane's window draw. `wake` is the pane's `WakeState`. From the
/// session thread, where asking the egui context would not be heard.
pub(crate) fn wake_from_session(wake: *mut c_void) {
    let state = unsafe { &*(wake.cast::<WakeState>()) };
    let _ = state.proxy.send_event(UserEvent::PickerWake { window_id: state.window_id });
}

impl TerminalPane {
    /// Creates a terminal of `app` in `window`, for the shell `start`
    /// says, which the daemon of `place` runs. The window decides whether
    /// it is tiled or floating.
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
        Ok(Self::new(host, wake, session, gl))
    }

    /// Whether the connection to the daemon this pane's shell is in has
    /// been lost: see `Link::lost`. The pane has nothing more to show.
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
}

impl TerminalPane {
    pub(super) fn status<'a>(&'a self, command_label: &'a str) -> PaneStatus<'a> {
        let copying = self.copying();
        let visual =
            copying && self.quick_select.is_none() && self.copy_mode.visual_anchor.is_some();
        let label = if let Some(picker) = self.pages.top() {
            picker.label()
        } else if let Some(quick) = &self.quick_select {
            if matches!(quick.state.purpose(), QuickSelectPurpose::YankLines { .. }) {
                "YANK LINES"
            } else {
                "QUICK SELECT"
            }
        } else if self.quick_wait.is_some() {
            "QUICK SELECT"
        } else if self.search.active {
            "SEARCH"
        } else if visual {
            match self.copy_mode.visual_mode {
                VisualMode::Characterwise => "VISUAL",
                VisualMode::Linewise => "V-LINE",
                VisualMode::Blockwise => "V-BLOCK",
            }
        } else if copying {
            "COPY"
        } else {
            command_label
        };
        let accent = if visual {
            crate::colors::palette().accent
        } else if copying || self.search.active {
            crate::colors::palette().accent
        } else {
            crate::colors::palette().muted_text
        };
        let separator = if copying || self.search.active {
            accent
        } else {
            crate::colors::palette().panel_background
        };
        let detail = self
            .quick_select
            .as_ref()
            .map(|quick| quick.state.status_text())
            .or_else(|| match &self.copy_wait {
                // Nothing at first, till it is drawn again then: a terminal
                // that comes soon shows nothing of the wait.
                Some(wait) => match WAIT_SHOWN.checked_sub(wait.since.elapsed()) {
                    Some(left) if !left.is_zero() => {
                        self.wake.context.request_repaint_after(left);
                        None
                    }
                    _ => Some("waiting for history…".to_owned()),
                },
                None => self.copy_mode.generation.map(|_| {
                    format!(
                        "{}:{}",
                        self.copy_mode.cursor.y.saturating_add(1),
                        self.copy_mode.cursor.x.saturating_add(1),
                    )
                }),
            });
        PaneStatus {
            label,
            accent,
            separator,
            detail,
        }
    }

    pub(super) fn handle_input(
        &mut self,
        ui: &egui::Ui,
        bounds: egui::Rect,
        bindings: &crate::picker::config::Bindings,
    ) -> PaneInput {
        self.copy_mode
            .set_scroll_padding(bindings.cursor_scroll_padding);
        let (picker_consumed, action) = self.handle_picker(ui, bounds, bindings);
        let quick_consumed = !picker_consumed && self.handle_quick_select_keys(ui);
        let copy_consumed =
            !picker_consumed && !quick_consumed && self.handle_copy_keys(ui, bindings);
        PaneInput {
            keyboard_blocked: picker_consumed
                || quick_consumed
                || copy_consumed
                || self.search.active,
            // Copy mode waiting for the terminal gives the shell no clicks
            // or turns of the wheel either.
            suppress_forward: picker_consumed || quick_consumed || self.copy_wait.is_some(),
            action,
        }
    }

    fn handle_quick_select_keys(&mut self, ui: &egui::Ui) -> bool {
        // Waiting for the terminal, it takes the keys, and Escape leaves it.
        if self.quick_wait.is_some() {
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.cancel_quick_select();
            }
            return true;
        }
        if self.quick_select.is_none() {
            return false;
        }
        let events = ui.input(|input| input.events.clone());
        for index in 0..events.len() {
            let action = self
                .quick_select
                .as_mut()
                .expect("quick select is active")
                .state
                .input(&events, index);
            match action {
                quick_select::InputAction::Cancel => {
                    self.cancel_quick_select();
                    break;
                }
                quick_select::InputAction::Page(down) => {
                    if !self.page_quick_select(down) {
                        self.cancel_quick_select();
                        break;
                    }
                }
                quick_select::InputAction::Changed => {
                    self.publish_quick_select();
                }
                quick_select::InputAction::Select { cell, shifted } => {
                    if matches!(
                        self.quick_select
                            .as_ref()
                            .map(|quick| quick.state.purpose()),
                        Some(QuickSelectPurpose::YankLines { .. })
                    ) {
                        self.complete_quick_select(ui.ctx(), cell);
                    } else if shifted {
                        self.paste_quick_select(cell);
                    } else {
                        use crate::config::quick_selects::Accept;
                        let action = self
                            .quick_select
                            .as_ref()
                            .expect("quick select is active")
                            .definition
                            .action
                            .clone();
                        match action {
                            Accept::Navigate => self.complete_quick_select(ui.ctx(), cell),
                            Accept::Copy => self.copy_quick_select(ui.ctx(), cell),
                            Accept::Paste => self.paste_quick_select(cell),
                            Accept::Lua(callback) => {
                                self.call_quick_select(callback, cell);
                                ui.ctx().request_repaint();
                            }
                        }
                    }
                    break;
                }
                quick_select::InputAction::None => {}
            }
        }
        true
    }
}

impl TerminalPane {
    /// Close the picker and the pages beneath it, and hand back the one that
    /// was on top, for where closing it returns to.
    fn take_pages(&mut self) -> Option<crate::picker::Page> {
        self.pages.apply(Outcome::Close).into_iter().next()
    }
    /// Show `picker`: alone when the user opened it, and otherwise on top of
    /// the pages there are.
    fn place_page(&mut self, alone: bool, page: impl Into<crate::picker::Page>) {
        // Whatever the pane still waited for is not wanted now.
        self.pending = None;
        if alone {
            self.pages.open(page.into());
        } else {
            self.pages.apply(Outcome::Push(page.into()));
        }
    }
    /// An accepted result's action showed nothing in the picker's place: the
    /// picker and the pages beneath it are done.
    fn end_pages(&mut self) {
        if let Some(picker) = self.take_pages() {
            picker.surrender_focus();
        }
    }
    /// How a picker's text is sized to match this terminal's cells.
    pub(super) fn picker_typography(&mut self, ctx: &egui::Context) -> crate::picker::font::Typography {
        self.picker_font.typography(ctx, self.host)
    }
    pub(super) fn show_background_overlays(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        if let Some(page) = self.pages.top_mut() {
            page.set_typography(self.picker_font.typography(ctx, self.host));
            page.show_scoped(ctx, bounds, self.workspace_bounds, false);
        }
    }

    // Text is typed input; line breaks are Enter keys, never bracketed paste.
    fn send_picker_text(host: *mut Host, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let enter_usb = crate::input::key_to_usb(egui::Key::Enter)
            .expect("Enter must have a USB key code")
            .0;
        for (index, chunk) in normalized.split('\n').enumerate() {
            if index > 0 {
                unsafe {
                    ghostty_ffi::nterm_host_key(host, 1, 0, enter_usb, 0, std::ptr::null());
                    ghostty_ffi::nterm_host_key(host, 0, 0, enter_usb, 0, std::ptr::null());
                }
            }
            if !chunk.is_empty() {
                if let Ok(text) = std::ffi::CString::new(chunk) {
                    unsafe {
                        ghostty_ffi::nterm_host_key(host, 1, 0, 0, 0, text.as_ptr());
                    }
                }
            }
        }
    }

    fn replace_picker_prompt(host: *mut Host, text: &str, before: u32, after: u32) {
        for (key, count) in [(egui::Key::Delete, after), (egui::Key::Backspace, before)] {
            let usb = crate::input::key_to_usb(key)
                .expect("prompt editing key must have a USB code")
                .0;
            for _ in 0..count {
                unsafe {
                    ghostty_ffi::nterm_host_key(host, 1, 0, usb, 0, std::ptr::null());
                    ghostty_ffi::nterm_host_key(host, 0, 0, usb, 0, std::ptr::null());
                }
            }
        }
        unsafe { ghostty_ffi::nterm_host_text(host, text.as_ptr().cast(), text.len()) };
    }
    /// A picker the daemon runs, which the daemon ended, goes from here:
    /// its file did what is done with a row, its program went, or the
    /// daemon did.
    fn end_closed_picker(&mut self, ctx: &egui::Context) {
        if let Some(ended) = self.pages.top().and_then(crate::picker::Page::fed).and_then(|fed| fed.closed()) {
            if let Some(page) = self.take_pages() {
                page.surrender_focus();
            }
            if let Some(message) = ended {
                self.show_error("The picker ended", message);
            }
            ctx.request_repaint();
        }
    }
    pub(super) fn open_picker(
        &mut self,
        ctx: &egui::Context,
        entry: crate::picker::config::PickerEntry,
    ) {
        self.open_picker_impl(ctx, entry, None, PickerOpen::Direct);
    }

    fn open_picker_impl(
        &mut self,
        ctx: &egui::Context,
        entry: crate::picker::config::PickerEntry,
        request_params: Option<std::collections::BTreeMap<String, String>>,
        open: PickerOpen,
    ) -> bool {
        // This picker is the one wanted now, not any still waited for.
        self.pending = None;
        if !entry.needs_context() {
            let context = crate::config::PickerContext::default();
            return self.open_with_context(ctx, entry, request_params, open, &context);
        }
        // A definition that is a function of what is at the cursor: the
        // session daemon says what is, and the picker opens when it has.
        // The window goes on meanwhile, and keys typed go to the shell.
        let (copy_line, copy_line_before_cursor) = if self.opened_from_copy(&open) {
            self.copy_cursor_line().unwrap_or_default()
        } else {
            Default::default()
        };
        match self.session.ask_at_cursor() {
            Ok(ask) => {
                let params = request_params;
                let waits = Waits::AtCursor(AskedAtCursor { entry, params, open, copy_line, copy_line_before_cursor });
                self.pending = Some(Pending { ask, overlays: self.overlays(), waits });
                true
            }
            Err(why) => {
                self.show_error("Could not open picker", why.into());
                false
            }
        }
    }

    /// Open the picker of `entry`, whose function, if it is one, is given
    /// `context`.
    fn open_with_context(
        &mut self,
        ctx: &egui::Context,
        entry: crate::picker::config::PickerEntry,
        request_params: Option<std::collections::BTreeMap<String, String>>,
        open: PickerOpen,
        context: &crate::config::PickerContext,
    ) -> bool {
        let mut options = match entry
            .open(context)
            .and_then(|options| match request_params {
                Some(params) => options.with_request(params),
                None => Ok(options),
            }) {
            Ok(crate::picker::config::PageOptions::Picker(options)) => options,
            Ok(crate::picker::config::PageOptions::Prompt(options)) => {
                self.open_prompt(ctx, options, open);
                return true;
            }
            Ok(crate::picker::config::PageOptions::Output(options)) => {
                return self.open_output(ctx, options, open);
            }
            Err(error) => {
                self.show_error("Could not open picker", error);
                return false;
            }
        };
        options.default_cwd(self.pwd());
        if let crate::picker::config::Source::Daemon(name) = &options.source {
            // The session daemon runs it, where the pane's shell is, and
            // the page is placed when the daemon says it is open: see
            // `handle_pipe_requests`.
            let name = name.clone();
            let mut params = options.params.clone();
            if options.position == crate::picker::config::Position::Cursor {
                params.entry("position".into()).or_insert_with(|| "cursor".into());
            }
            // Whether it opens with its preview showing, as `preview_visible`
            // says of any picker.
            params.entry("preview".into()).or_insert_with(|| options.preview_visible.to_string());
            // What is at this window's own cursor over what it copies from,
            // which the daemon cannot see. The shell's cursor and what it
            // printed are the daemon's to read.
            if !context.copy_line.is_empty() {
                params.entry("copy_line".into()).or_insert_with(|| context.copy_line.clone());
                params
                    .entry("copy_line_before_cursor".into())
                    .or_insert_with(|| context.copy_line_before_cursor.clone());
            }
            let cwd = params.contains_key("cwd");
            let ask = match self.session.ask_picker(name, params) {
                Ok(ask) => ask,
                Err(why) => {
                    self.show_error("Could not open picker", why.into());
                    return false;
                }
            };
            let waits = Waits::Picker(Asked {
                accept: crate::picker::Accept { callback: options.callback.clone(), params: options.params },
                direct: matches!(open, PickerOpen::Direct),
                replace: matches!(open, PickerOpen::FromCallback { .. }),
                cwd,
            });
            self.pending = Some(Pending { ask, overlays: self.overlays(), waits });
            return true;
        }
        if options.source.opens_on_window() {
            self.show_error(
                "Could not open picker",
                "The command palette, the theme picker and the messages picker open over the window, not in a pane".into(),
            );
            return false;
        }
        // A scrollback picker opened over the live terminal enters copy mode
        // beneath it, whose terminal it reads once that comes; closing it
        // leaves copy mode. It is placed first: it is opened from where it
        // was, and is there to be given a terminal frozen at once.
        let reads_terminal = options.source.reads_terminal();
        let placed = self.place_picker(ctx, options, open);
        if placed && reads_terminal && !self.copying() {
            self.enter_copy_mode(None);
        }
        placed
    }

    /// Place the picker of `options` over copy mode's copy of the pane's
    /// terminal, if it has it, which a scrollback picker reads. One placed
    /// before copy mode has it is given it when it comes: see `copy_came`.
    fn place_picker(&mut self, ctx: &egui::Context, options: crate::picker::config::Options, open: PickerOpen) -> bool {
        let host = self.host;
        let generation = self.copy_mode.generation;
        let from_copy = self.opened_from_copy(&open);
        let replace = matches!(open, PickerOpen::FromCallback { .. });
        let direct = matches!(open, PickerOpen::Direct);
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
        let mut total_rows = 0;
        if let Some(generation) = generation
            && options.source.reads_terminal()
        {
            let mut view = SnapshotView::default();
            if !unsafe { ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view) } {
                if !from_copy {
                    unsafe { ghostty_ffi::nterm_host_snapshot_end(host, generation) };
                }
                if from_copy {
                    self.close_copy_mode();
                }
                self.show_error(
                    "Picker unavailable",
                    "Unable to read the scrollback snapshot".into(),
                );
                return false;
            }
            if !from_copy {
                self.copy_mode.start(generation, view);
            }
            total_rows = view.total_rows;
        }
        let previous = if replace {
            self.pages
                .apply(Outcome::Back)
                .pop()
                .and_then(crate::picker::Page::into_picker)
        } else {
            None
        };
        self.place_page(
            direct,
            crate::picker::Picker::start_replacing(
                host,
                generation,
                from_copy,
                total_rows,
                ctx.clone(),
                options,
                &self.session.prompts(),
                previous,
            ),
        );
        if let Some(page) = self.pages.top_mut() {
            page.set_cursor_row(cursor_row);
        }
        true
    }
    /// Whether closing a page opened this way returns to copy mode.
    fn opened_from_copy(&self, open: &PickerOpen) -> bool {
        match *open {
            PickerOpen::Direct => self.copying(),
            PickerOpen::FromCallback { from_copy } | PickerOpen::Page { from_copy } => from_copy,
        }
    }
    /// Show a prompt for text, which an `Argument` definition opens.
    fn open_prompt(
        &mut self,
        ctx: &egui::Context,
        mut options: crate::picker::config::PromptOptions,
        open: PickerOpen,
    ) {
        // Its action gets the shell's directory unless the request named one.
        if let Some(pwd) = self.pwd() {
            options.params.entry("cwd".into()).or_insert(pwd);
        }
        let from_copy = self.opened_from_copy(&open);
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
        // A prompt has nothing to carry over from a page it replaces.
        if matches!(open, PickerOpen::FromCallback { .. }) {
            drop(self.pages.apply(Outcome::Back));
        }
        let mut prompt = crate::picker::Prompt::start(ctx.clone(), from_copy, options);
        prompt.cursor_row = cursor_row;
        self.place_page(matches!(open, PickerOpen::Direct), prompt);
    }
    /// Run a program and show what it prints, which an `Output` definition
    /// opens. False if the program could not be started.
    fn open_output(
        &mut self,
        ctx: &egui::Context,
        mut options: crate::picker::config::OutputOptions,
        open: PickerOpen,
    ) -> bool {
        // It runs in the shell's directory unless the request or the
        // definition named one.
        if options.cwd.is_none() {
            if let Some(pwd) = self.pwd() {
                options.params.entry("cwd".into()).or_insert(pwd);
            }
        }
        let from_copy = self.opened_from_copy(&open);
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
        let mut output = match crate::picker::Output::start(ctx.clone(), from_copy, options) {
            Ok(output) => output,
            Err(error) => {
                self.show_error("Could not show output", error);
                return false;
            }
        };
        // It has nothing to carry over from a page it replaces.
        if matches!(open, PickerOpen::FromCallback { .. }) {
            drop(self.pages.apply(Outcome::Back));
        }
        output.cursor_row = cursor_row;
        self.place_page(matches!(open, PickerOpen::Direct), output);
        true
    }
    pub(super) fn action_context(&self) -> crate::actions::ActionContext {
        crate::actions::ActionContext {
            copying: self.copying(),
            picker: !self.pages.is_empty(),
            search: self.search.active,
            quick_select: self.quick_selecting(),
            // The window's, which holds the command palette.
            palette: false,
        }
    }
    /// Whether copy mode is entered: with the terminal, or waiting for it.
    pub(super) fn copying(&self) -> bool {
        self.copy_mode.generation.is_some() || self.copy_wait.is_some()
    }

    pub(super) fn show_toasts(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        let issues = std::mem::take(
            &mut *self
                .wake
                .runtime_issues
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        for (operation, cause) in issues {
            if matches!(cause.as_str(), "SnapshotExpired" | "SnapshotUnavailable") {
                self.pages.apply(Outcome::Close);
                self.cancel_quick_select();
                self.close_search();
                self.close_copy_mode();
            }
            self.toasts.push_error(
                "Terminal operation failed".into(),
                format!("{operation}: {cause}"),
                10000,
            );
        }
        if self.toasts.is_empty() {
            return;
        }
        let cursor_row = self.picker_cursor_row();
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

    pub(super) fn picker_cursor_row(&self) -> Option<u32> {
        if let Some(generation) = self.copy_mode.generation {
            let mut view = SnapshotView::default();
            if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) } {
                return None;
            }
            self.copy_mode
                .cursor
                .y
                .checked_sub(view.viewport_top)
                .filter(|row| *row < u64::from(view.viewport_rows))
                .and_then(|row| u32::try_from(row).ok())
        } else {
            let mut cursor = ghostty_ffi::LiveCursor::default();
            unsafe { ghostty_ffi::nterm_host_live_cursor(self.host, &mut cursor) };
            cursor.in_viewport.then_some(cursor.row)
        }
    }

    pub(super) fn selected_text(&self) -> String {
        if let Some(text) = self.copy_mode.reflow_selection_text() {
            return text.to_owned();
        }
        if let Some(generation) = self.copy_mode.generation {
            let document = SnapshotNavigationDocument {
                host: self.host,
                generation,
                rows: self.copy_mode.total_rows(),
                commands: None,
            };
            let selection = self
                .copy_mode
                .visual_selection_to(self.copy_mode.cursor, |row| {
                    self.read_snapshot_row(generation, row)
                });
            use nfm_egui::copy_controller::CopyNavigationDocument;
            return selection
                .and_then(|selection| document.selection_text(&selection).ok())
                .unwrap_or_default();
        }
        let mut result = ghostty_ffi::SnapshotSelectionText::default();
        let copied = unsafe { ghostty_ffi::nterm_host_selection_text(self.host, &mut result) };
        if !copied {
            return String::new();
        }
        let text = if result.len == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(result.text, result.len) })
                .into_owned()
        };
        unsafe {
            if self.copy_mode.generation.is_some() {
                ghostty_ffi::nterm_host_snapshot_selection_text_free(&mut result);
            } else {
                ghostty_ffi::nterm_host_selection_text_free(&mut result);
            }
        }
        text
    }

    /// Call the Lua functions whose answers have come, or have waited too
    /// long. Each frame.
    pub(super) fn answer_laters(&mut self, ctx: &egui::Context) {
        for (then, answer) in self.later.answered() {
            let result = answer.call(then);
            self.finish_lua_action(result, ctx);
        }
    }

    pub(super) fn finish_lua_action(
        &mut self,
        result: Result<Vec<crate::lua_callbacks::Command>, String>,
        ctx: &egui::Context,
    ) {
        match result {
            Ok(commands) => {
                for command in commands {
                    let Some(command) = self.later.ask(command, Some(&self.session), ctx) else {
                        continue;
                    };
                    match command {
                        crate::lua_callbacks::Command::Clipboard { .. }
                        | crate::lua_callbacks::Command::SendFile { .. } => {}
                        crate::lua_callbacks::Command::ShowToast {
                            title,
                            message,
                            duration_ms,
                        } => self.toasts.push(title, message, duration_ms),
                        crate::lua_callbacks::Command::Paste(text) => {
                            self.close_copy_mode();
                            unsafe {
                                ghostty_ffi::nterm_host_text(
                                    self.host,
                                    text.as_ptr().cast(),
                                    text.len(),
                                );
                            }
                        }
                        crate::lua_callbacks::Command::SendText(text) => {
                            self.close_copy_mode();
                            Self::send_picker_text(self.host, &text);
                        }
                        crate::lua_callbacks::Command::ReplacePrompt {
                            text,
                            before,
                            after,
                        } => {
                            self.close_copy_mode();
                            Self::replace_picker_prompt(self.host, &text, before, after);
                        }
                        crate::lua_callbacks::Command::Navigate(_) => {}
                        crate::lua_callbacks::Command::ReplacePicker { .. } => {
                            self.show_error(
                                "Picker replacement failed",
                                "replace_picker requires a picker callback".into(),
                            );
                        }
                        crate::lua_callbacks::Command::PushPicker { .. } => {
                            self.show_error(
                                "Picker page failed",
                                "push_picker requires a picker callback".into(),
                            );
                        }
                        crate::lua_callbacks::Command::ClosePicker => {
                            if let Some(picker) = self.take_pages() {
                                picker.surrender_focus();
                                let (generation, from_copy) =
                                    (picker.generation(), picker.from_copy());
                                drop(picker);
                                self.handle_picker_action(
                                    crate::picker::Action::Cancel,
                                    generation,
                                    from_copy,
                                );
                            }
                        }
                    }
                }
            }
            Err(error) => self.show_error("Action failed", error),
        }
        ctx.request_repaint();
    }

    pub(super) fn execute_action(
        &mut self,
        action: &crate::actions::AppAction,
        ctx: &egui::Context,
    ) {
        use crate::actions::AppAction;
        match action {
            AppAction::OpenSearch => {
                if self.search.active {
                    self.search.focus_requested = true;
                } else {
                    self.open_search(String::new());
                }
            }
            AppAction::EnterCopyMode => {
                if !self.copying() {
                    self.enter_copy_mode(None);
                }
            }
            AppAction::ExitCopyMode => self.close_copy_mode(),
            // Outside copy mode, they enter it and are done in it once it has
            // the terminal; while it waits for that, they do nothing.
            AppAction::PreviousCommand | AppAction::NextCommand => {
                if self.copying() {
                    let count = self.copy_mode.command_navigation_count();
                    self.navigate_copy_command(matches!(action, AppAction::NextCommand), count);
                } else {
                    self.enter_copy_mode(Some(action.clone()));
                }
            }
            AppAction::ScrollLineUp | AppAction::ScrollLineDown => {
                if self.copying() {
                    let count = self.copy_mode.command_navigation_count();
                    self.scroll_copy_lines(matches!(action, AppAction::ScrollLineDown), count, ctx);
                } else {
                    self.enter_copy_mode(Some(action.clone()));
                }
            }
            _ => {}
        }
        ctx.request_repaint();
    }
    /// What the session daemon tells the pane next of its pickers.
    #[cfg(any(windows, unix))]
    fn next_request(&self) -> Option<crate::session::Event> {
        self.session.request()
    }
    /// Take what the session daemon has said to this pane: a picker to show,
    /// what is at the cursor, the pane's terminal, what it refused, or a
    /// note.
    #[cfg(any(windows, unix))]
    pub(super) fn handle_pipe_requests(
        &mut self,
        ctx: &egui::Context,
        bindings: &crate::picker::config::Bindings,
        interactive: bool,
    ) {
        use crate::session::Event;
        self.end_closed_picker(ctx);
        while let Some(event) = self.next_request() {
            match event {
                // The picker this pane asked the daemon for is open. It goes
                // where it was asked from, if that is still as it was.
                // One the daemon opened of itself, where another of its
                // pickers was. That one has ended, and has gone from here
                // by now or goes first.
                Event::Shown(shown) if shown.follows => {
                    self.end_closed_picker(ctx);
                    let refused = self.refuses_picker(interactive);
                    if refused.is_none() {
                        let at_cursor = shown.at_cursor;
                        let mut page = crate::picker::Fed::start(ctx.clone(), shown);
                        if at_cursor {
                            page.cursor_row = self.picker_cursor_row();
                        }
                        self.place_page(true, page);
                        ctx.request_repaint();
                    } else {
                        shown.close(refused.map(Into::into));
                    }
                }
                Event::Note { title, message, duration_ms, error } => {
                    if error {
                        self.show_error(title.as_deref().unwrap_or("The session daemon says"), message);
                    } else {
                        let shown = duration_ms.unwrap_or(2000).clamp(1, 60_000);
                        self.toasts.push(title.unwrap_or_default(), message, shown);
                    }
                    ctx.request_repaint();
                }
                Event::Shown(shown) if shown.asked.is_some() => {
                    let ask = shown.asked.unwrap_or_default();
                    match self.take_pending(ask, interactive) {
                        Some(Waits::Picker(asked)) => {
                            if asked.replace {
                                drop(self.pages.apply(Outcome::Back));
                            }
                            let at_cursor = shown.at_cursor;
                            let mut page = crate::picker::Fed::start_asked(ctx.clone(), shown, asked.accept);
                            if at_cursor {
                                page.cursor_row = self.picker_cursor_row();
                            }
                            self.place_page(asked.direct, page);
                            ctx.request_repaint();
                        }
                        _ => shown.close(None),
                    }
                }
                // What is at the cursor, for the picker that asked: it opens
                // if the pane is still as it was when it was asked for.
                Event::AtCursor { ask, at } => {
                    if let Some(Waits::AtCursor(asked)) = self.take_pending(ask, interactive) {
                        let context = crate::config::PickerContext {
                            line: at.line,
                            line_before_cursor: at.before,
                            cursor_column: u32::from(at.column),
                            recent_lines: at.recent,
                            cwd: self.pwd(),
                            copy_line: asked.copy_line,
                            copy_line_before_cursor: asked.copy_line_before_cursor,
                        };
                        self.open_with_context(ctx, asked.entry, asked.params, asked.open, &context);
                        ctx.request_repaint();
                    }
                }
                // The pane's whole terminal, for copy mode or the search bar
                // that waits for it, or the daemon's refusal to send it.
                Event::Snapshot { ask, bytes } => self.terminal_came(ask, Ok(bytes)),
                Event::Refused { ask, message } if self.waits_for_terminal(ask) => self.terminal_came(ask, Err(message)),
                Event::Refused { ask, message } => {
                    if let Some(pending) = self.pending.take_if(|pending| pending.ask == ask) {
                        let why = match pending.waits {
                            Waits::Picker(Asked { cwd: false, .. }) => {
                                format!("{message}\nThe shell has not said which directory it is in.")
                            }
                            _ => message,
                        };
                        self.show_error("Could not open picker", why);
                    }
                }
                Event::Shown(shown) => {
                    let refused = if !bindings.pipe_policy.enabled {
                        Some("picker pipe is disabled in Lua configuration")
                    } else {
                        self.refuses_picker(interactive)
                    };
                    match refused {
                        Some(why) => shown.close(Some(why.into())),
                        None => {
                            let at_cursor = shown.at_cursor;
                            let mut page = crate::picker::Fed::start(ctx.clone(), shown);
                            if at_cursor {
                                page.cursor_row = self.picker_cursor_row();
                            }
                            self.place_page(true, page);
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
    }

    fn handle_picker(
        &mut self,
        ui: &egui::Ui,
        bounds: egui::Rect,
        bindings: &crate::picker::config::Bindings,
    ) -> (bool, Option<crate::actions::AppAction>) {
        let was_active = !self.pages.is_empty();
        let consumed = false;
        let active = !self.pages.is_empty();
        let host = self.host;
        let typography = self.picker_font.typography(ui.ctx(), host);
        if let Some(page) = self.pages.top_mut() {
            page.set_typography(typography);
            if let Some(picker) = page.picker_mut() {
                picker.builtin_pickers = bindings.builtin_pickers;
                picker.set_cursor_scroll_padding(bindings.cursor_scroll_padding);
            }
        }
        let action = self
            .pages
            .top_mut()
            .and_then(|picker| picker.show_scoped(ui.ctx(), bounds, self.workspace_bounds, true));
        let mut application_action = None;
        if let Some(action) = action {
            let picker = self
                .pages
                .top()
                .expect("picker action requires active picker");
            let (generation, from_copy) = (picker.generation(), picker.from_copy());
            let action = match action {
                crate::picker::Action::Custom(action) => {
                    self.pending_callback = Some(PendingCallback {
                        action,
                        generation,
                        from_copy,
                    });
                    ui.ctx().request_repaint();
                    return (true, None);
                }
                other => other,
            };
            // Escape goes back a page; anything else ends them all.
            let escaped = matches!(action, crate::picker::Action::Cancel);
            drop(self.pages.apply(if escaped {
                Outcome::Back
            } else {
                Outcome::Close
            }));
            if !self.pages.is_empty() {
                // A snapshot a page still here reads stays, however far
                // beneath; one only the page that left read is let go.
                let read = self.pages.iter().map(crate::picker::Page::generation);
                if !reads_snapshot(read) {
                    self.leave_picker_view(from_copy);
                }
                ui.ctx().request_repaint();
                return (true, None);
            }
            // Surrender query focus before returning terminal/copy input.
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            application_action = self.handle_picker_action(action, generation, from_copy);
            ui.ctx().request_repaint();
        }
        (was_active || active || consumed, application_action)
    }

    fn handle_picker_action(
        &mut self,
        action: crate::picker::Action,
        generation: Option<u64>,
        from_copy: bool,
    ) -> Option<crate::actions::AppAction> {
        match action {
            crate::picker::Action::Execute(action) | crate::picker::Action::Stay { action, .. } => {
                return Some(action);
            }
            crate::picker::Action::Cancel | crate::picker::Action::Close => {
                self.restore_copy(from_copy)
            }
            crate::picker::Action::Navigate(target) => {
                if let Some(generation) = generation {
                    self.accept_picker_cell(generation, target);
                }
            }
            crate::picker::Action::SendInput(text) => {
                self.close_copy_mode();
                unsafe {
                    ghostty_ffi::nterm_host_text(self.host, text.as_ptr().cast(), text.len())
                };
            }
            // The pages are gone already, so there is nothing for it to end.
            crate::picker::Action::Custom(action) => {
                self.pending_callback = Some(PendingCallback {
                    action: crate::picker::CustomAction {
                        accepted: false,
                        ..action
                    },
                    generation,
                    from_copy,
                });
            }
        }
        None
    }

    pub(super) fn finish_picker_callback(
        &mut self,
        result: Result<Vec<crate::lua_callbacks::Command>, String>,
        generation: Option<u64>,
        from_copy: bool,
        ends_picker: bool,
        ctx: &egui::Context,
        bindings: &crate::picker::config::Bindings,
    ) {
        let mut ending = Ending::new(ends_picker);
        match result {
            Ok(commands) => {
                if ending.before(&commands) {
                    self.end_pages();
                }
                let mut navigated = false;
                let mut sent = false;
                for command in commands {
                    let Some(command) = self.later.ask(command, Some(&self.session), ctx) else {
                        continue;
                    };
                    match command {
                        crate::lua_callbacks::Command::Clipboard { .. }
                        | crate::lua_callbacks::Command::SendFile { .. } => {}
                        crate::lua_callbacks::Command::ReplacePicker { name, params } => {
                            if let Some(entry) = bindings.named(&name) {
                                let opened = self.open_picker_impl(
                                    ctx,
                                    entry,
                                    Some(params),
                                    PickerOpen::FromCallback { from_copy },
                                );
                                ending.replaced(opened);
                            } else {
                                self.show_error(
                                    "Picker replacement failed",
                                    format!("Unknown picker {name}"),
                                );
                            }
                        }
                        crate::lua_callbacks::Command::PushPicker { name, params } => {
                            let Some(entry) = bindings.named(&name) else {
                                self.show_error(
                                    "Picker page failed",
                                    format!("Unknown picker {name}"),
                                );
                                continue;
                            };
                            if self.pages.is_empty() {
                                self.show_error(
                                    "Picker page failed",
                                    "push_picker requires an open picker".into(),
                                );
                                continue;
                            }
                            ending.pushed();
                            self.open_picker_impl(
                                ctx,
                                entry,
                                Some(params),
                                PickerOpen::Page { from_copy },
                            );
                        }
                        crate::lua_callbacks::Command::ClosePicker => {
                            if let Some(picker) = self.pages.top() {
                                picker.surrender_focus();
                            }
                            self.pages.apply(Outcome::Close);
                            if sent {
                                self.close_copy_mode();
                            } else if !navigated {
                                self.restore_copy(from_copy);
                            }
                        }
                        crate::lua_callbacks::Command::ShowToast {
                            title,
                            message,
                            duration_ms,
                        } => self.toasts.push(title, message, duration_ms),
                        crate::lua_callbacks::Command::Navigate(target) => {
                            if let Some(generation) =
                                generation.filter(|g| self.copy_mode.generation == Some(*g))
                            {
                                self.accept_picker_cell(generation, target);
                                navigated = true;
                            } else {
                                self.show_error(
                                    "Picker navigation failed",
                                    "The saved terminal view has expired. Open the picker again."
                                        .into(),
                                );
                            }
                        }
                        crate::lua_callbacks::Command::Paste(text) => {
                            if self.pages.is_empty() {
                                self.close_copy_mode();
                            }
                            sent = true;
                            unsafe {
                                ghostty_ffi::nterm_host_text(
                                    self.host,
                                    text.as_ptr().cast(),
                                    text.len(),
                                );
                            }
                        }
                        crate::lua_callbacks::Command::SendText(text) => {
                            if self.pages.is_empty() {
                                self.close_copy_mode();
                            }
                            sent = true;
                            Self::send_picker_text(self.host, &text);
                        }
                        crate::lua_callbacks::Command::ReplacePrompt {
                            text,
                            before,
                            after,
                        } => {
                            if self.pages.is_empty() {
                                self.close_copy_mode();
                            }
                            sent = true;
                            Self::replace_picker_prompt(self.host, &text, before, after);
                        }
                    }
                }
                if ending.after() {
                    self.end_pages();
                }
                if !sent && !navigated && self.pages.is_empty() {
                    self.restore_copy(from_copy);
                }
            }
            Err(error) => {
                self.show_error("Picker action failed", error);
                if ending.after() {
                    self.end_pages();
                }
                if self.pages.is_empty() {
                    self.restore_copy(from_copy);
                }
            }
        }
    }

    fn accept_picker_cell(&mut self, generation: u64, target: SnapshotCell) {
        // A pending copy-mode word search must not move the cursor
        // again after accepting this picker result.
        self.search_worker.cancel();
        self.copy_mode.cancel_pending_search();
        self.copy_mode.clear_pending_for_navigation();
        self.apply_copy_target(generation, Motion::CharacterJump, target, false);
    }

    /// The same shortcut opens a quick select and closes it again. The window
    /// resolves which one from the bindings.
    pub(super) fn toggle_quick_select(
        &mut self,
        definition: Result<std::rc::Rc<crate::config::quick_selects::Definition>, String>,
    ) {
        if self.quick_selecting() {
            self.cancel_quick_select();
            return;
        }
        match definition {
            Ok(definition) => self.open_quick_select(definition),
            Err(error) => self.show_error("Quick select unavailable", error),
        }
    }

    /// Open quick select over copy mode's copy of the pane's terminal. Over
    /// copy mode that waits for it, it waits too; over the live terminal it
    /// enters copy mode beneath it, and waits for that.
    fn open_quick_select(
        &mut self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
    ) {
        if let Some(generation) = self.copy_mode.generation {
            self.quick_select_at(definition, generation, true);
            return;
        }
        let from_copy = self.copying();
        self.quick_wait = Some(QuickWait { definition, from_copy });
        if !from_copy {
            self.enter_copy_mode(None);
        }
        self.wake.context.request_repaint();
    }

    /// Open quick select over `generation` of the pane's terminal, frozen:
    /// copy mode's, or one frozen for it.
    fn quick_select_at(
        &mut self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
        generation: u64,
        from_copy: bool,
    ) {
        let host = self.host;
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view) } {
            if !from_copy {
                unsafe { ghostty_ffi::nterm_host_snapshot_end(host, generation) };
            }
            self.show_error(
                "Quick select unavailable",
                "Unable to read the terminal snapshot".into(),
            );
            return;
        }
        if !from_copy {
            self.copy_mode.start(generation, view);
        }
        self.quick_select = self.build_quick_select(definition, generation, from_copy, view, false);
        if self.quick_select.is_none() {
            if !from_copy {
                self.close_quick_copy_mode();
            }
            return;
        }
        if !self.publish_quick_select() {
            self.cancel_quick_select();
            self.show_error(
                "Quick select failed",
                "Unable to display selection labels".into(),
            );
        }
        self.wake.context.request_repaint();
    }

    fn publish_quick_select(&self) -> bool {
        self.publish_quick_select_with_viewport(std::ptr::null())
    }

    fn build_quick_select(
        &self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
        generation: u64,
        from_copy: bool,
        view: SnapshotView,
        _paged: bool,
    ) -> Option<ActiveQuickSelect> {
        let read = |row| Self::read_snapshot_row_from(self.quick_host(), generation, row);
        let state = QuickSelect::new_matching(
            generation,
            from_copy,
            view,
            &definition.patterns,
            &definition.alphabet,
            read,
            |_| true,
        )?;
        Some(ActiveQuickSelect { state, definition })
    }

    fn page_quick_select(&mut self, down: bool) -> bool {
        let Some(quick) = &self.quick_select else {
            return false;
        };
        let definition = quick.definition.clone();
        let quick = &quick.state;
        let (generation, from_copy, purpose) = (quick.generation, quick.from_copy, quick.purpose());
        let host = self.quick_host();
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view) } {
            self.cancel_quick_select();
            self.show_error(
                "Quick select failed",
                "The saved terminal view has expired. Open quick select again.".into(),
            );
            return false;
        }
        let view = QuickSelect::paged_view(view, down);
        let Some(mut quick) =
            self.build_quick_select(definition, generation, from_copy, view, true)
        else {
            return false;
        };
        quick.state.set_purpose(purpose);
        self.quick_select = Some(quick);
        // Move the viewport and replace labels in the same Ghostty operation.
        let viewport = SnapshotViewportOptions {
            top_row: &view.viewport_top,
            ..Default::default()
        };
        let published = self.publish_quick_select_with_viewport(&viewport);
        self.wake.context.request_repaint();
        published
    }

    fn publish_quick_select_with_viewport(&self, viewport: *const SnapshotViewportOptions) -> bool {
        let Some(quick) = &self.quick_select.as_ref().map(|quick| &quick.state) else {
            return false;
        };
        let palette = crate::colors::palette();
        let ranges: Vec<_> = quick.visible_hints().map(|hint| hint.range).collect();
        let text: Vec<_> = quick
            .cell_text()
            .into_iter()
            .map(|hint| ghostty_ffi::SnapshotCellText {
                cell: hint.cell,
                codepoint: hint.codepoint,
                style: SnapshotDecorationStyle {
                    foreground_rgb: crate::colors::rgb(palette.accent),
                    background_rgb: crate::colors::rgb(palette.background),
                    flags: 7,
                },
                bold: true,
            })
            .collect();
        let style = SnapshotDecorationStyle {
            foreground_rgb: crate::colors::rgb(palette.selection_text),
            background_rgb: crate::colors::rgb(palette.selection_background),
            flags: 3,
        };
        // Linewise yanks start from the origin row, so mark it with a
        // cursorline bar. It sits after the hints because earlier layers win.
        let origin_row = quick.origin_row().map(|y| SnapshotCellRange {
            start: SnapshotCell { x: 0, y },
            end: SnapshotCell {
                x: quick.view.columns.saturating_sub(1) as _,
                y,
            },
        });
        let mut layers = vec![SnapshotDecorationLayer {
            ranges: ranges.as_ptr(),
            range_count: ranges.len(),
            style,
        }];
        if let Some(range) = &origin_row {
            layers.push(SnapshotDecorationLayer {
                ranges: range,
                range_count: 1,
                style: SnapshotDecorationStyle {
                    foreground_rgb: crate::colors::rgb(palette.cursor_line_text),
                    background_rgb: crate::colors::rgb(palette.cursor_line_background),
                    flags: 3,
                },
            });
        }
        let applied = unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_cell_text(
                self.quick_host(),
                quick.generation,
                layers.as_ptr(),
                layers.len(),
                text.as_ptr(),
                text.len(),
                viewport,
            )
        };
        self.decorations_applied(quick.generation, applied)
    }

    fn cancel_quick_select(&mut self) {
        // One waiting for the terminal goes back to copy mode if it was
        // opened from there, and to the live terminal if not.
        if let Some(wait) = self.quick_wait.take() {
            if !wait.from_copy {
                self.close_quick_copy_mode();
            }
            self.wake.context.request_repaint();
            return;
        }
        let Some(quick) = self.quick_select.take().map(|quick| quick.state) else {
            return;
        };
        if quick.from_copy {
            self.publish_copy_decoration(quick.generation, self.copy_mode.cursor, false);
        } else {
            self.close_quick_copy_mode();
        }
        self.wake.context.request_repaint();
    }

    fn complete_quick_select(&mut self, ctx: &egui::Context, target: SnapshotCell) {
        let Some(quick) = self.quick_select.take().map(|quick| quick.state) else {
            return;
        };
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, quick.generation, &mut view) }
        {
            self.copy_controller_error("Quick-select snapshot expired".into());
            return;
        }
        let document = SnapshotNavigationDocument {
            host: self.host,
            generation: quick.generation,
            rows: view.total_rows,
            commands: None,
        };
        match nfm_egui::copy_controller::CopyController::new(&mut self.copy_mode, &document, view)
            .select_quick(quick.purpose(), target)
        {
            Ok(update) => {
                self.start_yank_pulse(&update);
                self.apply_copy_update(update, quick.generation, ctx, None);
            }
            Err(error) => self.copy_controller_error(error),
        }
    }

    /// The text of the hint starting at `target`. On failure the quick select
    /// is canceled and an error titled `failure` is shown.
    fn quick_select_text(&mut self, target: SnapshotCell, failure: &str) -> Option<Vec<u8>> {
        let quick = &self.quick_select.as_ref()?.state;
        let hint = quick.hints.iter().find(|hint| hint.range.start == target)?;
        let mut result = ghostty_ffi::SnapshotSelectionText::default();
        if !unsafe {
            ghostty_ffi::nterm_host_snapshot_selection_text(
                self.quick_host(),
                quick.generation,
                hint.range,
                false,
                false,
                &mut result,
            )
        } {
            self.cancel_quick_select();
            self.show_error(failure, "Unable to read the selected text".into());
            return None;
        }
        // Own the original text before releasing the snapshot. Ghostty's
        // selection formatter handles Unicode and joins soft-wrapped rows.
        let text = if result.len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.text, result.len) }.to_vec()
        };
        unsafe { ghostty_ffi::nterm_host_snapshot_selection_text_free(&mut result) };
        Some(text)
    }

    fn paste_quick_select(&mut self, target: SnapshotCell) {
        let Some(text) = self.quick_select_text(target, "Quick select paste failed") else {
            return;
        };
        self.quick_select = None;
        self.close_quick_copy_mode();
        let host = self.quick_host();
        unsafe { ghostty_ffi::nterm_host_text(host, text.as_ptr().cast(), text.len()) };
        self.wake.context.request_repaint();
    }

    /// Copy the match and leave quick select; a quick select opened from copy
    /// mode returns to it.
    fn copy_quick_select(&mut self, ctx: &egui::Context, target: SnapshotCell) {
        let Some(text) = self.quick_select_text(target, "Quick select copy failed") else {
            return;
        };
        ctx.copy_text(String::from_utf8_lossy(&text).into_owned());
        self.cancel_quick_select();
    }

    /// Hand the match to a Lua action, which runs like a picker callback:
    /// `item.text` is the match and `app:navigate(item)` enters copy mode
    /// there. The snapshot stays open until the callback finishes.
    fn call_quick_select(
        &mut self,
        callback: std::rc::Rc<crate::lua_callbacks::Callback>,
        target: SnapshotCell,
    ) {
        let Some(text) = self.quick_select_text(target, "Quick select action failed") else {
            return;
        };
        let Some(quick) = self.quick_select.take().map(|quick| quick.state) else {
            return;
        };
        let range = quick
            .hints
            .iter()
            .find(|hint| hint.range.start == target)
            .map(|hint| hint.range);
        // Remove the labels; a picker the callback opens shows the snapshot.
        if quick.from_copy {
            self.publish_copy_decoration(quick.generation, self.copy_mode.cursor, false);
        } else {
            unsafe {
                ghostty_ffi::nterm_host_snapshot_apply_decorations(
                    self.host,
                    quick.generation,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                )
            };
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        self.pending_callback = Some(PendingCallback {
            action: crate::picker::CustomAction {
                callback,
                text: text.clone(),
                filesystem: false,
                range,
                value: text,
                params: Default::default(),
                accepted: false,
            },
            generation: Some(quick.generation),
            from_copy: quick.from_copy,
        });
    }

    fn quick_host(&self) -> *mut Host {
        self.host
    }

    fn close_quick_copy_mode(&mut self) {
        self.close_copy_mode();
    }

    fn open_search(&mut self, needle: String) {
        self.copy_mode.cancel_pending_search();
        self.close_copy_mode();
        self.close_search();

        self.search = SearchUi {
            active: true,
            query: needle,
            focus_requested: true,
            ..SearchUi::default()
        };
        match self.freeze_terminal() {
            Freezing::Asked(ask) => self.search.waiting_for = Some(ask),
            Freezing::Done(generation) => self.search_at(generation),
        }
        self.wake.context.request_repaint();
    }

    fn open_copy_search(&mut self, backward: bool) {
        let Some(generation) = self.copy_mode.generation else {
            return;
        };
        self.search_worker.cancel_and_wait();
        let cursor = if self.copy_search_cursor != 0 {
            self.copy_search_cursor
        } else {
            (unsafe { ghostty_ffi::nterm_host_snapshot_cursor_new(self.host, generation) }) as usize
        };
        if cursor == 0 {
            self.show_error(
                "Search unavailable",
                "Unable to create snapshot cursor".into(),
            );
            return;
        }
        self.copy_mode.cancel_pending_search();
        let padding = self.copy_mode.scroll_padding();
        let origin = std::mem::take(&mut self.copy_mode);
        self.copy_mode.set_scroll_padding(padding);
        self.copy_search_cursor = 0;
        self.search = SearchUi {
            active: true,
            focus_requested: true,
            snapshot_generation: Some(generation),
            cursor,
            copy_origin: Some(origin),
            backward,
            ..Default::default()
        };
        self.publish_search_matches(false);
        self.queue_search();
        self.wake.context.request_repaint();
    }

    fn cancel_search(&mut self) {
        if self.search.copy_origin.is_some() {
            self.search_worker.cancel_and_wait();
            let mut search = std::mem::take(&mut self.search);
            self.copy_mode = search.copy_origin.take().unwrap();
            self.copy_search_cursor = search.cursor;
            if let Some(generation) = self.copy_mode.generation {
                self.apply_copy_target(
                    generation,
                    Motion::CharacterJump,
                    self.copy_mode.cursor,
                    false,
                );
            }
            self.wake.context.request_repaint();
        } else {
            self.close_search();
        }
    }

    /// Search `generation` of the pane's terminal, frozen for the search
    /// bar, or close the search bar and say why it could not be frozen.
    fn search_at(&mut self, generation: Result<u64, String>) {
        let host = self.search_host();
        let cursor = generation.and_then(|generation| {
            let cursor = unsafe { ghostty_ffi::nterm_host_snapshot_cursor_new(host, generation) };
            if cursor.is_null() {
                unsafe { ghostty_ffi::nterm_host_snapshot_end(host, generation) };
                return Err("Unable to create snapshot cursor".to_owned());
            }
            Ok((generation, cursor))
        });
        match cursor {
            Ok((generation, cursor)) => {
                self.search.snapshot_generation = Some(generation);
                self.search.cursor = cursor as usize;
                self.queue_search();
            }
            Err(why) => {
                self.close_search();
                self.show_error("Search unavailable", why);
            }
        }
    }

    fn close_search(&mut self) {
        let host = self.search_host();
        if self.search.cursor != 0 {
            self.search_worker.cancel_and_wait();
            unsafe { ghostty_ffi::nterm_host_snapshot_cursor_free(self.search.cursor as *mut _) };
        } else {
            self.search_worker.cancel();
        }
        if let Some(snapshot_generation) = self.search.snapshot_generation.take() {
            unsafe { ghostty_ffi::nterm_host_snapshot_end(host, snapshot_generation) };
        }
        self.search = SearchUi::default();
    }

    fn search_host(&self) -> *mut Host {
        self.host
    }

    /// Enter copy mode, and then do `then` in it. A daemon pane's terminal
    /// comes from its session daemon, so copy mode waits for it, and has it
    /// when it comes: see `copy_came`.
    fn enter_copy_mode(&mut self, then: Option<crate::actions::AppAction>) {
        self.close_search();
        match self.freeze_terminal() {
            Freezing::Asked(ask) => self.copy_wait = Some(CopyWait { ask, since: Instant::now(), then }),
            Freezing::Done(generation) => self.copy_came(then, generation),
        }
        self.wake.context.request_repaint();
    }

    /// Start copy mode over `generation` of the pane's terminal, frozen for
    /// it, its cursor showing, or say why it could not.
    fn copy_mode_at(&mut self, generation: u64) -> Result<(), String> {
        let mut state = SnapshotView::default();
        let mut actual = SnapshotCell::default();
        let ready =
            unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut state) }
                && ghostty_ffi::resolve_snapshot_cell(self.host, generation, state.cursor, false)
                    .map(|cell| actual = cell)
                    .is_some();
        if !ready || !self.publish_copy_decoration(generation, actual, true) {
            unsafe { ghostty_ffi::nterm_host_snapshot_end(self.host, generation) };
            return Err("Could not locate the cursor in the saved terminal view. Try again.".into());
        }
        state.cursor = actual;
        self.copy_mode.start(generation, state);
        self.prompt_boundaries.clear();
        self.wake.context.request_repaint();
        Ok(())
    }

    fn accept_search(&mut self) {
        // A single-line TextEdit can surrender focus on Enter. Keep search
        // usable if no match is ready yet or the query has no valid result.
        self.search.focus_requested = true;
        self.wake.context.request_repaint();
        if self.search.waiting || self.search.waiting_for.is_some() {
            self.search.accept_requested = true;
            return;
        }
        self.search.accept_requested = false;
        let Some(target) = self.search.copy_target() else {
            return;
        };
        let Some(generation) = self.search.snapshot_generation else {
            return;
        };
        let host = self.search_host();
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view) } {
            self.close_search();
            self.show_error(
                "Search navigation failed",
                "The saved search view has expired. Start a new search.".into(),
            );
            return;
        }
        let Some(actual) = ghostty_ffi::resolve_snapshot_cell(host, generation, target, false)
        else {
            self.close_search();
            self.show_error(
                "Search navigation failed",
                "Unable to resolve the selected match".into(),
            );
            return;
        };
        self.search_worker.cancel_and_wait();
        // Transfer ownership instead of closing search: ending this snapshot
        // would invalidate the match coordinates and briefly show live output.
        let search = std::mem::take(&mut self.search);
        self.copy_search_query = Some((search.query.clone(), search.regex));
        view.cursor = actual;
        self.copy_mode.start(generation, view);
        self.copy_search_cursor = search.cursor;
        if search.copy_origin.is_some() {
            self.copy_mode
                .begin_search(search.query_revision, !search.backward, 1);
            self.copy_mode
                .finish_search(search.query_revision, search.matches);
        } else {
            self.copy_mode
                .adopt_search(search.query_revision, search.matches);
        }
        self.prompt_boundaries.clear();
        self.wake.context.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        if !self.publish_copy_decoration(generation, actual, true) {
            self.close_copy_mode();
        }
        self.wake.context.request_repaint();
    }

    /// Leave copy mode, and close the pickers shown over it.
    fn close_copy_mode(&mut self) {
        self.pages.apply(Outcome::Close);
        self.end_copy_view();
    }

    /// The pages are gone: back to copy mode with its cursor showing if they
    /// were opened from it, and to live output if not. Copy mode's cursor
    /// shows once it has the terminal, which may have come since they were
    /// opened.
    fn restore_copy(&mut self, from_copy: bool) {
        if from_copy {
            if let Some(generation) = self.copy_mode.generation {
                self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
            }
        } else {
            self.close_copy_mode();
        }
    }

    /// A picker left the view it was shown over, and others stay: copy mode
    /// it was opened from shows its cursor again, and a snapshot it read
    /// alone is let go. The pickers are not touched.
    fn leave_picker_view(&mut self, from_copy: bool) {
        if !from_copy {
            self.end_copy_view();
        } else if let Some(generation) = self.copy_mode.generation {
            self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
        }
    }

    /// Let go of copy mode's snapshot and what reads it, back to live output,
    /// and of copy mode and quick select waiting for the terminal: what
    /// comes for them then is dropped. The pickers are not touched:
    /// `close_copy_mode` closes those too.
    fn end_copy_view(&mut self) {
        self.copy_wait = None;
        self.quick_wait = None;
        self.quick_select = None;
        if let Some(generation) = self.copy_mode.generation {
            if self.copy_search_cursor != 0 {
                self.search_worker.cancel_and_wait();
                unsafe {
                    ghostty_ffi::nterm_host_snapshot_cursor_free(self.copy_search_cursor as *mut _)
                };
            }
            unsafe { ghostty_ffi::nterm_host_snapshot_end(self.host, generation) };
            let padding = self.copy_mode.scroll_padding();
            self.copy_mode = command_blocks::copy_mode();
            self.copy_mode.set_scroll_padding(padding);
            self.copy_search_cursor = 0;
            self.copy_search_query = None;
            self.copy_search_refresh = None;
            self.prompt_boundaries.clear();
            self.wake.context.request_repaint();
        }
    }

    fn handle_copy_keys(
        &mut self,
        ui: &egui::Ui,
        bindings: &crate::picker::config::Bindings,
    ) -> bool {
        if self.search.active {
            return false;
        }
        // Waiting for the terminal, it takes the keys, and Escape leaves it.
        if self.copy_wait.is_some() {
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.close_copy_mode();
            }
            return true;
        }
        let was_active = self.copy_mode.generation.is_some();
        let events = ui.input(|input| input.events.clone());
        self.copy_mode.begin_input_batch();
        for (event_index, event) in events.iter().enumerate() {
            if self.copy_mode.generation.is_none() {
                break;
            }
            let action = self.copy_mode.input(event);
            let generation = self.copy_mode.generation.expect("copy mode is active");
            let mut view = SnapshotView::default();
            if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) } {
                self.copy_controller_error("The copy-mode snapshot is no longer available".into());
                break;
            }
            // The patterns of the pane's machine as they are now: see
            // `command_blocks::Boundaries`.
            let patterns = self.session.prompts();
            let document = SnapshotNavigationDocument {
                host: self.host,
                generation,
                rows: view.total_rows,
                commands: Some(command_blocks::Commands {
                    boundaries: &self.prompt_boundaries,
                    patterns: &patterns,
                    columns: view.columns,
                }),
            };
            let update = match nfm_egui::copy_controller::CopyController::new(
                &mut self.copy_mode,
                &document,
                view,
            )
            .execute(action)
            {
                Ok(update) => update,
                Err(error) => {
                    self.copy_controller_error(error);
                    break;
                }
            };
            self.start_yank_pulse(&update);
            let begins_search = update.effects.iter().any(|effect| {
                matches!(
                    effect,
                    nfm_egui::copy_controller::CopyEffect::BeginSearch { .. }
                )
            });
            let success = self.apply_copy_update(update, generation, ui.ctx(), Some(bindings));
            if begins_search {
                // Egui may emit a key and its text together. Neither trigger
                // belongs in the newly opened search prompt.
                let mut consumed = event_index + 1;
                if matches!(event, egui::Event::Key { .. })
                    && matches!(events.get(consumed), Some(egui::Event::Text(text)) if text == "/" || text == "?")
                {
                    consumed += 1;
                }
                ui.ctx().input_mut(|input| {
                    input.events.drain(..consumed);
                });
            }
            if !success {
                break;
            }
        }
        was_active || self.copy_mode.generation.is_some()
    }

    /// Start the pulse for a yank in `update`.
    fn start_yank_pulse(&mut self, update: &nfm_egui::copy_controller::CopyUpdate) {
        use nfm_egui::copy_controller::CopyEffect;
        if update
            .effects
            .iter()
            .any(|effect| matches!(effect, CopyEffect::CopyText { .. }))
        {
            self.yank_pulse_step = Some(0);
        }
    }

    fn copy_controller_error(&mut self, error: String) {
        self.close_copy_mode();
        self.show_error("Copy navigation failed", error);
    }

    fn apply_copy_update(
        &mut self,
        update: nfm_egui::copy_controller::CopyUpdate,
        generation: u64,
        ctx: &egui::Context,
        bindings: Option<&crate::picker::config::Bindings>,
    ) -> bool {
        if update.changed {
            let viewport = SnapshotViewportOptions {
                reveal: update.reveal.as_ref().map_or(std::ptr::null(), |cell| cell),
                top_row: update
                    .viewport_top
                    .as_ref()
                    .filter(|_| update.reveal.is_none())
                    .map_or(std::ptr::null(), |top| top),
                padding_rows: self.copy_mode.scroll_padding(),
                ..Default::default()
            };
            if !self.publish_copy_decoration_with_viewport(
                generation,
                self.copy_mode.cursor,
                &viewport,
            ) {
                self.copy_controller_error("Unable to publish copy-mode viewport".into());
                return false;
            }
            ctx.request_repaint();
        }
        if let Some(delay) = update.repaint_after {
            ctx.request_repaint_after(delay);
        }
        for effect in update.effects {
            use nfm_egui::copy_controller::CopyEffect;
            match effect {
                CopyEffect::BeginSearch { forward } => {
                    self.open_copy_search(!forward);
                    return false;
                }
                CopyEffect::Exit => {
                    self.close_copy_mode();
                    return false;
                }
                CopyEffect::CopyText { text, .. } => ctx.copy_text(text),
                CopyEffect::Search {
                    pattern,
                    forward,
                    count,
                    regex,
                } => {
                    self.submit_copy_search(pattern, forward, count, regex);
                }
                CopyEffect::ClearSearch { cancel_pending } => {
                    self.copy_search_query = None;
                    self.copy_search_refresh = None;
                    if cancel_pending {
                        self.search_worker.cancel();
                    }
                }
                CopyEffect::QuickSelect { origin } => {
                    let Some(bindings) = bindings else {
                        self.show_error(
                            "Quick select unavailable",
                            "Picker bindings unavailable".into(),
                        );
                        return false;
                    };
                    // Linewise yanks hint words: every row with text gets a label.
                    self.open_quick_select(bindings.quick_selects.words.clone());
                    if let Some(quick) = &mut self.quick_select {
                        quick
                            .state
                            .set_purpose(QuickSelectPurpose::YankLines { origin });
                        // open_quick_select published before the purpose was
                        // known; republish so the origin row is decorated.
                        if !self.publish_quick_select() {
                            self.cancel_quick_select();
                        }
                    }
                }
                // Enter: nothing is opened from copy mode here.
                CopyEffect::Open { .. } => {}
                CopyEffect::OpenLineSplit { cursor } => {
                    let Some(bindings) = bindings else {
                        self.show_error(
                            "Could not split this line",
                            "Picker bindings unavailable".into(),
                        );
                        return false;
                    };
                    let mut view = SnapshotView::default();
                    let picker = if unsafe {
                        ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view)
                    } {
                        crate::picker::Picker::start_line_split(
                            self.host,
                            generation,
                            view,
                            cursor.y,
                            ctx.clone(),
                            bindings.builtin_pickers,
                        )
                    } else {
                        Err("Unable to read the copy-mode snapshot".into())
                    };
                    match picker {
                        Ok(picker) => self.place_page(true, picker),
                        Err(error) => self.show_error("Could not split this line", error),
                    }
                    ctx.request_repaint();
                    return false;
                }
            }
        }
        true
    }

    fn apply_copy_target(
        &mut self,
        generation: u64,
        motion: Motion,
        requested: SnapshotCell,
        snap_right: bool,
    ) -> bool {
        if let Some(actual) = self.resolve_copy_cell(generation, requested, snap_right)
            && self.publish_copy_decoration(generation, actual, true)
        {
            let host = self.host;
            self.copy_mode.moved_with_rows(motion, actual, |row| {
                Self::read_snapshot_row_from(host, generation, row)
            });
            true
        } else {
            self.close_copy_mode();
            self.show_error(
                "Copy navigation failed",
                "This position is no longer available. Exit copy mode and try again.".into(),
            );
            false
        }
    }

    fn resolve_copy_cell(
        &self,
        generation: u64,
        requested: SnapshotCell,
        snap_right: bool,
    ) -> Option<SnapshotCell> {
        ghostty_ffi::resolve_snapshot_cell(self.host, generation, requested, snap_right)
    }

    /// The line the copy-mode cursor is on, and the part of it before the
    /// cursor. A line that wraps is given whole.
    fn copy_cursor_line(&self) -> Option<(String, String)> {
        let generation = self.copy_mode.generation?;
        let (mut line, byte) = self
            .copy_mode
            .line_under_cursor(|row| self.read_snapshot_row(generation, row))?;
        // A terminal row is blank cells out to the window's width.
        line.truncate(line.trim_end().len());
        let before = line[..byte.min(line.len())].to_owned();
        Some((line, before))
    }

    fn read_snapshot_row(&self, generation: u64, row: u64) -> Option<TextRow> {
        Self::read_snapshot_row_from(self.host, generation, row)
    }

    fn read_snapshot_row_from(host: *mut Host, generation: u64, row: u64) -> Option<TextRow> {
        let data = ghostty_ffi::read_snapshot_row(host, generation, row, false)?;
        Some(TextRow {
            text: String::from_utf8(data.text).ok()?,
            columns: data.columns,
            wraps_to_next: data.wraps_to_next,
        })
    }

    fn navigate_copy_command(&mut self, forward: bool, count: u32) -> bool {
        let Some(generation) = self.copy_mode.generation else {
            return false;
        };
        let Some(boundaries) = self.prompt_boundaries.get(
            self.host,
            generation,
            self.copy_mode.total_rows(),
            &self.session.prompts(),
        ) else {
            return false;
        };
        let target =
            command_blocks::jump_target(&boundaries, self.copy_mode.cursor.y, forward, count);
        // All configured prompt patterns are anchored at column zero. Reset
        // the preferred column just as a row-start motion does.
        target.is_none_or(|cell| self.apply_copy_target(generation, Motion::RowStart, cell, false))
    }

    /// Scroll the copy-mode viewport by rows, moving the cursor only to keep
    /// it visible, as Ctrl+Y / Ctrl+E do.
    fn scroll_copy_lines(&mut self, down: bool, count: u32, ctx: &egui::Context) {
        let Some(generation) = self.copy_mode.generation else {
            return;
        };
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) } {
            self.copy_controller_error("The copy-mode snapshot is no longer available".into());
            return;
        }
        let document = SnapshotNavigationDocument {
            host: self.host,
            generation,
            rows: view.total_rows,
            commands: None,
        };
        match nfm_egui::copy_controller::CopyController::new(&mut self.copy_mode, &document, view)
            .execute(nfm_egui::copy_mode::CopyAction::Scroll { down, count })
        {
            Ok(update) => {
                self.apply_copy_update(update, generation, ctx, None);
            }
            Err(error) => self.copy_controller_error(error),
        }
    }

    fn queue_search(&mut self) {
        let Some(snapshot_generation) = self.search.snapshot_generation else {
            return;
        };
        let (query, regex, cursor) = (
            self.search.query.clone(),
            self.search.regex,
            self.search.cursor,
        );
        self.search.query_revision =
            match self
                .search_worker
                .submit(snapshot_generation, query, regex, cursor)
            {
                Ok(revision) => revision,
                Err(error) => {
                    self.close_search();
                    self.show_error("Search unavailable", error);
                    return;
                }
            };
        self.search.waiting = true;
    }

    fn apply_search_result(&mut self) {
        if self.quick_select.is_some() || !self.pages.is_empty() {
            return;
        }
        let result = match self.search_worker.take_latest_result() {
            Ok(Some(result)) => result,
            Ok(None) => return,
            Err(error) => {
                self.copy_mode.cancel_pending_search();
                self.close_search();
                self.show_error("Search failed", error);
                return;
            }
        };
        if self.copy_mode.generation == Some(result.document_revision)
            && self.copy_search_refresh == Some(result.query_revision)
        {
            self.copy_search_refresh = None;
            if let Some(error) = result.error {
                self.show_error("Copy search failed", error);
            } else {
                self.copy_mode
                    .adopt_search(result.query_revision, result.matches);
                self.publish_copy_decoration(
                    result.document_revision,
                    self.copy_mode.cursor,
                    false,
                );
            }
            return;
        }
        if self.copy_mode.generation == Some(result.document_revision)
            && self.copy_mode.search_accepts_result(result.query_revision)
        {
            self.finish_copy_search_result(result);
            return;
        }
        if !self.search.active
            || self.search.snapshot_generation != Some(result.document_revision)
            || self.search.query_revision != result.query_revision
        {
            return;
        }
        self.search.apply_result(result.matches, result.error);
        self.publish_search_matches(true);
        if self.search.accept_requested {
            self.accept_search();
        }
    }

    fn finish_copy_search_result(&mut self, result: crate::search::SearchResult) {
        if let Some(error) = result.error {
            self.copy_mode.cancel_pending_search();
            self.show_error("Copy search failed", error);
            return;
        }
        let mut view = SnapshotView::default();
        if !unsafe {
            ghostty_ffi::nterm_host_snapshot_view(self.host, result.document_revision, &mut view)
        } {
            self.copy_controller_error("Copy-search snapshot expired".into());
            return;
        }
        let document = SnapshotNavigationDocument {
            host: self.host,
            generation: result.document_revision,
            rows: view.total_rows,
            commands: None,
        };
        let update =
            nfm_egui::copy_controller::CopyController::new(&mut self.copy_mode, &document, view)
                .finish_search(result.query_revision, result.matches, None);
        match update {
            Ok(update) => {
                let ctx = self.wake.context.clone();
                self.apply_copy_update(update, result.document_revision, &ctx, None);
            }
            Err(error) => self.copy_controller_error(error),
        }
    }

    fn navigate_search(&mut self, previous: bool) {
        self.search.navigate(previous);
        self.publish_search_matches(true);
    }

    fn submit_copy_search(&mut self, pattern: String, forward: bool, count: u32, regex: bool) {
        self.copy_search_query = Some((pattern.clone(), regex));
        self.copy_search_refresh = None;
        let Some(generation) = self.copy_mode.generation else {
            return;
        };
        if self.copy_search_cursor == 0 {
            let cursor =
                unsafe { ghostty_ffi::nterm_host_snapshot_cursor_new(self.host, generation) };
            if cursor.is_null() {
                return;
            }
            self.copy_search_cursor = cursor as usize;
        }
        let query_revision =
            match self
                .search_worker
                .submit(generation, pattern, regex, self.copy_search_cursor)
            {
                Ok(revision) => revision,
                Err(error) => {
                    self.copy_mode.cancel_pending_search();
                    self.show_error("Search unavailable", error);
                    return;
                }
            };
        self.copy_mode.begin_search(query_revision, forward, count);
        self.publish_copy_decoration(generation, self.copy_mode.cursor, false);
    }

    fn publish_copy_decoration(&self, generation: u64, cell: SnapshotCell, reveal: bool) -> bool {
        let viewport = SnapshotViewportOptions {
            reveal: if reveal { &cell } else { std::ptr::null() },
            padding_rows: self.copy_mode.scroll_padding(),
            ..Default::default()
        };
        self.publish_copy_decoration_with_viewport(generation, cell, &viewport)
    }

    fn publish_copy_decoration_with_viewport(
        &self,
        generation: u64,
        cell: SnapshotCell,
        viewport: *const SnapshotViewportOptions,
    ) -> bool {
        let range = SnapshotCellRange {
            start: cell,
            end: cell,
        };
        let caret_layer = SnapshotDecorationLayer {
            ranges: &range,
            range_count: 1,
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().background),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette()
                        .copy_cursor_background
                        .unwrap_or(crate::colors::palette().accent),
                ),
                // Bit 3 marks the caret so cursor shaders can track it.
                flags: 3 | 8,
            },
        };
        let selection = self
            .copy_mode
            .visual_selection_to(cell, |row| self.read_snapshot_row(generation, row));
        let selection_ranges = self
            .copy_mode
            .reflow_selection_ranges()
            .map(<[_]>::to_vec)
            .unwrap_or_else(|| {
                self.copy_decoration_ranges(
                    generation,
                    selection.as_ref().map(|selection| selection.range),
                    selection
                        .as_ref()
                        .is_some_and(|selection| selection.rectangle),
                    viewport,
                )
            });
        let selection_layer = selection.map(|_| SnapshotDecorationLayer {
            ranges: selection_ranges.as_ptr(),
            range_count: selection_ranges.len(),
            style: copy_selection_style(),
        });
        let matches_layer = SnapshotDecorationLayer {
            ranges: self.copy_mode.search_matches().as_ptr(),
            range_count: self.copy_mode.search_matches().len(),
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().search_match_text),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette().search_match_background,
                ),
                flags: 3,
            },
        };
        let yank = self.copy_mode.yank_highlight_range();
        let yank_ranges = self.copy_decoration_ranges(
            generation,
            yank,
            self.copy_mode.yank_highlight_is_rectangle(),
            viewport,
        );
        let yank_layer = yank.map(|_| SnapshotDecorationLayer {
            ranges: yank_ranges.as_ptr(),
            range_count: yank_ranges.len(),
            style: copy_yank_style(nfm_egui::copy_mode::yank_pulse_strength(
                self.yank_pulse_step.unwrap_or(0),
            )),
        });
        let active_match = self.copy_mode.search_matches().iter().find(|range| {
            (range.start.y, range.start.x) <= (cell.y, cell.x)
                && (cell.y, cell.x) <= (range.end.y, range.end.x)
        });
        let mut layers =
            copy_decoration_layers(caret_layer, selection_layer, yank_layer, matches_layer);
        if let Some(range) = active_match {
            // Earlier layers win. Keep cursor/yank precedence, but color the
            // whole active match before ordinary search matches.
            let index = layers.len() - 1;
            layers.insert(index, active_search_layer(range));
        }
        let applied = unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_decorations(
                self.host,
                generation,
                layers.as_ptr(),
                layers.len(),
                viewport,
            )
        };
        self.decorations_applied(generation, applied)
    }

    fn copy_decoration_ranges(
        &self,
        generation: u64,
        range: Option<SnapshotCellRange>,
        rectangle: bool,
        viewport: *const SnapshotViewportOptions,
    ) -> Vec<SnapshotCellRange> {
        let Some(range) = range else {
            return Vec::new();
        };
        if !rectangle {
            return vec![range];
        }
        let mut view = SnapshotView::default();
        if !unsafe { ghostty_ffi::nterm_host_snapshot_view(self.host, generation, &mut view) }
            || view.viewport_rows == 0
        {
            return Vec::new();
        }
        let height = u64::from(view.viewport_rows);
        let max_top = view.total_rows.saturating_sub(height);
        let mut top = view.viewport_top.min(max_top);
        // These pointers borrow local values for this decoration call only.
        if let Some(options) = unsafe { viewport.as_ref() } {
            if let Some(requested) = unsafe { options.top_row.as_ref() } {
                top = (*requested).min(max_top);
            } else if let Some(cell) = unsafe { options.reveal.as_ref() } {
                let padding = u64::from(options.padding_rows).min((height - 1) / 2);
                if cell.y < top + padding {
                    top = cell.y.saturating_sub(padding);
                } else if cell.y > top + height - 1 - padding {
                    top = cell.y.saturating_sub(height - 1 - padding);
                }
                top = top.min(max_top);
            }
        }
        nfm_egui::copy_mode::rectangle_row_ranges(range, top, height)
    }

    fn publish_search_matches(&self, reveal_selected: bool) {
        let Some(snapshot_generation) = self.search.snapshot_generation else {
            return;
        };
        let selected = self.search.selected_range();
        let viewport = SnapshotViewportOptions {
            reveal: selected
                .filter(|_| reveal_selected)
                .map_or(std::ptr::null(), |range| &range.start),
            padding_rows: self.copy_mode.scroll_padding(),
            ..Default::default()
        };
        let selected_layers = selected.map(active_search_layer);
        let matches_layer = SnapshotDecorationLayer {
            ranges: self.search.matches.as_ptr(),
            range_count: self.search.matches.len(),
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().search_match_text),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette().search_match_background,
                ),
                flags: 3,
            },
        };
        let mut layers = Vec::with_capacity(2);
        if let Some(layer) = selected_layers {
            layers.push(layer);
        }
        layers.push(matches_layer);
        let applied = unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_decorations(
                self.search_host(),
                snapshot_generation,
                layers.as_ptr(),
                layers.len(),
                &viewport,
            )
        };
        self.decorations_applied(snapshot_generation, applied);
    }

    pub(super) fn search_active(&self) -> bool {
        self.search.active
    }

    /// Shows the query field in `rect`, the status bar's free space.
    pub(super) fn show_search_bar(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        let action = self
            .search
            .show_bar(ctx, rect, self.search.waiting_for.is_some());
        if action.changed {
            self.search.accept_requested = false;
            self.queue_search();
        }
        if let Some(previous) = action.navigate {
            self.navigate_search(previous);
        }
        if action.close {
            self.cancel_search();
        } else if action.accept {
            self.accept_search();
        }
    }
}

// The renderer uses the first matching decoration. Yank feedback must cover the
// caret, even when the copied range contains only the caret's cell.
fn copy_selection_style() -> SnapshotDecorationStyle {
    SnapshotDecorationStyle {
        foreground_rgb: 0,
        background_rgb: crate::colors::rgb(crate::colors::palette().selection_background),
        // Invert original colors on non-default backgrounds.
        flags: 2 | 16,
    }
}

/// The yank pulse background at `strength`, from the terminal background up to
/// the selection color pushed toward the text color: lighter on dark themes and
/// darker on light ones, so it always stands out from the selection.
fn yank_pulse_background(palette: &crate::colors::UiPalette, strength: f32) -> egui::Color32 {
    let peak = crate::colors::blend(palette.selection_background, palette.text, 0.30);
    crate::colors::blend(palette.background, peak, strength)
}

fn copy_yank_style(strength: f32) -> SnapshotDecorationStyle {
    SnapshotDecorationStyle {
        foreground_rgb: 0,
        background_rgb: crate::colors::rgb(yank_pulse_background(
            &crate::colors::palette(),
            strength,
        )),
        // Only the background changes, so the copied text keeps its colors;
        // cells with a colored background invert, as in the selection.
        flags: 2 | 16,
    }
}

fn active_search_layer(range: &SnapshotCellRange) -> SnapshotDecorationLayer {
    let palette = crate::colors::palette();
    SnapshotDecorationLayer {
        ranges: std::ptr::from_ref(range),
        range_count: 1,
        style: SnapshotDecorationStyle {
            foreground_rgb: crate::colors::rgb(palette.background),
            background_rgb: crate::colors::rgb(palette.match_highlight),
            flags: 3,
        },
    }
}

fn copy_decoration_layers(
    caret: SnapshotDecorationLayer,
    selection: Option<SnapshotDecorationLayer>,
    yank: Option<SnapshotDecorationLayer>,
    matches: SnapshotDecorationLayer,
) -> Vec<SnapshotDecorationLayer> {
    let mut layers = Vec::with_capacity(4);
    if let Some(layer) = yank {
        layers.push(layer);
    }
    layers.push(caret);
    if let Some(layer) = selection {
        layers.push(layer);
    }
    layers.push(matches);
    layers
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapshotDecorationOwner {
    QuickSelect(u64),
    Search(u64),
    Copy(u64),
}

fn snapshot_decoration_refresh(
    quick: Option<u64>,
    search: Option<u64>,
    copy: Option<u64>,
    needs_refresh: impl FnOnce(u64) -> bool,
) -> Option<SnapshotDecorationOwner> {
    let owner = quick
        .map(SnapshotDecorationOwner::QuickSelect)
        .or_else(|| search.map(SnapshotDecorationOwner::Search))
        .or_else(|| copy.map(SnapshotDecorationOwner::Copy))?;
    let generation = match owner {
        SnapshotDecorationOwner::QuickSelect(generation)
        | SnapshotDecorationOwner::Search(generation)
        | SnapshotDecorationOwner::Copy(generation) => generation,
    };
    needs_refresh(generation).then_some(owner)
}

/// When the picker an action ran in ends. An accepted result ends it, and
/// the pages beneath it, unless the action shows something in its place; a
/// key's action or an argument's text ends nothing.
struct Ending {
    /// The picker is still to end.
    owed: bool,
}
impl Ending {
    fn new(took_result: bool) -> Self {
        Self { owed: took_result }
    }
    /// Whether the picker ends now, before the commands run. It waits when
    /// one of them needs it there: to replace, or to go on top of.
    fn before(&mut self, commands: &[crate::lua_callbacks::Command]) -> bool {
        let needed = commands.iter().any(|command| {
            matches!(
                command,
                crate::lua_callbacks::Command::ReplacePicker { .. }
                    | crate::lua_callbacks::Command::PushPicker { .. }
            )
        });
        if needed {
            return false;
        }
        std::mem::take(&mut self.owed)
    }
    /// A command replaced the picker. The one it opened is the one showing
    /// now; had none opened, the accepted one still ends.
    fn replaced(&mut self, opened: bool) {
        if opened {
            self.owed = false;
        }
    }
    /// A command went to push a page. The picker stays as it was: beneath
    /// the new page, or showing still when no page opened.
    fn pushed(&mut self) {
        self.owed = false;
    }
    /// Whether the picker ends now, after the commands or the action's error.
    fn after(&mut self) -> bool {
        std::mem::take(&mut self.owed)
    }
}

/// Whether any of the pages reads the terminal snapshot, given the snapshot
/// each reads. A pane has one snapshot, so a page that reads any reads it.
fn reads_snapshot(pages: impl IntoIterator<Item = Option<u64>>) -> bool {
    pages.into_iter().any(|generation| generation.is_some())
}

#[cfg(test)]
mod pending_tests {
    use super::*;

    /// A picker the pane waits on its daemon for opens when the answer
    /// comes if the pane is as it was when it was asked for, whatever was
    /// over it then; and not if that changed meanwhile.
    #[test]
    fn a_picker_waited_for_opens_if_the_pane_is_as_it_was_when_asked() {
        let bare = Overlays::default();
        let over_files = Overlays { pages: 1, ..bare };
        // The palette, over an open Files picker, chose a function picker
        // or a daemon picker: it opens in Files' place.
        assert_eq!(refuses(true, over_files, over_files), None);
        // A quick select's action asked for one in its place: the quick
        // select had already gone, and nothing else was over the pane.
        assert_eq!(refuses(true, bare, bare), None);
        // Asked for from the terminal, as always.
        assert_eq!(refuses(true, bare, bare), None);
        // Changed since: a picker opened or closed, a search began, a quick
        // select is showing, or another pane is the one in use.
        assert!(refuses(true, over_files, bare).is_some());
        assert!(refuses(true, bare, over_files).is_some());
        assert!(refuses(true, Overlays { search: true, ..bare }, bare).is_some());
        assert!(refuses(true, Overlays { quick_select: true, ..bare }, bare).is_some());
        assert!(refuses(false, bare, bare).is_some());
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use crate::lua_callbacks::Command;

    fn replace() -> Command {
        Command::ReplacePicker {
            name: "Files".into(),
            params: Default::default(),
        }
    }
    fn push() -> Command {
        Command::PushPicker {
            name: "Ripgrep".into(),
            params: Default::default(),
        }
    }

    #[test]
    fn a_snapshot_stays_while_any_page_left_reads_it() {
        // Lines, with a list on top, with lines on top of that: when the top
        // page leaves, the first still reads the snapshot.
        assert!(reads_snapshot([Some(7), None]));
        assert!(reads_snapshot([Some(7), Some(7)]));
        // Only the page that left read it.
        assert!(!reads_snapshot([None]));
        assert!(!reads_snapshot([None, None]));
    }

    #[test]
    fn an_accepted_result_ends_the_picker_unless_its_action_shows_another() {
        // Sending text: the picker is gone before the text is sent.
        let mut ending = Ending::new(true);
        assert!(ending.before(&[Command::SendText("nvim".into())]));
        assert!(!ending.after(), "it ends once");
        // No commands at all ends it too.
        assert!(Ending::new(true).before(&[]));

        // A page on top: the picker stays beneath it, and stays showing when
        // the page could not open.
        let mut ending = Ending::new(true);
        assert!(!ending.before(&[Command::ClosePicker, push()]));
        ending.pushed();
        assert!(!ending.after());

        // A replacement: the picker ends only when none opened.
        let mut ending = Ending::new(true);
        assert!(!ending.before(&[replace()]));
        ending.replaced(true);
        assert!(!ending.after());
        let mut ending = Ending::new(true);
        assert!(!ending.before(&[replace()]));
        ending.replaced(false);
        assert!(ending.after());

        // A picker that was never found, to replace or to push, shows nothing.
        let mut ending = Ending::new(true);
        assert!(!ending.before(&[push()]));
        assert!(ending.after());

        // The action failed.
        assert!(Ending::new(true).after());
    }

    #[test]
    fn a_keys_action_or_an_arguments_text_ends_nothing() {
        let mut ending = Ending::new(false);
        assert!(!ending.before(&[Command::SendText("ls".into())]));
        assert!(!ending.after());
        let mut ending = Ending::new(false);
        assert!(!ending.before(&[replace()]));
        ending.replaced(false);
        assert!(!ending.after());
        assert!(!Ending::new(false).after());
    }
}

#[cfg(test)]
mod copy_shortcut_tests {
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

    #[test]
    fn quick_select_labels_refresh_after_live_snapshot_handoff_without_navigation() {
        use super::*;
        // Quick select also holds copy-mode state for the same snapshot. Once
        // native code invalidates that snapshot's decorations, only hints own
        // the refresh; a copy repaint would erase them.
        assert_eq!(
            snapshot_decoration_refresh(Some(7), None, Some(7), |_| false),
            None
        );
        assert_eq!(
            snapshot_decoration_refresh(Some(7), None, Some(7), |generation| generation == 7),
            Some(SnapshotDecorationOwner::QuickSelect(7))
        );
        assert_eq!(
            snapshot_decoration_refresh(Some(7), Some(6), Some(7), |generation| generation == 7),
            Some(SnapshotDecorationOwner::QuickSelect(7))
        );
        assert_eq!(
            snapshot_decoration_refresh(None, None, Some(7), |_| true),
            Some(SnapshotDecorationOwner::Copy(7))
        );
    }

    #[test]
    fn unchanged_snapshot_does_not_republish_or_fall_through_to_other_modes() {
        use super::*;
        assert_eq!(
            snapshot_decoration_refresh(Some(7), Some(6), Some(7), |generation| {
                assert_eq!(generation, 7);
                false
            }),
            None
        );
        assert_eq!(
            snapshot_decoration_refresh(None, Some(7), Some(7), |_| true),
            Some(SnapshotDecorationOwner::Search(7))
        );
        assert_eq!(
            snapshot_decoration_refresh(None, None, None, |_| panic!("no active snapshot")),
            None
        );
    }
    #[test]
    fn active_search_layer_uses_full_match_and_distinct_configured_color() {
        use super::*;
        let range = SnapshotCellRange {
            start: SnapshotCell { x: 3, y: 2 },
            end: SnapshotCell { x: 8, y: 3 },
        };
        let layer = active_search_layer(&range);
        assert_eq!(layer.ranges, std::ptr::from_ref(&range));
        assert_eq!(layer.range_count, 1);
        assert_eq!(layer.style.flags, 3);
        assert_eq!(
            layer.style.background_rgb,
            crate::colors::rgb(crate::colors::palette().match_highlight)
        );
        assert_eq!(
            layer.style.foreground_rgb,
            crate::colors::rgb(crate::colors::palette().background)
        );
    }

    #[test]
    fn yank_pulse_stands_out_from_the_selection_and_fades() {
        use super::*;
        use crate::colors::{ThemeColors, UiPalette, contrast};
        let theme = |background, foreground, selection_background| {
            UiPalette::from_theme(&ThemeColors {
                background,
                foreground,
                selection_background,
                selection_foreground: 0,
                selection_flags: 1,
                ansi: [0; 16],
            })
        };
        // Dark, light, and light with a white selection.
        for palette in [
            theme(0x1e1e1e, 0xd4d4d4, 0x264f78),
            theme(0xffffff, 0x333333, 0xadd6ff),
            theme(0xffffff, 0x333333, 0xffffff),
        ] {
            let stand_out = |color| contrast(color, palette.background);
            let peak = yank_pulse_background(&palette, 1.0);
            assert!(stand_out(peak) > stand_out(palette.selection_background));
            let faded = yank_pulse_background(&palette, nfm_egui::copy_mode::YANK_PULSE[4]);
            assert!(stand_out(faded) < stand_out(peak));
        }
        // Only the background changes, and colored cells invert like the selection.
        assert_eq!(copy_yank_style(1.0).flags, copy_selection_style().flags);
    }

    #[test]
    fn single_cell_yank_takes_precedence_over_caret_and_restores_after_expiry() {
        use super::*;
        let range = SnapshotCellRange {
            start: SnapshotCell { x: 0, y: 0 },
            end: SnapshotCell { x: 0, y: 0 },
        };
        let layer = |color| SnapshotDecorationLayer {
            ranges: &range,
            range_count: 1,
            style: SnapshotDecorationStyle {
                foreground_rgb: 0,
                background_rgb: color,
                flags: 3,
            },
        };
        let active = copy_decoration_layers(layer(1), Some(layer(2)), Some(layer(3)), layer(4));
        assert_eq!(active[0].style.background_rgb, 3);
        assert_eq!(active[1].style.background_rgb, 1);
        assert_eq!(active[0].ranges, &range as *const _);
        assert_eq!(active[0].range_count, 1);
        let expired = copy_decoration_layers(layer(1), Some(layer(2)), None, layer(4));
        assert_eq!(expired[0].style.background_rgb, 1);
        assert_eq!(expired.len(), 3);
    }
    #[test]
    fn scroll_shortcuts_accept_platform_command_alias_for_control() {
        use super::copy_scroll_direction;
        for command in [false, true] {
            let modifiers = egui::Modifiers {
                ctrl: true,
                command,
                ..Default::default()
            };
            assert_eq!(copy_scroll_direction(egui::Key::E, modifiers), Some(true));
            assert_eq!(copy_scroll_direction(egui::Key::Y, modifiers), Some(false));
            assert_eq!(copy_scroll_direction(egui::Key::U, modifiers), None);
            for invalid in [
                egui::Modifiers {
                    shift: true,
                    ..modifiers
                },
                egui::Modifiers {
                    alt: true,
                    ..modifiers
                },
                egui::Modifiers {
                    ctrl: false,
                    ..modifiers
                },
            ] {
                assert_eq!(copy_scroll_direction(egui::Key::E, invalid), None);
                assert_eq!(copy_scroll_direction(egui::Key::Y, invalid), None);
            }
        }
    }

    #[test]
    fn viewport_position_keys_require_unmodified_z_suffixes() {
        use super::{ViewportPosition, copy_viewport_position_key};
        for (key, position) in [
            (egui::Key::T, ViewportPosition::Top),
            (egui::Key::Z, ViewportPosition::Center),
            (egui::Key::B, ViewportPosition::Bottom),
        ] {
            assert_eq!(
                copy_viewport_position_key(key, egui::Modifiers::NONE),
                Some(position)
            );
            assert_eq!(copy_viewport_position_key(key, egui::Modifiers::CTRL), None);
            assert_eq!(
                copy_viewport_position_key(key, egui::Modifiers::SHIFT),
                None
            );
        }
        assert_eq!(
            copy_viewport_position_key(egui::Key::W, egui::Modifiers::NONE),
            None
        );
    }

    use super::{
        CopyTextObject, copy_digit, copy_jump_prefix, copy_motion, copy_motion_with_prefix,
        copy_text_object_key, is_copy_modifier_key,
    };

    #[test]
    fn standalone_modifier_events_do_not_consume_yank_targets() {
        for key in [
            egui::Key::ShiftLeft,
            egui::Key::ShiftRight,
            egui::Key::ControlLeft,
            egui::Key::ControlRight,
            egui::Key::AltLeft,
            egui::Key::AltRight,
            egui::Key::SuperLeft,
            egui::Key::SuperRight,
        ] {
            assert!(is_copy_modifier_key(key));
        }
        assert!(!is_copy_modifier_key(egui::Key::W));
        assert!(!is_copy_modifier_key(egui::Key::Escape));
    }

    #[test]
    fn yank_text_object_keys_include_shifted_big_words_and_delimiters() {
        let shift = egui::Modifiers::SHIFT;
        assert!(matches!(
            copy_text_object_key(egui::Key::W, shift),
            Some(CopyTextObject::Word(true))
        ));
        assert!(matches!(
            copy_text_object_key(egui::Key::W, egui::Modifiers::NONE),
            Some(CopyTextObject::Word(false))
        ));
        assert!(matches!(
            copy_text_object_key(egui::Key::Quote, shift),
            Some(CopyTextObject::Quote('"'))
        ));
        assert!(matches!(
            copy_text_object_key(egui::Key::OpenCurlyBracket, shift),
            Some(CopyTextObject::Delimiter('{', '}'))
        ));
        // The pane registers `c` for commands; nfm has no built-in for it.
        assert!(copy_text_object_key(egui::Key::C, egui::Modifiers::NONE).is_none());
    }

    #[test]
    fn viewport_and_page_keys_respect_modifiers() {
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        assert!(matches!(
            copy_motion(egui::Key::H, shift),
            Some(nfm_egui::copy_mode::Motion::ViewportTop)
        ));
        assert!(matches!(
            copy_motion(egui::Key::M, shift),
            Some(nfm_egui::copy_mode::Motion::ViewportMiddle)
        ));
        assert!(matches!(
            copy_motion(egui::Key::L, shift),
            Some(nfm_egui::copy_mode::Motion::ViewportBottom)
        ));
        assert!(matches!(
            copy_motion(egui::Key::PageUp, egui::Modifiers::NONE),
            Some(nfm_egui::copy_mode::Motion::PageUp)
        ));
        assert!(matches!(
            copy_motion(egui::Key::PageDown, egui::Modifiers::NONE),
            Some(nfm_egui::copy_mode::Motion::PageDown)
        ));
        assert!(matches!(
            copy_motion(egui::Key::U, ctrl),
            Some(nfm_egui::copy_mode::Motion::HalfPageUp)
        ));
        assert!(matches!(
            copy_motion(egui::Key::D, ctrl),
            Some(nfm_egui::copy_mode::Motion::HalfPageDown)
        ));
        assert!(copy_motion(egui::Key::H, ctrl).is_none());
    }

    #[test]
    fn text_motion_keys_are_copy_mode_only() {
        use nfm_egui::copy_mode::Motion;
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            copy_motion(egui::Key::Num6, shift),
            Some(Motion::FirstNonblank)
        );
        assert_eq!(
            copy_motion(egui::Key::Num4, shift),
            Some(Motion::LastNonblank)
        );
        assert_eq!(
            copy_motion(egui::Key::W, egui::Modifiers::NONE),
            Some(Motion::ForwardWord)
        );
        assert_eq!(
            copy_motion(egui::Key::B, egui::Modifiers::NONE),
            Some(Motion::BackwardWord)
        );
        assert_eq!(
            copy_motion(egui::Key::E, egui::Modifiers::NONE),
            Some(Motion::ForwardWordEnd)
        );
        assert_eq!(
            copy_motion(egui::Key::Num0, egui::Modifiers::NONE),
            Some(Motion::RowStart)
        );
        assert_eq!(
            copy_motion(egui::Key::W, shift),
            Some(Motion::ForwardBigWord)
        );
        assert_eq!(
            copy_motion(egui::Key::B, shift),
            Some(Motion::BackwardBigWord)
        );
        assert_eq!(
            copy_motion(egui::Key::E, shift),
            Some(Motion::ForwardBigWordEnd)
        );
        assert_eq!(
            copy_motion(egui::Key::G, shift),
            Some(Motion::ScrollbackBottom)
        );
        assert_eq!(
            copy_motion(egui::Key::Num5, shift),
            Some(Motion::MatchingBracket)
        );
        assert_eq!(
            copy_jump_prefix(egui::Key::F, egui::Modifiers::NONE),
            Some((true, false))
        );
        assert_eq!(copy_jump_prefix(egui::Key::F, shift), Some((false, false)));
        assert_eq!(
            copy_jump_prefix(egui::Key::T, egui::Modifiers::NONE),
            Some((true, true))
        );
        assert_eq!(copy_jump_prefix(egui::Key::T, shift), Some((false, true)));
    }

    #[test]
    fn gg_prefix_moves_to_scrollback_top_and_other_keys_cancel_it() {
        use nfm_egui::copy_mode::{CopyMode, Motion};
        let mut mode = CopyMode::default();
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::G, egui::Modifiers::NONE),
            None
        );
        assert!(mode.pending_g);
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::G, egui::Modifiers::NONE),
            Some(Motion::ScrollbackTop)
        );
        assert!(!mode.pending_g);
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::G, egui::Modifiers::NONE),
            None
        );
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::H, egui::Modifiers::NONE),
            Some(Motion::Left)
        );
        assert!(!mode.pending_g);
    }

    #[test]
    fn next_copy_motions_and_digits_have_distinct_bindings() {
        use nfm_egui::copy_mode::{CopyMode, Motion};
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(copy_digit(egui::Key::Num0), Some(0));
        assert_eq!(copy_digit(egui::Key::Num9), Some(9));
        assert_eq!(
            copy_motion(egui::Key::Plus, egui::Modifiers::NONE),
            Some(Motion::NextLineNonblank)
        );
        assert_eq!(
            copy_motion(egui::Key::Minus, egui::Modifiers::NONE),
            Some(Motion::PreviousLineNonblank)
        );
        assert_eq!(
            copy_motion(egui::Key::Minus, shift),
            Some(Motion::LineNonblank)
        );
        let mut mode = CopyMode::default();
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::G, egui::Modifiers::NONE),
            None
        );
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::E, egui::Modifiers::NONE),
            Some(Motion::PreviousWordEnd)
        );
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::G, egui::Modifiers::NONE),
            None
        );
        assert_eq!(
            copy_motion_with_prefix(&mut mode, egui::Key::E, shift),
            Some(Motion::PreviousBigWordEnd)
        );
    }
}

/// The vertical wheel movement over `rect` this frame: positive is up.
fn wheel_over(ui: &egui::Ui, rect: egui::Rect) -> f32 {
    ui.input(|input| {
        if !input.pointer.hover_pos().is_some_and(|pos| rect.contains(pos)) {
            return 0.0;
        }
        input
            .events
            .iter()
            .map(|event| match event {
                egui::Event::MouseWheel { delta, .. } => delta.y,
                _ => 0.0,
            })
            .sum()
    })
}
#[cfg(test)]
mod beside_tests {
    use super::{SpawnOptions, start_beside};
    use crate::session::Place;

    #[test]
    fn a_shell_beside_a_pane_starts_where_that_pane_s_daemon_says() {
        let vm = Place::Remote("vm".into());
        let here = Place::Here;
        let start = |place: &Place, daemon: Option<(u32, Place)>| {
            let spawn = start_beside(SpawnOptions::default(), place, daemon);
            (spawn.beside, spawn.cwd)
        };
        // In a daemon, by the pane's number, on either machine: no folder is
        // named, and the daemon looks it up.
        assert_eq!(start(&vm, Some((12, vm.clone()))), (Some(12), None));
        assert_eq!(start(&here, Some((3, here.clone()))), (Some(3), None));
        // Another daemon's pane is no pane of this one.
        assert_eq!(start(&vm, Some((3, here.clone()))), (None, None));
        // One whose connection is lost names nothing.
        assert_eq!((start(&here, None), start(&vm, None)), ((None, None), (None, None)));
        // A folder named, or one of a remote's, is kept.
        let named = SpawnOptions { cwd: Some(r"C:\src".into()), ..Default::default() };
        let named = start_beside(named, &here, Some((3, here.clone())));
        assert_eq!((named.beside, named.cwd.as_deref()), (None, Some(r"C:\src")));
        let listed = SpawnOptions { there: Some(r"C:\work".into()), ..Default::default() };
        assert_eq!(start_beside(listed, &vm, Some((12, vm.clone()))).beside, None);
    }
}

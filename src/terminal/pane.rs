#[path = "snapshot_resize.rs"]
mod snapshot_resize;
use super::copy::{Copy, Over};
use super::quick_select::Hints;
use super::surface::{Terminal, WAIT_SHOWN};

use crate::ghostty_ffi::{self, SnapshotCell};
use crate::search::SearchUi;
#[cfg(test)]
use nfm_egui::copy_mode::{
    CopyTextObject, ViewportPosition, copy_digit, copy_jump_prefix, copy_motion,
    copy_motion_with_prefix, copy_scroll_direction, copy_text_object_key,
    copy_viewport_position_key, is_copy_modifier_key,
};
use nfm_egui::quick_select::Purpose as QuickSelectPurpose;
use nfm_egui::{Outcome, PageStack};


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
    let daemon = pane.terminal.session_pane().map(|id| (id, pane.terminal.place()));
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

/// Who opens a picker, which decides where it goes. Closing it returns to
/// copy mode if that is on, and to the live terminal if not.
enum PickerOpen {
    /// The user, alone.
    Direct,
    /// A callback, in place of the picker or quick select that ran it.
    FromCallback,
    /// A callback, as a page on top of the picker that ran it, which stays
    /// beneath.
    Page,
}

/// A Lua action for the window to run this frame. The window runs it, not
/// the pane, since the action can ask things of the window. It stays here
/// until it is done, and the held copy it reads with it: see
/// `snapshot_read`.
#[derive(Clone)]
pub(super) struct PendingCallback {
    pub(super) action: crate::picker::CustomAction,
    /// The terminal snapshot the page it came from read, if any.
    pub(super) generation: Option<u64>,
}

/// How a mode over the terminal ended, for the pane to finish: see `finish`.
pub(super) enum Ended {
    Nothing,
    /// Text for the shell.
    Text(String),
    /// A Lua action for the window to run, with the item chosen.
    Action(Box<crate::picker::CustomAction>),
    /// Land in copy mode at the cell, or yank the lines to it.
    Cell(QuickSelectPurpose, SnapshotCell),
}

/// What waits for the held copy of the terminal while it is asked for, to
/// open over it once it comes: see `arrived`. Pickers wait in their pages.
#[derive(Default)]
struct Waiting {
    copy: Option<CopyWait>,
    /// Quick select, of this definition.
    hints: Option<std::rc::Rc<crate::config::quick_selects::Definition>>,
}

/// Copy mode, waiting to start.
#[derive(Default)]
struct CopyWait {
    /// What it does once it has started.
    then: Option<crate::actions::AppAction>,
    /// The wheel opened it: see `Copy::wheeled`.
    wheel: bool,
    /// The search bar, opened meanwhile, which copy mode takes.
    bar: Option<SearchUi>,
}

impl Waiting {
    /// The search bar opened while copy mode waits.
    fn bar(&mut self) -> Option<&mut SearchUi> {
        self.copy.as_mut()?.bar.as_mut()
    }
}

pub(super) struct TerminalPane {
    pub(super) workspace_bounds: Option<egui::Rect>,
    /// The terminal the pane shows, under whatever is shown over it.
    terminal: Terminal,
    active: bool,
    /// Copy mode, while it is on and has the held copy.
    copy: Option<Copy>,
    /// How many rows copy mode keeps between its cursor and the edge.
    scroll_padding: u32,
    quick_select: Option<Hints>,
    /// What waits for the held copy of the terminal while it is asked for.
    waits: Waiting,

    /// The open picker and the pages beneath it: pickers whose action showed
    /// another on top with `app:push_picker`. The top one shows; Escape comes
    /// back to the one beneath, and closing any other way drops them all.
    pages: PageStack<crate::picker::Page>,
    picker_font: crate::picker::font::PickerFont,
    /// A picker or quick select action for the window to run, which the pane
    /// cannot: the action may ask for things only the window has. With it go
    /// the snapshot generation, which is held until it is done, and
    /// whether running it ends the picker: an accepted result does, unless
    /// the action shows a page or another picker, and a key's action or an
    /// argument's text does not.
    pub(super) pending_callback: Option<PendingCallback>,
    /// What its Lua functions asked for that answers later.
    later: super::later::Laters,
    /// What the pane waits on the session daemon for before a picker opens.
    pending: Option<Pending>,
}

impl TerminalPane {
    pub(super) fn new(terminal: Terminal) -> Self {
        let picker_font = crate::picker::font::PickerFont::new(terminal.context(), terminal.host());
        Self {
            workspace_bounds: None,
            terminal,
            active: false,
            copy: None,
            scroll_padding: 0,
            quick_select: None,
            waits: Waiting::default(),
            pages: PageStack::new(),
            picker_font,
            pending_callback: None,
            later: Default::default(),
            pending: None,
        }
    }

    /// The terminal the pane shows.
    pub(super) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub(super) fn acquire_frame(&mut self) -> bool {
        self.terminal.acquire_frame()
    }

    pub(super) fn dismiss_toasts(&mut self) {
        self.terminal.dismiss_toasts();
    }

    /// Whether Escape is free to dismiss toasts: an open picker or search
    /// closes on Escape first.
    pub(super) fn escape_dismisses_toasts(&self) -> bool {
        self.pages.is_empty() && !self.search_active()
    }

    pub(super) fn refresh_picker_font(&mut self, ctx: &egui::Context) {
        self.picker_font = crate::picker::font::PickerFont::new(ctx, self.terminal.host());
    }

    /// Close what is shown over the terminal, and hand the terminal back,
    /// to be destroyed after the frame whose paint may still draw it.
    pub(super) fn close(mut self) -> Terminal {
        self.pages.apply(Outcome::Close);
        self.cancel_quick_select();
        self.close_copy_mode();
        self.terminal
    }
}

impl TerminalPane {

    pub(super) fn set_active(&mut self, ctx: &egui::Context, active: bool, window_focused: bool) {
        if self.active != active {
            if !active && (self.search_active() || !self.pages.is_empty()) {
                ctx.memory_mut(|memory| {
                    if let Some(id) = memory.focused() {
                        memory.surrender_focus(id);
                    }
                });
            }
            if active {
                match (&mut self.copy, self.waits.bar()) {
                    (Some(copy), _) => copy.focus(),
                    (None, Some(bar)) => bar.focus_requested = true,
                    (None, None) => {}
                }
            }
            self.active = active;
        }
        self.terminal.set_focus(active && window_focused);
    }

    /// Why a picker a program asks for is not shown over this pane now,
    /// if it is not: the pane is not the one in use (`interactive`), or
    /// something else is shown over it.
    fn refuses_picker(&self, interactive: bool) -> Option<&'static str> {
        refuses(interactive, self.overlays(), Overlays::default())
    }

    /// What is over the pane now.
    fn overlays(&self) -> Overlays {
        Overlays { pages: self.pages.len(), search: self.search_active(), quick_select: self.quick_selecting() }
    }

    /// Whether quick select is open: with its hints, or waiting for the
    /// terminal to show them over.
    fn quick_selecting(&self) -> bool {
        self.quick_select.is_some() || self.waits.hints.is_some()
    }

    /// What the pane waited for with `ask`, now answered: taken, and given
    /// back if what waited may open, which it may when the pane is the one
    /// in use and what is over it is as it was when it was asked for.
    /// Anything else is dropped.
    fn take_pending(&mut self, ask: u64, interactive: bool) -> Option<Waits> {
        let pending = self.pending.take_if(|pending| pending.ask == ask)?;
        refuses(interactive, self.overlays(), pending.overlays).is_none().then_some(pending.waits)
    }

    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) -> bool {
        // Resize the live surface, then coordinate frozen-terminal reflow.
        // Readers are stopped before any frozen pages change.
        let resized = self.terminal.resize(rect, scale);
        if resized
            && let Err(error) = self.resize_snapshot()
        {
            self.pages.apply(Outcome::Close);
            self.quick_select = None;
            self.close_copy_mode();
            self.terminal.show_error("Snapshot resize failed", error);
        }
        resized
    }

    pub(super) fn update_modes(&mut self, ctx: &egui::Context) {
        // Font/scale changes can alter the native grid without changing pane pixels.
        if let Err(error) = self.resize_snapshot() {
            self.pages.apply(Outcome::Close);
            self.quick_select = None;
            self.close_copy_mode();
            self.terminal.show_error("Snapshot resize failed", error);
        }
        // Copy mode's search results and yank pulse wait while a picker or
        // hints cover it.
        let covered = !self.pages.is_empty() || self.quick_select.is_some();
        if let Some(copy) = &mut self.copy {
            let ended = copy.frame(&mut self.terminal, covered);
            self.copy_ended(ended);
        }
        // Native code invalidates decorations when their presentation changes,
        // including a reflow that leaves the viewport at the same row.
        self.refresh_decorations();
        // The held copy waited for is said to be once it has been for long
        // enough: see `status`.
        if self.snapshot_read()
            && let Some(left) = self.terminal.waited().and_then(|waited| WAIT_SHOWN.checked_sub(waited))
        {
            ctx.request_repaint_after(left);
        }
    }

    /// Draw on the held copy again once its view has moved: what was drawn
    /// covers only the view it was drawn for.
    pub(super) fn refresh_decorations(&mut self) {
        if self.terminal.held_stale() {
            self.redraw();
        }
    }

    /// Draw on the held copy what is shown over it, as its view is scrolled
    /// now: quick select's labels, or else copy mode, or else nothing.
    /// Whether it could be drawn.
    fn redraw(&self) -> bool {
        if let Some(quick) = &self.quick_select {
            quick.draw(&self.terminal)
        } else if let Some(copy) = &self.copy {
            copy.draw(&self.terminal, false)
        } else {
            self.terminal.clear_held();
            true
        }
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
        // A daemon pane's surface keeps no history, so the wheel has none to
        // scroll. Wheel-up enters copy mode on the daemon's instead, and the
        // scroll below moves that once the daemon has sent it. Turns of the
        // wheel meanwhile reach nothing, the one that entered it included:
        // see `handle_input`.
        let wheel = wheel_over(ui, rect);
        if wheel > 0.0
            && !self.copying()
            && self.terminal.wheel_wants_history()
        {
            self.enter_copy_mode(CopyWait { wheel: true, ..CopyWait::default() });
            if self.waits.copy.is_some() {
                return;
            }
        }
        let scrolled = self.terminal.forward(ui, rect, keyboard_blocked);
        if scrolled {
            self.refresh_decorations();
            if let Some(copy) = &self.copy {
                let ended = copy.wheeled(&self.terminal, wheel);
                self.copy_ended(ended);
            }
        }
    }
}

/// What is on top of the pane: see `top`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Top {
    Picker,
    /// Quick select's hints.
    Hints,
    /// The held copy, which copy mode or quick select waits for.
    Waiting,
    Copy,
    /// The live terminal, which has the keys.
    Shell,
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


impl TerminalPane {
    pub(super) fn status<'a>(&'a self, command_label: &'a str) -> PaneStatus<'a> {
        let copying = self.copying();
        let copy = self.copy.as_ref().map(Copy::status);
        let label = if let Some(picker) = self.pages.top() {
            picker.label()
        } else if let Some(quick) = &self.quick_select {
            if matches!(quick.state.purpose(), QuickSelectPurpose::YankLines { .. }) {
                "YANK LINES"
            } else {
                "QUICK SELECT"
            }
        } else if self.waits.hints.is_some() {
            "QUICK SELECT"
        } else if let Some((label, _)) = &copy {
            label
        } else if self.search_active() {
            "SEARCH"
        } else if copying {
            "COPY"
        } else {
            command_label
        };
        let accented = copying || self.search_active() || self.quick_selecting();
        let accent = if accented {
            crate::colors::palette().accent
        } else {
            crate::colors::palette().muted_text
        };
        let separator = if accented {
            accent
        } else {
            crate::colors::palette().panel_background
        };
        let detail = self
            .quick_select
            .as_ref()
            .map(|quick| quick.state.status_text())
            .or_else(|| match self.terminal.waited() {
                // Nothing at first: a copy that comes soon shows nothing of
                // the wait. The search bar shows its own.
                Some(waited) if self.snapshot_read() => {
                    (waited >= WAIT_SHOWN).then(|| "waiting for history…".to_owned())
                }
                _ => copy.map(|(_, cursor)| cursor),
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
        self.scroll_padding = bindings.cursor_scroll_padding;
        let top = self.top();
        let action = self.handle_picker(ui, bounds, bindings);
        match top {
            // The keys go nowhere, and Escape leaves copy mode, or the quick
            // select that waits; a search bar opened meanwhile has it first.
            Top::Waiting => {
                if self.waits.bar().is_none() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    if self.waits.hints.is_some() {
                        self.cancel_quick_select();
                    } else {
                        self.close_copy_mode();
                    }
                }
            }
            Top::Hints => self.handle_quick_select_keys(ui),
            Top::Copy => self.handle_copy_keys(ui, bindings),
            Top::Picker | Top::Shell => {}
        }
        PaneInput {
            keyboard_blocked: top != Top::Shell,
            // Nor clicks or turns of the wheel, which a picker or the hints
            // take, and which, while the held copy is waited for, have
            // nothing to go to.
            suppress_forward: matches!(top, Top::Picker | Top::Hints) || self.terminal.asked().is_some(),
            action,
        }
    }

    /// What is on top of the pane now, which its keys go to.
    fn top(&self) -> Top {
        if !self.pages.is_empty() {
            Top::Picker
        } else if self.quick_select.is_some() {
            Top::Hints
        } else if self.terminal.asked().is_some() {
            Top::Waiting
        } else if self.copy.is_some() {
            Top::Copy
        } else {
            Top::Shell
        }
    }

    fn handle_quick_select_keys(&mut self, ui: &egui::Ui) {
        let Some(quick) = &mut self.quick_select else {
            return;
        };
        let events = ui.input(|input| input.events.clone());
        let Some(ended) = quick.keys(&mut self.terminal, ui.ctx(), &events) else {
            return;
        };
        self.cancel_quick_select();
        self.finish(ended);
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
        self.picker_font.typography(ctx, self.terminal.host())
    }
    pub(super) fn show_background_overlays(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        if let Some(page) = self.pages.top_mut() {
            page.set_typography(self.picker_font.typography(ctx, self.terminal.host()));
            page.show_scoped(ctx, bounds, self.workspace_bounds, false);
        }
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
                self.terminal.show_error("The picker ended", message);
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
        let (copy_line, copy_line_before_cursor) =
            self.copy.as_ref().and_then(|copy| copy.cursor_line(&self.terminal)).unwrap_or_default();
        match self.terminal.session().ask_at_cursor() {
            Ok(ask) => {
                let params = request_params;
                let waits = Waits::AtCursor(AskedAtCursor { entry, params, open, copy_line, copy_line_before_cursor });
                self.pending = Some(Pending { ask, overlays: self.overlays(), waits });
                true
            }
            Err(why) => {
                self.terminal.show_error("Could not open picker", why.into());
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
                self.terminal.show_error("Could not open picker", error);
                return false;
            }
        };
        options.default_cwd(self.terminal.pwd());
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
            let ask = match self.terminal.session().ask_picker(name, params) {
                Ok(ask) => ask,
                Err(why) => {
                    self.terminal.show_error("Could not open picker", why.into());
                    return false;
                }
            };
            let waits = Waits::Picker(Asked {
                accept: crate::picker::Accept { callback: options.callback.clone(), params: options.params },
                direct: matches!(open, PickerOpen::Direct),
                replace: matches!(open, PickerOpen::FromCallback),
                cwd,
            });
            self.pending = Some(Pending { ask, overlays: self.overlays(), waits });
            return true;
        }
        if options.source.opens_on_window() {
            self.terminal.show_error(
                "Could not open picker",
                "The command palette, the theme picker and the messages picker open over the window, not in a pane".into(),
            );
            return false;
        }
        self.place_picker(ctx, options, open);
        true
    }

    /// Place the picker of `options` over the held copy of the terminal,
    /// if anything still reads it. A scrollback picker reads it, and is
    /// given it now if it is held, or once it comes (see `arrived`).
    fn place_picker(&mut self, ctx: &egui::Context, options: crate::picker::config::Options, open: PickerOpen) {
        self.settle_snapshot();
        let host = self.terminal.host();
        let generation = self.terminal.held();
        let reads_terminal = options.source.reads_terminal();
        let replace = matches!(open, PickerOpen::FromCallback);
        let direct = matches!(open, PickerOpen::Direct);
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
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
                ctx.clone(),
                options,
                &self.terminal.session().prompts(),
                previous,
            ),
        );
        if let Some(page) = self.pages.top_mut() {
            page.set_cursor_row(cursor_row);
        }
        if reads_terminal {
            match generation {
                Some(generation) => {
                    self.give_pickers(Ok(generation));
                }
                None => self.take_copy(),
            }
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
        if let Some(pwd) = self.terminal.pwd() {
            options.params.entry("cwd".into()).or_insert(pwd);
        }
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
        // A prompt has nothing to carry over from a page it replaces.
        if matches!(open, PickerOpen::FromCallback) {
            drop(self.pages.apply(Outcome::Back));
        }
        let mut prompt = crate::picker::Prompt::start(ctx.clone(), options);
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
            if let Some(pwd) = self.terminal.pwd() {
                options.params.entry("cwd".into()).or_insert(pwd);
            }
        }
        let cursor_row = if options.position == crate::picker::config::Position::Cursor {
            self.picker_cursor_row()
        } else {
            None
        };
        let mut output = match crate::picker::Output::start(ctx.clone(), options) {
            Ok(output) => output,
            Err(error) => {
                self.terminal.show_error("Could not show output", error);
                return false;
            }
        };
        // It has nothing to carry over from a page it replaces.
        if matches!(open, PickerOpen::FromCallback) {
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
            search: self.search_active(),
            quick_select: self.quick_selecting(),
            // The window's, which holds the command palette.
            palette: false,
        }
    }
    /// Whether copy mode is on: it has the held copy, or waits for it.
    pub(super) fn copying(&self) -> bool {
        self.copy.is_some() || self.waits.copy.is_some()
    }
    pub(super) fn show_toasts(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        if self.terminal.runtime_issues() {
            self.pages.apply(Outcome::Close);
            self.cancel_quick_select();
            self.close_copy_mode();
        }
        let cursor_row = self.picker_cursor_row();
        self.terminal.show_toasts(ctx, bounds, cursor_row);
    }

    pub(super) fn picker_cursor_row(&self) -> Option<u32> {
        if let Some(copy) = &self.copy {
            copy.cursor_row(&self.terminal)
        } else {
            self.terminal.cursor_row()
        }
    }

    pub(super) fn selected_text(&self) -> String {
        if let Some(copy) = &self.copy {
            return copy.selected_text(&self.terminal);
        }
        self.terminal.selected_text()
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
                    let Some(command) = self.later.ask(command, Some(self.terminal.session()), ctx) else {
                        continue;
                    };
                    match command {
                        crate::lua_callbacks::Command::Clipboard { .. }
                        | crate::lua_callbacks::Command::SendFile { .. } => {}
                        crate::lua_callbacks::Command::ShowToast {
                            title,
                            message,
                            duration_ms,
                        } => self.terminal.toast(title, message, duration_ms),
                        crate::lua_callbacks::Command::Paste(text) => {
                            self.close_copy_mode();
                            self.terminal.paste(&text);
                        }
                        crate::lua_callbacks::Command::SendText(text) => {
                            self.close_copy_mode();
                            self.terminal.type_text(&text);
                        }
                        crate::lua_callbacks::Command::ReplacePrompt {
                            text,
                            before,
                            after,
                        } => {
                            self.close_copy_mode();
                            self.terminal.replace_prompt(&text, before, after);
                        }
                        crate::lua_callbacks::Command::Navigate(_) => {}
                        crate::lua_callbacks::Command::ReplacePicker { .. } => {
                            self.terminal.show_error(
                                "Picker replacement failed",
                                "replace_picker requires a picker callback".into(),
                            );
                        }
                        crate::lua_callbacks::Command::PushPicker { .. } => {
                            self.terminal.show_error(
                                "Picker page failed",
                                "push_picker requires a picker callback".into(),
                            );
                        }
                        crate::lua_callbacks::Command::ClosePicker => {
                            if let Some(picker) = self.take_pages() {
                                picker.surrender_focus();
                            }
                        }
                    }
                }
            }
            Err(error) => self.terminal.show_error("Action failed", error),
        }
        ctx.request_repaint();
    }

    pub(super) fn execute_action(
        &mut self,
        action: &crate::actions::AppAction,
        ctx: &egui::Context,
    ) {
        use crate::actions::AppAction;
        if matches!(action, AppAction::ExitCopyMode) {
            self.close_copy_mode();
        } else if let Some(copy) = &mut self.copy {
            let ended = copy.action(&mut self.terminal, action);
            self.copy_ended(ended);
        } else {
            match action {
                AppAction::OpenSearch => match self.waits.bar() {
                    Some(bar) => bar.focus_requested = true,
                    None => self.open_search(true),
                },
                // Outside copy mode, they enter it and are done in it once it
                // has the terminal; while it waits for that, they do nothing.
                AppAction::EnterCopyMode
                | AppAction::PreviousCommand
                | AppAction::NextCommand
                | AppAction::ScrollLineUp
                | AppAction::ScrollLineDown => {
                    let then = (!matches!(action, AppAction::EnterCopyMode)).then(|| action.clone());
                    if !self.copying() {
                        self.enter_copy_mode(CopyWait { then, ..CopyWait::default() });
                    }
                }
                _ => {}
            }
        }
        ctx.request_repaint();
    }
    /// What the session daemon has said to the pane next, if anything: see
    /// `handle_pipe_requests`.
    #[cfg(any(windows, unix))]
    fn next_request(&self) -> Option<crate::session::Event> {
        self.terminal.session().request()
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
                        self.terminal.show_error(title.as_deref().unwrap_or("The session daemon says"), message);
                    } else {
                        let shown = duration_ms.unwrap_or(2000).clamp(1, 60_000);
                        self.terminal.toast(title.unwrap_or_default(), message, shown);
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
                            cwd: self.terminal.pwd(),
                            copy_line: asked.copy_line,
                            copy_line_before_cursor: asked.copy_line_before_cursor,
                        };
                        self.open_with_context(ctx, asked.entry, asked.params, asked.open, &context);
                        ctx.request_repaint();
                    }
                }
                // The pane's whole terminal, for copy mode, a quick select or a
                // picker that waits for it, or the daemon's refusal to send it.
                Event::Snapshot { ask, bytes } => self.snapshot_came(ask, Ok(bytes)),
                Event::Refused { ask, message } if self.terminal.asked() == Some(ask) => self.snapshot_came(ask, Err(message)),
                Event::Refused { ask, message } => {
                    if let Some(pending) = self.pending.take_if(|pending| pending.ask == ask) {
                        let why = match pending.waits {
                            Waits::Picker(Asked { cwd: false, .. }) => {
                                format!("{message}\nThe shell has not said which directory it is in.")
                            }
                            _ => message,
                        };
                        self.terminal.show_error("Could not open picker", why);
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
    ) -> Option<crate::actions::AppAction> {
        let host = self.terminal.host();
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
            let generation = picker.generation();
            let action = match action {
                crate::picker::Action::Custom(action) => {
                    self.pending_callback = Some(PendingCallback { action, generation });
                    ui.ctx().request_repaint();
                    return None;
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
                ui.ctx().request_repaint();
                return None;
            }
            // Surrender query focus before returning terminal/copy input.
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            application_action = self.handle_picker_action(action, generation);
            ui.ctx().request_repaint();
        }
        application_action
    }

    fn handle_picker_action(
        &mut self,
        action: crate::picker::Action,
        generation: Option<u64>,
    ) -> Option<crate::actions::AppAction> {
        match action {
            crate::picker::Action::Execute(action) | crate::picker::Action::Stay { action, .. } => {
                return Some(action);
            }
            crate::picker::Action::Cancel | crate::picker::Action::Close => {}
            crate::picker::Action::Navigate(target) => {
                if let Some(generation) = generation {
                    self.accept_picker_cell(generation, target);
                }
            }
            crate::picker::Action::SendInput(text) => {
                self.close_copy_mode();
                self.terminal.paste(&text);
            }
            // The pages are gone already, so there is nothing for it to end.
            crate::picker::Action::Custom(action) => {
                self.pending_callback = Some(PendingCallback {
                    action: crate::picker::CustomAction {
                        accepted: false,
                        ..action
                    },
                    generation,
                });
            }
        }
        None
    }

    /// The Lua action pending here is done, with `result`, and is let go.
    pub(super) fn finish_picker_callback(
        &mut self,
        result: Result<Vec<crate::lua_callbacks::Command>, String>,
        ends_picker: bool,
        ctx: &egui::Context,
        bindings: &crate::picker::config::Bindings,
    ) {
        let generation = self.pending_callback.as_ref().and_then(|callback| callback.generation);
        let mut ending = Ending::new(ends_picker);
        match result {
            Ok(commands) => {
                if ending.before(&commands) {
                    self.end_pages();
                }
                let mut sent = false;
                for command in commands {
                    let Some(command) = self.later.ask(command, Some(self.terminal.session()), ctx) else {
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
                                    PickerOpen::FromCallback,
                                );
                                ending.replaced(opened);
                            } else {
                                self.terminal.show_error(
                                    "Picker replacement failed",
                                    format!("Unknown picker {name}"),
                                );
                            }
                        }
                        crate::lua_callbacks::Command::PushPicker { name, params } => {
                            let Some(entry) = bindings.named(&name) else {
                                self.terminal.show_error(
                                    "Picker page failed",
                                    format!("Unknown picker {name}"),
                                );
                                continue;
                            };
                            if self.pages.is_empty() {
                                self.terminal.show_error(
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
                                PickerOpen::Page,
                            );
                        }
                        crate::lua_callbacks::Command::ClosePicker => {
                            if let Some(picker) = self.pages.top() {
                                picker.surrender_focus();
                            }
                            self.pages.apply(Outcome::Close);
                            if sent {
                                self.close_copy_mode();
                            }
                        }
                        crate::lua_callbacks::Command::ShowToast {
                            title,
                            message,
                            duration_ms,
                        } => self.terminal.toast(title, message, duration_ms),
                        crate::lua_callbacks::Command::Navigate(target) => {
                            if let Some(generation) =
                                generation.filter(|g| self.terminal.held() == Some(*g))
                            {
                                self.accept_picker_cell(generation, target);
                            } else {
                                self.terminal.show_error(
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
                            self.terminal.paste(&text);
                        }
                        crate::lua_callbacks::Command::SendText(text) => {
                            if self.pages.is_empty() {
                                self.close_copy_mode();
                            }
                            sent = true;
                            self.terminal.type_text(&text);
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
                            self.terminal.replace_prompt(&text, before, after);
                        }
                    }
                }
                if ending.after() {
                    self.end_pages();
                }
            }
            Err(error) => {
                self.terminal.show_error("Picker action failed", error);
                if ending.after() {
                    self.end_pages();
                }
            }
        }
        self.pending_callback = None;
    }

    /// Copy mode over the held copy `generation`, for an accepted result to
    /// land in: started if it is not on. False, with a toast, if it could
    /// not be.
    fn land_in_copy(&mut self, generation: u64) -> bool {
        if self.copy.is_some() && self.terminal.held() == Some(generation) {
            return true;
        }
        let started = self.copy_mode_at(generation, SearchUi::default(), false);
        if let Err(why) = &started {
            self.terminal.show_error("Copy mode failed", why.clone());
        }
        started.is_ok()
    }

    /// Land in copy mode at `target`, which a picker chose, over the held
    /// copy `generation`.
    fn accept_picker_cell(&mut self, generation: u64, target: SnapshotCell) {
        if self.land_in_copy(generation)
            && let Some(copy) = &mut self.copy
        {
            let ended = copy.land(&mut self.terminal, target);
            self.copy_ended(ended);
        }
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
            Err(error) => self.terminal.show_error("Quick select unavailable", error),
        }
    }

    /// Open quick select over the held copy of the terminal: copy mode's,
    /// or, over the live terminal, one held for it alone. It waits for one
    /// asked for.
    fn open_quick_select(
        &mut self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
    ) {
        if self.copy.is_some()
            && let Some(generation) = self.terminal.held()
        {
            self.quick_select_at(definition, generation);
            return;
        }
        // A copy nothing reads any more is let go before it waits.
        self.settle_snapshot();
        self.waits.hints = Some(definition);
        self.take_copy();
    }

    /// Open quick select over the held copy of the terminal, `generation`;
    /// with none to show, what is beneath is drawn again.
    fn quick_select_at(
        &mut self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
        generation: u64,
    ) {
        let from_copy = self.copying();
        let purpose = QuickSelectPurpose::Navigate;
        self.quick_select = Hints::open(&mut self.terminal, definition, generation, from_copy, purpose);
        if self.quick_select.is_none() {
            self.redraw();
        }
    }

    /// Leave quick select, or waiting for it: back to copy mode, with its
    /// cursor, if that is on.
    fn cancel_quick_select(&mut self) {
        let quick = self.quick_select.take();
        if self.waits.hints.take().is_none() && quick.is_none() {
            return;
        }
        self.redraw();
        self.terminal.context().request_repaint();
    }

    /// Land in copy mode at `target`, which quick select chose, or yank the
    /// lines to it, as `purpose` says: from the live terminal, copy mode
    /// starts over the held copy.
    fn pick(&mut self, purpose: QuickSelectPurpose, target: SnapshotCell) {
        if let Some(generation) = self.terminal.held()
            && self.land_in_copy(generation)
            && let Some(copy) = &mut self.copy
        {
            let ended = copy.pick(&mut self.terminal, purpose, target);
            self.copy_ended(ended);
        }
    }

    /// Open the search bar while copy mode waits for the held copy,
    /// entering copy mode from the live terminal; `backward` searches toward
    /// older output from copy mode's cursor. Copy mode takes it once it has
    /// the held copy: see `copy_mode_at`.
    fn open_search(&mut self, backward: bool) {
        let bar = Some(SearchUi {
            active: true,
            focus_requested: true,
            backward,
            ..SearchUi::default()
        });
        match &mut self.waits.copy {
            Some(wait) => wait.bar = bar,
            None => self.enter_copy_mode(CopyWait { bar, ..CopyWait::default() }),
        }
        self.terminal.context().request_repaint();
    }

    /// Enter copy mode, as `wait` says, once it has the held copy of the
    /// terminal: at once, or when it comes (`snapshot_came`). A copy nothing
    /// reads any more is let go before it waits.
    fn enter_copy_mode(&mut self, wait: CopyWait) {
        self.settle_snapshot();
        self.waits.copy = Some(wait);
        self.take_copy();
    }

    /// Read the held copy of the terminal for what waits for it: copy mode,
    /// quick select or the pickers. They have it at once, or when it comes
    /// (`snapshot_came`). One that nothing reads any more is let go first,
    /// and a fresh one taken. A picker still waited for is not wanted now.
    fn take_copy(&mut self) {
        self.pending = None;
        self.settle_snapshot();
        if let Some(generation) = self.terminal.read_held() {
            self.arrived(generation);
        }
        self.terminal.context().request_repaint();
    }

    /// Whether anything reads the held copy, or waits for it: copy mode, a
    /// quick select, a page, or a Lua action from one of them.
    fn snapshot_read(&self) -> bool {
        self.copy.is_some()
            || self.waits.copy.is_some()
            || self.quick_selecting()
            || self.pages.iter().any(crate::picker::Page::reads_copy)
            || self.pending_callback.as_ref().is_some_and(|callback| callback.generation.is_some())
    }

    /// Let go of the held copy, or of asking for it, once nothing reads it.
    pub(super) fn settle_snapshot(&mut self) {
        if !self.snapshot_read() {
            self.terminal.release_held();
        }
    }

    /// The held copy asked for with `ask` has come, `bytes`, or will not,
    /// and why. One no longer asked for is dropped unread.
    fn snapshot_came(&mut self, ask: u64, bytes: Result<Vec<u8>, String>) {
        if let Some(generation) = self.terminal.held_came(ask, bytes) {
            self.arrived(generation);
            self.terminal.context().request_repaint();
        }
    }

    /// The held copy is had, `generation`, or could not be, and why. What
    /// waited for it opens over it: copy mode, which then does what it was
    /// to, with the search bar opened meanwhile; quick select; the pickers.
    /// If it could not, they leave, and a picker says why, or else a toast.
    fn arrived(&mut self, generation: Result<u64, String>) {
        let Waiting { copy, hints: quick } = std::mem::take(&mut self.waits);
        let title = if quick.is_some() {
            "Quick select unavailable"
        } else if copy.as_ref().is_some_and(|wait| wait.bar.is_some()) {
            "Search unavailable"
        } else {
            "Copy mode failed"
        };
        let mut then = None;
        let generation = match (copy, generation) {
            (Some(wait), Ok(generation)) => {
                then = wait.then;
                self.copy_mode_at(generation, wait.bar.unwrap_or_default(), wait.wheel).map(|()| generation)
            }
            (_, generation) => generation,
        };
        match generation {
            Ok(generation) => {
                if let Some(action) = then {
                    self.execute_action(&action, &self.terminal.context().clone());
                }
                if let Some(definition) = quick {
                    self.quick_select_at(definition, generation);
                }
                self.give_pickers(Ok(generation));
            }
            Err(why) => {
                // The copy goes once nothing else reads it: `settle_snapshot`.
                if !self.give_pickers(Err(why.clone())) {
                    self.terminal.show_error(title, why);
                }
            }
        }
    }

    /// Give the pickers that wait for the held copy `generation`, or why it
    /// did not come. Whether any waited.
    fn give_pickers(&mut self, generation: Result<u64, String>) -> bool {
        let copy = generation.and_then(|generation| {
            ghostty_ffi::snapshot_view(self.terminal.host(), generation)
                .map(|view| crate::picker::TerminalCopy { generation, rows: view.total_rows })
                .ok_or_else(|| "Unable to read the scrollback snapshot".to_owned())
        });
        let mut given = false;
        for picker in self.pages.iter_mut().filter_map(crate::picker::Page::picker_mut) {
            given |= picker.give(copy.clone());
        }
        given
    }

    /// Start copy mode over the held copy of the terminal, `generation`, its
    /// cursor showing, with `bar`, the search bar opened while it waited, and
    /// `wheel` if the wheel opened it; or say why it could not.
    fn copy_mode_at(&mut self, generation: u64, bar: SearchUi, wheel: bool) -> Result<(), String> {
        let padding = self.scroll_padding;
        self.copy = Some(Copy::at(&mut self.terminal, generation, padding, bar, wheel)?);
        Ok(())
    }

    /// Leave copy mode, and close the pickers shown over it.
    fn close_copy_mode(&mut self) {
        self.pages.apply(Outcome::Close);
        self.end_copy_view();
    }

    /// Leave copy mode, the search bar and quick select, back to live
    /// output, and let go of the copy, or of waiting for it: one that comes
    /// then is dropped. The pickers that read it are closed first
    /// (`close_copy_mode`).
    fn end_copy_view(&mut self) {
        self.waits = Waiting::default();
        self.quick_select = None;
        if self.copy.take().is_some() {
            self.terminal.context().request_repaint();
        }
        self.terminal.release_held();
    }

    fn handle_copy_keys(&mut self, ui: &egui::Ui, bindings: &crate::picker::config::Bindings) {
        let Some(copy) = &mut self.copy else {
            return;
        };
        let events = ui.input(|input| input.events.clone());
        let over = Over { hints: &mut self.quick_select, pages: &mut self.pages };
        let ended = copy.keys(&mut self.terminal, over, ui.ctx(), &events, bindings);
        self.copy_ended(ended);
    }

    /// Copy mode has ended, if it has: it goes, with what is over it.
    fn copy_ended(&mut self, ended: Option<Ended>) {
        if let Some(ended) = ended {
            self.close_copy_mode();
            self.finish(ended);
        }
    }

    /// A mode over the terminal has ended, and is gone: do what it ended
    /// with.
    fn finish(&mut self, ended: Ended) {
        match ended {
            Ended::Nothing => {}
            // Sent to the shell: back to live output.
            Ended::Text(text) => {
                self.close_copy_mode();
                self.terminal.paste(&text);
            }
            Ended::Action(action) => {
                let generation = self.terminal.held();
                self.pending_callback = Some(PendingCallback { action: *action, generation });
            }
            Ended::Cell(purpose, target) => self.pick(purpose, target),
        }
    }

    pub(super) fn search_active(&self) -> bool {
        self.copy.as_ref().map_or(self.waits.copy.as_ref().is_some_and(|wait| wait.bar.is_some()), Copy::searching)
    }

    /// Shows the search bar in `rect`, the status bar's free space: copy
    /// mode's, or the one opened while copy mode waits for the held copy.
    pub(super) fn show_search_bar(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        if let Some(copy) = &mut self.copy {
            let ended = copy.show_bar(&mut self.terminal, ctx, rect);
            return self.copy_ended(ended);
        }
        let pending = self.terminal.asked().is_some();
        let Some(wait) = &mut self.waits.copy else {
            return;
        };
        let Some(bar) = &mut wait.bar else {
            return;
        };
        let action = bar.show_bar(ctx, rect, pending, 0);
        if action.close {
            wait.bar = None;
        } else if action.accept {
            // A single-line TextEdit can surrender focus on Enter.
            bar.focus_requested = true;
        }
        if action.close || action.accept {
            ctx.request_repaint();
        }
    }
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

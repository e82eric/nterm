use super::copy::Copy;
use super::quick_select::Hints;
use super::surface::{Terminal, WAIT_SHOWN};

use crate::ghostty_ffi::SnapshotCell;
use nfm_egui::quick_select::Purpose as QuickSelectPurpose;
use super::pages::{Here, PickerOpen, Pages};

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

/// What is shown over copy mode, lent to it so that its keys can open
/// quick select or a page there, and do nothing else with them.
pub(super) struct Over<'a> {
    hints: &'a mut Option<Hints>,
    pages: &'a mut Pages,
}

impl Over<'_> {
    /// Open quick select of `definition` over the held copy `generation`,
    /// for `purpose`. False if its labels could not be shown.
    pub(super) fn hints(
        &mut self,
        terminal: &mut Terminal,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
        generation: u64,
        purpose: QuickSelectPurpose,
    ) -> bool {
        *self.hints = Hints::open(terminal, definition, generation, true, purpose);
        self.hints.is_some()
    }

    /// Show `page` alone over copy mode.
    pub(super) fn page(&mut self, page: crate::picker::Page) {
        self.pages.place(true, page);
    }
}

/// How a mode over the terminal ended, for the pane to finish: see `finish`.
pub(super) enum Ended {
    Nothing,
    /// Text for the shell.
    Text(String),
    /// A Lua action for the window to run, with the item chosen.
    Action(Box<crate::picker::CustomAction>),
    /// Land in copy mode at the cell, or yank the lines to it, as quick
    /// select does.
    Cell(QuickSelectPurpose, SnapshotCell),
    /// Land in copy mode at the cell of the held copy, which a picker over
    /// it chose: copy mode's own search stays.
    Land(u64, SnapshotCell),
    /// An action of the window's, which a picker row runs.
    App(crate::actions::AppAction),
}

pub(super) struct PaneController {
    pub(super) workspace_bounds: Option<egui::Rect>,
    /// The terminal the pane shows, under whatever is shown over it.
    terminal: Terminal,
    active: bool,
    /// Copy mode, while it is on and has the held copy.
    copy: Option<Copy>,
    /// How many rows copy mode keeps between its cursor and the edge.
    scroll_padding: u32,
    quick_select: Option<Hints>,

    pages: Pages,
    /// A picker or quick select action for the window to run, which the pane
    /// cannot: the action may ask for things only the window has. With it go
    /// the snapshot generation, which is held until it is done, and
    /// whether running it ends the picker: an accepted result does, unless
    /// the action shows a page or another picker, and a key's action or an
    /// argument's text does not.
    pub(super) pending_callback: Option<PendingCallback>,
    /// What its Lua functions asked for that answers later.
    later: super::later::Laters,
}

/// What is on top of the pane: see `top`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Top {
    Picker,
    /// Quick select's hints.
    Hints,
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

impl PaneController {
    pub(super) fn new(terminal: Terminal) -> Self {
        Self {
            pages: Pages::new(&terminal),
            workspace_bounds: None,
            terminal,
            active: false,
            copy: None,
            scroll_padding: 0,
            quick_select: None,
            pending_callback: None,
            later: Default::default(),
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
        self.pages.refresh_font(ctx, &self.terminal);
    }

    /// Close what is shown over the terminal, and hand the terminal back,
    /// to be destroyed after the frame whose paint may still draw it.
    pub(super) fn close(mut self) -> Terminal {
        self.pages.close();
        self.cancel_quick_select();
        self.close_copy_mode();
        self.terminal
    }

    pub(super) fn set_active(&mut self, ctx: &egui::Context, active: bool, window_focused: bool) {
        if self.active != active {
            if !active && (self.search_active() || !self.pages.is_empty()) {
                ctx.memory_mut(|memory| {
                    if let Some(id) = memory.focused() {
                        memory.surrender_focus(id);
                    }
                });
            }
            if active
                && let Some(copy) = &mut self.copy
            {
                copy.focus();
            }
            self.active = active;
        }
        self.terminal.set_focus(active && window_focused);
    }

    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) -> bool {
        // Resize the live surface, then coordinate frozen-terminal reflow.
        // Readers are stopped before any frozen pages change.
        let resized = self.terminal.resize(rect, scale);
        if resized
            && let Err(error) = self.resize_snapshot()
        {
            self.pages.close();
            self.quick_select = None;
            self.close_copy_mode();
            self.terminal.show_error("Snapshot resize failed", error);
        }
        resized
    }

    pub(super) fn update_modes(&mut self, ctx: &egui::Context) {
        // Font/scale changes can alter the native grid without changing pane pixels.
        if let Err(error) = self.resize_snapshot() {
            self.pages.close();
            self.quick_select = None;
            self.close_copy_mode();
            self.terminal.show_error("Snapshot resize failed", error);
        }
        self.copy_frame();
        self.hints_frame();
        // Native code invalidates decorations when their presentation changes,
        // including a reflow that leaves the viewport at the same row.
        self.refresh_decorations();
        // What nothing reads any more is let go: a quick select left while
        // it waited, or why the copy could not be had once all have been told.
        self.settle_snapshot();
        // The held copy waited for is said to be once it has been for long
        // enough: see `status`.
        if let Some(left) = self.terminal.waited().and_then(|waited| WAIT_SHOWN.checked_sub(waited)) {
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
        if let Some(drawn) = self.quick_select.as_ref().and_then(|quick| quick.draw(&self.terminal)) {
            drawn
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
            self.enter_copy_mode(None, true);
            if self.terminal.asked().is_some() {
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

    pub(super) fn status<'a>(&'a self, command_label: &'a str) -> PaneStatus<'a> {
        let copy = self.copy.as_ref().map(Copy::status);
        let hints = self.quick_select.as_ref().map(Hints::status);
        let label = if let Some(label) = self.pages.label() {
            label
        } else if let Some((label, _)) = &hints {
            label
        } else if let Some((label, _)) = &copy {
            label
        } else {
            command_label
        };
        let accented = self.copy.is_some() || self.quick_select.is_some();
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
        let detail = hints
            .and_then(|(_, status)| status)
            .or_else(|| match self.terminal.waited() {
                // Nothing at first: a copy that comes soon shows nothing of
                // the wait. The search bar shows its own.
                Some(waited) if self.snapshot_read() => {
                    (waited >= WAIT_SHOWN).then(|| "waiting for history…".to_owned())
                }
                _ => copy.and_then(|(_, cursor)| cursor),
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
        let lua = &mut self.pending_callback;
        let ended = self.pages.show(ui, &mut self.terminal, bounds, self.workspace_bounds, bindings, lua);
        let action = ended.and_then(|ended| self.finish(ended));
        match top {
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
        let ended = quick.keys(&mut self.terminal, ui.ctx(), &events);
        self.hints_ended(ended);
    }

    /// Quick select has ended, if it has: it goes.
    fn hints_ended(&mut self, ended: Option<Ended>) {
        if let Some(ended) = ended {
            self.cancel_quick_select();
            self.finish(ended);
        }
    }

    /// Quick select waiting opens once the terminal has the held copy: see
    /// `Hints::frame`.
    fn hints_frame(&mut self) {
        let from_copy = self.copying();
        if let Some(quick) = &mut self.quick_select {
            let ended = quick.frame(&mut self.terminal, from_copy);
            self.hints_ended(ended);
        }
    }

    /// How a picker's text is sized to match this terminal's cells.
    pub(super) fn picker_typography(&mut self, ctx: &egui::Context) -> crate::picker::font::Typography {
        self.pages.typography(ctx, &self.terminal)
    }
    pub(super) fn show_background_overlays(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        self.pages.show_background(ctx, &mut self.terminal, bounds, self.workspace_bounds);
    }

    pub(super) fn open_picker(&mut self, entry: crate::picker::config::PickerEntry) {
        let here = self.opening_picker();
        self.pages.open(&mut self.terminal, entry, None, PickerOpen::Direct, &here);
    }

    /// A picker is about to open over the pane, over the held copy of the
    /// terminal if it reads it: a copy nothing reads any more is let go
    /// first. What the pane says of itself to it.
    fn opening_picker(&mut self) -> Here {
        self.settle_snapshot();
        self.here()
    }

    /// What the pane says of itself to a picker opening over it.
    fn here(&self) -> Here {
        Here {
            cursor_row: self.picker_cursor_row(),
            copy_line: self.copy.as_ref().and_then(|copy| copy.cursor_line(&self.terminal)).unwrap_or_default(),
            search: self.search_active(),
            quick_select: self.quick_select.is_some(),
        }
    }

    pub(super) fn action_context(&self) -> crate::actions::ActionContext {
        crate::actions::ActionContext {
            copying: self.copying(),
            picker: !self.pages.is_empty(),
            search: self.search_active(),
            quick_select: self.quick_select.is_some(),
            // The window's, which holds the command palette.
            palette: false,
        }
    }
    /// Whether copy mode is on: it has the held copy, or waits for it.
    pub(super) fn copying(&self) -> bool {
        self.copy.is_some()
    }
    pub(super) fn show_toasts(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        if self.terminal.runtime_issues() {
            self.pages.close();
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
            self.finish_lua(result, None, ctx);
        }
    }

    /// A Lua function has run for this pane, with `result`: do its commands.
    /// `picker`, the pickers it may show, is given when the picker's action
    /// pending here ran it; what only a picker may do refuses without one.
    /// When the pickers end is theirs to say: see `Pages::action_starts`. A
    /// send leaves copy mode once no picker page is open.
    pub(super) fn finish_lua(
        &mut self,
        result: Result<Vec<crate::lua_callbacks::Command>, String>,
        picker: Option<&crate::picker::config::Bindings>,
        ctx: &egui::Context,
    ) {
        use crate::lua_callbacks::Command;
        // An action that failed runs nothing.
        let commands = result.unwrap_or_else(|error| {
            let title = if picker.is_some() { "Picker action failed" } else { "Action failed" };
            self.terminal.show_error(title, error);
            Vec::new()
        });
        let accepted = self.pending_callback.as_ref().is_some_and(|callback| callback.action.accepted);
        let mut ending = self.pages.action_starts(picker.is_some() && accepted, &commands);
        let mut sent = false;
        for command in commands {
            let Some(command) = self.later.ask(command, Some(self.terminal.session()), ctx) else {
                continue;
            };
            match command {
                Command::Clipboard { .. } | Command::SendFile { .. } => {}
                // A picker in place of this one, or a page on top of it.
                command @ (Command::ReplacePicker { .. } | Command::PushPicker { .. }) => {
                    let here = self.opening_picker();
                    self.pages.open_from_action(&mut ending, &mut self.terminal, picker, command, &here);
                }
                Command::ClosePicker => {
                    self.pages.end();
                    if sent {
                        self.close_copy_mode();
                    }
                }
                Command::ShowToast {
                    title,
                    message,
                    duration_ms,
                } => self.terminal.toast(title, message, duration_ms),
                Command::Navigate(target) => {
                    if picker.is_none() {
                        continue;
                    }
                    let generation = self.pending_callback.as_ref().and_then(|callback| callback.generation);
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
                Command::Paste(text) => {
                    self.leave_for_send();
                    sent = true;
                    self.terminal.paste(&text);
                }
                Command::SendText(text) => {
                    self.leave_for_send();
                    sent = true;
                    self.terminal.type_text(&text);
                }
                Command::ReplacePrompt {
                    text,
                    before,
                    after,
                } => {
                    self.leave_for_send();
                    sent = true;
                    self.terminal.replace_prompt(&text, before, after);
                }
            }
        }
        self.pages.action_ends(ending);
        // The picker's action is done, and is let go.
        if picker.is_some() {
            self.pending_callback = None;
        } else {
            ctx.request_repaint();
        }
    }

    /// Text goes to the shell: copy mode is left once no picker page is open.
    fn leave_for_send(&mut self) {
        if self.pages.is_empty() {
            self.close_copy_mode();
        }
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
                // Outside copy mode, they enter it, and are done in it: see
                // `Copy::waiting`.
                AppAction::OpenSearch
                | AppAction::EnterCopyMode
                | AppAction::PreviousCommand
                | AppAction::NextCommand
                | AppAction::ScrollLineUp
                | AppAction::ScrollLineDown => {
                    let then = (!matches!(action, AppAction::EnterCopyMode)).then(|| action.clone());
                    self.enter_copy_mode(then, false);
                }
                _ => {}
            }
        }
        ctx.request_repaint();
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
        self.pages.end_closed(&mut self.terminal, ctx);
        while let Some(event) = self.terminal.session().request() {
            match event {
                Event::Note { title, message, duration_ms, error } => {
                    self.terminal.daemon_note(title, message, duration_ms, error);
                }
                // The pane's whole terminal, or the daemon's refusal to send it:
                // the terminal holds it, and what waits for it reads it there.
                Event::Snapshot { ask, bytes } => self.terminal.held_came(ask, Ok(bytes)),
                Event::Refused { ask, message } if self.terminal.asked() == Some(ask) => {
                    self.terminal.held_came(ask, Err(message));
                }
                // A picker the daemon runs, or what one waits for: it may open
                // over the held copy, as one the user opens does.
                event => {
                    let here = self.opening_picker();
                    self.pages.request(&mut self.terminal, ctx, event, &here, bindings, interactive);
                }
            }
        }
    }

    /// Copy mode over the held copy `generation`, for an accepted result to
    /// land in: started if it is not on. False, with a toast, if it could
    /// not be.
    fn land_in_copy(&mut self, generation: u64) -> bool {
        if self.copy.is_some() && self.terminal.held() == Some(generation) {
            return true;
        }
        match Copy::at(&mut self.terminal, generation, self.scroll_padding) {
            Ok(copy) => {
                self.copy = Some(copy);
                true
            }
            Err(why) => {
                self.terminal.show_error("Copy mode failed", why);
                false
            }
        }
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
        if self.quick_select.is_some() {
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
        // Over the live terminal, a picker still waited for is not wanted
        // now, and a copy nothing reads any more is let go before it waits.
        if self.copy.is_none() || self.terminal.held().is_none() {
            self.pages.forget_wait();
            self.settle_snapshot();
        }
        self.quick_select = Some(Hints::Waiting(definition));
        // It opens at once if the terminal has the copy already.
        self.hints_frame();
    }

    /// Leave quick select, or waiting for it: back to copy mode, with its
    /// cursor, if that is on.
    fn cancel_quick_select(&mut self) {
        if self.quick_select.take().is_none() {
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

    /// Enter copy mode, to do `then` once it has the held copy of the
    /// terminal; `wheel` if the wheel entered it: see `Copy::waiting`. A
    /// picker still waited for is not wanted now, and a copy nothing reads
    /// any more is let go before it waits; one held already starts it now.
    fn enter_copy_mode(&mut self, then: Option<crate::actions::AppAction>, wheel: bool) {
        self.pages.forget_wait();
        self.settle_snapshot();
        self.copy = Some(Copy::waiting(self.scroll_padding, then, wheel));
        self.copy_frame();
    }

    /// Whether anything reads the held copy, or waits for it: copy mode, a
    /// quick select, a page, or a Lua action from one of them.
    fn snapshot_read(&self) -> bool {
        self.copy.is_some()
            || self.quick_select.is_some()
            || self.pages.reads_copy()
            || self.pending_callback.as_ref().is_some_and(|callback| callback.generation.is_some())
    }

    /// Let go of the held copy, or of asking for it, once nothing reads it.
    pub(super) fn settle_snapshot(&mut self) {
        if !self.snapshot_read() {
            self.terminal.release_held();
        }
    }

    /// Leave copy mode, and close the pickers shown over it.
    fn close_copy_mode(&mut self) {
        self.pages.close();
        self.end_copy_view();
    }

    /// Leave copy mode, the search bar and quick select, back to live
    /// output, and let go of the copy, or of waiting for it: one that comes
    /// then is dropped. The pickers that read it are closed first
    /// (`close_copy_mode`).
    fn end_copy_view(&mut self) {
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

    /// Copy mode's frame: see `Copy::frame`. Its search results and yank
    /// pulse wait while a picker or hints cover it.
    fn copy_frame(&mut self) {
        let covered = !self.pages.is_empty() || self.quick_select.is_some();
        if let Some(copy) = &mut self.copy {
            let ended = copy.frame(&mut self.terminal, covered);
            self.copy_ended(ended);
        }
    }

    /// Copy mode has ended, if it has: it goes, with what is over it.
    fn copy_ended(&mut self, ended: Option<Ended>) {
        if let Some(ended) = ended {
            self.close_copy_mode();
            self.finish(ended);
        }
    }

    /// A mode over the terminal has ended, and is gone: do what it ended
    /// with. An action of the window's is the window's to do.
    fn finish(&mut self, ended: Ended) -> Option<crate::actions::AppAction> {
        match ended {
            Ended::Nothing => {}
            Ended::App(action) => return Some(action),
            // Sent to the shell, under the one rule for a send.
            Ended::Text(text) => {
                self.leave_for_send();
                self.terminal.paste(&text);
            }
            Ended::Action(action) => {
                let generation = self.terminal.held();
                self.pending_callback = Some(PendingCallback { action: *action, generation });
            }
            Ended::Cell(purpose, target) => self.pick(purpose, target),
            Ended::Land(generation, target) => self.accept_picker_cell(generation, target),
        }
        None
    }

    pub(super) fn search_active(&self) -> bool {
        self.copy.as_ref().is_some_and(Copy::searching)
    }

    /// Shows the search bar in `rect`, the status bar's free space: copy
    /// mode's, open or waiting for the held copy.
    pub(super) fn show_search_bar(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        if let Some(copy) = &mut self.copy {
            let ended = copy.show_bar(&mut self.terminal, ctx, rect);
            self.copy_ended(ended);
        }
    }

    /// Coordinate an in-place frozen-terminal resize without retaining its old pages.
    pub(super) fn resize_snapshot(&mut self) -> Result<(), String> {
        let Some(generation) = self.terminal.held() else {
            return Ok(());
        };
        let (columns, rows) = self.terminal.grid_size();
        let Some(before) = self.terminal.view(generation) else {
            return Err("Snapshot unavailable during resize".into());
        };
        if before.columns == u32::from(columns) && before.viewport_rows == u32::from(rows) {
            return Ok(());
        }
        // Every page that reads the snapshot gets ready, not only the one
        // showing; one still capturing it closes them all.
        if self.pages.prepare_resize() {
            self.pages.close();
            if !self.snapshot_read() {
                return Ok(());
            }
        }
        let mut cells = Vec::new();
        let anchors = match &mut self.copy {
            Some(copy) => copy.cells(&self.terminal, before.total_rows, &mut cells)?,
            None => None,
        };
        let purpose = self.quick_select.as_ref().and_then(Hints::origin).map(|origin| {
            let index = cells.len();
            cells.push(origin);
            index
        });
        // Ghostty carries every retained position through the reflow in place.
        if !self.terminal.reflow_held(&mut cells) {
            return Err("Unable to reflow snapshot".into());
        }
        let Some(view) = self.terminal.view(generation) else {
            return Err("Resized snapshot unavailable".into());
        };
        let origin = purpose.map(|index| cells[index]);
        self.quick_select = (self.quick_select.as_ref())
            .and_then(|quick| quick.resized(&self.terminal, view, origin));
        if let (Some(copy), Some(anchors)) = (&mut self.copy, anchors) {
            let hints = self.quick_select.is_some();
            copy.reflowed(&mut self.terminal, anchors, &cells, view, hints)?;
        }
        // What copy mode did not draw: the hints, or nothing.
        self.refresh_decorations();
        Ok(())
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

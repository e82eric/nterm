use super::copy::Copy;
use super::quick_select::QuickSelect;
use super::surface::{Terminal, WAIT_SHOWN};

use nfm_egui::copy_mode::CellPosition;
use nfm_egui::quick_select::Purpose as QuickSelectPurpose;
use super::pages::{Here, PickerOpen, Pages};

/// A Lua action for the window to run this frame. The window runs it, not
/// the pane, since the action can ask things of the window. It stays here
/// until it is done, and the held copy it reads with it: see
/// `held_read`.
#[derive(Clone)]
pub(super) struct PendingCallback {
    pub(super) action: crate::picker::CustomAction,
    /// The terminal snapshot the page it came from read, if any.
    pub(super) generation: Option<u64>,
}

/// What is shown over copy mode, lent to it so that its keys can open
/// quick select or a page there, and do nothing else with them.
pub(super) struct Over<'a> {
    quick_select: &'a mut Option<QuickSelect>,
    pages: &'a mut Pages,
}

impl Over<'_> {
    /// Open quick select of `definition` over the held copy `generation`,
    /// for `purpose`. False if its labels could not be shown.
    pub(super) fn quick_select(
        &mut self,
        terminal: &mut Terminal,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
        generation: u64,
        purpose: QuickSelectPurpose,
    ) -> bool {
        *self.quick_select = QuickSelect::open(terminal, definition, generation, true, purpose);
        self.quick_select.is_some()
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
    /// Yank the lines from the first cell to the second, which quick
    /// select chose in copy mode.
    YankLines(CellPosition, CellPosition),
    /// Land in copy mode at the cell of the held copy, which a picker or
    /// quick select over it chose: copy mode's own search stays.
    Land(u64, CellPosition),
    /// An action of the window's, which a picker row runs.
    App(crate::actions::AppAction),
}

pub(super) struct PaneController {
    pub(super) workspace_bounds: Option<egui::Rect>,
    /// The terminal the pane shows, under whatever is shown over it.
    terminal: Terminal,
    active: bool,
    /// Copy mode, while it is on or waits for the held copy.
    copy: Option<Copy>,
    /// How many rows copy mode keeps between its cursor and the edge.
    scroll_padding: u32,
    quick_select: Option<QuickSelect>,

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
    QuickSelect,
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

    pub(super) fn resize(&mut self, rect: egui::Rect, scale: f32) {
        // Resize what is drawn live, then lay the held copy out again.
        if self.terminal.resize(rect, scale) {
            self.resize_held();
        }
    }

    /// As `Terminal::before_frame`.
    pub(super) fn before_frame(&mut self) {
        self.terminal.before_frame();
    }

    pub(super) fn update_modes(&mut self, ctx: &egui::Context) {
        // Font/scale changes can alter the native grid without changing pane pixels.
        self.resize_held();
        self.copy_frame();
        self.quick_select_frame();
        // The held copy waited for is said to be once it has been for long
        // enough: see `status`.
        if self.held_read()
            && let Some(left) = self.terminal.waited().and_then(|waited| WAIT_SHOWN.checked_sub(waited))
        {
            ctx.request_repaint_after(left);
        }
    }

    /// Draw on the held copy what is shown over it, as its view is scrolled
    /// now: quick select's labels, or else copy mode, or else nothing.
    fn redraw(&mut self) {
        let terminal = &mut self.terminal;
        let drawn = self.quick_select.as_ref().is_some_and(|quick| quick.draw(terminal))
            || self.copy.as_ref().is_some_and(|copy| copy.draw(terminal));
        if !drawn {
            terminal.mark_held(Default::default());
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
            self.terminal.end_composing();
            return;
        }
        // The window has no history for the wheel to scroll. Wheel-up enters
        // copy mode on the daemon's instead, and the scroll below moves that
        // once the daemon has sent it. Turns of the wheel meanwhile reach nothing,
        // the one that entered it included: see `handle_input`.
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
        if self.terminal.forward(ui, rect, keyboard_blocked) {
            self.redraw();
            if let Some(copy) = &self.copy {
                let ended = copy.wheeled(&self.terminal, wheel);
                self.copy_ended(ended);
            }
        }
    }

    pub(super) fn status<'a>(&'a self, command_label: &'a str) -> PaneStatus<'a> {
        let copy = self.copy.as_ref().map(Copy::status);
        let quick_select = self.quick_select.as_ref().map(QuickSelect::status);
        let label = if let Some(label) = self.pages.label() {
            label
        } else if let Some((label, _)) = &quick_select {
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
        let detail = quick_select
            .and_then(|(_, status)| status)
            .or_else(|| match self.terminal.waited() {
                // Nothing at first: a copy that comes soon shows nothing of
                // the wait. The search bar shows its own.
                Some(waited) if self.held_read() => {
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
        painter_factory: &crate::grid::PainterFactory,
        bounds: egui::Rect,
        bindings: &crate::picker::config::Bindings,
    ) -> PaneInput {
        self.scroll_padding = bindings.cursor_scroll_padding;
        let top = self.top();
        let lua = &mut self.pending_callback;
        let ended = self.pages.show(ui, painter_factory, &mut self.terminal, bounds, self.workspace_bounds, bindings, lua);
        let action = ended.and_then(|ended| self.finish(ended));
        match top {
            Top::QuickSelect => self.handle_quick_select_keys(ui),
            Top::Copy => self.handle_copy_keys(ui, bindings),
            Top::Picker | Top::Shell => {}
        }
        PaneInput {
            keyboard_blocked: top != Top::Shell,
            // Nor clicks or turns of the wheel, which a picker or the hints
            // take, and which, while the held copy is waited for, have
            // nothing to go to.
            suppress_forward: matches!(top, Top::Picker | Top::QuickSelect) || self.terminal.asked().is_some(),
            action,
        }
    }

    /// What is on top of the pane now, which its keys go to.
    fn top(&self) -> Top {
        if !self.pages.is_empty() {
            Top::Picker
        } else if self.quick_select.is_some() {
            Top::QuickSelect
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
        self.quick_select_ended(ended);
    }

    /// Quick select has ended, if it has: it goes.
    fn quick_select_ended(&mut self, ended: Option<Ended>) {
        if let Some(ended) = ended {
            self.cancel_quick_select();
            self.finish(ended);
        }
    }

    /// Quick select waiting opens once the terminal has the held copy: see
    /// `QuickSelect::frame`.
    fn quick_select_frame(&mut self) {
        let from_copy = self.copying();
        if let Some(quick) = &mut self.quick_select {
            let ended = quick.frame(&mut self.terminal, from_copy);
            self.quick_select_ended(ended);
        }
    }

    /// How a picker's text is sized to match this terminal's cells.
    pub(super) fn picker_typography(&mut self, ctx: &egui::Context) -> crate::picker::font::Typography {
        self.pages.typography(ctx, &self.terminal)
    }
    pub(super) fn show_background_overlays(&mut self, ctx: &egui::Context, painter_factory: &crate::grid::PainterFactory, bounds: egui::Rect) {
        self.pages.show_background(ctx, painter_factory, &mut self.terminal, bounds, self.workspace_bounds);
    }

    pub(super) fn open_picker(&mut self, entry: crate::picker::config::PickerEntry) {
        self.open_page(entry, None, PickerOpen::Direct);
    }

    /// Open the picker of `entry` over the pane, as `open` says, with what
    /// was asked of it. False, and why is said, if it could not.
    pub(super) fn open_page(
        &mut self,
        entry: crate::picker::config::PickerEntry,
        params: Option<std::collections::BTreeMap<String, String>>,
        open: PickerOpen,
    ) -> bool {
        let here = self.opening_picker();
        self.pages.open(&mut self.terminal, entry, params, open, &here)
    }

    /// A picker is about to open over the pane, over the held copy of the
    /// terminal if it reads it: a copy nothing reads any more is let go
    /// first. What the pane says of itself to it.
    fn opening_picker(&mut self) -> Here {
        self.settle_held();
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

    /// As `Terminal::selected_text`, or what copy mode has selected.
    pub(super) fn selected_text(&mut self) -> Option<String> {
        if let Some(copy) = &self.copy {
            return copy.selected_text(&mut self.terminal);
        }
        self.terminal.selected_text()
    }

    /// Take the first `count` events of the pass, which came before a shortcut
    /// of the window's, if they are for the shell.
    pub(super) fn typed_before(&mut self, count: usize, ui: &egui::Ui) {
        if count > 0 && self.top() == Top::Shell && !ui.ctx().egui_wants_keyboard_input() {
            let events: Vec<_> = ui.input_mut(|input| input.events.drain(..count).collect());
            self.terminal.typed_before(&events, ui);
        }
    }

    /// Take what was typed here while a Lua function waited, if it is for the
    /// shell.
    pub(super) fn typed_meanwhile(&mut self, events: &[egui::Event], ui: &egui::Ui) {
        if self.top() == Top::Shell {
            self.terminal.typed_before(events, ui);
        }
    }

    /// The Lua functions of this pane whose answers have come, or have
    /// waited too long, each called: what it asked for is the window's to
    /// do. Each frame.
    pub(super) fn laters_answered(&mut self) -> Vec<Result<Vec<crate::lua_callbacks::Command>, String>> {
        self.later.answered().into_iter().map(|(then, answer)| answer.call(then)).collect()
    }

    /// Start what `command` asks, if it is one that answers later;
    /// otherwise give it back.
    pub(super) fn ask_later(
        &mut self,
        command: crate::lua_callbacks::Command,
        ctx: &egui::Context,
    ) -> Option<crate::lua_callbacks::Command> {
        self.later.ask(command, Some(self.terminal.session()), ctx)
    }

    /// Whether a picker or a page is open over the pane.
    pub(super) fn has_pages(&self) -> bool {
        !self.pages.is_empty()
    }

    /// Close the picker and the pages beneath it: the pane is where it was
    /// when they opened, in copy mode if they opened over it.
    pub(super) fn end_pages(&mut self) {
        self.pages.end();
    }

    /// Close them, and leave copy mode and what else is over the terminal:
    /// the pane is at its shell.
    pub(super) fn return_to_shell(&mut self) {
        self.pages.end();
        self.close_copy_mode();
    }

    /// Send what `command` says to the shell, and nothing else: what is
    /// over the terminal stays as it is.
    pub(super) fn send(&mut self, command: crate::lua_callbacks::Command) {
        use crate::lua_callbacks::Command;
        match command {
            Command::Paste(text) => self.terminal.paste(&text),
            Command::SendText(text) => self.terminal.type_text(&text),
            Command::ReplacePrompt { text, before, after } => self.terminal.replace_prompt(&text, before, after),
            _ => {}
        }
    }

    /// Land in copy mode at `target` of the held copy `generation`, which
    /// a picker's action read; it says so if that copy is held no more.
    pub(super) fn navigate(&mut self, generation: Option<u64>, target: CellPosition) {
        match generation.filter(|generation| self.terminal.held() == Some(*generation)) {
            Some(generation) => self.land_in_copy(generation, target),
            None => self.terminal.show_error(
                "Picker navigation failed",
                "The saved terminal view has expired. Open the picker again.".into(),
            ),
        }
    }

    pub(super) fn show_error(&mut self, title: &str, error: String) {
        self.terminal.show_error(title, error);
    }

    pub(super) fn toast(&mut self, title: String, message: String, duration_ms: u64) {
        self.terminal.toast(title, message, duration_ms);
    }

    pub(super) fn execute_action(
        &mut self,
        action: &crate::actions::AppAction,
        ctx: &egui::Context,
    ) {
        use crate::actions::AppAction;
        if matches!(action, AppAction::ExitCopyMode) {
            self.close_copy_mode();
        } else if matches!(action, AppAction::ResumePicker) {
            // Over the held copy too, as a picker the user opens is.
            let here = self.opening_picker();
            self.pages.resume(&mut self.terminal, &here);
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
                Event::Note(note) => self.terminal.daemon_note(note),
                // The pane's whole terminal, or the daemon's refusal to send it:
                // the terminal holds it, and what waits for it reads it there.
                Event::History { ask, rows } => self.held_came(ask, Ok(rows)),
                Event::Refused { ask, message } if self.terminal.asked() == Some(ask) => {
                    self.held_came(ask, Err(message));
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

    /// What waits for the held copy starts now, and not in the next pass, so
    /// that the first picture of the copy has it.
    fn held_came(&mut self, ask: u64, rows: Result<crate::terminal::rows::HeldRows, String>) {
        self.terminal.held_came(ask, rows);
        self.copy_frame();
        self.quick_select_frame();
    }

    /// Land in copy mode at `target`, which a picker or quick select chose,
    /// over the held copy `generation`: copy mode starts over it if it is
    /// not on, or says why it could not.
    fn land_in_copy(&mut self, generation: u64, target: CellPosition) {
        if self.copy.is_none() || self.terminal.held() != Some(generation) {
            match Copy::at(&mut self.terminal, generation, self.scroll_padding) {
                Ok(copy) => self.copy = Some(copy),
                Err(why) => return self.terminal.show_error("Copy mode failed", why),
            }
        }
        let ended = self.copy.as_mut().and_then(|copy| copy.land(&mut self.terminal, target));
        self.copy_ended(ended);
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
            self.settle_held();
        }
        self.quick_select = Some(QuickSelect::Waiting(definition));
        // It opens at once if the terminal has the copy already.
        self.quick_select_frame();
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

    /// Yank the lines from `origin` to `target`, which quick select chose
    /// over copy mode, whose Shift+Y opened it.
    fn yank_lines(&mut self, origin: CellPosition, target: CellPosition) {
        let ended = self.copy.as_mut().and_then(|copy| copy.yank_lines(&mut self.terminal, origin, target));
        self.copy_ended(ended);
    }

    /// Enter copy mode, to do `then` once it has the held copy of the
    /// terminal; `wheel` if the wheel entered it: see `Copy::waiting`. A
    /// picker still waited for is not wanted now, and a copy nothing reads
    /// any more is let go before it waits; one held already starts it now.
    fn enter_copy_mode(&mut self, then: Option<crate::actions::AppAction>, wheel: bool) {
        self.pages.forget_wait();
        self.settle_held();
        self.copy = Some(Copy::waiting(self.scroll_padding, then, wheel));
        self.copy_frame();
    }

    /// Whether anything reads the held copy, or waits for it: copy mode, a
    /// quick select, a page, or a Lua action from one of them.
    fn held_read(&self) -> bool {
        self.copy.is_some()
            || self.quick_select.is_some()
            || self.pages.reads_copy()
            || self.pending_callback.as_ref().is_some_and(|callback| callback.generation.is_some())
    }

    /// Let go of the held copy, or of asking for it, once nothing reads it.
    fn settle_held(&mut self) {
        if !self.held_read() {
            self.terminal.release_held();
        }
    }

    /// The last of a pass: nothing changes what the pane shows after it. A
    /// held copy that nothing reads any more is let go, and one that something
    /// does is drawn as it is now.
    pub(super) fn end_pass(&mut self) {
        self.settle_held();
        self.terminal.draw_held();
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
        let over = Over { quick_select: &mut self.quick_select, pages: &mut self.pages };
        let ended = copy.keys(&mut self.terminal, over, ui.ctx(), bindings);
        if ended.is_some() {
            self.copy_ended(ended);
            // The shell has what was typed after that.
            self.typed_before(ui.input(|input| input.events.len()), ui);
        }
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
            // Sent to the shell, and the pane goes back to it.
            Ended::Text(text) => {
                self.return_to_shell();
                self.terminal.paste(&text);
            }
            Ended::Action(action) => {
                let generation = self.terminal.held();
                self.pending_callback = Some(PendingCallback { action: *action, generation });
            }
            Ended::YankLines(origin, target) => self.yank_lines(origin, target),
            Ended::Land(generation, target) => self.land_in_copy(generation, target),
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

    /// Lay the held copy out again if the terminal has another size, with
    /// what is shown over it.
    fn resize_held(&mut self) {
        let Some(generation) = self.terminal.held() else { return };
        let (columns, rows) = self.terminal.grid_size();
        if (self.terminal.view(generation))
            .is_some_and(|view| (view.columns, view.viewport_rows) == (columns.into(), rows.into()))
        {
            return;
        }
        if let Err(error) = self.reflow_held(generation) {
            self.pages.close();
            self.quick_select = None;
            self.close_copy_mode();
            self.terminal.show_error("Snapshot resize failed", error);
        }
    }

    fn reflow_held(&mut self, generation: u64) -> Result<(), String> {
        let mut cells = Vec::new();
        let anchors = match (&mut self.copy, self.terminal.rows(generation)) {
            (Some(copy), Some(rows)) => copy.cells(rows, &mut cells)?,
            _ => None,
        };
        let purpose = self.quick_select.as_ref().and_then(QuickSelect::origin).map(|origin| {
            let index = cells.len();
            cells.push(origin);
            index
        });
        self.terminal.reflow_held(&mut cells);
        if let Some(held) = self.terminal.held_copy() {
            self.pages.reflowed(held);
        }
        let view = self.terminal.view(generation).expect("the held copy");
        let origin = purpose.map(|index| cells[index]);
        self.quick_select = (self.quick_select.as_ref())
            .and_then(|quick| quick.resized(&self.terminal, view, origin));
        if let (Some(copy), Some(anchors)) = (&mut self.copy, anchors) {
            let hints = self.quick_select.is_some();
            copy.reflowed(&mut self.terminal, anchors, &cells, view, hints)?;
        }
        self.redraw();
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

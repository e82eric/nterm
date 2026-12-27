use super::copy::Copy;
use super::quick_select::QuickSelect;
use super::surface::{Terminal, WAIT_SHOWN};
use nterm_session::copying::{Copying, Said, Start};

use crate::config::quick_selects::Definitions;
use nfm_egui::copy_mode::CellPosition;
use super::pages::{Here, PickerOpen, Pages};

/// A Lua action for the window to run this frame. The window runs it, not
/// the pane, since the action can ask things of the window. It stays here
/// until it is done, and the copy of the rows that it is of with it: see
/// `copy_read`.
#[derive(Clone)]
pub(super) struct PendingCallback {
    pub(super) action: crate::picker::CustomAction,
    /// The number of the copy that the page it came from read, if any.
    pub(super) generation: Option<u64>,
}

/// How a mode over the terminal ended, for the pane to finish: see `finish`.
pub(super) enum Ended {
    Nothing,
    /// Text for the shell.
    Text(String),
    /// A Lua action for the window to run, with the item chosen.
    Action(Box<crate::picker::CustomAction>),
    /// Yank the lines to this cell, which quick select chose in copy mode.
    YankLines(CellPosition),
    /// Land in copy mode at the cell of the copy with this number, which a
    /// picker or quick select over it chose: copy mode's own search stays.
    Land(u64, CellPosition),
    /// An action of the window's, which a picker row runs.
    App(crate::actions::AppAction),
}

pub(super) struct PaneController {
    pub(super) workspace_bounds: Option<egui::Rect>,
    /// The terminal the pane shows, under whatever is shown over it.
    terminal: Terminal,
    active: bool,
    /// Copy mode, while it is on or is waited for.
    copy: Option<Copy>,
    /// How many rows copy mode keeps between its cursor and the edge.
    scroll_padding: u32,
    quick_selects: Definitions,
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
            quick_selects: Definitions::default(),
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
        if self.terminal.resize(rect, scale) {
            self.fit_copy();
        }
    }

    /// As `Terminal::before_frame`.
    pub(super) fn before_frame(&mut self) {
        self.terminal.before_frame();
    }

    pub(super) fn update_modes(&mut self, ctx: &egui::Context) {
        // Font/scale changes can alter the native grid without changing pane pixels.
        self.fit_copy();
        // The copy waited for is said to be once it has been for long enough:
        // see `status`.
        if let Some(left) = self.terminal.waited().and_then(|waited| WAIT_SHOWN.checked_sub(waited)) {
            ctx.request_repaint_after(left);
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
        // copy mode on the daemon's instead, and those after it scroll that.
        if wheel_over(ui, rect) > 0.0 && !self.copying() && self.terminal.wheel_wants_history() {
            self.enter_copy_mode(None, true);
            return;
        }
        self.terminal.forward(ui, rect, keyboard_blocked, !keyboard_blocked && self.copying());
    }

    pub(super) fn status<'a>(&'a self, command_label: &'a str) -> PaneStatus<'a> {
        let copy = self.copy.as_ref().map(|copy| copy.status(&self.terminal));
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
            .or_else(|| copy.and_then(|(_, cursor)| cursor))
            // Nothing at first: a copy that comes soon shows nothing of the
            // wait. The search bar shows its own.
            .or_else(|| self.terminal.waited().filter(|waited| *waited >= WAIT_SHOWN).map(|_| "waiting for history…".to_owned()));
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
        self.quick_selects = bindings.quick_selects.clone();
        let top = self.top();
        let lua = &mut self.pending_callback;
        let ended = self.pages.show(ui, painter_factory, &mut self.terminal, bounds, self.workspace_bounds, bindings, lua);
        let action = ended.and_then(|ended| self.finish(ended));
        if top == Top::QuickSelect {
            self.handle_quick_select_keys(ui);
        }
        PaneInput {
            // The search bar has them while it is open.
            keyboard_blocked: !matches!(top, Top::Copy | Top::Shell) || self.search_active(),
            // Nor clicks or turns of the wheel, which a picker or the hints
            // take.
            suppress_forward: matches!(top, Top::Picker | Top::QuickSelect),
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
        let Some(ended) = ended else { return };
        // Yanking lines is what the daemon's hints are for, and ends them.
        if !matches!(ended, Ended::YankLines(_)) {
            self.terminal.copying(Copying::CloseHints);
        }
        self.quick_select = None;
        self.terminal.context().request_repaint();
        self.finish(ended);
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

    /// A picker is about to open over the pane, over the copy of its rows if it
    /// reads that: one nothing reads any more is let go first. What the pane says of itself to it.
    fn opening_picker(&mut self) -> Here {
        self.settle_copy();
        self.here()
    }

    /// What the pane says of itself to a picker opening over it.
    fn here(&self) -> Here {
        Here {
            cursor_row: self.picker_cursor_row(),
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
    /// Whether copy mode is on, or is waited for.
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
        self.terminal.selected_text()
    }

    /// Take the first `count` events of the pass, which came before a shortcut
    /// of the window's, if they are for the shell or copy mode.
    pub(super) fn typed_before(&mut self, count: usize, ui: &egui::Ui) {
        if count > 0 && self.has_keys() && (self.copying() || !ui.ctx().egui_wants_keyboard_input()) {
            let events: Vec<_> = ui.input_mut(|input| input.events.drain(..count).collect());
            self.terminal.typed_before(&events, ui, self.copy.is_some());
        }
    }

    /// Take what was typed here while a Lua function waited, if it is for the
    /// shell or copy mode.
    pub(super) fn typed_meanwhile(&mut self, events: &[egui::Event], ui: &egui::Ui) {
        if self.has_keys() {
            self.terminal.typed_before(events, ui, self.copy.is_some());
        }
    }

    /// Whether what is typed is for the shell, or copy mode, and nothing over
    /// those.
    fn has_keys(&self) -> bool {
        matches!(self.top(), Top::Shell | Top::Copy) && !self.search_active()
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

    /// Land in copy mode at `target` of the copy with the number `generation`,
    /// which a picker's action read; it says so if there is another now.
    pub(super) fn navigate(&mut self, generation: Option<u64>, target: CellPosition) {
        match generation.filter(|generation| self.is_kept(*generation)) {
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
            // Over the copy too, as a picker the user opens is.
            let here = self.opening_picker();
            self.pages.resume(&mut self.terminal, &here);
        } else if let Some(copy) = &mut self.copy {
            copy.action(&mut self.terminal, action);
        } else {
            match action {
                // Outside copy mode, they enter it, and are done in it.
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
                Event::Copying { copy, said } if self.terminal.kept() == Some(copy) => {
                    self.said(ctx, said, bindings, interactive);
                }
                Event::Copying { .. } => {}
                // The pane's rows for its pickers, or the daemon's refusal to
                // send them.
                Event::History { ask, rows } => self.terminal.held_came(ask, Ok(rows)),
                Event::Refused { ask, message } if self.terminal.asked() == Some(ask) => {
                    self.terminal.held_came(ask, Err(message));
                }
                // A picker the daemon runs, or what one waits for: it may open
                // over the copy, as one the user opens does.
                event => {
                    let here = self.opening_picker();
                    self.pages.request(&mut self.terminal, ctx, event, &here, bindings, interactive);
                }
            }
        }
    }

    /// The daemon says something of the copy it keeps for this pane. What a key
    /// opened, if nothing else is over copy mode by now, has what was typed
    /// after that key.
    fn said(&mut self, ctx: &egui::Context, said: Said, bindings: &crate::picker::config::Bindings, interactive: bool) {
        ctx.request_repaint();
        let free = self.top() == Top::Copy && !self.search_active();
        let typed = match said {
            Said::Ended => {
                self.terminal.gone();
                return self.close_copy_mode();
            }
            Said::NoHints => return self.quick_select = None,
            Said::Hints(hints) => {
                let typed = hints.typed;
                if typed.is_some() && free {
                    self.quick_select = Some(QuickSelect::opened(bindings.quick_selects.words.clone()));
                }
                match &mut self.quick_select {
                    Some(quick) if typed.is_none() || free => quick.take(&self.terminal, hints),
                    _ if typed.is_some() => self.terminal.copying(Copying::CloseHints),
                    _ => {}
                }
                let Some(typed) = typed else { return };
                typed
            }
            Said::Search { typed, backward } => {
                if let Some(copy) = self.copy.as_mut().filter(|_| free) {
                    copy.open_search(&mut self.terminal, backward);
                }
                typed
            }
            Said::Split { typed, row, rows } => {
                if free {
                    match crate::picker::Picker::start_line_split(rows, row, ctx.clone(), bindings.builtin_pickers) {
                        Ok(picker) => self.pages.place(true, picker),
                        Err(error) => self.terminal.show_error("Could not split this line", error),
                    }
                }
                typed
            }
        };
        self.terminal.copying(Copying::TakenUp);
        if free && interactive {
            let after = self.terminal.typed_after(typed);
            ctx.input_mut(|input| drop(input.events.splice(0..0, after)));
        }
    }

    fn is_kept(&self, number: u64) -> bool {
        self.terminal.kept().is_some_and(|kept| u64::from(kept) == number)
    }

    /// Land in copy mode at `target`, which a picker or quick select chose, of
    /// the copy with the number `generation`: copy mode starts on that if it is
    /// not on.
    fn land_in_copy(&mut self, generation: u64, target: CellPosition) {
        if !self.is_kept(generation) {
            return;
        }
        if self.copy.is_none() {
            self.start_copy(None, false);
        }
        self.terminal.copying(Copying::Land(target));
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

    /// Open quick select over the copy of the pane's rows: copy mode's, or, over
    /// the live terminal, one made for it alone.
    fn open_quick_select(
        &mut self,
        definition: std::rc::Rc<crate::config::quick_selects::Definition>,
    ) {
        // Over the live terminal, a picker still waited for is not wanted
        // now, and a copy nothing reads any more is let go.
        if self.copy.is_none() {
            self.pages.forget_wait();
            self.settle_copy();
        }
        self.quick_select = Some(QuickSelect::open(&mut self.terminal, definition));
    }

    /// Leave quick select: back to copy mode, with its cursor, if that is on.
    fn cancel_quick_select(&mut self) {
        if self.quick_select.is_some() {
            self.quick_select_ended(Some(Ended::Nothing));
        }
    }

    /// Enter copy mode, which then does `then`; `wheel` if the wheel entered it.
    /// A picker still waited for is not wanted now, and a copy nothing reads any
    /// more is let go before another is made.
    fn enter_copy_mode(&mut self, then: Option<crate::actions::AppAction>, wheel: bool) {
        self.pages.forget_wait();
        self.settle_copy();
        self.start_copy(then.as_ref(), wheel);
    }

    /// Start copy mode on the copy there is, or a new one.
    fn start_copy(&mut self, then: Option<&crate::actions::AppAction>, wheel: bool) {
        let words = self.quick_selects.words.patterns.iter().map(|pattern| pattern.as_str().to_owned()).collect();
        let start = Start { wheel, padding: self.scroll_padding, words };
        self.copy = Some(Copy::start(&mut self.terminal, start, then));
    }

    /// Whether anything reads the copy of the pane's rows, or waits for it: copy
    /// mode, a quick select, a page, or a Lua action from one of them.
    fn copy_read(&self) -> bool {
        self.copy.is_some()
            || self.quick_select.is_some()
            || self.pages.reads_copy()
            || self.pending_callback.as_ref().is_some_and(|callback| callback.generation.is_some())
    }

    /// Let go of the copy once nothing reads it.
    fn settle_copy(&mut self) {
        if !self.copy_read() {
            self.terminal.release_held();
            self.terminal.let_go();
        }
    }

    /// The last of a pass: nothing changes what the pane shows after it.
    pub(super) fn end_pass(&mut self) {
        self.settle_copy();
    }

    /// Leave copy mode, the search bar and quick select, back to live output,
    /// and close the pickers shown over it.
    fn close_copy_mode(&mut self) {
        self.pages.close();
        self.quick_select = None;
        if self.copy.take().is_some() {
            self.terminal.context().request_repaint();
        }
        self.terminal.release_held();
        self.terminal.let_go();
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
                let generation = self.terminal.kept().map(u64::from);
                self.pending_callback = Some(PendingCallback { action: *action, generation });
            }
            Ended::YankLines(target) => self.terminal.copying(Copying::YankTo(target)),
            Ended::Land(generation, target) => self.land_in_copy(generation, target),
        }
        None
    }

    pub(super) fn search_active(&self) -> bool {
        self.copy.as_ref().is_some_and(Copy::searching)
    }

    /// Shows the search bar in `rect`, the status bar's free space: copy
    /// mode's.
    pub(super) fn show_search_bar(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        if let Some(copy) = &mut self.copy {
            copy.show_bar(&mut self.terminal, ctx, rect);
        }
    }

    /// Have the copy laid out for the pane as large as it is now.
    fn fit_copy(&mut self) {
        self.terminal.fit_copy();
        if self.terminal.fit_held()
            && let Some(held) = self.terminal.held_copy()
        {
            self.pages.reflowed(held);
        }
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

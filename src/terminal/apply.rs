//! What a Lua function asked of `app`, done: the one place it is done,
//! whichever pages its picker was a page of and whether or not there is a
//! pane.
//!
//! A run has a host, the pages its picker commands act on, and a subject,
//! the pane its text goes to. They are not the same thing: a page of the
//! window's has the active pane for its subject, or none in a window with
//! no workspace. What is said of the run, its error and its toasts, is said
//! on the subject, or else on the window.

use super::stack::{Around, Ending, PickerOpen};
use super::workspace::PaneAt;
use super::TerminalView;
use crate::lua_callbacks::Command;

/// The pages a run's picker commands act on.
#[derive(Clone, Copy)]
pub(super) enum Host {
    /// Those over a pane.
    Pane(PaneAt),
    /// The window's own.
    Window,
}

/// A Lua function that is called for, with what is selected at a pane.
pub(super) enum Call {
    /// A key's, or a row's of the command palette, where a pane is active.
    Action { callback: std::rc::Rc<crate::lua_callbacks::Callback>, origin: Option<PaneAt> },
    /// The one that the pane keeps: see `PendingCallback`.
    Picker(PaneAt),
    /// Of a page of the window's own.
    Window { action: crate::picker::CustomAction, subject: Option<PaneAt> },
}

impl Call {
    fn pane(&self) -> Option<PaneAt> {
        match self {
            Self::Action { origin, .. } => *origin,
            Self::Picker(at) => Some(*at),
            Self::Window { subject, .. } => *subject,
        }
    }
}

/// What ran the function, which says what it may ask for.
pub(super) enum Origin {
    /// A page's action: `accepted` if for a result the page accepted,
    /// which ends the pages unless the action shows another. With the
    /// terminal snapshot the page read, if it read one.
    Page { accepted: bool, generation: Option<u64> },
    /// A key, or a row of the command palette.
    Action,
    /// The answer to what an earlier run asked for.
    Later,
}

/// Why what needs a pane is not done where there was none.
const NO_PANE: &str = "There is no pane here: paste, send_text, replace_prompt and navigate need one";

impl TerminalView {
    /// A Lua function has run, with `result`: do its commands, on `host`
    /// and to `subject`. With no subject, what needs a pane is refused and
    /// said to be. A subject that has gone since is another matter: what
    /// was for it goes with it, and nothing is said.
    pub(super) fn apply_lua(
        &mut self,
        host: Host,
        subject: Option<PaneAt>,
        origin: Origin,
        result: Result<Vec<Command>, String>,
        ctx: &egui::Context,
    ) {
        let (from_page, accepted, generation) = match origin {
            Origin::Page { accepted, generation } => (true, accepted, generation),
            Origin::Action | Origin::Later => (false, false, None),
        };
        // An action that failed runs nothing.
        let commands = result.unwrap_or_else(|error| {
            let title = if from_page { "Picker action failed" } else { "Action failed" };
            self.say_error(subject, title, error);
            Vec::new()
        });
        let mut ending = Ending::new(accepted);
        if ending.before(&commands) {
            self.end_pages(host);
        }
        let mut refused = false;
        for command in commands {
            // What answers later is asked for by the pane, whose daemon
            // may be the one to answer; with no pane, by the window.
            let command = match subject {
                Some(at) => match self.workspaces.terminal_mut(at) {
                    Some(pane) => pane.ask_later(command, ctx),
                    None => Some(command),
                },
                None => self.later.ask(command, None, ctx),
            };
            let Some(command) = command else { continue };
            match command {
                Command::Clipboard { .. } | Command::SendFile { .. } => {}
                Command::ReplacePicker { name, params } => {
                    self.open_from_action(host, subject, from_page, &mut ending, name, params, false)
                }
                Command::PushPicker { name, params } => {
                    self.open_from_action(host, subject, from_page, &mut ending, name, params, true)
                }
                Command::ClosePicker => self.end_pages(host),
                Command::ReturnToShell => {
                    self.end_pages(host);
                    if let Some(pane) = subject.and_then(|at| self.workspaces.terminal_mut(at)) {
                        pane.return_to_shell();
                    }
                }
                Command::ShowToast { title, message, duration_ms } => {
                    match subject.and_then(|at| self.workspaces.terminal_mut(at)) {
                        Some(pane) => pane.toast(title, message, duration_ms),
                        None => self.toasts.push(title, message, duration_ms),
                    }
                }
                Command::Navigate(target) => match (host, subject) {
                    // Only a page's action goes to a place in what the
                    // page read.
                    _ if !from_page => {}
                    (Host::Pane(_), Some(at)) => {
                        if let Some(pane) = self.workspaces.terminal_mut(at) {
                            pane.navigate(generation, target);
                        }
                    }
                    (Host::Window, Some(_)) => self.say_error(
                        subject,
                        "Picker navigation failed",
                        "Only a picker over a pane's terminal goes to a place in it".into(),
                    ),
                    (_, None) => refused = true,
                },
                command @ (Command::Paste(_) | Command::SendText(_) | Command::ReplacePrompt { .. }) => match subject {
                    Some(at) => {
                        if let Some(pane) = self.workspaces.terminal_mut(at) {
                            pane.send(command);
                        }
                    }
                    None => refused = true,
                },
            }
        }
        if refused {
            self.say_error(None, if from_page { "Picker action failed" } else { "Action failed" }, NO_PANE.into());
        }
        if ending.after() {
            self.end_pages(host);
        }
        // A pane's page keeps its action until it is done: see
        // `PendingCallback`. It is let go.
        if let (true, Host::Pane(at)) = (from_page, host) {
            if let Some(pane) = self.workspaces.terminal_mut(at) {
                pane.pending_callback = None;
            }
        }
        ctx.request_repaint();
    }

    /// Say an error of a run: on its subject, or on the window when it has
    /// none or that has gone.
    fn say_error(&mut self, subject: Option<PaneAt>, title: &str, error: String) {
        match subject.and_then(|at| self.workspaces.terminal_mut(at)) {
            Some(pane) => pane.show_error(title, error),
            None => self.show_error(title, error),
        }
    }

    /// Close the pages of `host`, and give up the keys the one showing had.
    fn end_pages(&mut self, host: Host) {
        match host {
            Host::Pane(at) => {
                if let Some(pane) = self.workspaces.terminal_mut(at) {
                    pane.end_pages();
                }
            }
            Host::Window => self.close_window_picker(),
        }
    }

    /// An action's `app:replace_picker` or `app:push_picker`: the picker
    /// called `name` opens on `host`, in place of the page that ran the
    /// action or as a page on top of it. Neither without a page's action,
    /// nor a page without one open.
    #[allow(clippy::too_many_arguments)]
    fn open_from_action(
        &mut self,
        host: Host,
        subject: Option<PaneAt>,
        from_page: bool,
        ending: &mut Ending,
        name: String,
        params: std::collections::BTreeMap<String, String>,
        push: bool,
    ) {
        let (title, call) = if push {
            ("Picker page failed", "push_picker")
        } else {
            ("Picker replacement failed", "replace_picker")
        };
        if !from_page {
            return self.say_error(subject, title, format!("{call} requires a picker callback"));
        }
        let Some(entry) = self.picker_bindings.named(&name) else {
            return self.say_error(subject, title, format!("Unknown picker {name}"));
        };
        let open = if push { PickerOpen::Page } else { PickerOpen::FromCallback };
        let has_pages = match host {
            Host::Pane(at) => match self.workspaces.terminal(at) {
                Some(pane) => pane.has_pages(),
                // The pane has gone, and its pages with it.
                None => return,
            },
            Host::Window => !self.pages.is_empty(),
        };
        if push && !has_pages {
            return self.say_error(subject, title, "push_picker requires an open picker".into());
        }
        if push {
            ending.pushed();
        }
        let opened = match host {
            Host::Pane(at) => self.workspaces.terminal_mut(at).is_some_and(|pane| pane.open_page(entry, Some(params), open)),
            Host::Window => self.open_window_page(&name, entry, params, open),
        };
        if !push {
            ending.replaced(opened);
        }
    }

    /// Open the picker called `name` as a page of the window's own, where
    /// no terminal is: beside the active pane's shell when there is one.
    /// False, and why is said, if it could not open: a page that needs a
    /// pane opens over one.
    pub(super) fn open_window_page(
        &mut self,
        name: &str,
        entry: crate::picker::config::PickerEntry,
        params: std::collections::BTreeMap<String, String>,
        open: PickerOpen,
    ) -> bool {
        let page = if entry.needs_context() {
            Err("It is made from what is at a pane's cursor: it opens over a pane".to_owned())
        } else {
            entry.open(&crate::config::PickerContext::default()).and_then(|page| page.with_request(params))
        };
        let pane = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at));
        let cwd = pane.and_then(|pane| pane.terminal().pwd());
        let cursor_row = pane.and_then(|pane| pane.picker_cursor_row());
        let ctx = self.context.clone();
        let prompts = crate::config::prompts::Patterns::none();
        let around = Around { ctx: &ctx, cwd, cursor_row, over_pane: false, held: None, prompts: &prompts };
        match page.and_then(|page| self.pages.open(page, open, around)) {
            Ok(()) => {
                // Drawn as its rows are found, in a window that draws
                // nothing else meanwhile.
                if let Some(picker) = self.pages.top_mut().and_then(crate::picker::Page::picker_mut) {
                    picker.bind_search_wake(self.proxy.clone(), self.window.id);
                }
                ctx.request_repaint();
                true
            }
            Err(error) => {
                self.show_error("Could not open picker", format!("{name}: {error}"));
                false
            }
        }
    }

    /// The action of a page of the window's own is run, and what it asked
    /// is done: its pages are the window's, and its text goes to the
    /// active pane, when there is one.
    pub(super) fn run_window_callback(
        &mut self,
        action: crate::picker::CustomAction,
        gl: &crate::graphics::Context,
        ctx: &egui::Context,
    ) {
        let subject = self.workspaces.active_pane();
        self.call(Call::Window { action, subject }, gl, ctx);
    }

    /// Call the Lua function of `call`, with what is selected at its pane: now,
    /// or once the pane's daemon has said. What is done at the pane until then
    /// comes after it.
    pub(super) fn call(&mut self, call: Call, gl: &crate::graphics::Context, ctx: &egui::Context) {
        if self.awaiting.is_empty()
            && let Some(selection) = self.selected_at(call.pane())
        {
            return self.call_with(call, selection, gl, ctx);
        }
        if let Some(pane) = call.pane().and_then(|at| self.workspaces.terminal_mut(at)) {
            pane.terminal_mut().hold_input();
        }
        self.awaiting.push_back(call);
    }

    /// Call those that waited for what is selected, as far as it is known. Each
    /// pass.
    pub(super) fn call_awaiting(&mut self, gl: &crate::graphics::Context, ctx: &egui::Context) {
        while let Some(at) = self.awaiting.front().map(Call::pane) {
            let Some(selection) = self.selected_at(at) else { return };
            let call = self.awaiting.pop_front().expect("the first");
            self.call_with(call, selection, gl, ctx);
            if let Some(pane) = at.and_then(|at| self.workspaces.terminal_mut(at)) {
                pane.terminal_mut().let_input_go();
            }
        }
    }

    /// What is selected at a pane: nothing where there is none. None while its
    /// daemon is asked.
    fn selected_at(&mut self, at: Option<PaneAt>) -> Option<String> {
        match at.and_then(|at| self.workspaces.terminal_mut(at)) {
            Some(pane) => pane.selected_text(),
            None => Some(String::new()),
        }
    }

    fn call_with(&mut self, call: Call, selection: String, gl: &crate::graphics::Context, ctx: &egui::Context) {
        match call {
            Call::Action { callback, origin } => {
                let result = callback.with_host(&mut |request| self.host_request(request, gl), || callback.call_action(selection));
                // With no pane it is the window's to do, as far as it can be
                // done there.
                let host = origin.map_or(Host::Window, Host::Pane);
                self.apply_lua(host, origin, Origin::Action, result, ctx);
            }
            Call::Picker(origin) => self.call_picker(origin, selection, gl, ctx),
            Call::Window { action, subject } => self.call_window(action, subject, selection, gl, ctx),
        }
    }

    fn call_window(
        &mut self,
        action: crate::picker::CustomAction,
        subject: Option<PaneAt>,
        selection: String,
        gl: &crate::graphics::Context,
        ctx: &egui::Context,
    ) {
        let result = action.callback.with_host(&mut |request| self.host_request(request, gl), || {
            action.callback.call_with_selection(
                &action.text,
                &action.value,
                action.filesystem,
                None,
                action.range,
                &action.params,
                selection,
            )
        });
        let from = Origin::Page { accepted: action.accepted, generation: None };
        self.apply_lua(Host::Window, subject, from, result, ctx);
    }

    /// Call the Lua functions whose answers have come, or have waited too
    /// long, and do what they ask: each pane's, and the window's own. Each
    /// frame, with or without a workspace.
    pub(super) fn answer_laters(&mut self, ctx: &egui::Context) {
        let mut answered = Vec::new();
        for workspace in self.workspaces.iter_mut() {
            let id = workspace.id;
            for (pane, controller) in workspace.live_mut() {
                let at = PaneAt { workspace: id, pane };
                answered.extend(controller.laters_answered().into_iter().map(|result| (Some(at), result)));
            }
        }
        answered.extend(self.later.answered().into_iter().map(|(then, answer)| (None, answer.call(then))));
        for (subject, result) in answered {
            let host = subject.map_or(Host::Window, Host::Pane);
            self.apply_lua(host, subject, Origin::Later, result, ctx);
        }
    }
}

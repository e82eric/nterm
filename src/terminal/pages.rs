//! The pickers over a pane: the one open and the pages beneath it, how
//! they open, what the pane waits on its session daemon for before one
//! does, how their text is sized, and what a result does. Each answers the
//! pane when the pickers end: see `Ended`.
use super::pane::{Ended, PendingCallback};
pub(super) use super::stack::PickerOpen;
use super::stack::{Around, Stack};
use super::surface::Terminal;
use crate::grid::PainterFactory;
use crate::picker::{Action, Page};

/// The open picker and the pages beneath it: pickers whose action showed
/// another on top with `app:push_picker`. The stack is as the window's own
/// is (`Stack`); what is here is what a terminal adds to it: its held
/// copy, its font, and what its session daemon runs or says.
pub(super) struct Pages {
    stack: Stack,
    font: crate::picker::font::PickerFont,
    /// What the pane waits on the session daemon for before a picker opens.
    pending: Option<Pending>,
    /// The last pickers the pane asked the daemon for, by the number each
    /// was first shown with: what is done with a row of one, should the
    /// daemon bring it back. See `resume`.
    asked: std::collections::VecDeque<(u32, crate::picker::Accept, Option<crate::picker::config::Layout>)>,
}

/// How many of the pickers a pane asked for it can still be given back.
const REMEMBERED: usize = 8;

/// What the pane says of itself when a picker opens over it.
pub(super) struct Here {
    /// The row a picker shown at the cursor goes by: copy mode's cursor's,
    /// or the terminal's.
    pub(super) cursor_row: Option<u32>,
    /// The line at copy mode's cursor, and the part of it before the cursor.
    pub(super) copy_line: (String, String),
    pub(super) search: bool,
    pub(super) quick_select: bool,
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
    /// The daemon shows again the one it kept for the pane, if it has one.
    Resume,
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
    /// The layout its definition here named, which lays it out whatever
    /// the daemon names.
    layout: Option<crate::picker::config::Layout>,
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

impl Pages {
    pub(super) fn new(terminal: &Terminal) -> Self {
        Self {
            stack: Stack::default(),
            font: crate::picker::font::PickerFont::new(terminal.context(), |bold| terminal.font(bold)),
            pending: None,
            asked: Default::default(),
        }
    }

    pub(super) fn refresh_font(&mut self, ctx: &egui::Context, terminal: &Terminal) {
        self.font = crate::picker::font::PickerFont::new(ctx, |bold| terminal.font(bold));
    }

    /// How a picker's text is sized to match the terminal's cells.
    pub(super) fn typography(&mut self, ctx: &egui::Context, terminal: &Terminal) -> crate::picker::font::Typography {
        self.font.typography(ctx, terminal.cells())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// What the status bar calls the picker showing, if one is.
    pub(super) fn label(&self) -> Option<&str> {
        self.stack.label()
    }

    /// Close the picker and the pages beneath it.
    pub(super) fn close(&mut self) {
        self.stack.close();
    }

    /// Close them, and give up the keys the one showing had.
    pub(super) fn end(&mut self) {
        self.stack.end();
    }

    /// A picker still waited for is not wanted now.
    pub(super) fn forget_wait(&mut self) {
        self.pending = None;
    }

    /// Whether a page reads the held copy of the terminal, or waits for it.
    pub(super) fn reads_copy(&self) -> bool {
        self.stack.iter().any(Page::reads_copy)
    }

    /// The pickers that wait for the held copy ask the terminal for it, and
    /// are given it once it has it, or why it could not be had. Nothing
    /// while it is still asked for.
    fn ask_copy(&mut self, terminal: &mut Terminal) {
        if !self.stack.iter().any(|page| page.reads_copy() && page.generation().is_none()) {
            return;
        }
        let Some(generation) = terminal.read_held() else {
            return;
        };
        let copy = generation.and_then(|generation| {
            terminal.view(generation)
                .map(|view| crate::picker::TerminalCopy { generation, rows: view.total_rows })
                .ok_or_else(|| "Unable to read the scrollback snapshot".to_owned())
        });
        for picker in self.stack.iter_mut().filter_map(Page::picker_mut) {
            picker.give(copy.clone());
        }
    }

    /// Before the held copy is laid out again: every page that reads it
    /// gets ready, not only the one showing. Whether one is still capturing
    /// it, which they cannot be ready for.
    pub(super) fn prepare_resize(&mut self) -> bool {
        let mut capturing = false;
        for picker in self.stack.iter_mut().filter_map(Page::picker_mut) {
            capturing |= picker.prepare_snapshot_resize();
        }
        capturing
    }

    /// Show `page`: alone when the user opened it, and otherwise on top of
    /// the pages there are.
    pub(super) fn place(&mut self, alone: bool, page: impl Into<Page>) {
        // Whatever the pane still waited for is not wanted now.
        self.pending = None;
        self.stack.place(alone, page);
    }

    /// The picker showing, over the pane in `bounds`, takes its keys and
    /// draws. A Lua action it runs goes to `lua`, the pane's, while the
    /// pickers stay. What they end with once a result or Escape has closed
    /// them all. Those that wait for the held copy ask for it first, as
    /// they do when shown behind: see `ask_copy`.
    pub(super) fn show(
        &mut self,
        ui: &egui::Ui,
        painter_factory: &PainterFactory,
        terminal: &mut Terminal,
        bounds: egui::Rect,
        workspace_bounds: Option<egui::Rect>,
        bindings: &crate::picker::config::Bindings,
        lua: &mut Option<PendingCallback>,
    ) -> Option<Ended> {
        self.ask_copy(terminal);
        let typography = self.typography(ui.ctx(), terminal);
        let (action, generation) = self.stack.show(ui.ctx(), painter_factory, Some(typography), bounds, workspace_bounds, bindings)?;
        let action = match action {
            Action::Custom(action) => {
                *lua = Some(PendingCallback { action, generation });
                return None;
            }
            other => other,
        };
        // Escape goes back a page; anything else ends them all. The keys
        // go back to the terminal, or to copy mode, once none is left.
        if !self.stack.leave(ui.ctx(), &action) {
            return None;
        }
        Some(match action {
            Action::Execute(action) | Action::Stay { action, .. } => Ended::App(action),
            Action::Navigate(target) => match generation {
                Some(generation) => Ended::Land(generation, target),
                None => Ended::Nothing,
            },
            Action::SendInput(text) => Ended::Text(text),
            // Escape, a result that does nothing more, and a Lua action,
            // which runs above.
            _ => Ended::Nothing,
        })
    }

    /// The picker showing, drawn behind the window's own overlays.
    pub(super) fn show_background(
        &mut self,
        ctx: &egui::Context,
        painter_factory: &PainterFactory,
        terminal: &mut Terminal,
        bounds: egui::Rect,
        workspace_bounds: Option<egui::Rect>,
    ) {
        self.ask_copy(terminal);
        let typography = self.typography(ctx, terminal);
        self.stack.show_background(ctx, painter_factory, Some(typography), bounds, workspace_bounds);
    }

    /// A picker the daemon runs, which the daemon ended, goes from here:
    /// its file did what is done with a row, its program went, or the
    /// daemon did.
    pub(super) fn end_closed(&mut self, terminal: &mut Terminal, ctx: &egui::Context) {
        if let Some(ended) = self.stack.top().and_then(Page::fed).and_then(|fed| fed.closed()) {
            self.end();
            if let Some(message) = ended {
                terminal.show_error("The picker ended", message);
            }
            ctx.request_repaint();
        }
    }

    /// Open the picker of `entry`, as `open` says, over the pane, `here`.
    /// One whose definition is a function of what is at the cursor opens
    /// once the session daemon has said what is. False if it could not.
    pub(super) fn open(
        &mut self,
        terminal: &mut Terminal,
        entry: crate::picker::config::PickerEntry,
        request_params: Option<std::collections::BTreeMap<String, String>>,
        open: PickerOpen,
        here: &Here,
    ) -> bool {
        // This picker is the one wanted now, not any still waited for.
        self.pending = None;
        if !entry.needs_context() {
            let context = crate::config::PickerContext::default();
            return self.open_with_context(terminal, entry, request_params, open, &context, here);
        }
        // A definition that is a function of what is at the cursor: the
        // session daemon says what is, and the picker opens when it has.
        // The window goes on meanwhile, and keys typed go to the shell.
        let (copy_line, copy_line_before_cursor) = here.copy_line.clone();
        match terminal.session().ask_at_cursor() {
            Ok(ask) => {
                let params = request_params;
                let waits = Waits::AtCursor(AskedAtCursor { entry, params, open, copy_line, copy_line_before_cursor });
                self.pending = Some(Pending { ask, overlays: self.overlays(here), waits });
                true
            }
            Err(why) => {
                terminal.show_error("Could not open picker", why.into());
                false
            }
        }
    }

    /// What is over the pane now.
    fn overlays(&self, here: &Here) -> Overlays {
        Overlays { pages: self.stack.len(), search: here.search, quick_select: here.quick_select }
    }

    /// Ask the session daemon for the picker it last showed over the pane,
    /// as it was left: the rows it had, and what was typed. The daemon
    /// keeps one that had listed all its rows when it ended. Nothing is
    /// asked while a picker is showing.
    pub(super) fn resume(&mut self, terminal: &mut Terminal, here: &Here) {
        if !self.stack.is_empty() {
            return;
        }
        match terminal.session().ask_resume() {
            Ok(ask) => self.pending = Some(Pending { ask, overlays: self.overlays(here), waits: Waits::Resume }),
            Err(why) => terminal.show_error("Could not show the last picker again", why.into()),
        }
    }

    /// What the pane waited for with `ask`, now answered: taken, and given
    /// back if what waited may open, which it may when the pane is the one
    /// in use and what is over it is as it was when it was asked for.
    /// Anything else is dropped.
    fn take_pending(&mut self, ask: u64, interactive: bool, here: &Here) -> Option<Waits> {
        let pending = self.pending.take_if(|pending| pending.ask == ask)?;
        refuses(interactive, self.overlays(here), pending.overlays).is_none().then_some(pending.waits)
    }

    /// Open the picker of `entry`, whose function, if it is one, is given
    /// `context`.
    fn open_with_context(
        &mut self,
        terminal: &mut Terminal,
        entry: crate::picker::config::PickerEntry,
        request_params: Option<std::collections::BTreeMap<String, String>>,
        open: PickerOpen,
        context: &crate::config::PickerContext,
        here: &Here,
    ) -> bool {
        use crate::picker::config::PageOptions;
        let page = entry.open(context).and_then(|options| match request_params {
            Some(params) => options.with_request(params),
            None => Ok(options),
        });
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                terminal.show_error("Could not open picker", error);
                return false;
            }
        };
        if let PageOptions::Picker(mut options) = page {
            let name = match &options.source {
                crate::picker::config::Source::Daemon(name) => name.clone(),
                _ => return self.open_here(terminal, PageOptions::Picker(options), open, here),
            };
            options.default_cwd(terminal.pwd());
            // The session daemon runs it, where the pane's shell is, and
            // the page is placed when the daemon says it is open: see
            // `request`.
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
            let ask = match terminal.session().ask_picker(name, params) {
                Ok(ask) => ask,
                Err(why) => {
                    terminal.show_error("Could not open picker", why.into());
                    return false;
                }
            };
            let waits = Waits::Picker(Asked {
                accept: crate::picker::Accept { callback: options.callback.clone(), params: options.params },
                direct: matches!(open, PickerOpen::Direct),
                replace: matches!(open, PickerOpen::FromCallback),
                layout: options.layout,
                cwd,
            });
            self.pending = Some(Pending { ask, overlays: self.overlays(here), waits });
            return true;
        }
        self.open_here(terminal, page, open, here)
    }

    /// Open a page this window runs, over the pane: with the shell's
    /// directory, and over the held copy of the terminal if one is held. A
    /// scrollback picker reads it, and asks for it now, and as it shows,
    /// until it has it: see `ask_copy`. False, and why is said, if it
    /// could not open.
    fn open_here(
        &mut self,
        terminal: &mut Terminal,
        page: crate::picker::config::PageOptions,
        open: PickerOpen,
        here: &Here,
    ) -> bool {
        let prompts = terminal.session().prompts();
        let around = Around {
            ctx: terminal.context(),
            cwd: terminal.pwd(),
            cursor_row: here.cursor_row,
            held: Some((terminal.held_copies(), terminal.held())),
            prompts: &prompts,
        };
        if let Err(error) = self.stack.open(page, open, around) {
            terminal.show_error("Could not open picker", error);
            return false;
        }
        // Whatever the pane still waited for is not wanted now.
        self.pending = None;
        self.ask_copy(terminal);
        true
    }

    /// Take what the session daemon said of a picker: one it shows, what is
    /// at the cursor for one that waits for that, or its refusal of one
    /// asked for.
    #[cfg(any(windows, unix))]
    pub(super) fn request(
        &mut self,
        terminal: &mut Terminal,
        ctx: &egui::Context,
        event: crate::session::Event,
        here: &Here,
        bindings: &crate::picker::config::Bindings,
        interactive: bool,
    ) {
        use crate::session::Event;
        match event {
            // One the daemon opened of itself, where another of its
            // pickers was. That one has ended, and has gone from here
            // by now or goes first.
            Event::Shown(shown) if shown.follows => {
                // Brought back because the pane asked: that is answered.
                if shown.resumes.is_some() {
                    self.pending.take_if(|pending| matches!(pending.waits, Waits::Resume));
                }
                self.end_closed(terminal, ctx);
                match refuses(interactive, self.overlays(here), Overlays::default()) {
                    None => self.show_fed(ctx, shown, None, None, true, here, bindings),
                    refused => shown.close(refused.map(Into::into)),
                }
            }
            // The picker this pane asked the daemon for is open. It goes
            // where it was asked from, if that is still as it was.
            Event::Shown(shown) if shown.asked.is_some() => {
                let ask = shown.asked.unwrap_or_default();
                match self.take_pending(ask, interactive, here) {
                    Some(Waits::Picker(asked)) => {
                        if asked.replace {
                            drop(self.stack.back());
                        }
                        let first = shown.first();
                        self.asked.retain(|(number, ..)| *number != first);
                        self.asked.push_back((first, asked.accept.clone(), asked.layout));
                        while self.asked.len() > REMEMBERED {
                            self.asked.pop_front();
                        }
                        self.show_fed(ctx, shown, Some(asked.accept), asked.layout, asked.direct, here, bindings);
                    }
                    // One this pane asked for before, as it was left: what
                    // is done with its row is what was to be done then.
                    Some(Waits::Resume) => {
                        let first = shown.first();
                        let known = self.asked.iter().find(|(number, ..)| *number == first);
                        match known.map(|(_, accept, layout)| (accept.clone(), *layout)) {
                            Some((accept, layout)) => self.show_fed(ctx, shown, Some(accept), layout, true, here, bindings),
                            None => {
                                shown.close(None);
                                terminal.show_error(
                                    "Could not show the last picker again",
                                    "This window is not the one that opened it, and does not know what is done with a row of it".into(),
                                );
                            }
                        }
                    }
                    _ => shown.close(None),
                }
            }
            Event::Shown(shown) => {
                let refused = if !bindings.pipe_policy.enabled {
                    Some("picker pipe is disabled in Lua configuration")
                } else {
                    refuses(interactive, self.overlays(here), Overlays::default())
                };
                match refused {
                    Some(why) => shown.close(Some(why.into())),
                    None => self.show_fed(ctx, shown, None, None, true, here, bindings),
                }
            }
            // What is at the cursor, for the picker that asked: it opens
            // if the pane is still as it was when it was asked for.
            Event::AtCursor { ask, at } => {
                if let Some(Waits::AtCursor(asked)) = self.take_pending(ask, interactive, here) {
                    let context = crate::config::PickerContext {
                        line: at.line,
                        line_before_cursor: at.before,
                        cursor_column: u32::from(at.column),
                        recent_lines: at.recent,
                        cwd: terminal.pwd(),
                        copy_line: asked.copy_line,
                        copy_line_before_cursor: asked.copy_line_before_cursor,
                    };
                    self.open_with_context(terminal, asked.entry, asked.params, asked.open, &context, here);
                    ctx.request_repaint();
                }
            }
            Event::Refused { ask, message } => {
                if let Some(pending) = self.pending.take_if(|pending| pending.ask == ask) {
                    if matches!(pending.waits, Waits::Resume) {
                        terminal.show_error("Could not show the last picker again", message);
                        return;
                    }
                    let why = match pending.waits {
                        Waits::Picker(Asked { cwd: false, .. }) => {
                            format!("{message}\nThe shell has not said which directory it is in.")
                        }
                        _ => message,
                    };
                    terminal.show_error("Could not open picker", why);
                }
            }
            // The pane's own.
            Event::Note(_) | Event::Snapshot { .. } => {}
        }
    }

    /// Show the picker the daemon runs and has `shown`, at the cursor if it
    /// asks; with `accept`, what is done with its row, if this pane asked
    /// for it. It is laid out by `layout`, which its definition here named,
    /// or else by the one of `bindings` the daemon names. A name this
    /// window has no layout for lays out nothing: the file that gave it is
    /// another machine's.
    #[cfg(any(windows, unix))]
    #[allow(clippy::too_many_arguments)]
    fn show_fed(
        &mut self,
        ctx: &egui::Context,
        shown: std::sync::Arc<crate::session::Shown>,
        accept: Option<crate::picker::Accept>,
        layout: Option<crate::picker::config::Layout>,
        alone: bool,
        here: &Here,
        bindings: &crate::picker::config::Bindings,
    ) {
        let layout = layout.or_else(|| shown.layout.as_deref().and_then(|name| bindings.layouts.named(name)));
        let mut page = match accept {
            Some(accept) => crate::picker::Fed::start_asked(ctx.clone(), shown, accept),
            None => crate::picker::Fed::start(ctx.clone(), shown),
        };
        if let Some(layout) = layout {
            page.lay_out(layout);
        }
        if page.position() == crate::picker::config::Position::Cursor {
            page.cursor_row = here.cursor_row;
        }
        self.place(alone, page);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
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


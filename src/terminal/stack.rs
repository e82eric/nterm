//! A stack of pages: pickers, prompts for text and what a program prints.
//! The top one shows; Escape comes back to the one beneath, and closing any
//! other way drops them all. A pane has one over its terminal (`Pages`),
//! and the window has one of its own: nothing here knows of a terminal.
//! What a page needs of one is given as it opens (`Around`), and a page
//! that cannot open says why.
use crate::grid::PainterFactory;
use crate::lua_callbacks::Command;
use crate::picker::{Action, Page};
use nfm_egui::{Outcome, PageStack};

/// A page of a stack, and what the stack's holder keeps with it: `F`, which
/// goes when the page does.
struct Held<F> {
    page: Page,
    with: F,
}

pub(super) struct Stack<F = ()> {
    pages: PageStack<Held<F>>,
}

/// Who opens a page, which decides where it goes.
pub(super) enum PickerOpen {
    /// The user, alone.
    Direct,
    /// A callback, in place of the picker or quick select that ran it.
    FromCallback,
    /// A callback, as a page on top of the picker that ran it, which stays
    /// beneath.
    Page,
}

/// What is around a page as it opens: what its holder has for it.
pub(super) struct Around<'a> {
    pub(super) ctx: &'a egui::Context,
    /// The directory of the shell it is opened from, when there is one.
    pub(super) cwd: Option<String>,
    /// The row a page shown at the cursor goes by.
    pub(super) cursor_row: Option<u32>,
    /// The held copies of a pane's terminal, and the one held now: a
    /// scrollback picker reads them. None of a holder with no terminal.
    pub(super) held: Option<(super::HeldCopies, Option<u64>)>,
    pub(super) prompts: &'a crate::config::prompts::Patterns,
}

impl<F> Default for Stack<F> {
    fn default() -> Self {
        Self { pages: PageStack::new() }
    }
}

impl<F> Stack<F> {
    pub(super) fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.pages.len()
    }

    /// The page showing.
    pub(super) fn top(&self) -> Option<&Page> {
        self.pages.top().map(|held| &held.page)
    }

    pub(super) fn top_mut(&mut self) -> Option<&mut Page> {
        self.pages.top_mut().map(|held| &mut held.page)
    }

    /// The page showing, with what is kept with it.
    pub(super) fn top_with(&self) -> Option<(&Page, &F)> {
        self.pages.top().map(|held| (&held.page, &held.with))
    }

    pub(super) fn top_with_mut(&mut self) -> Option<(&mut Page, &mut F)> {
        self.pages.top_mut().map(|held| (&mut held.page, &mut held.with))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Page> {
        self.pages.iter().map(|held| &held.page)
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Page> {
        self.pages.iter_mut().map(|held| &mut held.page)
    }

    /// What the status bar calls the page showing, if one is.
    pub(super) fn label(&self) -> Option<&str> {
        self.top().map(Page::label)
    }

    /// Close the page showing and the pages beneath it.
    pub(super) fn close(&mut self) {
        self.pages.apply(Outcome::Close);
    }

    /// Close them, and give up the keys the one showing had.
    pub(super) fn end(&mut self) {
        if let Some(held) = self.pages.apply(Outcome::Close).into_iter().next() {
            held.page.surrender_focus();
        }
    }

    /// Take the page showing away: the one beneath shows.
    pub(super) fn back(&mut self) -> Option<Page> {
        self.pages.apply(Outcome::Back).pop().map(|held| held.page)
    }

    /// Show `page`, keeping `with` with it: alone, or else on top of the
    /// pages there are.
    pub(super) fn place_with(&mut self, alone: bool, page: impl Into<Page>, with: F) {
        let held = Held { page: page.into(), with };
        if alone {
            self.pages.open(held);
        } else {
            self.pages.apply(Outcome::Push(held));
        }
    }

    /// The page showing takes its keys and draws, in `bounds`. What it
    /// answered, if it did, with the terminal snapshot it read: the pages
    /// are as they were, for the holder to say what becomes of them. See
    /// `leave`.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        painter_factory: &PainterFactory,
        typography: Option<crate::picker::font::Typography>,
        bounds: egui::Rect,
        workspace_bounds: Option<egui::Rect>,
        bindings: &crate::picker::config::Bindings,
    ) -> Option<(Action, Option<u64>)> {
        let page = self.top_mut()?;
        page.draw_with(painter_factory);
        if let Some(typography) = typography {
            page.set_typography(typography);
        }
        if let Some(picker) = page.picker_mut() {
            picker.builtin_pickers = bindings.builtin_pickers;
            picker.set_cursor_scroll_padding(bindings.cursor_scroll_padding);
        }
        let action = page.show_scoped(ctx, bounds, workspace_bounds, true)?;
        let generation = page.generation();
        ctx.request_repaint();
        Some((action, generation))
    }

    /// The page showing, drawn behind what has the keys.
    pub(super) fn show_background(
        &mut self,
        ctx: &egui::Context,
        painter_factory: &PainterFactory,
        typography: Option<crate::picker::font::Typography>,
        bounds: egui::Rect,
        workspace_bounds: Option<egui::Rect>,
    ) {
        if let Some(page) = self.top_mut() {
            page.draw_with(painter_factory);
            if let Some(typography) = typography {
                page.set_typography(typography);
            }
            page.show_scoped(ctx, bounds, workspace_bounds, false);
        }
    }

    /// What the page showing answered is done with: Escape goes back a
    /// page, and anything else ends them all. Whether none is left, when
    /// the keys they had are given up.
    pub(super) fn leave(&mut self, ctx: &egui::Context, action: &Action) -> bool {
        let escaped = matches!(action, Action::Cancel);
        drop(self.pages.apply(if escaped { Outcome::Back } else { Outcome::Close }));
        if !self.pages.is_empty() {
            return false;
        }
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        true
    }
}

impl<F: Default> Stack<F> {
    /// Show `page`: alone, or else on top of the pages there are.
    pub(super) fn place(&mut self, alone: bool, page: impl Into<Page>) {
        self.place_with(alone, page, F::default());
    }

    /// Open the page `options` describes, as `open` says, with what is
    /// `around` it. Why not, when it cannot open here: the session daemon
    /// runs some for a pane, some read a pane's terminal, and some are the
    /// window's own.
    pub(super) fn open(
        &mut self,
        options: crate::picker::config::PageOptions,
        open: PickerOpen,
        around: Around,
    ) -> Result<(), String> {
        use crate::picker::config::{PageOptions, Position, Source};
        let alone = matches!(open, PickerOpen::Direct);
        let replaces = matches!(open, PickerOpen::FromCallback);
        match options {
            PageOptions::Picker(mut options) => {
                if matches!(options.source, Source::Daemon(_)) {
                    return Err("The session daemon runs it where a pane's shell is: it opens over a pane".into());
                }
                if options.source.opens_on_window() {
                    return Err("The command palette, the theme picker and the messages picker open over the window by their own actions, not as a page".into());
                }
                if options.source.reads_terminal() && around.held.is_none() {
                    return Err("It reads a pane's terminal: it opens over a pane".into());
                }
                options.default_cwd(around.cwd);
                let cursor_row = around.cursor_row.filter(|_| options.position == Position::Cursor);
                let previous = if replaces { self.back().and_then(Page::into_picker) } else { None };
                let (copies, generation) = match around.held {
                    Some((copies, generation)) => (Some(copies), generation),
                    None => (None, None),
                };
                let mut picker = crate::picker::Picker::start_replacing(
                    copies,
                    generation,
                    around.ctx.clone(),
                    options,
                    around.prompts,
                    previous,
                );
                picker.cursor_row = cursor_row;
                self.place(alone, picker);
            }
            // Its action gets the shell's directory unless the request
            // named one.
            PageOptions::Prompt(mut options) => {
                if let Some(cwd) = around.cwd {
                    options.params.entry("cwd".into()).or_insert(cwd);
                }
                let cursor_row = around.cursor_row.filter(|_| options.position == Position::Cursor);
                // A prompt has nothing to carry over from a page it replaces.
                if replaces {
                    drop(self.back());
                }
                let mut prompt = crate::picker::Prompt::start(around.ctx.clone(), options);
                prompt.cursor_row = cursor_row;
                self.place(alone, prompt);
            }
            // It runs in the shell's directory unless the request or the
            // definition named one.
            PageOptions::Output(mut options) => {
                if options.cwd.is_none()
                    && let Some(cwd) = around.cwd
                {
                    options.params.entry("cwd".into()).or_insert(cwd);
                }
                let cursor_row = around.cursor_row.filter(|_| options.position == Position::Cursor);
                let mut output = crate::picker::Output::start(around.ctx.clone(), options)?;
                // Nor has it.
                if replaces {
                    drop(self.back());
                }
                output.cursor_row = cursor_row;
                self.place(alone, output);
            }
        }
        Ok(())
    }
}

/// When the picker an action ran in ends. An accepted result ends it, and
/// the pages beneath it, unless the action shows something in its place; a
/// key's action or an argument's text ends nothing.
pub(super) struct Ending {
    /// The picker is still to end.
    owed: bool,
}
impl Ending {
    pub(super) fn new(took_result: bool) -> Self {
        Self { owed: took_result }
    }
    /// Whether the picker ends now, before the commands run. It waits when
    /// one of them needs it there: to replace, or to go on top of.
    pub(super) fn before(&mut self, commands: &[Command]) -> bool {
        let needed = commands
            .iter()
            .any(|command| matches!(command, Command::ReplacePicker { .. } | Command::PushPicker { .. }));
        if needed {
            return false;
        }
        std::mem::take(&mut self.owed)
    }
    /// A command replaced the picker. The one it opened is the one showing
    /// now; had none opened, the accepted one still ends.
    pub(super) fn replaced(&mut self, opened: bool) {
        if opened {
            self.owed = false;
        }
    }
    /// A command went to push a page. The picker stays as it was: beneath
    /// the new page, or showing still when no page opened.
    pub(super) fn pushed(&mut self) {
        self.owed = false;
    }
    /// Whether the picker ends now, after the commands or the action's error.
    pub(super) fn after(&mut self) -> bool {
        std::mem::take(&mut self.owed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A stack with no terminal opens what needs none, and says why of what
    /// needs one.
    #[test]
    fn a_page_that_needs_a_pane_says_so_where_there_is_none() {
        use crate::picker::config::{Options, PageOptions, Source};
        let ctx = egui::Context::default();
        let patterns = crate::config::prompts::Patterns::none();
        let around = || Around { ctx: &ctx, cwd: None, cursor_row: None, held: None, prompts: &patterns };
        let mut stack = Stack::<()>::default();
        let daemon = Options { source: Source::Daemon("Files".into()), ..Options::default() };
        let why = stack.open(PageOptions::Picker(daemon), PickerOpen::Direct, around()).unwrap_err();
        assert!(why.contains("over a pane"), "{why}");
        let palette = Options { source: Source::CommandPalette(Vec::new()), ..Options::default() };
        assert!(stack.open(PageOptions::Picker(palette), PickerOpen::Direct, around()).is_err());
        assert!(stack.is_empty());
    }
}

//! Copy mode, as the window has it: the session daemon has the rows it is on,
//! and does what is typed. Here are the search bar over it, and what the status
//! bar says.
use super::surface::Terminal;
use crate::actions::AppAction;
use crate::search::SearchUi;
use nterm_session::copying::{Copying, Mode, Search, Selects, Shown, Start};

/// Copy mode, from when it is asked for until it is left or the daemon says
/// that it has ended.
#[derive(Default)]
pub(super) struct Copy {
    /// Closed while not `active`.
    bar: SearchUi,
}

impl Copy {
    /// Start copy mode on the pane's rows as they are now, or on the copy that
    /// it has of them. It then does `action`.
    pub(super) fn start(terminal: &mut Terminal, start: Start, action: Option<&AppAction>) -> Self {
        terminal.keep();
        terminal.copying(Copying::Start(start));
        let mut copy = Self::default();
        if let Some(action) = action {
            copy.action(terminal, action);
        }
        copy
    }

    /// Whether the search bar is open, which has the keys then.
    pub(super) fn searching(&self) -> bool {
        self.bar.active
    }

    /// An action of the window's bindings or palette, done in copy mode.
    pub(super) fn action(&mut self, terminal: &mut Terminal, action: &AppAction) {
        match action {
            AppAction::OpenSearch if self.bar.active => self.bar.focus_requested = true,
            AppAction::OpenSearch => self.open_search(terminal, true),
            AppAction::PreviousCommand | AppAction::NextCommand => {
                terminal.copying(Copying::Command { forward: matches!(action, AppAction::NextCommand) });
            }
            AppAction::ScrollLineUp | AppAction::ScrollLineDown => {
                terminal.copying(Copying::ScrollLine { down: matches!(action, AppAction::ScrollLineDown) });
            }
            _ => {}
        }
    }

    /// Open the search bar, its query to type; `backward` searches toward older
    /// output from the cursor. A key may have opened it that was typed before
    /// the window did.
    pub(super) fn open_search(&mut self, terminal: &mut Terminal, backward: bool) {
        if !self.bar.active {
            self.bar = SearchUi { active: true, focus_requested: true, backward, ..SearchUi::default() };
            terminal.copying(Copying::Search(Search::Open { backward }));
            terminal.context().request_repaint();
        }
    }

    /// The search bar in `rect`, the status bar's free space, while it is
    /// open. What is typed shows at once, and what is found for it once the
    /// daemon has said.
    pub(super) fn show_bar(&mut self, terminal: &mut Terminal, ctx: &egui::Context, rect: egui::Rect) {
        if !self.bar.active {
            return;
        }
        let shown = terminal.shown();
        let found = mode_of(&shown).and_then(|mode| mode.found.as_ref());
        let action = self.bar.show_bar(ctx, rect, terminal.waited().is_some(), found);
        let search = |search| terminal.copying(Copying::Search(search));
        if action.changed {
            search(Search::Query { text: self.bar.query.clone(), regex: self.bar.regex });
        }
        if let Some(previous) = action.navigate {
            search(Search::Navigate { previous });
        }
        if action.close || action.accept {
            search(if action.close { Search::Cancel } else { Search::Accept });
            self.bar = SearchUi::default();
            ctx.memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
            ctx.request_repaint();
        }
    }

    /// The pane has the keys again: the bar, if open, takes them.
    pub(super) fn focus(&mut self) {
        if self.bar.active {
            self.bar.focus_requested = true;
        }
    }

    /// What the status bar says of copy mode, and where its cursor is once it
    /// has started.
    pub(super) fn status(&self, terminal: &Terminal) -> (&'static str, Option<String>) {
        let shown = terminal.shown();
        let mode = mode_of(&shown);
        let label = match mode.and_then(|mode| mode.selects) {
            _ if self.bar.active => "SEARCH",
            Some(Selects::Characters) => "VISUAL",
            Some(Selects::Lines) => "V-LINE",
            Some(Selects::Block) => "V-BLOCK",
            None => "COPY",
        };
        let cursor = mode.map(|mode| format!("{}:{}", mode.cursor.y.saturating_add(1), mode.cursor.x.saturating_add(1)));
        (label, cursor)
    }

    /// The cursor's row in the view, if it is in it: the live terminal's, until
    /// copy mode has started.
    pub(super) fn cursor_row(&self, terminal: &Terminal) -> Option<u32> {
        let Some(shown) = terminal.shown() else { return terminal.cursor_row() };
        let row = shown.mode.as_ref()?.cursor.y.checked_sub(shown.top)?;
        u32::try_from(row).ok().filter(|row| *row < u32::from(terminal.grid_size().1))
    }
}

fn mode_of(shown: &Option<std::sync::Arc<Shown>>) -> Option<&Mode> {
    shown.as_ref().and_then(|shown| shown.mode.as_ref())
}

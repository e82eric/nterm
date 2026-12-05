//! Copy mode over the pane's held copy of the terminal: its cursor, its
//! selection and searches, the search bar over it, and how it is drawn on
//! the copy and carried through a resize. It answers the pane only when it
//! ends; what it opens over itself, it opens through `Over`.
#[path = "command_blocks.rs"]
mod command_blocks;
use super::pane::{Ended, Over};
use super::surface::Terminal;
use crate::actions::AppAction;
use crate::ghostty_ffi::{
    self, SnapshotCell, SnapshotCellRange, SnapshotDecorationLayer, SnapshotDecorationStyle,
    SnapshotView, SnapshotViewportOptions,
};
use crate::picker::config::Bindings;
use crate::search::{SearchResult, SearchUi, SnapshotSearchAdapter};
use nfm_egui::copy_controller::{CopyController, CopyEffect, CopyUpdate};
use nfm_egui::copy_mode::{CopyMode, CopySelection, Motion, TextRow, VisualMode};
#[cfg(test)]
use nfm_egui::copy_mode::{
    CopyTextObject, ViewportPosition, copy_digit, copy_jump_prefix, copy_motion,
    copy_motion_with_prefix, copy_scroll_direction, copy_text_object_key,
    copy_viewport_position_key, is_copy_modifier_key,
};
use nfm_egui::quick_select::Purpose;

const EXPIRED: &str = "The copy-mode snapshot is no longer available";

/// Copy mode, from when it is asked for: waiting for the held copy, which
/// it asks the terminal for each frame (`frame`), or on over it. Dropping
/// it leaves.
pub(super) enum Copy {
    Waiting(Wait),
    On(Box<On>),
}

/// Copy mode before it has the held copy, and what it then does.
pub(super) struct Wait {
    /// The action it does once it has started.
    then: Option<AppAction>,
    /// The wheel opened it: see `Copy::wheeled`.
    wheel: bool,
    /// The search bar, opened meanwhile, which searches once it has started.
    bar: SearchUi,
    /// How many rows it keeps between its cursor and the edge.
    padding: u32,
}

/// Copy mode on over the held copy `generation`.
pub(super) struct On {
    generation: u64,
    mode: CopyMode,
    /// The step of the current yank pulse; the mode holds its range and expiry.
    pulse: Option<usize>,
    boundaries: command_blocks::Boundaries,
    /// The search bar over copy mode; closed while not `active`.
    bar: SearchUi,
    worker: SnapshotSearchAdapter,
    /// Ghostty's cursor over the held copy that copy mode's searches, the
    /// bar's included, read with; made the first time one runs.
    cursor: Option<ghostty_ffi::SnapshotCursor>,
    /// Copy mode's search, which a resize runs again: the query, whether it
    /// is a regex, and whether n goes forward.
    query: Option<(String, bool, bool)>,
    refresh: Option<u64>,
    /// The wheel opened it: scrolling back down to the end leaves.
    wheel: bool,
}

impl Copy {
    /// Copy mode, asked for: it starts once it has the held copy, with
    /// `padding` rows around its cursor, and then does `then`, except the
    /// search bar, which opens at once; `wheel` if the wheel opened it. Its
    /// first `frame` may start it at once.
    pub(super) fn waiting(padding: u32, then: Option<AppAction>, wheel: bool) -> Self {
        let search = matches!(then, Some(AppAction::OpenSearch));
        let bar = if search { open_bar(true) } else { SearchUi::default() };
        Self::Waiting(Wait { then: then.filter(|_| !search), wheel, bar, padding })
    }

    /// Copy mode over the held copy `generation`, started now, or why it
    /// could not: see `On::at`.
    pub(super) fn at(terminal: &mut Terminal, generation: u64, padding: u32) -> Result<Self, String> {
        On::at(terminal, generation, padding, SearchUi::default(), false).map(|on| Self::On(Box::new(on)))
    }

    /// Copy mode waiting starts once the terminal has the held copy, and
    /// does what it was to; or it says why it could not, and ends. Nothing
    /// while the copy is still asked for.
    fn start(&mut self, terminal: &mut Terminal) -> Option<Ended> {
        let Self::Waiting(wait) = self else {
            return None;
        };
        let held = terminal.read_held()?;
        let title = if wait.bar.active { "Search unavailable" } else { "Copy mode failed" };
        let bar = std::mem::take(&mut wait.bar);
        match held.and_then(|generation| On::at(terminal, generation, wait.padding, bar, wait.wheel)) {
            Ok(on) => {
                let then = wait.then.take();
                *self = Self::On(Box::new(on));
                then.and_then(|then| self.action(terminal, &then))
            }
            Err(why) => {
                terminal.show_error(title, why);
                Some(Ended::Nothing)
            }
        }
    }

    /// Copy mode's keys, `events`; while its bar is open the bar has them.
    pub(super) fn keys(
        &mut self,
        terminal: &mut Terminal,
        mut over: Over<'_>,
        ctx: &egui::Context,
        events: &[egui::Event],
        bindings: &Bindings,
    ) -> Option<Ended> {
        let on = match self {
            Self::On(on) => on,
            // Only Escape, which leaves; the bar opened meanwhile has it first.
            Self::Waiting(wait) => {
                let escape = !wait.bar.active
                    && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                return escape.then_some(Ended::Nothing);
            }
        };
        if on.bar.active {
            return None;
        }
        on.mode.set_scroll_padding(bindings.cursor_scroll_padding);
        on.mode.begin_input_batch();
        for (event_index, event) in events.iter().enumerate() {
            let action = on.mode.input(event);
            let mut begins_search = false;
            let step = on.run(terminal, Some((bindings, &mut over)), EXPIRED, |mut controller| {
                let update = controller.execute(action)?;
                begins_search = update
                    .effects
                    .iter()
                    .any(|effect| matches!(effect, CopyEffect::BeginSearch { .. }));
                Ok(update)
            });
            if begins_search {
                // Egui may emit a key and its text together. Neither trigger
                // belongs in the newly opened search prompt.
                let mut consumed = event_index + 1;
                if matches!(event, egui::Event::Key { .. })
                    && matches!(events.get(consumed), Some(egui::Event::Text(text)) if text == "/" || text == "?")
                {
                    consumed += 1;
                }
                ctx.input_mut(|input| {
                    input.events.drain(..consumed);
                });
            }
            match step {
                Ok(true) => {}
                Ok(false) => break,
                Err(ended) => return Some(ended),
            }
        }
        None
    }

    /// Each frame: the searches' results, and the yank pulse. Neither while
    /// `covered` by a picker or hints, nor the pulse while the bar is open.
    pub(super) fn frame(&mut self, terminal: &mut Terminal, covered: bool) -> Option<Ended> {
        let on = match self {
            Self::On(on) => on,
            Self::Waiting(_) => return self.start(terminal),
        };
        if covered {
            return None;
        }
        if let Err(ended) = on.search_result(terminal) {
            return Some(ended);
        }
        if on.bar.active {
            return None;
        }
        let now = std::time::Instant::now();
        if on.mode.clear_expired_yank_highlight(now) {
            on.pulse = None;
            on.draw(terminal, false);
        } else if let Some(remaining) = on.mode.yank_highlight_remaining(now) {
            let (step, next) = nfm_egui::copy_mode::yank_pulse_timing(remaining);
            if let Some(current) = &mut on.pulse
                && *current != step
            {
                *current = step;
                on.draw(terminal, false);
            }
            terminal.context().request_repaint_after(next);
        }
        None
    }

    /// An action of the window's bindings or palette, done in copy mode.
    pub(super) fn action(&mut self, terminal: &mut Terminal, action: &AppAction) -> Option<Ended> {
        let on = match self {
            Self::On(on) => on,
            // Only the search bar opens meanwhile: it searches once copy mode
            // has started.
            Self::Waiting(wait) => {
                if matches!(action, AppAction::OpenSearch) {
                    if wait.bar.active {
                        wait.bar.focus_requested = true;
                    } else {
                        wait.bar = open_bar(true);
                    }
                }
                return None;
            }
        };
        match action {
            AppAction::OpenSearch if on.bar.active => {
                on.bar.focus_requested = true;
                None
            }
            AppAction::OpenSearch => {
                on.open_search(terminal, true);
                None
            }
            AppAction::PreviousCommand | AppAction::NextCommand => {
                let count = on.mode.command_navigation_count();
                on.next_command(terminal, matches!(action, AppAction::NextCommand), count).err()
            }
            // Scroll by rows, moving the cursor only to keep it in view, as
            // Ctrl+Y and Ctrl+E do.
            AppAction::ScrollLineUp | AppAction::ScrollLineDown => {
                let down = matches!(action, AppAction::ScrollLineDown);
                let count = on.mode.command_navigation_count();
                on.run(terminal, None, EXPIRED, |mut controller| {
                    controller.execute(nfm_egui::copy_mode::CopyAction::Scroll { down, count })
                })
                .err()
            }
            _ => None,
        }
    }

    /// Land at `target`, which a picker chose. A search still pending does
    /// not move the cursor after; copy mode's own search stays for n and N.
    /// Copy mode still waiting starts first, over the copy the terminal has.
    pub(super) fn land(&mut self, terminal: &mut Terminal, target: SnapshotCell) -> Option<Ended> {
        if let Some(ended) = self.start(terminal) {
            return Some(ended);
        }
        let Self::On(on) = self else {
            return None;
        };
        on.worker.cancel();
        on.mode.cancel_pending_search();
        on.mode.clear_pending_for_navigation();
        on.move_to(terminal, Motion::CharacterJump, target, false).err()
    }

    /// Land at `target`, which quick select chose, or yank the lines to it,
    /// as `purpose` says. Copy mode still waiting starts first, as for `land`.
    pub(super) fn pick(
        &mut self,
        terminal: &mut Terminal,
        purpose: Purpose,
        target: SnapshotCell,
    ) -> Option<Ended> {
        if let Some(ended) = self.start(terminal) {
            return Some(ended);
        }
        let Self::On(on) = self else {
            return None;
        };
        on.run(terminal, None, "Quick-select snapshot expired", |mut controller| {
            controller.select_quick(purpose, target)
        })
        .err()
    }

    /// The search bar in `rect`, the status bar's free space, while it is
    /// open.
    pub(super) fn show_bar(
        &mut self,
        terminal: &mut Terminal,
        ctx: &egui::Context,
        rect: egui::Rect,
    ) -> Option<Ended> {
        let on = match self {
            Self::On(on) => on,
            // Its results wait for copy mode to start.
            Self::Waiting(wait) => {
                if wait.bar.active {
                    let action = wait.bar.show_bar(ctx, rect, terminal.asked().is_some(), 0);
                    if action.close {
                        wait.bar = SearchUi::default();
                    } else if action.accept {
                        // A single-line TextEdit can surrender focus on Enter.
                        wait.bar.focus_requested = true;
                    }
                    if action.close || action.accept {
                        ctx.request_repaint();
                    }
                }
                return None;
            }
        };
        if !on.bar.active {
            return None;
        }
        let matches = on.mode.search_matches().len();
        let action = on.bar.show_bar(ctx, rect, false, matches);
        if action.changed {
            on.queue_search(terminal);
        }
        if let Some(previous) = action.navigate {
            on.navigate_search(terminal, previous);
        }
        if action.close {
            on.cancel_search(terminal);
        } else if action.accept {
            return on.accept_search(terminal).err();
        }
        None
    }

    /// The view was scrolled, by `wheel`: copy mode the wheel opened leaves
    /// once scrolled back down to the end, as the wheel alone would have.
    pub(super) fn wheeled(&self, terminal: &Terminal, wheel: f32) -> Option<Ended> {
        let Self::On(on) = self else {
            return None;
        };
        let at_end = terminal.view(on.generation)
            .is_some_and(|view| view.viewport_top + u64::from(view.viewport_rows) >= view.total_rows);
        (on.wheel && wheel < 0.0 && !on.bar.active && at_end).then_some(Ended::Nothing)
    }

    /// The pane has the keys again: the bar, if open, takes them.
    pub(super) fn focus(&mut self) {
        let bar = match self {
            Self::Waiting(wait) => &mut wait.bar,
            Self::On(on) => &mut on.bar,
        };
        if bar.active {
            bar.focus_requested = true;
        }
    }

    /// Whether the search bar is open.
    pub(super) fn searching(&self) -> bool {
        match self {
            Self::Waiting(wait) => wait.bar.active,
            Self::On(on) => on.bar.active,
        }
    }

    /// What the status bar says of copy mode, and where its cursor is once
    /// it has started.
    pub(super) fn status(&self) -> (&'static str, Option<String>) {
        let on = match self {
            Self::On(on) => on,
            Self::Waiting(wait) => return (if wait.bar.active { "SEARCH" } else { "COPY" }, None),
        };
        let label = if on.bar.active {
            "SEARCH"
        } else if on.mode.visual_anchor.is_some() {
            match on.mode.visual_mode {
                VisualMode::Characterwise => "VISUAL",
                VisualMode::Linewise => "V-LINE",
                VisualMode::Blockwise => "V-BLOCK",
            }
        } else {
            "COPY"
        };
        let cursor = on.mode.cursor;
        (label, Some(format!("{}:{}", cursor.y.saturating_add(1), cursor.x.saturating_add(1))))
    }

    /// The cursor's row in the view, if it is in it.
    pub(super) fn cursor_row(&self, terminal: &Terminal) -> Option<u32> {
        let Self::On(on) = self else {
            // The live terminal's, until copy mode has started.
            return terminal.cursor_row();
        };
        let view = terminal.view(on.generation)?;
        on.mode
            .cursor
            .y
            .checked_sub(view.viewport_top)
            .filter(|row| *row < u64::from(view.viewport_rows))
            .and_then(|row| u32::try_from(row).ok())
    }

    /// The text copy mode has selected, if any.
    pub(super) fn selected_text(&self, terminal: &Terminal) -> String {
        let Self::On(on) = self else {
            return terminal.selected_text();
        };
        if let Some(text) = on.mode.reflow_selection_text() {
            return text.to_owned();
        }
        let document = SnapshotNavigationDocument::new(terminal, on.generation, on.mode.total_rows());
        let selection =
            on.mode.visual_selection_to(on.mode.cursor, |row| terminal.row(on.generation, row));
        use nfm_egui::copy_controller::CopyNavigationDocument;
        selection
            .and_then(|selection| document.selection_text(&selection).ok())
            .unwrap_or_default()
    }

    /// The line the cursor is on, and the part of it before the cursor. A
    /// line that wraps is given whole.
    pub(super) fn cursor_line(&self, terminal: &Terminal) -> Option<(String, String)> {
        let Self::On(on) = self else {
            return None;
        };
        let (mut line, byte) =
            on.mode.line_under_cursor(|row| terminal.row(on.generation, row))?;
        // A terminal row is blank cells out to the window's width.
        line.truncate(line.trim_end().len());
        let before = line[..byte.min(line.len())].to_owned();
        Some((line, before))
    }

    /// Before a reflow: stop searching, and add to `cells` the positions
    /// copy mode keeps, for the reflow to carry; see `reflowed`.
    pub(super) fn cells(
        &mut self,
        terminal: &Terminal,
        rows: u64,
        cells: &mut Vec<SnapshotCell>,
    ) -> Result<Option<Anchors>, String> {
        let Self::On(on) = self else {
            return Ok(None);
        };
        on.forget_search_cursor();
        let document = SnapshotNavigationDocument::new(terminal, on.generation, rows);
        capture(&on.mode, &document, cells).map(Some)
    }

    /// After a reflow to `view`: put back what `cells` carried, forget the
    /// prompts found before, and search again: the bar from its first
    /// match, as where its view was is gone. Unless `hints` are over it or
    /// its bar is open, the cursor is scrolled into view, which a shorter
    /// view can leave off screen.
    pub(super) fn reflowed(
        &mut self,
        terminal: &mut Terminal,
        anchors: Anchors,
        cells: &[SnapshotCell],
        view: SnapshotView,
        hints: bool,
    ) -> Result<(), String> {
        let Self::On(on) = self else {
            return Ok(());
        };
        let document = SnapshotNavigationDocument::new(terminal, on.generation, view.total_rows);
        restore(&mut on.mode, anchors, cells, view, &document)?;
        on.boundaries.clear();
        on.bar.selected = None;
        on.bar.opened_top = None;
        if on.bar.active {
            on.queue_search(terminal);
        } else if let Some((pattern, regex, _)) = on.query.clone() {
            on.restart_search(terminal, pattern, regex)?;
        }
        if !on.bar.active && !hints && !on.draw(terminal, true) {
            return Err("Unable to reveal copy-mode cursor after resize".into());
        }
        Ok(())
    }

    /// Draw copy mode on the held copy, its cursor scrolled into view if
    /// `reveal`; None while it waits, with nothing to draw. Whether it could
    /// be.
    pub(super) fn draw(&self, terminal: &Terminal, reveal: bool) -> Option<bool> {
        let Self::On(on) = self else { return None };
        Some(on.draw(terminal, reveal))
    }
}

impl Drop for On {
    fn drop(&mut self) {
        self.forget_search_cursor();
    }
}

// What copy mode does behind its doors. An Err is how it ended.
impl On {
    /// Copy mode over the held copy `generation`, its cursor where the
    /// terminal's is, drawn, and scrolled into view with `padding` rows
    /// around it; with `bar`, the search bar opened while it was waited
    /// for, which searches at once; `wheel` if the wheel opened it. Or why
    /// it could not start.
    fn at(
        terminal: &mut Terminal,
        generation: u64,
        padding: u32,
        bar: SearchUi,
        wheel: bool,
    ) -> Result<Self, String> {
        const LOST: &str = "Could not locate the cursor in the saved terminal view. Try again.";
        let mut state = terminal.view(generation).ok_or(LOST)?;
        state.cursor = terminal.resolve(generation, state.cursor, false).ok_or(LOST)?;
        let mut mode = command_blocks::copy_mode();
        mode.set_scroll_padding(padding);
        mode.start(generation, state);
        let mut copy = Self {
            generation,
            mode,
            pulse: None,
            boundaries: Default::default(),
            bar,
            worker: SnapshotSearchAdapter::new(terminal.context().clone()),
            cursor: None,
            query: None,
            refresh: None,
            wheel,
        };
        if !copy.draw(terminal, true) {
            return Err(LOST.into());
        }
        if copy.bar.active {
            copy.search_at(terminal);
        }
        terminal.context().request_repaint();
        Ok(copy)
    }

    /// Draw copy mode on the held copy, its cursor scrolled into view if
    /// `reveal`.
    fn draw(&self, terminal: &Terminal, reveal: bool) -> bool {
        let cursor = self.mode.cursor;
        let viewport = SnapshotViewportOptions {
            reveal: if reveal { &cursor } else { std::ptr::null() },
            padding_rows: self.mode.scroll_padding(),
            ..Default::default()
        };
        self.draw_in(terminal, &viewport)
    }

    /// Ask copy mode's controller for an update with `ask`, over the held
    /// copy and the prompts found in it, and do what it says: a yank
    /// pulses. The copy gone (`expired`) or the controller failing leaves.
    /// Ok(false) when copy mode takes no more of this frame's keys.
    fn run(
        &mut self,
        terminal: &mut Terminal,
        open: Option<(&Bindings, &mut Over<'_>)>,
        expired: &str,
        ask: impl FnOnce(CopyController<'_, SnapshotNavigationDocument<'_>>) -> Result<CopyUpdate, String>,
    ) -> Result<bool, Ended> {
        let patterns = terminal.session().prompts();
        let update = terminal
            .view(self.generation)
            .ok_or_else(|| expired.to_owned())
            .and_then(|view| {
                let document = SnapshotNavigationDocument {
                    commands: Some(command_blocks::Commands {
                        boundaries: &self.boundaries,
                        patterns: &patterns,
                        columns: view.columns,
                    }),
                    ..SnapshotNavigationDocument::new(terminal, self.generation, view.total_rows)
                };
                ask(CopyController::new(&mut self.mode, &document, view))
            });
        let update = update.map_err(|error| failed(terminal, error))?;
        if update.effects.iter().any(|effect| matches!(effect, CopyEffect::CopyText { .. })) {
            self.pulse = Some(0);
        }
        self.apply(terminal, update, open)
    }

    fn apply(
        &mut self,
        terminal: &mut Terminal,
        update: CopyUpdate,
        mut open: Option<(&Bindings, &mut Over<'_>)>,
    ) -> Result<bool, Ended> {
        let ctx = terminal.context().clone();
        if update.changed {
            let viewport = SnapshotViewportOptions {
                reveal: update.reveal.as_ref().map_or(std::ptr::null(), |cell| cell),
                top_row: update
                    .viewport_top
                    .as_ref()
                    .filter(|_| update.reveal.is_none())
                    .map_or(std::ptr::null(), |top| top),
                padding_rows: self.mode.scroll_padding(),
                ..Default::default()
            };
            if !self.draw_in(terminal, &viewport) {
                return Err(failed(terminal, "Unable to publish copy-mode viewport".into()));
            }
            ctx.request_repaint();
        }
        if let Some(delay) = update.repaint_after {
            ctx.request_repaint_after(delay);
        }
        for effect in update.effects {
            match effect {
                CopyEffect::BeginSearch { forward } => {
                    self.open_search(terminal, !forward);
                    return Ok(false);
                }
                CopyEffect::Exit => return Err(Ended::Nothing),
                CopyEffect::CopyText { text, .. } => ctx.copy_text(text),
                CopyEffect::Search {
                    pattern,
                    forward,
                    count,
                    regex,
                } => self.submit_search(terminal, pattern, forward, count, regex),
                CopyEffect::ClearSearch { cancel_pending } => {
                    self.query = None;
                    self.refresh = None;
                    if cancel_pending {
                        self.worker.cancel();
                    }
                }
                // Only copy mode's own keys, which lend what is over it, yank
                // lines or split one.
                CopyEffect::QuickSelect { origin } => {
                    if let Some((bindings, over)) = &mut open {
                        // Linewise yanks hint words: every row with text gets a label.
                        let words = bindings.quick_selects.words.clone();
                        let purpose = Purpose::YankLines { origin };
                        if !over.hints(terminal, words, self.generation, purpose) {
                            self.draw(terminal, false);
                        }
                    }
                }
                // Enter: nothing is opened from copy mode here.
                CopyEffect::Open { .. } => {}
                CopyEffect::OpenLineSplit { cursor } => {
                    let Some((bindings, over)) = &mut open else {
                        continue;
                    };
                    let picker = match terminal.view(self.generation) {
                        // The picker holds the surface, to read the held copy as it goes.
                        Some(view) => crate::picker::Picker::start_line_split(
                            terminal.host(),
                            self.generation,
                            view,
                            cursor.y,
                            ctx.clone(),
                            bindings.builtin_pickers,
                        ),
                        None => Err("Unable to read the copy-mode snapshot".into()),
                    };
                    ctx.request_repaint();
                    match picker {
                        Ok(picker) => over.page(picker.into()),
                        Err(error) => terminal.show_error("Could not split this line", error),
                    }
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Move the cursor to `requested`, as `motion` does, and show it; a
    /// position no longer there leaves.
    fn move_to(
        &mut self,
        terminal: &mut Terminal,
        motion: Motion,
        requested: SnapshotCell,
        snap_right: bool,
    ) -> Result<(), Ended> {
        let generation = self.generation;
        if let Some(actual) = terminal.resolve(generation, requested, snap_right) {
            self.mode.moved_with_rows(motion, actual, |row| terminal.row(generation, row));
            if self.draw(terminal, true) {
                return Ok(());
            }
        }
        terminal.show_error(
            "Copy navigation failed",
            "This position is no longer available. Exit copy mode and try again.".into(),
        );
        Err(Ended::Nothing)
    }

    /// Move to the prompt `count` commands after the cursor, or before it.
    fn next_command(&mut self, terminal: &mut Terminal, forward: bool, count: u32) -> Result<(), Ended> {
        let patterns = terminal.session().prompts();
        let total = self.mode.total_rows();
        let Some(boundaries) = self.boundaries.get(terminal, self.generation, total, &patterns)
        else {
            return Ok(());
        };
        match command_blocks::jump_target(&boundaries, self.mode.cursor.y, forward, count) {
            // All configured prompt patterns are anchored at column zero. Reset
            // the preferred column just as a row-start motion does.
            Some(cell) => self.move_to(terminal, Motion::RowStart, cell, false),
            None => Ok(()),
        }
    }

    /// Ghostty's cursor that copy mode's searches read the held copy with,
    /// made the first time.
    fn search_cursor(&mut self, terminal: &Terminal) -> Result<usize, String> {
        if self.cursor.is_none() {
            self.cursor = terminal.search_cursor(self.generation);
        }
        self.cursor.as_ref().map(ghostty_ffi::SnapshotCursor::raw).ok_or_else(|| "Unable to create snapshot cursor".into())
    }

    /// Stop searching and let go of the search cursor, which a reflow
    /// would leave pointing at the old rows.
    fn forget_search_cursor(&mut self) {
        self.worker.cancel_and_wait();
        self.cursor = None;
    }

    /// Open the search bar; `backward` searches toward older output from
    /// the cursor.
    fn open_search(&mut self, terminal: &mut Terminal, backward: bool) {
        self.mode.cancel_pending_search();
        self.bar = open_bar(backward);
        self.search_at(terminal);
        terminal.context().request_repaint();
    }

    /// Search for the bar's query from where the view is now.
    fn search_at(&mut self, terminal: &mut Terminal) {
        self.bar.opened_top =
            terminal.view(self.generation).map(|view| view.viewport_top);
        self.queue_search(terminal);
    }

    fn close_search(&mut self) {
        self.worker.cancel();
        self.bar = SearchUi::default();
    }

    /// Close the bar, back to copy mode as it was before the search: its
    /// own search found again, and its view where it was.
    fn cancel_search(&mut self, terminal: &mut Terminal) {
        let top = self.bar.opened_top;
        self.close_search();
        self.mode.adopt_search(0, Vec::new());
        if let Some((pattern, regex, _)) = self.query.clone()
            && let Err(error) = self.restart_search(terminal, pattern, regex)
        {
            terminal.show_error("Search unavailable", error);
        }
        self.publish_search(terminal, top);
        terminal.context().request_repaint();
    }

    /// Enter: close the bar, the cursor on the match picked, if any. Its
    /// search stays copy mode's for n and N; one in error does not. Before
    /// the results have come, Enter does nothing.
    fn accept_search(&mut self, terminal: &mut Terminal) -> Result<(), Ended> {
        let ctx = terminal.context().clone();
        // A single-line TextEdit can surrender focus on Enter.
        self.bar.focus_requested = true;
        ctx.request_repaint();
        if self.bar.waiting {
            return Ok(());
        }
        let picked = self.bar.selected.and_then(|index| self.mode.search_matches().get(index));
        let target = picked.map(|range| range.start);
        let bar = &self.bar;
        self.query = bar.error.is_none().then(|| (bar.query.clone(), bar.regex, !bar.backward));
        self.close_search();
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        let moved = match target {
            Some(target) => self.move_to(terminal, Motion::CharacterJump, target, false),
            None => {
                self.draw(terminal, true);
                Ok(())
            }
        };
        ctx.request_repaint();
        moved
    }

    /// Search for the bar's query, or close the bar and say why it cannot.
    fn queue_search(&mut self, terminal: &mut Terminal) {
        let (query, regex) = (self.bar.query.clone(), self.bar.regex);
        let submitted = self
            .search_cursor(terminal)
            .and_then(|cursor| self.worker.submit(self.generation, query, regex, cursor));
        match submitted {
            Ok(revision) => {
                self.bar.query_revision = revision;
                self.bar.waiting = true;
            }
            Err(error) => {
                self.close_search();
                terminal.show_error("Search unavailable", error);
            }
        }
    }

    /// A search's result, if one has come: the bar's, copy mode's, or copy
    /// mode's found again after a resize or the bar.
    fn search_result(&mut self, terminal: &mut Terminal) -> Result<(), Ended> {
        let result = match self.worker.take_latest_result() {
            Ok(Some(result)) => result,
            Ok(None) => return Ok(()),
            Err(error) => {
                self.mode.cancel_pending_search();
                self.close_search();
                terminal.show_error("Search failed", error);
                return Ok(());
            }
        };
        let shown = !self.bar.active;
        if shown && self.refresh == Some(result.query_revision) {
            self.refresh = None;
            if let Some(error) = result.error {
                terminal.show_error("Copy search failed", error);
            } else if let Some(&(_, _, forward)) = self.query.as_ref() {
                // Found again where it now is, n still going its way; the
                // cursor stays.
                self.mode.begin_search(result.query_revision, forward, 1);
                self.mode.finish_search(result.query_revision, result.matches);
                self.draw(terminal, false);
            }
            return Ok(());
        }
        if shown && self.mode.search_accepts_result(result.query_revision) {
            return self.finish_search(terminal, result);
        }
        if !self.bar.active || self.bar.query_revision != result.query_revision {
            return Ok(());
        }
        self.bar.found(&mut self.mode, result);
        let top = self.bar.opened_top;
        self.publish_search(terminal, top);
        Ok(())
    }

    fn finish_search(&mut self, terminal: &mut Terminal, result: SearchResult) -> Result<(), Ended> {
        if let Some(error) = result.error {
            self.mode.cancel_pending_search();
            terminal.show_error("Copy search failed", error);
            return Ok(());
        }
        self.run(terminal, None, "Copy-search snapshot expired", |mut controller| {
            controller.finish_search(result.query_revision, result.matches, None)
        })
        .map(|_| ())
    }

    /// Ctrl+N / Ctrl+P in the bar: pick the next or previous match.
    fn navigate_search(&mut self, terminal: &Terminal, previous: bool) {
        let count = self.mode.search_matches().len();
        self.bar.selected =
            nfm_egui::document_search::navigate_match_index(self.bar.selected, count, previous);
        let top = self.bar.opened_top;
        self.publish_search(terminal, top);
    }

    /// Draw copy mode with the bar's picked match in view; with none, its
    /// view at `top`, or else its cursor in view.
    fn publish_search(&self, terminal: &Terminal, top: Option<u64>) {
        let picked = self.bar.selected.and_then(|index| self.mode.search_matches().get(index));
        let reveal = picked.map(|range| range.start).or(top.is_none().then_some(self.mode.cursor));
        let viewport = SnapshotViewportOptions {
            reveal: reveal.as_ref().map_or(std::ptr::null(), |cell| cell),
            top_row: top.as_ref().filter(|_| reveal.is_none()).map_or(std::ptr::null(), |top| top),
            padding_rows: self.mode.scroll_padding(),
            ..Default::default()
        };
        self.draw_in(terminal, &viewport);
    }

    fn submit_search(
        &mut self,
        terminal: &mut Terminal,
        pattern: String,
        forward: bool,
        count: u32,
        regex: bool,
    ) {
        self.query = Some((pattern.clone(), regex, forward));
        self.refresh = None;
        let submitted = self
            .search_cursor(terminal)
            .and_then(|cursor| self.worker.submit(self.generation, pattern, regex, cursor));
        let query_revision = match submitted {
            Ok(revision) => revision,
            Err(error) => {
                self.mode.cancel_pending_search();
                terminal.show_error("Search unavailable", error);
                return;
            }
        };
        self.mode.begin_search(query_revision, forward, count);
        self.draw(terminal, false);
    }

    /// Find copy mode's search again, after a resize or the bar, without
    /// moving its cursor: see `search_result`.
    fn restart_search(&mut self, terminal: &Terminal, pattern: String, regex: bool) -> Result<(), String> {
        let cursor = self.search_cursor(terminal)?;
        self.refresh = Some(self.worker.submit(self.generation, pattern, regex, cursor)?);
        Ok(())
    }

    /// Draw copy mode on the held copy, scrolled as `viewport` asks.
    fn draw_in(&self, terminal: &Terminal, viewport: *const SnapshotViewportOptions) -> bool {
        let generation = self.generation;
        let cell = self.mode.cursor;
        let range = SnapshotCellRange {
            start: cell,
            end: cell,
        };
        // No caret while the search bar is open: what it picks is shown.
        let caret_layer = (!self.bar.active).then_some(SnapshotDecorationLayer {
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
        });
        let selection = self
            .mode
            .visual_selection_to(cell, |row| terminal.row(generation, row));
        let selection_ranges = self
            .mode
            .reflow_selection_ranges()
            .map(<[_]>::to_vec)
            .unwrap_or_else(|| {
                decoration_ranges(
                    terminal,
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
            ranges: self.mode.search_matches().as_ptr(),
            range_count: self.mode.search_matches().len(),
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().search_match_text),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette().search_match_background,
                ),
                flags: 3,
            },
        };
        let yank = self.mode.yank_highlight_range();
        let yank_ranges = decoration_ranges(
                    terminal,
            generation,
            yank,
            self.mode.yank_highlight_is_rectangle(),
            viewport,
        );
        let yank_layer = yank.map(|_| SnapshotDecorationLayer {
            ranges: yank_ranges.as_ptr(),
            range_count: yank_ranges.len(),
            style: copy_yank_style(nfm_egui::copy_mode::yank_pulse_strength(
                self.pulse.unwrap_or(0),
            )),
        });
        // The bar's picked match, or else the one under the cursor.
        let matches = self.mode.search_matches();
        let active_match = if self.bar.active {
            self.bar.selected.and_then(|index| matches.get(index))
        } else {
            matches.iter().find(|range| {
                (range.start.y, range.start.x) <= (cell.y, cell.x)
                    && (cell.y, cell.x) <= (range.end.y, range.end.x)
            })
        };
        let mut layers =
            copy_decoration_layers(caret_layer, selection_layer, yank_layer, matches_layer);
        if let Some(range) = active_match {
            // Earlier layers win. Keep cursor/yank precedence, but color the
            // whole active match before ordinary search matches.
            let index = layers.len() - 1;
            layers.insert(index, active_search_layer(range));
        }
        terminal.draw_held(&layers, &[], viewport)
    }
}

/// The search bar, opened, its query to type: `backward` searches toward
/// older output.
fn open_bar(backward: bool) -> SearchUi {
    SearchUi { active: true, focus_requested: true, backward, ..SearchUi::default() }
}

/// Say why copy mode's controller failed: copy mode leaves.
fn failed(terminal: &mut Terminal, error: String) -> Ended {
    terminal.show_error("Copy navigation failed", error);
    Ended::Nothing
}

fn decoration_ranges(
    terminal: &Terminal,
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
    let Some(view) = terminal
        .view(generation)
        .filter(|view| view.viewport_rows != 0)
    else {
        return Vec::new();
    };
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
    caret: Option<SnapshotDecorationLayer>,
    selection: Option<SnapshotDecorationLayer>,
    yank: Option<SnapshotDecorationLayer>,
    matches: SnapshotDecorationLayer,
) -> Vec<SnapshotDecorationLayer> {
    let mut layers = Vec::with_capacity(4);
    if let Some(layer) = yank {
        layers.push(layer);
    }
    layers.extend(caret);
    layers.extend(selection);
    layers.push(matches);
    layers
}

/// Synchronous copy-controller access; the pane keeps the snapshot alive for
/// this input call. Native pointers are never sent to an asynchronous worker.
struct SnapshotNavigationDocument<'a> {
    terminal: &'a Terminal,
    generation: u64,
    rows: u64,
    /// Present when copy mode's controller runs, where `ic`/`ac` select
    /// commands.
    commands: Option<command_blocks::Commands<'a>>,
}
impl<'a> SnapshotNavigationDocument<'a> {
    fn new(terminal: &'a Terminal, generation: u64, rows: u64) -> Self {
        Self { terminal, generation, rows, commands: None }
    }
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
                self.terminal,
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
        self.terminal
            .row(self.generation, row)
            .map(Some)
            .ok_or_else(|| "Unable to read copy-mode snapshot row".into())
    }
    fn resolve_cell(&self, cell: SnapshotCell, right: bool) -> Result<SnapshotCell, String> {
        self.terminal
            .resolve(self.generation, cell, right)
            .ok_or_else(|| "Unable to resolve copy-mode snapshot cell".into())
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        let bytes = self.terminal.copied_text(self.generation, selection.range, selection.trim, selection.rectangle)?;
        let mut text = String::from_utf8(bytes).map_err(|error| error.utf8_error().to_string())?;
        if selection.linewise {
            text.push('\n');
        }
        Ok(text)
    }
}

pub(super) struct Anchors {
    offset: usize,
    has_anchor: bool,
    range_count: usize,
    text: Option<String>,
}

fn capture<D: nfm_egui::copy_controller::CopyNavigationDocument>(
    mode: &CopyMode,
    document: &D,
    cells: &mut Vec<SnapshotCell>,
) -> Result<Anchors, String> {
    let offset = cells.len();
    cells.push(mode.cursor);
    if let Some(anchor) = mode.visual_anchor {
        cells.push(anchor);
    }
    let mut read_error = None;
    let selection = mode.visual_selection_to(mode.cursor, |row| match document.text_row(row) {
        Ok(row) => row,
        Err(error) => {
            read_error = Some(error);
            None
        }
    });
    if let Some(error) = read_error {
        return Err(error);
    }
    if mode.visual_anchor.is_some() && selection.is_none() {
        return Err("Unable to preserve selection during resize".into());
    }
    let text = match mode.reflow_selection_text() {
        Some(text) => Some(text.to_owned()),
        None => selection
            .as_ref()
            .map(|s| document.selection_text(s))
            .transpose()?,
    };
    let ranges = if let Some(ranges) = mode.reflow_selection_ranges() {
        ranges.to_vec()
    } else if let Some(selection) = selection {
        if selection.rectangle {
            nfm_egui::copy_mode::rectangle_row_ranges(selection.range, 0, mode.total_rows())
        } else {
            vec![selection.range]
        }
    } else {
        Vec::new()
    };
    for range in &ranges {
        cells.extend([range.start, range.end]);
    }
    Ok(Anchors {
        offset,
        has_anchor: mode.visual_anchor.is_some(),
        range_count: ranges.len(),
        text,
    })
}

fn restore<D: nfm_egui::copy_controller::CopyNavigationDocument>(
    mode: &mut CopyMode,
    anchors: Anchors,
    cells: &[SnapshotCell],
    view: SnapshotView,
    document: &D,
) -> Result<(), String> {
    let cursor = cells[anchors.offset];
    let anchor = anchors.has_anchor.then(|| cells[anchors.offset + 1]);
    let start = anchors.offset + 1 + usize::from(anchors.has_anchor);
    let ranges = cells[start..start + anchors.range_count * 2]
        .chunks_exact(2)
        .map(|pair| SnapshotCellRange {
            start: pair[0],
            end: pair[1],
        })
        .collect();
    mode.apply_reflow(view, cursor, anchor, ranges, anchors.text);
    if mode.visual_mode == VisualMode::Linewise
        && let Some(range) = mode
            .reflow_selection_ranges()
            .and_then(|ranges| ranges.first())
            .copied()
    {
        // Reflow tracks text positions, so a pin in old trailing blanks can
        // land at the last text cell. Linewise highlighting still covers the
        // entire logical line, including all of its new wrapped rows.
        let mut read_error = None;
        let expanded = mode.linewise_range_between(range.start, range.end, |row| {
            match document.text_row(row) {
                Ok(row) => row,
                Err(error) => {
                    read_error = Some(error);
                    None
                }
            }
        });
        if let Some(error) = read_error {
            return Err(error);
        }
        let expanded = expanded.ok_or("Unable to restore linewise selection after resize")?;
        let text = mode.reflow_selection_text().map(str::to_owned);
        mode.apply_reflow(view, cursor, anchor, vec![expanded], text);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_search_layer_uses_full_match_and_distinct_configured_color() {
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
        let active = copy_decoration_layers(Some(layer(1)), Some(layer(2)), Some(layer(3)), layer(4));
        assert_eq!(active[0].style.background_rgb, 3);
        assert_eq!(active[1].style.background_rgb, 1);
        assert_eq!(active[0].ranges, &range as *const _);
        assert_eq!(active[0].range_count, 1);
        let expired = copy_decoration_layers(Some(layer(1)), Some(layer(2)), None, layer(4));
        assert_eq!(expired[0].style.background_rgb, 1);
        assert_eq!(expired.len(), 3);
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use nfm_egui::copy_controller::CopyNavigationDocument;
    use nfm_egui::copy_mode::{CopyAction, Motion};

    struct Document;
    impl CopyNavigationDocument for Document {
        fn text_row(&self, y: u64) -> Result<Option<TextRow>, String> {
            Ok((y < 3).then(|| TextRow {
                text: "abcdefgh".into(),
                columns: (0..8).collect(),
                wraps_to_next: false,
            }))
        }
        fn resolve_cell(&self, cell: SnapshotCell, _: bool) -> Result<SnapshotCell, String> {
            Ok(cell)
        }
        fn selection_text(&self, _: &CopySelection) -> Result<String, String> {
            Ok("bcd\nbcd\nbcd".into())
        }
    }

    #[test]
    fn snapshot_resize_captures_every_block_segment_and_restores_exact_text() {
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Blockwise);
        mode.moved(Motion::CharacterJump, SnapshotCell { x: 3, y: 2 });
        let mut cells = Vec::new();
        let anchors = capture(&mode, &Document, &mut cells).unwrap();
        assert_eq!(anchors.range_count, 3);
        assert_eq!(anchors.text.as_deref(), Some("bcd\nbcd\nbcd"));
        // Cursor/anchor duplicate two of the six row-segment endpoints.
        assert_eq!(cells.len(), 8);
        for cell in &mut cells {
            cell.y += 10;
        }
        let resized = SnapshotView {
            total_rows: 20,
            columns: 4,
            ..view
        };
        restore(&mut mode, anchors, &cells, resized, &Document).unwrap();
        assert_eq!(mode.cursor, SnapshotCell { x: 3, y: 12 });
        assert_eq!(mode.visual_anchor, Some(SnapshotCell { x: 1, y: 10 }));
        assert_eq!(mode.reflow_selection_text(), Some("bcd\nbcd\nbcd"));
        assert_eq!(mode.reflow_selection_ranges().unwrap().len(), 3);
        let mut next = Vec::new();
        let second = capture(&mode, &Document, &mut next).unwrap();
        assert_eq!(second.text.as_deref(), Some("bcd\nbcd\nbcd"));
    }

    #[test]
    fn snapshot_resize_block_movement_keeps_rectangle_after_widening() {
        use nfm_egui::copy_controller::CopyController;
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 4,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Blockwise);
        mode.moved(Motion::CharacterJump, SnapshotCell { x: 3, y: 1 });
        let mut cells = Vec::new();
        let anchors = capture(&mode, &Document, &mut cells).unwrap();
        let widened = SnapshotView { columns: 8, ..view };
        restore(&mut mode, anchors, &cells, widened, &Document).unwrap();
        assert!(mode.reflow_selection_ranges().is_some());
        for motion in [Motion::Down, Motion::Left] {
            CopyController::new(&mut mode, &Document, widened)
                .execute(CopyAction::Motion {
                    motion,
                    count: 1,
                    explicit_count: false,
                })
                .unwrap();
            assert_eq!(mode.visual_mode, VisualMode::Blockwise);
            let selection = mode
                .visual_selection_to(mode.cursor, |row| Document.text_row(row).unwrap())
                .unwrap();
            assert!(selection.rectangle);
            assert_eq!(selection.range.start, SnapshotCell { x: 1, y: 0 });
        }
        assert_eq!(mode.cursor, SnapshotCell { x: 2, y: 2 });
        assert!(mode.reflow_selection_ranges().is_none());
    }

    #[test]
    fn snapshot_resize_linewise_selection_expands_translated_text_to_full_wrapped_rows() {
        struct WrappedDocument;
        impl CopyNavigationDocument for WrappedDocument {
            fn text_row(&self, y: u64) -> Result<Option<TextRow>, String> {
                Ok((y < 3).then(|| TextRow {
                    text: "abc".into(),
                    columns: vec![0, 1, 2],
                    wraps_to_next: y < 2,
                }))
            }
            fn resolve_cell(&self, cell: SnapshotCell, _: bool) -> Result<SnapshotCell, String> {
                Ok(cell)
            }
            fn selection_text(&self, _: &CopySelection) -> Result<String, String> {
                Ok("original selected text\n".into())
            }
        }
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Linewise);
        for columns in [4, 16, 6] {
            // Simulate translated endpoints landing inside a wrapped logical
            // line and at its last text cell instead of the row's right edge.
            let cells = [
                SnapshotCell { x: 1, y: 1 },
                SnapshotCell { x: 1, y: 1 },
                SnapshotCell { x: 0, y: 1 },
                SnapshotCell { x: 2, y: 2 },
            ];
            restore(
                &mut mode,
                Anchors {
                    offset: 0,
                    has_anchor: true,
                    range_count: 1,
                    text: Some("original selected text\n".into()),
                },
                &cells,
                SnapshotView { columns, ..view },
                &WrappedDocument,
            )
            .unwrap();
            assert_eq!(
                mode.visual_selection_to(mode.cursor, |row| {
                    WrappedDocument.text_row(row).unwrap()
                })
                .unwrap()
                .range,
                SnapshotCellRange {
                    start: SnapshotCell { x: 0, y: 0 },
                    end: SnapshotCell {
                        x: columns - 1,
                        y: 2
                    },
                }
            );
            assert_eq!(
                mode.reflow_selection_text(),
                Some("original selected text\n")
            );
            let mut next = Vec::new();
            capture(&mode, &WrappedDocument, &mut next).unwrap();
            assert_eq!(next[2], SnapshotCell { x: 0, y: 0 });
            assert_eq!(
                next[3],
                SnapshotCell {
                    x: columns - 1,
                    y: 2
                }
            );
            mode.moved_with_rows(Motion::Down, SnapshotCell { x: 1, y: 2 }, |row| {
                WrappedDocument.text_row(row).unwrap()
            });
            assert_eq!(mode.visual_mode, VisualMode::Linewise);
            assert_eq!(mode.cursor, SnapshotCell { x: 1, y: 2 });
            assert_eq!(
                mode.visual_selection_to(mode.cursor, |row| {
                    WrappedDocument.text_row(row).unwrap()
                })
                .unwrap()
                .range
                .start,
                SnapshotCell { x: 0, y: 0 }
            );
        }
    }

    #[test]
    fn snapshot_resize_character_selection_captures_cursor_anchor_and_range() {
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Characterwise);
        mode.moved(Motion::Right, SnapshotCell { x: 3, y: 0 });
        let mut cells = Vec::new();
        capture(&mode, &Document, &mut cells).unwrap();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0], cells[3]);
        assert_eq!(cells[1], cells[2]);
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

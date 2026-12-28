//! A window's copy of a pane's rows, which its user looks through while the
//! shell goes on: copy mode on it, its searches, and what a quick select hints.
//!
//! Each has a thread of its own, which has the pane's lock only while it reads
//! the rows, and to have its screen sent: searching a long one or laying it out
//! anew holds up neither the pane nor another. It takes what the window does in
//! the order that was done in, so nothing typed before the rows are there is
//! held back or lost. It stays until the window lets go of the copy: what the
//! window did after a key that left copy mode, and before it could know, is done
//! in the same order, by the program or by copy mode started anew.
//!
//! A page is shown this way too, as rows that no program writes: see `Copy::of_page`.
use crate::page::{self, Source};
use crate::pictures;
use crate::server::{Outbox, Shell, State};
use listing::Copied;
use nfm_copy_mode::copy_controller::{CopyController, CopyEffect, CopyNavigationDocument, CopyUpdate, Purpose};
use nfm_copy_mode::copy_mode::{
    CellPosition, CellRange, CopyAction, CopyMode, CopySelection, Motion, TextRow, Top, View, VisualMode, WordObject,
    matches_in_view, rectangle_row_ranges, yank_pulse_strength, yank_pulse_timing,
};
use nfm_copy_mode::document_search::navigate_match_index;
use nfm_copy_mode::keys;
use nfm_copy_mode::search_service::{SearchResult, SearchService, SearchTicket};
use nterm_session::copying::{Copying, Found, Hint, Hints, Mark, Mode, Said, Search, Selects, Shown, Start};
use nterm_session::held::HeldRows;
use nterm_session::held::commands::{self, Boundaries, Commands};
use nterm_session::input::Input;
use nterm_session::screen::{Modes, Screen};
use nterm_session::prompts::Patterns;
use nterm_session::lines::Colors;
use nterm_session::protocol::{Control, Frame, PaneId, Size};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

pub(crate) mod listing;

/// How many rows before a line that is split, and after it, go with it: for its
/// preview, and for a line that wraps.
const SPLIT_AROUND: u64 = 10;

/// A client's copy, as its pane has it. It is let go by dropping this.
pub(crate) struct Copy {
    client: u64,
    number: u32,
    /// Copy mode is on, or will be once the thread comes to it, or the thread has
    /// yet to come to what was typed after it: what is typed is the thread's to
    /// give to one or the other.
    pub(crate) started: bool,
    told: Sender<Told>,
    /// It is a page: not one client's, and there as long as the pane is.
    page: bool,
    /// What is seen of it once there is something, and a number for that.
    shown: Option<(u64, Arc<Screen>)>,
}

/// What its thread is told.
pub(crate) enum Told {
    /// The window did this.
    Did(Input),
    /// Say what is selected.
    Selected(u32),
    /// Say what is at the cursor.
    AtCursor(u64),
    /// Have a picker list the rows as they are laid out now.
    List(Sender<Copied>),
    /// A search is done.
    Searched,
    /// For a page: this client has it now, with these patterns.
    Taken(Box<Link>, Patterns),
    /// For a page: another in its place.
    Page(Arc<Source>),
    /// For a page: the terminal's colors may be others.
    Colored,
    /// For a page: the pane is this large.
    Fits(Size),
    Gone,
}

impl Copy {
    /// Copy the rows of `shell` for `client`, to be called `number`.
    pub(crate) fn open(shell: &Arc<Shell>, client: u64, outbox: &Outbox, number: u32, size: [u16; 2], patterns: Patterns) -> std::io::Result<Self> {
        let link = Link { shell: Arc::downgrade(shell), pane: shell.id, client, outbox: outbox.clone(), number };
        let told = Kept::start(link, size, patterns, Kept::read)?;
        Ok(Self { client, number, started: false, page: false, told, shown: None })
    }

    /// The page of `shell`, which is `source`, for a pane this large. Whoever shows the
    /// pane reads it, and copy mode is on it from the start: a client that opens a copy
    /// has this one. The pane's lock is held until the pane has it.
    pub(crate) fn of_page(shell: &Arc<Shell>, source: Source, size: Size) -> std::io::Result<Self> {
        // To nobody, until a client has it.
        let link = Link { shell: Arc::downgrade(shell), pane: shell.id, client: 0, outbox: channel().0, number: 0 };
        let page = Paged { source: Arc::new(source), colors: None, cell: [size.cell_width, size.cell_height] };
        let begin = move |copy: &mut Kept| {
            copy.page = Some(page);
            copy.lay_out()
        };
        let told = Kept::start(link, [size.cols, size.rows], Patterns::none(), begin)?;
        Ok(Self { client: 0, number: 0, started: true, page: true, told, shown: None })
    }

    pub(crate) fn is_page(&self) -> bool {
        self.page
    }

    /// Whoever had the page, `client` has it now, as its copy `number`.
    pub(crate) fn take(&mut self, shell: &Arc<Shell>, client: u64, outbox: &Outbox, number: u32, patterns: Patterns) {
        (self.client, self.number) = (client, number);
        let link = Link { shell: Arc::downgrade(shell), pane: shell.id, client, outbox: outbox.clone(), number };
        self.tell(Told::Taken(Box::new(link), patterns));
    }

    pub(crate) fn of(&self, client: u64) -> bool {
        self.client == client
    }

    /// What is seen of it, once there is something.
    pub(crate) fn shown(&self) -> Option<((Option<u32>, u64), Arc<Screen>)> {
        self.shown.as_ref().map(|(turn, screen)| ((Some(self.number), *turn), screen.clone()))
    }

    pub(crate) fn is(&self, number: u32) -> bool {
        self.number == number
    }

    pub(crate) fn tell(&mut self, told: Told) {
        self.started |= matches!(&told, Told::Did(Input::Copying(Copying::Start(_))));
        let _ = self.told.send(told);
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = self.told.send(Told::Gone);
    }
}

/// Its thread's way to the pane and to the window.
pub(crate) struct Link {
    /// The pane may go meanwhile.
    shell: Weak<Shell>,
    pane: PaneId,
    client: u64,
    outbox: Outbox,
    number: u32,
}

/// The rows, as they were read.
struct Read {
    rows: Arc<HeldRows>,
    height: u32,
    modes: Modes,
}

impl Link {
    fn is(&self, copy: &Copy) -> bool {
        copy.page || (copy.client, copy.number) == (self.client, self.number)
    }

    /// The pane's rows as they are now, the pictures among them to be sent. None
    /// if the copy was let go meanwhile, too.
    fn rows(&self, size: [u16; 2]) -> Option<Read> {
        let [columns, height] = size.map(|cells| cells.max(1));
        let shell = self.shell.upgrade()?;
        let (rows, modes) = {
            let state = &mut *shell.state.lock().unwrap();
            state.copies.iter().find(|copy| self.is(copy))?;
            let (pictures, rows) = state.terminal.rows()?;
            let modes = state.terminal.modes();
            state.gallery(shell.id, self.client, &self.outbox).hold(pictures::of(&pictures), modes.alternate);
            pictures::send(&shell, state);
            (rows, modes)
        };
        let rows = rows.rewrapped(columns.into()).ending(rows.blank(), height.into());
        Some(Read { rows: Arc::new(rows), height: height.into(), modes })
    }

    fn send(&self, control: Control) {
        let _ = self.outbox.send(Frame::Control(control).encode());
    }

    fn say(&self, said: Said) {
        self.send(Control::Copying { pane: self.pane, copy: self.number, said });
    }

    fn say_error(&self, title: &str, message: String) {
        self.send(Control::Note { pane: Some(self.pane), title: Some(title.into()), message, duration_ms: None, error: true });
    }

    /// The program has what was typed.
    fn done(&self, input: &Input) {
        let Some(shell) = self.shell.upgrade() else { return };
        let copied = shell.done(&mut shell.state.lock().unwrap(), input);
        if let Some(text) = copied {
            self.send(Control::Copied { pane: self.pane, text });
        }
    }
}

/// `client` has a copy of `shell` no more: it sees the shell again, and needs
/// no pictures but those it shows.
pub(crate) fn left(shell: &Arc<Shell>, state: &mut State, client: u64) {
    if let Some(gallery) = state.galleries.iter_mut().find(|gallery| gallery.of(client)) {
        gallery.hold(Vec::new(), false);
    }
    pictures::send(shell, state);
    shell.changed.notify_all();
}

/// Where the view goes.
#[derive(Clone, Copy)]
enum Scroll {
    Stay,
    /// No further than it takes to have the cell's row in view, with this many
    /// rows around it.
    Reveal(CellPosition, u32),
    /// To have it start there.
    Top(Top),
}

/// The copy, as its thread has it.
struct Kept {
    link: Link,
    heard: Receiver<Told>,
    /// What was heard while a search was waited for.
    waiting: VecDeque<Told>,
    /// The columns and rows of the pane.
    size: [u16; 2],
    /// Nothing is on it: the window sees the shell, and the rows are read again
    /// before something is.
    left: bool,
    /// The number of what was typed last, or of the start of copy mode after it.
    after: u32,
    patterns: Arc<Patterns>,
    boundaries: Boundaries,
    rows: Arc<HeldRows>,
    /// Where the view starts, and how many cells high it is.
    top: Top,
    height: u32,
    /// Those of the terminal as it was copied.
    modes: Modes,
    mode: Option<On>,
    hints: Option<Hinting>,
    /// How many times it was looked for hints.
    hinted: u32,
    search: SearchService,
    ticket: Option<SearchTicket>,
    /// A key opened something that the window has the keys for now, and has not
    /// said so yet.
    away: bool,
    turn: u64,
    page: Option<Paged>,
}

/// A page, as its thread has it.
struct Paged {
    source: Arc<Source>,
    /// Those that it was laid out in, once it was.
    colors: Option<Colors>,
    /// The size of a cell in pixels.
    cell: [u32; 2],
}

/// Copy mode, once it is on.
struct On {
    mode: CopyMode,
    /// How strongly the last yank is marked, while it is.
    pulse: f32,
    wheel: bool,
    words: Vec<String>,
    bar: Option<Bar>,
    /// Copy mode's search, which a resize runs again: the query, whether it is a
    /// regex, and whether n goes forward.
    query: Option<(String, bool, bool)>,
    refresh: Option<u64>,
}

/// The search bar, open in the window. Its matches are copy mode's search; it
/// picks one of them, and copy mode's cursor moves there only once it is
/// accepted.
struct Bar {
    backward: bool,
    text: String,
    regex: bool,
    /// The number of its search, until that is done.
    revision: Option<u64>,
    selected: Option<usize>,
    error: Option<String>,
    /// Where the view was as the bar opened: shown again while nothing is
    /// picked, and once it is canceled. None once a resize moved it.
    opened_top: Option<Top>,
}

struct Hinting {
    patterns: Vec<regex::Regex>,
    purpose: Purpose,
    number: u32,
}

/// Copy mode has ended, for this if something went wrong.
struct Over(Option<(&'static str, String)>);

impl Kept {
    /// Start the thread of a copy for `size`, with the rows that `begin` gives it.
    fn start(link: Link, size: [u16; 2], patterns: Patterns, begin: impl FnOnce(&mut Self) -> bool + Send + 'static) -> std::io::Result<Sender<Told>> {
        let (told, heard) = channel();
        let searched = told.clone();
        let name = format!("pane {} copy", link.pane);
        let run = move || {
            let search = SearchService::new(move || drop(searched.send(Told::Searched)));
            let mut copy = Kept {
                link,
                heard,
                waiting: VecDeque::new(),
                size,
                left: true,
                after: 0,
                patterns: Arc::new(patterns),
                boundaries: Boundaries::default(),
                top: Top::default(),
                rows: Arc::new(HeldRows::of(1, &[""])),
                height: 1,
                modes: Modes::default(),
                mode: None,
                hints: None,
                hinted: 0,
                search,
                ticket: None,
                away: false,
                turn: 0,
                page: None,
            };
            begin(&mut copy);
            copy.run();
        };
        std::thread::Builder::new().name(name).spawn(run)?;
        Ok(told)
    }

    fn run(mut self) {
        loop {
            let next = self.waiting.pop_front().or_else(|| self.heard.try_recv().ok()).or_else(|| self.caught_up());
            let told = match next {
                Some(told) => told,
                None => {
                    let pulse = self.pulse();
                    if !self.left {
                        self.show();
                    }
                    match pulse.map_or_else(|| self.heard.recv().map_err(RecvTimeoutError::from), |next| self.heard.recv_timeout(next)) {
                        Ok(told) => told,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            };
            let on_rows = matches!(told, Told::List(_) | Told::Did(Input::Copying(Copying::Start(_) | Copying::Hints { .. })));
            let hinted = self.hints.is_some();
            if let Told::Did(Input::Typed { number, .. } | Input::Copying(Copying::Start(Start { number, .. }))) = told {
                self.after = number;
            }
            if self.left && on_rows && !self.read() {
                continue;
            }
            let done = match told {
                Told::Did(input) => self.did(input),
                // It would move the view, which its hints are of.
                Told::Searched if hinted => Ok(()),
                Told::Searched => self.searched(),
                Told::Selected(ask) => {
                    self.link.send(Control::Selected { ask, pane: self.link.pane, text: self.selected_text() });
                    Ok(())
                }
                Told::AtCursor(ask) => {
                    self.say_at_cursor(ask);
                    Ok(())
                }
                Told::List(to) => {
                    // The picker may have been closed meanwhile.
                    let _ = to.send(Copied { rows: self.rows.clone(), patterns: self.patterns.clone() });
                    Ok(())
                }
                Told::Taken(link, patterns) => {
                    (self.link, self.patterns) = (*link, Arc::new(patterns));
                    self.open_page();
                    Ok(())
                }
                Told::Page(source) => {
                    if let Some(page) = &mut self.page {
                        (page.source, page.colors) = (source, None);
                    }
                    self.lay_out();
                    Ok(())
                }
                Told::Colored => {
                    self.lay_out();
                    Ok(())
                }
                Told::Fits(size) => {
                    if let Some(page) = &mut self.page {
                        page.cell = [size.cell_width, size.cell_height];
                    }
                    self.resize([size.cols, size.rows])
                }
                Told::Gone => return,
            };
            let done = done.and_then(|()| if hinted && self.hints.is_none() { self.searched() } else { Ok(()) });
            if let Err(Over(why)) = done {
                self.leave(why);
            }
        }
    }

    /// Whatever is told next, while nothing is on it. There is nothing: what is
    /// typed from now on goes to the program without coming by here.
    fn caught_up(&mut self) -> Option<Told> {
        let shell = self.link.shell.upgrade().filter(|_| self.left)?;
        let mut state = shell.state.lock().unwrap();
        let told = self.heard.try_recv().ok();
        if told.is_none()
            && let Some(copy) = state.copies.iter_mut().find(|copy| self.link.is(copy))
        {
            copy.started = false;
        }
        told
    }

    /// Copy the pane's rows as they are now. False if that cannot be.
    fn read(&mut self) -> bool {
        let Some(read) = self.link.rows(self.size) else {
            self.leave(Some(("Copy mode failed", "Unable to read the terminal".into())));
            self.link.say(Said::NoHints);
            return false;
        };
        (self.rows, self.height, self.modes) = (read.rows, read.height, read.modes);
        self.top = self.view().last_top();
        self.boundaries.clear();
        self.left = false;
        true
    }

    /// Lay the page out if that is another now. Its reader stays where they are, if there is
    /// as much to read, and goes on searching.
    fn lay_out(&mut self) -> bool {
        let (Some(shell), Some(page)) = (self.link.shell.upgrade(), &mut self.page) else { return false };
        let (colors, before) = {
            let mut state = shell.state.lock().unwrap();
            let Some((_, rows)) = state.terminal.rows() else { return false };
            (rows.colors().clone(), state.figures.clone())
        };
        if page.colors.as_ref() == Some(&colors) {
            return false;
        }
        let (document, figures) = page::made(&page.source, &colors, &before);
        let rows = HeldRows::laid_out(&document, &colors, self.size[0], page.cell);
        page.colors = Some(colors);
        {
            let state = &mut *shell.state.lock().unwrap();
            state.figures = figures;
            pictures::send(&shell, state);
        }
        (self.rows, self.height, self.left) = (Arc::new(rows), self.size[1].max(1).into(), false);
        let was = self.mode.as_mut().map(|on| (on.bar.take(), on.query.take()));
        self.open_page();
        let (Some(on), Some((bar, query))) = (&mut self.mode, was) else { return true };
        (on.bar, on.query) = (bar, query.clone());
        if let Some(bar) = &mut on.bar {
            (bar.selected, bar.opened_top) = (None, None);
            self.search_for_bar();
        } else if let Some((pattern, regex, _)) = query {
            self.restart_search(pattern, regex);
        }
        true
    }

    /// Copy mode is on the page anew, where it was, with nothing selected or searched for.
    fn open_page(&mut self) {
        let (cursor, padding, words) = match self.mode.take() {
            Some(on) => (on.mode.cursor, on.mode.scroll_padding(), on.words),
            None => (CellPosition { x: 0, y: 0 }, 0, Vec::new()),
        };
        self.away = false;
        if self.hints.take().is_some() {
            self.link.say(Said::NoHints);
        }
        self.cancel();
        self.boundaries.clear();
        self.scroll(Scroll::Stay);
        self.begin(CellPosition { y: cursor.y.min(self.rows.len().saturating_sub(1)), ..cursor }, false, padding, words);
    }

    /// Copy mode is over, for `why` if something went wrong: the window sees the
    /// program again. A page is left only by closing its pane, and all else of copy mode is.
    fn leave(&mut self, why: Option<(&'static str, String)>) {
        if self.page.is_some() {
            if let Some((title, why)) = why {
                self.link.say_error(title, why);
            }
            return self.open_page();
        }
        (self.mode, self.away, self.left) = (None, false, true);
        if self.hints.take().is_some() {
            self.link.say(Said::NoHints);
        }
        self.cancel();
        let Some(shell) = self.link.shell.upgrade() else { return };
        let state = &mut *shell.state.lock().unwrap();
        let Some(copy) = state.copies.iter_mut().find(|copy| self.link.is(copy)) else { return };
        copy.shown = None;
        if let Some((title, why)) = why {
            self.link.say_error(title, why);
        }
        self.link.say(Said::Ended { after: self.after });
        left(&shell, state, self.link.client);
    }

    /// What is seen of it now is to be sent.
    fn show(&mut self) {
        let Some(shell) = self.link.shell.upgrade() else { return };
        self.turn += 1;
        let screen = Screen {
            page: self.rows.page(self.top, self.height),
            pictures: self.rows.pictures_from(self.top.row, self.height),
            modes: self.modes,
            copy: Some(self.shown()),
        };
        let mut state = shell.state.lock().unwrap();
        if let Some(copy) = state.copies.iter_mut().find(|copy| self.link.is(copy)) {
            copy.shown = Some((self.turn, Arc::new(screen)));
        }
        drop(state);
        shell.changed.notify_all();
    }

    fn shown(&self) -> Shown {
        let hints = self.hints.as_ref().map(|hints| hints.number);
        let marks = self.mode.as_ref().filter(|_| hints.is_none()).map_or_else(Vec::new, |on| self.marks(on));
        let mode = self.mode.as_ref().map(|on| Mode {
            cursor: on.mode.cursor,
            selects: on.mode.visual_anchor.map(|_| match on.mode.visual_mode {
                VisualMode::Characterwise => Selects::Characters,
                VisualMode::Linewise => Selects::Lines,
                VisualMode::Blockwise => Selects::Block,
            }),
            found: on.bar.as_ref().map(|bar| Found {
                matches: on.mode.search_matches().len() as u32,
                picked: bar.selected.map(|selected| selected as u32),
                error: bar.error.clone(),
            }),
        });
        Shown { number: self.link.number, top: self.top.row, marks, hints, mode }
    }

    /// What copy mode marks of the rows in view.
    fn marks(&self, on: &On) -> Vec<(Mark, Vec<CellRange>)> {
        let view = self.view();
        let cell = on.mode.cursor;
        // The bar's picked match, or else the one under the cursor.
        let matches = on.mode.search_matches();
        let picked = match &on.bar {
            Some(bar) => bar.selected.and_then(|index| matches.get(index)),
            None => matches.iter().find(|range| {
                (range.start.y, range.start.x) <= (cell.y, cell.x) && (cell.y, cell.x) <= (range.end.y, range.end.x)
            }),
        };
        let selection = on.mode.visual_selection_to(cell, |row| self.rows.row(row));
        let selected = match (on.mode.reflow_selection_ranges(), selection) {
            (Some(ranges), _) => ranges.iter().copied().filter(|range| in_view(range, view)).collect(),
            (None, Some(selection)) => seen(selection.range, selection.rectangle, view),
            (None, None) => Vec::new(),
        };
        let yanked = on.mode.yank_highlight_range();
        // What is yanked is seen, also over the cursor: that may be all that was
        // copied.
        let marks = [
            (Mark::Yanked(on.pulse), yanked.map_or_else(Vec::new, |range| seen(range, on.mode.yank_highlight_is_rectangle(), view))),
            // No cursor while the search bar is open: what it picks is shown.
            (Mark::Cursor, if on.bar.is_some() { Vec::new() } else { seen(CellRange { start: cell, end: cell }, false, view) }),
            (Mark::Selected, selected),
            (Mark::Picked, picked.map_or_else(Vec::new, |range| seen(*range, false, view))),
            (Mark::Found, matches_seen(matches, view).to_vec()),
        ];
        marks.into_iter().filter(|(_, ranges)| !ranges.is_empty()).collect()
    }

    /// How long the last yank is marked as it is now, if it is.
    fn pulse(&mut self) -> Option<Duration> {
        let on = self.mode.as_mut()?;
        let now = Instant::now();
        on.mode.clear_expired_yank_highlight(now);
        let (step, next) = yank_pulse_timing(on.mode.yank_highlight_remaining(now)?);
        on.pulse = yank_pulse_strength(step);
        Some(next)
    }

    fn view(&self) -> View<'_> {
        self.rows.view(self.top, self.height)
    }

    fn scroll(&mut self, scroll: Scroll) {
        let view = self.view();
        self.top = match scroll {
            Scroll::Stay => view.within(self.top),
            Scroll::Reveal(cell, padding) => view.revealed(cell.y, padding),
            Scroll::Top(top) => view.within(top),
        };
    }

    fn did(&mut self, input: Input) -> Result<(), Over> {
        let what = match input {
            Input::Typed { .. } if self.mode.is_none() => {
                self.link.done(&input);
                return Ok(());
            }
            Input::Typed { keys, .. } => return if self.away { Ok(()) } else { self.keys(&keys) },
            Input::Copying(what) => what,
            _ => return Ok(()),
        };
        match what {
            // Its pane does these.
            Copying::Open { .. } => {}
            // Its own size is a page's: see `Told::Fits`.
            Copying::Resize(_) if self.page.is_some() => {}
            Copying::Close => return Err(Over(None)),
            // They would move the view, which its hints are of.
            Copying::Scroll { .. } | Copying::Command { .. } | Copying::ScrollLine { .. } if self.hints.is_some() => {}
            Copying::Resize(size) => return self.resize(size),
            Copying::Scroll { rows, down } => {
                self.top = self.view().moved(rows > 0, rows.unsigned_abs());
                let leaves = self.mode.as_ref().is_some_and(|on| on.wheel && on.bar.is_none());
                if leaves && down && self.top == self.view().last_top() {
                    return Err(Over(None));
                }
            }
            Copying::Start(start) => self.start_mode(start),
            Copying::Command { forward } => return self.next_command(forward),
            // Moving the cursor only to keep it in view, as Ctrl+Y and Ctrl+E do.
            Copying::ScrollLine { down } => {
                let Some(on) = &mut self.mode else { return Ok(()) };
                let count = on.mode.command_navigation_count();
                return self.ask(|mut controller| controller.execute(CopyAction::Scroll { down, count })).map(drop);
            }
            Copying::Search(search) => return self.search(search),
            Copying::Land { cell, columns } => return self.land(cell, columns.into()),
            Copying::Hints { patterns } => self.hint(&patterns, Purpose::Navigate, None),
            Copying::PageHints { down } => {
                self.top = self.view().paged(down).viewport_top;
                self.hint_again();
            }
            Copying::YankTo(target) => {
                let Some(Hinting { purpose, .. }) = self.hints.take() else { return Ok(()) };
                return self.ask(|mut controller| controller.select_quick(purpose, target)).map(drop);
            }
            Copying::CloseHints => self.hints = None,
            Copying::TakenUp => self.away = false,
        }
        Ok(())
    }

    /// Copy mode starts, its cursor where the terminal's is, scrolled into view.
    fn start_mode(&mut self, Start { wheel, padding, words, .. }: Start) {
        match &mut self.mode {
            None => {
                self.begin(self.view().cursor, wheel, padding, words);
                self.reveal();
            }
            // A page's was not started by a window, which has these.
            Some(on) if self.page.is_some() => {
                on.mode.set_scroll_padding(padding);
                on.words = words;
            }
            Some(_) => {}
        }
    }

    /// Copy mode is on, its cursor at `cursor`.
    fn begin(&mut self, cursor: CellPosition, wheel: bool, padding: u32, words: Vec<String>) {
        let mut view = self.view();
        view.cursor = self.rows.resolve(cursor, false).unwrap_or(cursor);
        let mut mode = commands::copy_mode();
        mode.set_scroll_padding(padding);
        mode.start(self.link.number.into(), view);
        self.mode = Some(On { mode, pulse: 1.0, wheel, words, bar: None, query: None, refresh: None });
    }

    /// Scroll copy mode's cursor into view, with the rows around it.
    fn reveal(&mut self) {
        if let Some(on) = &self.mode {
            self.scroll(Scroll::Reveal(on.mode.cursor, on.mode.scroll_padding()));
        }
    }

    /// What one or more keys type, until one opens something or leaves: what
    /// comes with that key is not for what it opened.
    fn keys(&mut self, typed: &[keys::Event]) -> Result<(), Over> {
        if self.mode.is_some() {
            self.on().begin_input_batch();
        }
        for event in typed {
            let Some(on) = &mut self.mode else { return Ok(()) };
            let action = on.mode.input(event);
            if !self.ask(|mut controller| controller.execute(action))? {
                break;
            }
        }
        Ok(())
    }

    /// Ask copy mode's controller for an update with `ask`, over the rows and
    /// the prompts found in them, and do what it says. False when something was
    /// opened that has the keys now.
    fn ask(&mut self, ask: impl FnOnce(CopyController<'_, Document<'_>>) -> Result<CopyUpdate, String>) -> Result<bool, Over> {
        let view = self.rows.view(self.top, self.height);
        let Some(on) = &mut self.mode else { return Ok(true) };
        let document = Document {
            rows: &self.rows,
            generation: self.link.number.into(),
            commands: Commands { boundaries: &self.boundaries, patterns: &self.patterns },
        };
        match ask(CopyController::new(&mut on.mode, &document, view)) {
            Ok(update) => self.apply(update),
            Err(error) => Err(Over(Some(("Copy navigation failed", error)))),
        }
    }

    fn apply(&mut self, update: CopyUpdate) -> Result<bool, Over> {
        let Some(on) = &mut self.mode else { return Ok(true) };
        if update.changed {
            let scroll = match (update.reveal, update.viewport_top) {
                (Some(cell), _) => Scroll::Reveal(cell, on.mode.scroll_padding()),
                (None, Some(top)) => Scroll::Top(top),
                (None, None) => Scroll::Stay,
            };
            self.scroll(scroll);
        }
        for effect in update.effects {
            let Some(on) = &mut self.mode else { return Ok(true) };
            match effect {
                CopyEffect::BeginSearch { forward } => {
                    self.away = true;
                    self.link.say(Said::Search { typed: self.after, backward: !forward });
                    return Ok(false);
                }
                CopyEffect::Exit => return Err(Over(None)),
                CopyEffect::CopyText { text, .. } => self.link.send(Control::Copied { pane: self.link.pane, text }),
                CopyEffect::Search { pattern, forward, count, regex } => {
                    on.query = Some((pattern.clone(), regex, forward));
                    on.refresh = None;
                    match self.submit(pattern, regex) {
                        Ok(revision) => self.on().begin_search(revision, forward, count),
                        Err(error) => {
                            self.on().cancel_pending_search();
                            self.link.say_error("Search unavailable", error);
                        }
                    }
                }
                CopyEffect::ClearSearch { cancel_pending } => {
                    (on.query, on.refresh) = (None, None);
                    if cancel_pending {
                        self.cancel();
                    }
                }
                CopyEffect::QuickSelect { origin } => {
                    // Linewise yanks hint words: every row with text gets a label.
                    let words = on.words.clone();
                    self.hint(&words, Purpose::YankLines { origin }, Some(self.after));
                    if self.hints.is_some() {
                        self.away = true;
                        return Ok(false);
                    }
                }
                // Enter: nothing is opened from copy mode here.
                CopyEffect::Open { .. } => {}
                CopyEffect::OpenLineSplit { cursor } => {
                    self.away = true;
                    let row = cursor.y;
                    let rows = self.rows.around(row, SPLIT_AROUND);
                    self.link.say(Said::Split { typed: self.after, row, rows });
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Copy mode, which is on.
    fn on(&mut self) -> &mut CopyMode {
        &mut self.mode.as_mut().expect("copy mode is on").mode
    }

    /// Move the cursor to `requested`, as `motion` does, and show it; a position
    /// no longer there leaves.
    fn move_to(&mut self, motion: Motion, requested: CellPosition) -> Result<(), Over> {
        let Some(on) = &mut self.mode else { return Ok(()) };
        let Some(actual) = self.rows.resolve(requested, false) else {
            return Err(Over(Some(("Copy navigation failed", "This position is no longer available. Exit copy mode and try again.".into()))));
        };
        let rows = &self.rows;
        on.mode.moved_with_rows(motion, actual, |row| rows.row(row));
        self.reveal();
        Ok(())
    }

    /// Move to the prompt as many commands after the cursor as were typed, or
    /// before it.
    fn next_command(&mut self, forward: bool) -> Result<(), Over> {
        let Some(on) = &mut self.mode else { return Ok(()) };
        let count = on.mode.command_navigation_count();
        let boundaries = self.boundaries.get(&self.rows, self.link.number.into(), &self.patterns);
        match commands::jump_target(&boundaries, on.mode.cursor.y, forward, count) {
            // All configured prompt patterns are anchored at column zero. Reset
            // the preferred column just as a row-start motion does.
            Some(cell) => self.move_to(Motion::RowStart, cell),
            None => Ok(()),
        }
    }

    /// Land at `target`, which a picker or a quick select chose while the copy
    /// was, or as it still is, laid out in so many columns. A search still
    /// pending does not move the cursor after; copy mode's own stays for n and N.
    fn land(&mut self, target: CellPosition, columns: u32) -> Result<(), Over> {
        self.hints = None;
        if self.mode.is_none() {
            return Ok(());
        }
        self.cancel();
        let mode = self.on();
        mode.cancel_pending_search();
        mode.clear_pending_for_navigation();
        let target = if columns == self.rows.columns() { Some(target) } else { self.rows.carried(&self.rows.rewrapped(columns), target) };
        // One that is not there is past all rows.
        self.move_to(Motion::CharacterJump, target.unwrap_or(CellPosition { x: 0, y: u64::MAX }))
    }

    /// Search the rows for `query`: the number its result comes with.
    fn submit(&mut self, query: String, regex: bool) -> Result<u64, String> {
        let ticket = self.search.submit(self.link.number.into(), self.rows.clone(), query, regex)?;
        let revision = ticket.query_revision;
        self.ticket = Some(ticket);
        Ok(revision)
    }

    fn cancel(&mut self) {
        self.ticket = None;
        self.search.cancel();
    }

    /// What is done in the search bar.
    fn search(&mut self, search: Search) -> Result<(), Over> {
        let top = self.top;
        let Some(on) = &mut self.mode else { return Ok(()) };
        match search {
            Search::Open { backward } => {
                on.mode.cancel_pending_search();
                let bar = Bar {
                    backward,
                    text: String::new(),
                    regex: false,
                    revision: None,
                    selected: None,
                    error: None,
                    opened_top: Some(top),
                };
                on.bar = Some(bar);
                self.search_for_bar();
            }
            Search::Query { text, regex } => {
                if let Some(bar) = &mut on.bar {
                    (bar.text, bar.regex) = (text, regex);
                    self.search_for_bar();
                }
            }
            Search::Navigate { previous } => {
                let count = on.mode.search_matches().len();
                if let Some(bar) = &mut on.bar {
                    bar.selected = navigate_match_index(bar.selected, count, previous);
                    self.show_picked();
                }
            }
            Search::Accept => return self.accept_search(),
            Search::Cancel => {
                let Some(bar) = on.bar.take() else { return Ok(()) };
                on.mode.adopt_search(0, Vec::new());
                let query = on.query.clone();
                self.cancel();
                if let Some((pattern, regex, _)) = query {
                    self.restart_search(pattern, regex);
                }
                match bar.opened_top {
                    Some(top) => self.scroll(Scroll::Top(top)),
                    None => self.reveal(),
                }
            }
        }
        Ok(())
    }

    /// Search for what the bar has.
    fn search_for_bar(&mut self) {
        let Some(bar) = self.mode.as_mut().and_then(|on| on.bar.as_mut()) else { return };
        let (text, regex) = (bar.text.clone(), bar.regex);
        let submitted = self.submit(text, regex);
        let Some(bar) = self.mode.as_mut().and_then(|on| on.bar.as_mut()) else { return };
        match submitted {
            Ok(revision) => bar.revision = Some(revision),
            Err(error) => {
                (bar.revision, bar.error) = (None, Some(error.clone()));
                self.link.say_error("Search unavailable", error);
            }
        }
    }

    /// The bar was closed with the match it picked: the cursor goes there, and
    /// its search stays copy mode's for n and N, unless it is in error. What it
    /// searches for is waited for, and what is done meanwhile comes after.
    fn accept_search(&mut self) -> Result<(), Over> {
        while self.mode.as_ref().and_then(|on| on.bar.as_ref()).is_some_and(|bar| bar.revision.is_some()) {
            match self.heard.recv() {
                Ok(Told::Searched) => self.searched()?,
                // The copy is let go, and the loop hears of it next.
                Ok(Told::Gone) | Err(_) => {
                    self.waiting.push_front(Told::Gone);
                    return Ok(());
                }
                Ok(told) => self.waiting.push_back(told),
            }
        }
        let Some(on) = &mut self.mode else { return Ok(()) };
        let Some(bar) = on.bar.take() else { return Ok(()) };
        let picked = bar.selected.and_then(|index| on.mode.search_matches().get(index)).map(|range| range.start);
        on.query = bar.error.is_none().then_some((bar.text, bar.regex, !bar.backward));
        self.cancel();
        match picked {
            Some(target) => self.move_to(Motion::CharacterJump, target),
            None => {
                self.reveal();
                Ok(())
            }
        }
    }

    /// The view has the match the bar picked, or is where it was as it opened.
    fn show_picked(&mut self) {
        let Some(on) = &self.mode else { return };
        let Some(bar) = &on.bar else { return };
        let picked = bar.selected.and_then(|index| on.mode.search_matches().get(index));
        let scroll = match (picked, bar.opened_top) {
            (Some(range), _) => Scroll::Reveal(range.start, on.mode.scroll_padding()),
            (None, Some(top)) => Scroll::Top(top),
            (None, None) => Scroll::Reveal(on.mode.cursor, on.mode.scroll_padding()),
        };
        self.scroll(scroll);
    }

    /// A search's result, if it is still wanted: the bar's, copy mode's, or copy
    /// mode's found again after a resize or the bar.
    fn searched(&mut self) -> Result<(), Over> {
        let result = self.search.take_latest_result();
        let Some(on) = &mut self.mode else { return Ok(()) };
        let result = match result {
            Ok(Some(result)) => result,
            Ok(None) => return Ok(()),
            Err(error) => {
                on.mode.cancel_pending_search();
                if let Some(bar) = &mut on.bar {
                    (bar.revision, bar.error) = (None, Some(error.clone()));
                }
                self.link.say_error("Search failed", error);
                return Ok(());
            }
        };
        if let Some(bar) = &mut on.bar {
            if bar.revision == Some(result.query_revision) {
                bar.take(&mut on.mode, result);
                self.show_picked();
            }
            return Ok(());
        }
        if on.refresh == Some(result.query_revision) {
            on.refresh = None;
            if let Some(error) = result.error {
                self.link.say_error("Copy search failed", error);
            } else if let Some(&(_, _, forward)) = on.query.as_ref() {
                // Found again where it now is, n still going its way; the
                // cursor stays.
                on.mode.begin_search(result.query_revision, forward, 1);
                on.mode.finish_search(result.query_revision, result.matches);
            }
        } else if on.mode.search_accepts_result(result.query_revision) {
            if let Some(error) = result.error {
                on.mode.cancel_pending_search();
                self.link.say_error("Copy search failed", error);
                return Ok(());
            }
            return self.ask(|mut controller| controller.finish_search(result.query_revision, result.matches, None)).map(drop);
        }
        Ok(())
    }

    /// Find copy mode's search again, after a resize or the bar, without moving
    /// its cursor: see `searched`.
    fn restart_search(&mut self, pattern: String, regex: bool) {
        match self.submit(pattern, regex) {
            Ok(revision) => {
                if let Some(on) = &mut self.mode {
                    on.refresh = Some(revision);
                }
            }
            Err(error) => self.link.say_error("Search unavailable", error),
        }
    }

    /// Hint what matches `patterns` of the rows in view, for `purpose`: a key
    /// opened it if it is the one `typed`. Those that are no patterns match
    /// nothing: the window has checked them.
    fn hint(&mut self, patterns: &[String], purpose: Purpose, typed: Option<u32>) {
        let patterns = patterns.iter().filter_map(|pattern| regex::Regex::new(pattern).ok()).collect();
        self.hints = Some(Hinting { patterns, purpose, number: 0 });
        self.find_hints(typed);
    }

    fn hint_again(&mut self) {
        self.find_hints(None);
    }

    fn find_hints(&mut self, typed: Option<u32>) {
        let view = self.rows.view(self.top, self.height);
        let Some(hinting) = &mut self.hints else { return };
        let Some(found) = matches_in_view(view, &hinting.patterns, |row| self.rows.row(row), |_| true) else {
            self.hints = None;
            self.link.say(Said::NoHints);
            self.link.say_error("Quick select unavailable", "Unable to read the terminal snapshot".into());
            return;
        };
        self.hinted += 1;
        hinting.number = self.hinted;
        let hint = |range: CellRange| Hint { range, text: self.rows.text(range, false, false).unwrap_or_default() };
        let origin = match hinting.purpose {
            Purpose::YankLines { origin } => Some(origin),
            Purpose::Navigate => None,
        };
        self.link.say(Said::Hints(Hints {
            number: self.hinted,
            typed,
            origin,
            top: view.viewport_top.row,
            size: [view.columns as u16, view.viewport_rows as u16],
            hints: found.into_iter().map(hint).collect(),
        }));
    }

    /// The text copy mode has selected, if any, or the terminal while that is off.
    fn selected_text(&self) -> String {
        let Some(on) = &self.mode else {
            let shell = self.link.shell.upgrade();
            return shell.map(|shell| shell.state.lock().unwrap().terminal.selected_text()).unwrap_or_default();
        };
        if let Some(text) = on.mode.reflow_selection_text() {
            return text.to_owned();
        }
        let selection = on.mode.visual_selection_to(on.mode.cursor, |row| self.rows.row(row));
        selection.and_then(|selection| selection_text(&self.rows, &selection).ok()).unwrap_or_default()
    }

    /// Say what is at the terminal's cursor, and at copy mode's: the line that is
    /// on, and the part of it before the cursor. A line that wraps is given
    /// whole.
    fn say_at_cursor(&self, ask: u64) {
        let Some(shell) = self.link.shell.upgrade() else { return };
        let mut at = shell.state.lock().unwrap().terminal.at_cursor();
        if let Some((mut line, byte)) = self.mode.as_ref().and_then(|on| on.mode.line_under_cursor(|row| self.rows.row(row))) {
            // A terminal row is blank cells out to the window's width.
            line.truncate(line.trim_end().len());
            at.copy_line_before = line[..byte.min(line.len())].to_owned();
            at.copy_line = line;
        }
        self.link.send(Control::AtCursor { ask, at });
    }

    /// Lay the rows out again for a view of another size, with the positions
    /// that copy mode has carried along to where their text went, and search and
    /// hint again. The cursor is scrolled into view, which a lower view can leave
    /// it out of, unless something is over copy mode.
    fn resize(&mut self, size: [u16; 2]) -> Result<(), Over> {
        self.size = size;
        let [columns, height] = size.map(|cells| u32::from(cells.max(1)));
        let cell = self.page.as_ref().map_or(self.rows.pixels(), |page| page.cell);
        if self.left || (columns, height, cell) == (self.rows.columns(), self.height, self.rows.pixels()) {
            return Ok(());
        }
        self.cancel();
        // Whoever turned the wheel on a page has its cursor behind them.
        let reveals = self.page.is_none() || self.mode.as_ref().is_some_and(|on| self.view().visible().contains(&on.mode.cursor.y));
        let before = self.rows.clone();
        let mut cells = vec![CellPosition { x: 0, y: self.top.row }];
        let anchors = match self.mode.as_ref().map(|on| capture(&on.mode, &before, &mut cells)).transpose() {
            Ok(anchors) => anchors,
            Err(error) => return Err(Over(Some(("Snapshot resize failed", error)))),
        };
        if let Some(Hinting { purpose: Purpose::YankLines { origin }, .. }) = &self.hints {
            cells.push(*origin);
        }
        let rows = match self.page {
            Some(_) => before.fitted(columns, cell),
            None => before.resized(columns, self.height as usize, height as usize),
        };
        for cell in &mut cells {
            *cell = rows.carried(&before, *cell).expect("a cell of the copy");
        }
        (self.rows, self.height) = (Arc::new(rows), height);
        self.scroll(Scroll::Top(Top { row: cells[0].y, ..self.top }));
        self.boundaries.clear();
        if let Some(Hinting { purpose: Purpose::YankLines { origin }, .. }) = &mut self.hints {
            *origin = cells[cells.len() - 1];
        }
        self.hint_again();
        let view = self.rows.view(self.top, self.height);
        let (Some(on), Some(anchors)) = (&mut self.mode, anchors) else { return Ok(()) };
        if let Err(error) = restore(&mut on.mode, anchors, &cells, view, &self.rows) {
            return Err(Over(Some(("Snapshot resize failed", error))));
        }
        let query = on.query.clone();
        if let Some(bar) = &mut on.bar {
            (bar.selected, bar.opened_top) = (None, None);
            self.search_for_bar();
            return Ok(());
        }
        if let Some((pattern, regex, _)) = query {
            self.restart_search(pattern, regex);
        }
        if reveals && self.hints.is_none() {
            self.reveal();
        }
        Ok(())
    }
}

impl Bar {
    /// Its search has `result`: it becomes copy mode's search, in the bar's
    /// direction for n and N, and the match picked is the next one from copy
    /// mode's cursor. A query in error finds nothing.
    fn take(&mut self, mode: &mut CopyMode, result: SearchResult) {
        let matches = if result.error.is_some() { Vec::new() } else { result.matches };
        mode.begin_search(result.query_revision, !self.backward, 1);
        let next = mode.finish_search(result.query_revision, matches);
        self.selected = next.and_then(|next| mode.search_matches().iter().position(|range| range.start == next));
        self.error = result.error;
        self.revision = None;
    }
}

fn in_view(range: &CellRange, view: View) -> bool {
    let rows = view.visible();
    range.start.y < rows.end && range.end.y >= rows.start
}

/// What is in `view` of a range, which may be a rectangle.
fn seen(range: CellRange, rectangle: bool, view: View) -> Vec<CellRange> {
    if rectangle {
        let rows = view.visible();
        rectangle_row_ranges(range, rows.start, rows.end - rows.start)
    } else {
        Some(range).filter(|range| in_view(range, view)).into_iter().collect()
    }
}

/// The matches in `view`. They are given from the last to the first, and there
/// can be many.
fn matches_seen<'a>(matches: &'a [CellRange], view: View) -> &'a [CellRange] {
    let rows = view.visible();
    let matches = &matches[matches.partition_point(|range| range.start.y >= rows.end)..];
    &matches[..matches.partition_point(|range| range.end.y >= rows.start)]
}

/// The rows as copy mode's controller reads them, which `ic`/`ac` select
/// commands of.
struct Document<'a> {
    rows: &'a HeldRows,
    generation: u64,
    commands: Commands<'a>,
}

impl CopyNavigationDocument for Document<'_> {
    fn host_object(&self, key: char, object: WordObject, count: u32, cursor: CellPosition) -> Result<Option<CopySelection>, String> {
        Ok((key == commands::OBJECT_KEY)
            .then(|| self.commands.selection(self.rows, self.generation, object, count, cursor.y))
            .flatten())
    }

    fn text_row(&self, row: u64) -> Result<Option<TextRow>, String> {
        Ok(self.rows.row(row))
    }

    fn resolve_cell(&self, cell: CellPosition, right: bool) -> Result<CellPosition, String> {
        self.rows.resolve(cell, right).ok_or_else(|| "Unable to resolve copy-mode snapshot cell".into())
    }

    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        selection_text(self.rows, selection)
    }
}

fn selection_text(rows: &HeldRows, selection: &CopySelection) -> Result<String, String> {
    let mut text = (rows.text(selection.range, selection.trim, selection.rectangle))
        .ok_or("The selected text is no longer available")?;
    if selection.linewise {
        text.push('\n');
    }
    Ok(text)
}

/// Where among the cells that a resize carries along those of copy mode are,
/// and what was selected.
struct Anchors {
    offset: usize,
    has_anchor: bool,
    range_count: usize,
    text: Option<String>,
}

fn capture(mode: &CopyMode, rows: &HeldRows, cells: &mut Vec<CellPosition>) -> Result<Anchors, String> {
    let offset = cells.len();
    cells.push(mode.cursor);
    cells.extend(mode.visual_anchor);
    let selection = mode.visual_selection_to(mode.cursor, |row| rows.row(row));
    if mode.visual_anchor.is_some() && selection.is_none() {
        return Err("Unable to preserve selection during resize".into());
    }
    let text = match mode.reflow_selection_text() {
        Some(text) => Some(text.to_owned()),
        None => selection.as_ref().map(|selection| selection_text(rows, selection)).transpose()?,
    };
    let ranges = match (mode.reflow_selection_ranges(), selection) {
        (Some(ranges), _) => ranges.to_vec(),
        (None, Some(selection)) if selection.rectangle => rectangle_row_ranges(selection.range, 0, mode.total_rows()),
        (None, selection) => selection.into_iter().map(|selection| selection.range).collect(),
    };
    for range in &ranges {
        cells.extend([range.start, range.end]);
    }
    Ok(Anchors { offset, has_anchor: mode.visual_anchor.is_some(), range_count: ranges.len(), text })
}

fn restore(mode: &mut CopyMode, anchors: Anchors, cells: &[CellPosition], view: View, rows: &HeldRows) -> Result<(), String> {
    let cursor = cells[anchors.offset];
    let anchor = anchors.has_anchor.then(|| cells[anchors.offset + 1]);
    let start = anchors.offset + 1 + usize::from(anchors.has_anchor);
    let ranges = cells[start..start + anchors.range_count * 2]
        .chunks_exact(2)
        .map(|pair| CellRange { start: pair[0], end: pair[1] })
        .collect();
    mode.apply_reflow(view, cursor, anchor, ranges, anchors.text);
    if mode.visual_mode == VisualMode::Linewise
        && let Some(range) = mode.reflow_selection_ranges().and_then(|ranges| ranges.first()).copied()
    {
        // Reflow tracks text positions, so a pin in old trailing blanks can
        // land at the last text cell. Linewise highlighting still covers the
        // entire logical line, including all of its new wrapped rows.
        let expanded = (mode.linewise_range_between(range.start, range.end, |row| rows.row(row)))
            .ok_or("Unable to restore linewise selection after resize")?;
        let text = mode.reflow_selection_text().map(str::to_owned);
        mode.apply_reflow(view, cursor, anchor, vec![expanded], text);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

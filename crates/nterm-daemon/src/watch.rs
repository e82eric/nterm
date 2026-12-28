//! What a pane shows, sent to the windows that watch it.
//!
//! Each is sent the whole screen once, and then what is different: at once if
//! nothing is on its way to it, and otherwise when it says that it took the
//! last. What a pane showed in between is never sent, so a window or a
//! connection that is slow has one screen to come at the most, and neither the
//! shell nor another pane waits for it.
//!
//! A pane has one thread for it, which has the pane's lock only while it reads
//! the rows.
use crate::copying::Copy;
use crate::pictures;
use crate::server::{Outbox, Shell, State};
use nterm_session::screen::Screen;
use nterm_session::protocol::{Control, Frame, PaneId};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a program can hold its screen (mode 2026): as long as a terminal
/// of Ghostty's lets it.
const HOLD: Duration = Duration::from_secs(1);
/// The shortest time between two names that a window is told of a pane.
const NAMES: Duration = Duration::from_millis(100);

/// Which screen it is: that of a copy with this number, or else the terminal's,
/// at that turn of its.
type Turn = (Option<u32>, u64);

/// One that watches a pane, which need not be the window that shows it.
pub(crate) struct Watcher {
    /// The client's number for this, which may watch a pane more than once.
    number: u32,
    client: u64,
    /// It is shown the client's copy of the rows while there is one. All are shown a page.
    copy: bool,
    outbox: Outbox,
    /// The screen it has once it took all that was sent.
    sent: Option<Arc<Screen>>,
    turn: Option<Turn>,
    /// It has yet to say that it took the last.
    waits: bool,
}

impl Watcher {
    pub(crate) fn new(client: u64, number: u32, copy: bool, outbox: Outbox) -> Self {
        Self { number, client, copy, outbox, sent: None, turn: None, waits: false }
    }

    pub(crate) fn is(&self, client: u64, number: u32) -> bool {
        (self.client, self.number) == (client, number)
    }

    pub(crate) fn of(&self, client: u64) -> bool {
        self.client == client
    }

    /// It took what was last sent.
    pub(crate) fn took(&mut self) {
        self.waits = false;
    }

    /// What it is shown in place of the terminal's screen, if anything.
    fn copy(&self, copies: &[Copy]) -> Option<(Turn, Arc<Screen>)> {
        copies.iter().find(|copy| copy.is_page() || self.copy && copy.of(self.client)).and_then(Copy::shown)
    }

    /// Whether it is one of `client`'s and is shown the terminal's screen.
    pub(crate) fn sees_terminal(&self, client: u64, copies: &[Copy]) -> bool {
        self.client == client && self.copy(copies).is_none()
    }

    fn is_due(&self, turn: Turn) -> bool {
        !self.waits && self.turn != Some(turn)
    }
}

/// Send what `shell` shows until it has ended.
pub(crate) fn run(shell: &Arc<Shell>) {
    // The screen last read, and the turn it is of.
    let mut last: Option<(u64, Arc<Screen>)> = None;
    let mut named = Instant::now() - NAMES;
    let mut state = shell.state.lock().unwrap();
    loop {
        let now = Instant::now();
        let held = state.terminal.held_since().map(|since| since + HOLD);
        if held.is_some_and(|until| now >= until) {
            state.terminal.end_hold();
        }
        let State { watchers, copies, terminal, .. } = &mut *state;
        let seen = watchers.iter().any(|watcher| watcher.copy(copies).is_none());
        let moves = if seen { terminal.animate() } else { None };
        let turn = terminal.turn();
        let wanted = watchers.iter().any(|watcher| watcher.copy(copies).is_none() && watcher.is_due((None, turn)));
        let known = last.as_ref().is_some_and(|(of, _)| *of == turn);
        let reads = wanted && (known || terminal.can_be_read());
        let due: Vec<_> = (watchers.iter_mut())
            .filter_map(|watcher| {
                let (turn, copy) = match watcher.copy(copies) {
                    Some((turn, screen)) => (turn, Some(screen)),
                    None => ((None, turn), None),
                };
                if !watcher.is_due(turn) || copy.is_none() && !reads {
                    return None;
                }
                (watcher.turn, watcher.waits) = (Some(turn), true);
                Some((watcher.client, watcher.number, watcher.outbox.clone(), watcher.sent.clone(), copy))
            })
            .collect();
        if !due.is_empty() {
            if reads && !known {
                last = None;
            }
            let rows = if reads && !known { terminal.read() } else { None };
            drop(state);
            if let Some(rows) = rows {
                last = Some((turn, Arc::new(rows.screen())));
            }
            let mut done = Vec::new();
            for (client, number, outbox, sent, copy) in due {
                let screen = copy.or_else(|| last.as_ref().map(|(_, screen)| screen.clone()));
                let change = screen.as_ref().and_then(|screen| screen.since(sent.as_deref()));
                done.push((client, number, screen.filter(|_| change.is_some())));
                if let Some(change) = change {
                    let _ = outbox.send(Frame::Changed { watch: number, bytes: change.encode() }.encode());
                }
            }
            state = shell.state.lock().unwrap();
            for (client, number, changed) in done {
                for watcher in state.watchers.iter_mut().filter(|watcher| watcher.is(client, number)) {
                    if changed.is_some() {
                        watcher.sent = changed.clone();
                    } else {
                        watcher.took();
                    }
                }
            }
            if let Some((_, screen)) = last.as_ref().filter(|_| reads) {
                state.shows = pictures::of(&screen.pictures);
                pictures::send(shell, &mut state);
            }
            continue;
        }
        let name = (state.terminal.is_renamed() && state.taken.is_some()).then(|| named + NAMES);
        if name.is_some_and(|at| now >= at) {
            named = now;
            let told = name_of(shell.id, &mut state.terminal);
            state.send(Frame::Control(told).encode());
            continue;
        }
        if state.has_ended() {
            return;
        }
        let until = held.into_iter().chain(name).chain(moves).min();
        state = match until {
            Some(until) => shell.changed.wait_timeout(state, until.saturating_duration_since(now)).unwrap().0,
            None => shell.changed.wait(state).unwrap(),
        };
    }
}

/// What `terminal` is called now.
fn name_of(pane: PaneId, terminal: &mut crate::vt::Terminal) -> Control {
    let (title, pwd) = terminal.name();
    Control::Named { pane, title, pwd }
}

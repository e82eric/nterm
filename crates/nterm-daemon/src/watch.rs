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
use crate::pictures;
use crate::server::{Outbox, Shell};
use nterm_session::lines::screen::Screen;
use nterm_session::protocol::{Control, Frame, PaneId};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a program can hold its screen (mode 2026): as long as a terminal
/// of Ghostty's lets it.
const HOLD: Duration = Duration::from_secs(1);
/// The shortest time between two names that a window is told of a pane.
const NAMES: Duration = Duration::from_millis(100);

/// One that watches a pane, which need not be the window that shows it.
pub(crate) struct Watcher {
    /// The client's number for this, which may watch a pane more than once.
    number: u32,
    client: u64,
    outbox: Outbox,
    /// The screen it has once it took all that was sent.
    sent: Option<Arc<Screen>>,
    /// The turn of the terminal's which that is of.
    turn: Option<u64>,
    /// It has yet to say that it took the last.
    waits: bool,
}

impl Watcher {
    pub(crate) fn new(client: u64, number: u32, outbox: Outbox) -> Self {
        Self { number, client, outbox, sent: None, turn: None, waits: false }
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

    fn is_due(&self, turn: u64) -> bool {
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
        let moves = if state.watchers.is_empty() { None } else { state.terminal.animate() };
        let turn = state.terminal.turn();
        let wanted = state.watchers.iter().any(|watcher| watcher.is_due(turn));
        let known = last.as_ref().is_some_and(|(of, _)| *of == turn);
        if wanted && (known || state.terminal.can_be_read()) {
            if !known {
                last = None;
            }
            let rows = if known { None } else { state.terminal.read() };
            let due: Vec<_> = state
                .watchers
                .iter_mut()
                .filter(|watcher| watcher.is_due(turn))
                .map(|watcher| {
                    (watcher.turn, watcher.waits) = (Some(turn), true);
                    (watcher.client, watcher.number, watcher.outbox.clone(), watcher.sent.clone())
                })
                .collect();
            drop(state);
            if let Some(rows) = rows {
                last = Some((turn, Arc::new(rows.screen())));
            }
            let mut done = Vec::new();
            for (client, number, outbox, sent) in due {
                let change = last.as_ref().and_then(|(_, screen)| screen.since(sent.as_deref()));
                done.push((client, number, change.is_some()));
                if let Some(change) = change {
                    let _ = outbox.send(Frame::Changed { watch: number, bytes: change.encode() }.encode());
                }
            }
            state = shell.state.lock().unwrap();
            for (client, number, changed) in done {
                for watcher in state.watchers.iter_mut().filter(|watcher| watcher.is(client, number)) {
                    if changed {
                        watcher.sent = last.as_ref().map(|(_, screen)| screen.clone());
                    } else {
                        watcher.took();
                    }
                }
            }
            if let Some((_, screen)) = &last {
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

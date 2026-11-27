//! The daemon proper: panes that outlive the UIs attached to them.
//!
//! Threads, per pane: one reads the shell's output into the pane's terminal
//! and forwards it; one writes to the shell; one waits for the shell to end.
//! Per connection: one reads the UI's messages; one writes to the UI.
//!
//! Nothing that can block on the shell or on a UI happens under a pane's
//! lock. Writes to either go through a queue with its own thread.

use crate::{
    conpty,
    log::{log, trace},
    picker::{Opening, Pickers, Showing},
    vt::Terminal,
};
use nterm_session::{
    GHOSTTY_REVISION,
    pipe::{Connection, Listener},
    shell::{DAEMON_VARIABLE, PANE_VARIABLE, PIPE_VARIABLE, PROGRAM_VARIABLE, SHARE_VARIABLE},
    protocol::{
        Control, Frame, PROTOCOL_VERSION, PaneId, PaneInfo, SessionInfo, Size, TerminalSettings,
    },
};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, BufReader, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant},
};

pub struct Options {
    pub session: String,
    /// How long to stay with no panes and no UI before exiting.
    pub idle: Duration,
    /// The file of the pickers of this machine, in place of looking for
    /// it: see `configured`.
    pub pickers: Option<std::path::PathBuf>,
}

/// Encoded frames on their way to one UI, or to one program in a shell.
type Outbox = Sender<Vec<u8>>;

/// Queued in place of a frame: write what was queued before it, then close
/// the connection. No frame is empty.
const CLOSE: &[u8] = &[];

struct Session {
    name: String,
    panes: Mutex<HashMap<PaneId, Arc<Pane>>>,
    /// The panes a UI has asked for whose shells are not started: each waits
    /// for the UI to say what size it is. They are kept apart from `panes`,
    /// every one of which has a shell.
    waiting: Mutex<HashMap<PaneId, Waiting>>,
    /// Where the UI that shows a session shows it, by the session's name,
    /// as the UI last said: see `Control::Space`.
    spaces: Mutex<HashMap<String, nterm_session::layout::Space>>,
    next_pane: AtomicU32,
    next_client: AtomicU64,
    /// What the UI last sent; new panes start from it.
    settings: Mutex<TerminalSettings>,
    /// The UIs' sessions, by the names the UIs gave them.
    sessions: Mutex<BTreeMap<String, Saved>>,
    /// Sent to when the sessions, or anything a UI is told of them, may have
    /// changed: see `tell_sessions`.
    sessions_changed: Sender<()>,
    clients: Mutex<HashMap<u64, Outbox>>,
    /// The conversations under way between programs in shells and UIs.
    channels: Mutex<HashMap<u32, Channel>>,
    next_channel: AtomicU32,
    /// The pickers the daemon is running for programs in shells.
    pickers: Pickers,
}

/// A program in a pane's shell talking to the UI attached to that pane. The
/// daemon passes their messages on unread. It lasts until either ends it, or
/// the UI leaves the pane.
struct Channel {
    pane: PaneId,
    /// The UI's client number and the way to it.
    ui: u64,
    ui_outbox: Outbox,
    /// The way to the program.
    shell: Outbox,
}

/// One workspace of a UI: the panes in it, and the UI's own account of how
/// they are laid out, which the daemon keeps and does not read.
struct Saved {
    panes: Vec<PaneId>,
    layout: nterm_session::layout::Workspace,
    /// How many changes the daemon itself has made to the layout.
    changes: u64,
}

/// A pane asked for and not started: what it is to run and where, and the
/// client that asked, which alone starts it.
struct Waiting {
    client: u64,
    command: String,
    cwd: Option<String>,
}

struct Pane {
    id: PaneId,
    command: String,
    process: conpty::Process,
    /// Bytes for the shell: the UI's input and the terminal's replies, in the
    /// order they were queued.
    input: Sender<Vec<u8>>,
    state: Mutex<State>,
}

struct State {
    terminal: Terminal,
    /// Gone once the shell has ended.
    console: Option<conpty::Console>,
    size: Size,
    /// The UI that shows this pane and gets its output. A pane is shown by
    /// one UI at a time.
    shown: Option<(u64, Outbox)>,
    exited: Option<u32>,
    /// The shell's output has ended. That it has before the shell did is
    /// what is left when the pseudoconsole goes on its own.
    silent: bool,
    /// Forget the pane as soon as its shell has ended.
    closing: bool,
}

impl Pane {
    fn info(&self) -> PaneInfo {
        self.info_of(&mut self.state.lock().unwrap())
    }

    /// The pane's info, for a caller that holds its state.
    fn info_of(&self, state: &mut State) -> PaneInfo {
        PaneInfo {
            title: state.terminal.title(),
            pwd: state.terminal.pwd(),
            pane: self.id,
            pid: self.process.pid,
            creation_time: self.process.creation_time,
            command: self.command.clone(),
            size: state.size,
            exited: state.exited,
            attached: state.shown.is_some(),
        }
    }
}

impl State {
    /// Send a frame to the UI that shows the pane. One that cannot be sent
    /// to has gone, and no longer shows it.
    fn send(&mut self, frame: Vec<u8>) {
        self.shown.take_if(|(_, outbox)| outbox.send(frame).is_err());
    }

    /// Reflow the terminal, then tell the pseudoconsole, as the UI's own
    /// terminal did when it owned the shell.
    fn resize(&mut self, pane: &Pane, size: Size) {
        if size.cols == 0 || size.rows == 0 || size == self.size || self.exited.is_some() {
            return;
        }
        let grid_changed = (size.cols, size.rows) != (self.size.cols, self.size.rows);
        self.size = size;
        let replies = self.terminal.resize(size);
        if !replies.is_empty() {
            let _ = pane.input.send(replies);
        }
        if grid_changed && let Some(console) = &self.console {
            console.resize(size.cols, size.rows);
        }
    }

    /// The pane's screen, for a UI to start from when it takes the pane
    /// or to look at. `pictures` for the pixels of the pictures on it.
    fn send_screen(&mut self, pane: PaneId, to: &Outbox, pictures: bool) -> bool {
        let frame = Frame::Screen { pane, bytes: self.terminal.screen(pictures) }.encode();
        to.send(frame).is_ok()
    }
}

impl Session {
    fn pane(&self, id: PaneId) -> Option<Arc<Pane>> {
        self.panes.lock().unwrap().get(&id).cloned()
    }

    /// The folder pane `id`'s shell last reported, if there is one on this
    /// machine: where a shell started beside it starts.
    fn folder_of(&self, id: PaneId) -> Option<String> {
        let reported = self.pane(id)?.state.lock().unwrap().terminal.pwd()?;
        let folder = nterm_session::reported_folder(&reported);
        std::path::Path::new(&folder).is_dir().then_some(folder)
    }

    fn broadcast(&self, control: Control) {
        let frame = Frame::Control(control).encode();
        for outbox in self.clients.lock().unwrap().values() {
            let _ = outbox.send(frame.clone());
        }
    }

    /// The sessions may have changed; the UIs are told if they have. Nothing
    /// is worked out here, so this is safe under any lock.
    fn sessions_changed(&self) {
        let _ = self.sessions_changed.send(());
    }

    /// Every session with the shells of it that are running, and last the
    /// running shells in none. A session with no running shell is forgotten
    /// here: nothing could show it again.
    fn sessions(&self) -> Vec<SessionInfo> {
        let mut panes: Vec<Arc<Pane>> = self.panes.lock().unwrap().values().cloned().collect();
        panes.sort_by_key(|pane| pane.id);
        let mut running: BTreeMap<PaneId, PaneInfo> = panes
            .iter()
            .map(|pane| (pane.id, pane.info()))
            .filter(|(_, info)| info.exited.is_none())
            .collect();
        // A pane that waits to be started keeps its session, which is not
        // listed until a shell of it runs.
        let waiting: Vec<PaneId> = self.waiting.lock().unwrap().keys().copied().collect();
        let mut sessions = self.sessions.lock().unwrap();
        let mut listed = Vec::new();
        sessions.retain(|id, saved| {
            let panes: Vec<PaneInfo> =
                saved.panes.iter().filter_map(|pane| running.remove(pane)).collect();
            let runs = !panes.is_empty();
            if runs {
                listed.push(SessionInfo { id: id.clone(), panes, layout: Some(saved.layout.clone()) });
            }
            runs || saved.panes.iter().any(|pane| waiting.contains(pane))
        });
        if !running.is_empty() {
            let panes = running.into_values().collect();
            listed.push(SessionInfo { id: String::new(), panes, layout: None });
        }
        listed
    }

    /// End the conversations `which` picks. Each program is told and its
    /// connection closed; the UI is told too unless it is the one that has
    /// gone.
    fn end_channels(&self, which: impl Fn(u32, &Channel) -> bool, tell_ui: bool) {
        let ended: Vec<(u32, Channel)> = {
            let mut channels = self.channels.lock().unwrap();
            let numbers: Vec<u32> =
                channels.iter().filter(|(n, c)| which(**n, c)).map(|(n, _)| *n).collect();
            numbers.into_iter().filter_map(|n| Some((n, channels.remove(&n)?))).collect()
        };
        for (number, channel) in ended {
            let _ = channel.shell.send(Frame::Control(Control::ShellClosed { channel: 0 }).encode());
            let _ = channel.shell.send(CLOSE.to_vec());
            if tell_ui {
                let closed = Control::ShellClosed { channel: number };
                let _ = channel.ui_outbox.send(Frame::Control(closed).encode());
            }
        }
    }

    /// A pane that is to run `command` for client `client`, its shell not
    /// started: see `Control::Add`. The shell is told which pane it is, so
    /// the number is taken now. One whose shell does not start is not used
    /// again.
    fn add(&self, client: u64, command: String, cwd: Option<String>) -> PaneId {
        let id = self.next_pane.fetch_add(1, Ordering::Relaxed);
        self.waiting.lock().unwrap().insert(id, Waiting { client, command, cwd });
        id
    }

    /// Change the layout of session `name` for client `client`, which
    /// shows it. Returns each session the change has changed: its name,
    /// how many changes the daemon has made to it, its layout after this
    /// one, and the pane the change added. The session asked of is last.
    fn change_layout(
        &self,
        client: u64,
        name: &str,
        change: nterm_session::layout::Change,
    ) -> Result<Vec<(String, u64, nterm_session::layout::Workspace, Option<PaneId>)>, String> {
        use nterm_session::layout::{Change, Moved};
        let unknown = || format!("there is no workspace {name:?} here");
        // Take `panes` from the sessions they are in, other than `name`.
        // Gives each session that lost one, as it is after.
        let take = |sessions: &mut BTreeMap<String, Saved>, panes: &[PaneId]| {
            let mut left = Vec::new();
            for (other, saved) in sessions.iter_mut().filter(|(other, _)| other.as_str() != name) {
                let before = saved.panes.len();
                for pane in panes {
                    if saved.panes.contains(pane) {
                        saved.layout.take_out(*pane, false);
                        saved.panes.retain(|held| held != pane);
                    }
                }
                if saved.panes.len() != before {
                    saved.changes += 1;
                    left.push((other.clone(), saved.changes, saved.layout.clone(), None));
                }
            }
            sessions.retain(|_, saved| !saved.panes.is_empty());
            left
        };
        // A workspace is made as a UI says it is, once.
        if let Change::New { layout } = change {
            if name.is_empty() {
                return Err("a workspace needs a name".into());
            }
            let mut sessions = self.sessions.lock().unwrap();
            if sessions.contains_key(name) {
                return Err(format!("there is a workspace {name:?} here already"));
            }
            let panes = layout.members();
            let mut changed = take(&mut *sessions, &panes);
            sessions.insert(name.to_string(), Saved { panes, layout: layout.clone(), changes: 0 });
            drop(sessions);
            self.sessions_changed();
            changed.push((name.to_string(), 0, layout, None));
            return Ok(changed);
        }
        // A workspace is made around one new pane.
        if let Change::Make { command, cwd, beside, mode, name: called, appearance } = change {
            if name.is_empty() {
                return Err("a workspace needs a name".into());
            }
            if self.sessions.lock().unwrap().contains_key(name) {
                return Err(format!("there is a workspace {name:?} here already"));
            }
            // As `AddPane`: where the pane beside it is, when that is known.
            let folder = beside.and_then(|pane| self.folder_of(pane)).or(cwd);
            let added = self.add(client, command, folder);
            let layout = nterm_session::layout::Workspace {
                version: nterm_session::layout::VERSION,
                panes: vec![added],
                focused: Some(added),
                layout: mode,
                name: called,
                appearance,
                ..Default::default()
            };
            let saved = Saved { panes: vec![added], layout: layout.clone(), changes: 0 };
            self.sessions.lock().unwrap().insert(name.to_string(), saved);
            self.sessions_changed();
            return Ok(vec![(name.to_string(), 0, layout, Some(added))]);
        }
        if !self.sessions.lock().unwrap().contains_key(name) {
            return Err(unknown());
        }
        // A pane from another workspace, or from none.
        if let Change::Take { pane } = change {
            let known = self.pane(pane).is_some() || self.waiting.lock().unwrap().contains_key(&pane);
            let mut sessions = self.sessions.lock().unwrap();
            let held = sessions.get(name).ok_or_else(unknown)?.panes.contains(&pane);
            if !known && !held {
                return Err(format!("there is no pane {pane} here"));
            }
            let mut changed = if held { Vec::new() } else { take(&mut *sessions, &[pane]) };
            let saved = sessions.get_mut(name).ok_or_else(unknown)?;
            if !held {
                saved.layout.take_in(Moved::Pane(pane));
                saved.panes.push(pane);
                saved.changes += 1;
            }
            changed.push((name.to_string(), saved.changes, saved.layout.clone(), None));
            drop(sessions);
            self.sessions_changed();
            return Ok(changed);
        }
        // From one workspace to another, which may be new.
        if let Change::Move { pane, to, float } = &change {
            if to.is_empty() || to == name {
                return Err("a pane is moved to another workspace".into());
            }
            let mut sessions = self.sessions.lock().unwrap();
            let source = sessions.get_mut(name).ok_or_else(unknown)?;
            let Some(moved) = source.layout.take_out(*pane, *float) else {
                return Err(format!("the workspace has no pane {pane}"));
            };
            let gone = match &moved {
                Moved::Pane(pane) => vec![*pane],
                Moved::Float(float) => float.all(),
            };
            source.panes.retain(|pane| !gone.contains(pane));
            source.changes += 1;
            let from = (name.to_string(), source.changes, source.layout.clone(), None);
            if source.panes.is_empty() {
                sessions.remove(name);
            }
            let target = sessions
                .entry(to.clone())
                .or_insert_with(|| {
                    let layout = nterm_session::layout::Workspace { version: nterm_session::layout::VERSION, ..Default::default() };
                    Saved { panes: Vec::new(), layout, changes: 0 }
                });
            target.layout.take_in(moved);
            target.panes.extend(gone);
            target.changes += 1;
            let into = (to.clone(), target.changes, target.layout.clone(), None);
            drop(sessions);
            self.sessions_changed();
            return Ok(vec![into, from]);
        }
        // A pane's folder, unless it is said: where `beside`'s shell is.
        let folder = |cwd: Option<String>, beside: Option<PaneId>| {
            cwd.or_else(|| beside.and_then(|pane| self.folder_of(pane)))
        };
        // What is asked of the panes, before the sessions are held.
        let (added, change) = match change {
            Change::AddFloat { command, cwd, beside } => {
                let like = beside.and_then(|pane| self.pane(pane));
                // What is said, which may be the machine's own shell, or
                // else what the pane beside it runs.
                let like = like.map(|pane| pane.command.clone()).filter(|command| !command.is_empty());
                let command = command.clone().or(like);
                let command = command.ok_or("a float needs a command, or a pane whose command it runs")?;
                let added = self.add(client, command, folder(cwd.clone(), beside));
                (Some(added), Change::AddFloat { command: None, cwd, beside })
            }
            Change::AddPane { command, cwd, beside, float, after, focus } => {
                // As `Add`: where the pane beside it is, when that is known.
                let folder = beside.and_then(|pane| self.folder_of(pane)).or_else(|| cwd.clone());
                let added = self.add(client, command.clone(), folder);
                (Some(added), Change::AddPane { command, cwd, beside, float, after, focus })
            }
            change => (None, change),
        };
        let mut sessions = self.sessions.lock().unwrap();
        let made = match (sessions.get_mut(name), added, &change) {
            (None, ..) => Err(unknown()),
            (Some(saved), Some(added), Change::AddFloat { .. }) => {
                saved.layout.add_float(added);
                Ok(saved)
            }
            (Some(saved), Some(added), Change::AddPane { float, after, focus, .. }) => {
                saved.layout.add_pane(added, *float, *after, *focus).map(|()| saved)
            }
            (Some(saved), ..) => saved.layout.apply(&change).map(|()| saved),
        };
        // A pane that has gone from the layout is none of the session's.
        let closed = match (&made, &change) {
            (Ok(_), Change::Close { pane }) => Some(*pane),
            _ => None,
        };
        match made {
            Ok(saved) => {
                saved.panes.extend(added);
                saved.panes.retain(|pane| Some(*pane) != closed);
                saved.changes += 1;
                let answer = vec![(name.to_string(), saved.changes, saved.layout.clone(), added)];
                // A workspace with no pane left is not kept.
                if saved.panes.is_empty() {
                    sessions.remove(name);
                }
                drop(sessions);
                if let Some(pane) = closed {
                    self.close(client, pane);
                }
                self.sessions_changed();
                Ok(answer)
            }
            Err(error) => {
                // The pane made for a change that was not.
                if let Some(added) = added {
                    self.waiting.lock().unwrap().remove(&added);
                }
                Err(error)
            }
        }
    }

    /// Carry out `steps` for client `client` and pane `pane`: what a
    /// function of the machine's file asked for, of a picker over that
    /// pane, in order. Each is the daemon's to do. The client hears of a
    /// float as of any change to a layout, of text as what the shell
    /// prints, and of another picker as of any that opens; a note is
    /// sent to it to show. It is sent a note, too, of a step that could
    /// not be done.
    fn carry_out(self: &Arc<Self>, client: u64, pane: Option<PaneId>, steps: Vec<crate::previewing::PaneStep>) {
        use crate::{previewing::PaneStep, vt::Key};
        let tell = |told: Control| {
            if let Some(outbox) = self.clients.lock().unwrap().get(&client) {
                let _ = outbox.send(Frame::Control(told).encode());
            }
        };
        let failed = |title: &str, message: String| {
            log(format_args!("client {client}: {title}: {message}"));
            tell(Control::Note { pane, title: Some(title.to_owned()), message, duration_ms: None, error: true });
        };
        for step in steps {
            let ((PaneStep::Toast { .. }, _) | (_, Some(_))) = (&step, pane) else {
                failed("That was not done", "the picker is over no pane".to_owned());
                continue;
            };
            let over = pane.unwrap_or_default();
            match step {
                PaneStep::Toast { title, message, duration_ms } => {
                    tell(Control::Note { pane, title, message, duration_ms, error: false });
                }
                PaneStep::FloatingPane { command, cwd } => {
                    if !self.add_float_beside(client, over, command, cwd) {
                        failed("Could not open floating pane", "the pane is in no workspace".to_owned());
                    }
                }
                // Text for the pane's shell, which is the daemon's own.
                PaneStep::SendText { text } => {
                    self.write_as(over, |terminal| terminal.typed(&text));
                }
                PaneStep::Paste { text } => {
                    self.write_as(over, |terminal| terminal.pasted(&text));
                }
                PaneStep::ReplacePrompt { text, before, after } => {
                    self.write_as(over, |terminal| {
                        let mut bytes = Vec::new();
                        for (key, count) in [(Key::Delete, after), (Key::Backspace, before)] {
                            for _ in 0..count.min(4096) {
                                bytes.extend(terminal.pressed(key));
                            }
                        }
                        bytes.extend(terminal.pasted(&text));
                        bytes
                    });
                }
                // Another picker, where this one was: it lists from the
                // folder the pane's shell is in, unless told another.
                PaneStep::Picker { name, mut params } => {
                    if let Some(folder) = self.folder_of(over) {
                        params.entry("cwd".into()).or_insert(folder);
                    }
                    let Some(outbox) = self.clients.lock().unwrap().get(&client).cloned() else { continue };
                    let of = self.pane(over);
                    let at_cursor = || match &of {
                        Some(pane) => pane.state.lock().unwrap().terminal.at_cursor(),
                        None => Default::default(),
                    };
                    if let Err(message) = self.pickers.following(client, &outbox, over, &name, &params, &at_cursor) {
                        failed("Could not open picker", message);
                    }
                }
            }
        }
    }

    /// Write to the shell of pane `pane` what `bytes` gives for the pane's
    /// terminal as it is now: keys and pastes, as the shell's program
    /// asked for them. It is written in turn with what a UI's user types.
    /// False when the pane has no shell.
    fn write_as(&self, pane: PaneId, bytes: impl FnOnce(&mut crate::vt::Terminal) -> Vec<u8>) -> bool {
        let Some(pane) = self.pane(pane) else { return false };
        let bytes = bytes(&mut pane.state.lock().unwrap().terminal);
        bytes.is_empty() || pane.input.send(bytes).is_ok()
    }

    /// Add a float to the workspace pane `beside` is in, for a picker over
    /// that pane which client `client` shows, and tell the client how the
    /// workspace is laid out then. False when no workspace has the pane,
    /// or the float could not be added: it is the client's to make.
    fn add_float_beside(self: &Arc<Self>, client: u64, beside: PaneId, command: Option<String>, cwd: Option<String>) -> bool {
        let held = |(_, saved): &(&String, &Saved)| saved.panes.contains(&beside);
        let name = self.sessions.lock().unwrap().iter().find(held).map(|(name, _)| name.clone());
        let Some(name) = name else { return false };
        let change = nterm_session::layout::Change::AddFloat { command, cwd, beside: Some(beside) };
        log(format_args!("workspace {name}: a picker over pane {beside} asks for {change:?}"));
        let changed = match self.change_layout(client, &name, change.clone()) {
            Ok(changed) => changed,
            Err(error) => {
                log(format_args!("workspace {name}: the float was not added: {error}"));
                return false;
            }
        };
        let Some(outbox) = self.clients.lock().unwrap().get(&client).cloned() else { return true };
        for (session, changes, layout, added) in changed {
            // As when a UI asks: see `start_placed`. One that could not be
            // started has gone, and every UI has been told.
            let started = match added.map(|pane| self.start_placed(client, &session, &layout, pane)) {
                Some(Err(message)) => {
                    log(format_args!("workspace {session}: the float's shell was not started: {message}"));
                    continue;
                }
                Some(Ok(started)) => started,
                None => None,
            };
            let told = Control::LayoutChanged {
                session,
                changes,
                layout,
                request: None,
                change: Some(change.clone()),
                added,
                started,
            };
            let _ = outbox.send(Frame::Control(told).encode());
        }
        true
    }

    /// Start the shell of pane `pane`, which a change just added to session
    /// `name` for client `client`, at the size it has where the client
    /// shows the session laid out as `layout`. Nothing, and the pane goes
    /// on waiting for `Start`, when the client has not said where that is,
    /// or the pane is not shown there. Why not, when the shell could not
    /// be started: the pane has gone from the session then.
    fn start_placed(
        self: &Arc<Self>,
        client: u64,
        name: &str,
        layout: &nterm_session::layout::Workspace,
        pane: PaneId,
    ) -> Result<Option<PaneInfo>, String> {
        let Some(space) = self.spaces.lock().unwrap().get(name).copied() else { return Ok(None) };
        let Some((cols, rows)) = layout.grid_of(pane, &space) else { return Ok(None) };
        let size = Size { cols, rows, cell_width: space.cells.cell_width, cell_height: space.cells.cell_height };
        // It waits until its shell runs, or it has gone from the session:
        // a session none of whose panes runs or waits is not kept.
        let waits = {
            let waiting = self.waiting.lock().unwrap();
            waiting.get(&pane).filter(|waits| waits.client == client).map(|waits| (waits.command.clone(), waits.cwd.clone()))
        };
        let Some((command, cwd)) = waits else { return Ok(None) };
        let started = self.start(pane, command, cwd, size);
        if started.is_err() {
            self.left(pane);
        }
        self.waiting.lock().unwrap().remove(&pane);
        let started = started?;
        log(format_args!("workspace {name}: pane {pane} is started as it is added, at {cols}x{rows}"));
        Ok(Some(started.info()))
    }

    /// Pane `pane` has no shell any more, and nobody asked for it to be
    /// closed: its shell ended, or could not be started. It goes from the
    /// workspace it is in, and every UI is told how the workspace is then.
    /// False when it is in none.
    fn left(&self, pane: PaneId) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        let held = |(_, saved): &(&String, &Saved)| saved.panes.contains(&pane);
        let Some(name) = sessions.iter().find(held).map(|(name, _)| name.clone()) else { return false };
        let saved = sessions.get_mut(&name).expect("the session just found");
        saved.layout.remove(pane);
        saved.panes.retain(|held| *held != pane);
        saved.changes += 1;
        let told = Control::LayoutChanged {
            session: name.clone(),
            changes: saved.changes,
            layout: saved.layout.clone(),
            request: None,
            change: Some(nterm_session::layout::Change::Close { pane }),
            added: None,
            started: None,
        };
        // A workspace with no pane left is not kept.
        if saved.panes.is_empty() {
            sessions.remove(&name);
        }
        drop(sessions);
        log(format_args!("workspace {name}: pane {pane} has gone from it"));
        self.broadcast(told);
        self.sessions_changed();
        true
    }

    /// End the shell of pane `pane_id` for client `client`.
    fn close(&self, client: u64, pane_id: PaneId) {
        // One that waits to be started has no shell to end.
        if self.waiting.lock().unwrap().remove(&pane_id).is_some() {
            return;
        }
        let Some(pane) = self.pane(pane_id) else { return };
        // An exit that follows is this client's doing, and the log of a
        // lost shell says so.
        log(format_args!("pane {pane_id}: client {client} asks to close it"));
        let mut state = pane.state.lock().unwrap();
        if state.exited.is_some() {
            drop(state);
            self.panes.lock().unwrap().remove(&pane_id);
        } else {
            state.closing = true;
            pane.process.terminate();
        }
    }

    /// Start the shell of pane `id`, which waited for its size.
    fn start(
        self: &Arc<Self>,
        id: PaneId,
        command: String,
        cwd: Option<String>,
        size: Size,
    ) -> Result<Arc<Pane>, String> {
        if size.cols == 0 || size.rows == 0 {
            return Err("a pane needs a size".into());
        }
        // The settings are in place before the shell can write a byte.
        let settings = self.settings.lock().unwrap().clone();
        let terminal = Terminal::new(size, &settings)?;
        // The shell has the daemon's own environment: a UI names none.
        let mut env: Vec<(String, String)> = std::env::vars_os()
            .map(|(key, value)| (key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
            .collect();
        // A profile loads code from the share folder, so its path is only
        // ever this daemon's own: one the daemon was started with is dropped.
        let ours = [DAEMON_VARIABLE, PANE_VARIABLE, PIPE_VARIABLE, PROGRAM_VARIABLE, SHARE_VARIABLE];
        env.retain(|(key, _)| !ours.iter().any(|ours| same_variable(key, ours)));
        // A terminal's program is told what terminal it is in. Ghostty's
        // own name needs its terminfo, which the machine may not have.
        #[cfg(unix)]
        if !env.iter().any(|(key, _)| key == "TERM") {
            env.extend(terminal_variables());
        }
        if let Some(share) = crate::configured::installed().into_iter().find(|share| share.is_dir()) {
            env.push((SHARE_VARIABLE.into(), share.to_string_lossy().into_owned()));
        }
        if let Ok(pipe) = nterm_session::pipe::name(&self.name) {
            env.push((PIPE_VARIABLE.into(), pipe));
        }
        if let Ok(program) = std::env::current_exe() {
            env.push((PROGRAM_VARIABLE.into(), program.to_string_lossy().into_owned()));
        }
        env.push((DAEMON_VARIABLE.into(), self.name.clone()));
        env.push((PANE_VARIABLE.into(), id.to_string()));
        // With none given it is the user's own, not the daemon's, which is
        // where the daemon keeps its log. A window on another machine gives
        // none: it knows no directory of this one.
        let cwd = cwd.or_else(|| std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok());
        // `~` is this machine's home folder, as a remote's directory says it.
        let cwd = cwd.map(|cwd| match crate::picker::in_home(cwd.clone().into()) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(_) => cwd,
        });
        let spawned = conpty::spawn(&command, cwd.as_deref(), &env, size.cols, size.rows)
            .map_err(|error| error.to_string())?;
        let conpty::Spawned { console, output, input, process } = spawned;

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let pane = Arc::new(Pane {
            id,
            command,
            process,
            input: input_tx,
            state: Mutex::new(State {
                terminal,
                console: Some(console),
                size,
                shown: None,
                exited: None,
                silent: false,
                closing: false,
            }),
        });
        self.panes.lock().unwrap().insert(id, pane.clone());
        self.sessions_changed();
        log(format_args!(
            "pane {id}: pid {} {}x{} {:?}",
            pane.process.pid, size.cols, size.rows, pane.command
        ));

        let thread = |name: &str| std::thread::Builder::new().name(format!("pane {id} {name}"));
        thread("input")
            .spawn(move || {
                for bytes in input_rx {
                    trace(id, "<", &bytes);
                    if let Err(code) = input.write(&bytes) {
                        // Nothing more can be given to the shell. Said, for
                        // this is how a pseudoconsole that went on its own
                        // is first met.
                        log(format_args!("pane {id}: input not taken (error {code})"));
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;

        let reader = {
            let pane = pane.clone();
            thread("output")
                .spawn(move || {
                    let mut buffer = vec![0u8; 65536];
                    loop {
                        let count = match output.read(&mut buffer) {
                            Ok(count) if count > 0 => count,
                            end => {
                                let mut state = pane.state.lock().unwrap();
                                state.silent = true;
                                // The pseudoconsole is closed here once the
                                // shell has ended. Output that ends while it
                                // is still open ended some other way.
                                if state.console.is_some() {
                                    log(format_args!(
                                        "pane {}: output ended (error {}) with its shell still running",
                                        pane.id,
                                        end.err().unwrap_or(0)
                                    ));
                                }
                                break;
                            }
                        };
                        let bytes = &buffer[..count];
                        trace(pane.id, ">", bytes);
                        let mut state = pane.state.lock().unwrap();
                        // This terminal answers the program's queries whether
                        // or not a UI is attached.
                        let replies = state.terminal.feed(bytes);
                        if !replies.is_empty() {
                            let _ = pane.input.send(replies);
                        }
                        if state.shown.is_some() {
                            state.send(Frame::encode_output(pane.id, bytes));
                        }
                    }
                })
                .map_err(|error| error.to_string())?
        };

        let session = self.clone();
        let waiting = pane.clone();
        thread("wait")
            .spawn(move || {
                let pane = waiting;
                let code = pane.process.wait();
                // Closing the pseudoconsole flushes what the shell last
                // wrote and ends the reader. Not under the lock: it blocks
                // until the reader, which takes the lock, has drained it.
                let (console, silent) = {
                    let mut state = pane.state.lock().unwrap();
                    (state.console.take(), state.silent)
                };
                drop(console);
                let _ = reader.join();
                let closing = {
                    let mut state = pane.state.lock().unwrap();
                    state.exited = Some(code);
                    state.closing
                };
                log(format_args!(
                    "pane {}: exited with {code}{}",
                    pane.id,
                    if silent { ", after its output had ended" } else { "" }
                ));
                // With no UI connected there is nobody to close it, and it
                // would keep the daemon from ever being idle.
                if closing || session.clients.lock().unwrap().is_empty() {
                    session.panes.lock().unwrap().remove(&pane.id);
                }
                session.end_channels(|_, channel| channel.pane == pane.id, true);
                session.pickers.end_where(|of, _| of == Some(pane.id), true);
                session.broadcast(Control::Exited { pane: pane.id, code });
                // It goes from its workspace, and with that from here: no
                // UI has to ask.
                if session.left(pane.id) {
                    session.panes.lock().unwrap().remove(&pane.id);
                }
                session.sessions_changed();
            })
            .map_err(|error| error.to_string())?;
        Ok(pane)
    }

    fn shutdown(&self) -> ! {
        log(format_args!("shutdown requested"));
        for pane in self.panes.lock().unwrap().values() {
            pane.process.terminate();
        }
        std::process::exit(0);
    }
}

/// Whether two environment variable names are one: regardless of case on
/// Windows, exactly elsewhere.
fn same_variable(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// `TERM` and what goes with it, for a shell that was given none.
/// `xterm-ghostty` where its terminfo is: installed beside the daemon
/// (`share/terminfo`, which `TERMINFO` then names) or on the machine.
/// Otherwise `xterm-256color`, which every machine has and which Ghostty's
/// terminal answers to.
#[cfg(unix)]
fn terminal_variables() -> Vec<(String, String)> {
    const ENTRY: &str = "x/xterm-ghostty";
    let beside = crate::configured::installed()
        .into_iter()
        .filter_map(|share| share.parent().map(|share| share.join("terminfo")))
        .find(|terminfo| terminfo.join(ENTRY).is_file());
    let home = std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".terminfo"));
    let system = ["/usr/share/terminfo", "/lib/terminfo", "/etc/terminfo"]
        .into_iter()
        .map(std::path::PathBuf::from)
        .chain(home)
        .any(|terminfo| terminfo.join(ENTRY).is_file());
    let mut variables = vec![("COLORTERM".to_owned(), "truecolor".to_owned())];
    match (beside, system) {
        (_, true) => variables.push(("TERM".into(), "xterm-ghostty".into())),
        (Some(terminfo), false) => {
            variables.push(("TERM".into(), "xterm-ghostty".into()));
            variables.push(("TERMINFO".into(), terminfo.to_string_lossy().into_owned()));
        }
        (None, false) => variables.push(("TERM".into(), "xterm-256color".into())),
    }
    variables
}

/// Serve the session until told to shut down or left idle.
pub fn run(options: Options) -> io::Result<()> {
    let mut listener = Listener::bind(&options.session)?;
    let (sessions_changed, changes) = mpsc::channel();
    let session = Arc::new(Session {
        sessions: Mutex::default(),
        sessions_changed,
        name: options.session,
        panes: Mutex::default(),
        waiting: Mutex::default(),
        spaces: Mutex::default(),
        next_pane: AtomicU32::new(1),
        next_client: AtomicU64::new(1),
        settings: Mutex::default(),
        clients: Mutex::default(),
        channels: Mutex::default(),
        next_channel: AtomicU32::new(1),
        pickers: Pickers::new(options.pickers.clone()),
    });
    let carries = Arc::downgrade(&session);
    session.pickers.carried_by(Arc::new(move |ui, pane, steps| {
        if let Some(session) = carries.upgrade() {
            session.carry_out(ui, pane, steps);
        }
    }));
    log(format_args!(
        "serving session {:?}, pid {}, snapshot format {}, ghostty {GHOSTTY_REVISION}, conpty {}",
        session.name,
        std::process::id(),
        crate::vt::snapshot_version(),
        conpty::source()
    ));

    {
        let session = session.clone();
        let idle = options.idle;
        std::thread::spawn(move || {
            let mut since = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let busy = !session.panes.lock().unwrap().is_empty()
                    || !session.clients.lock().unwrap().is_empty();
                if busy {
                    since = Instant::now();
                } else if since.elapsed() >= idle {
                    log(format_args!("no panes and no UI; exiting"));
                    std::process::exit(0);
                }
            }
        });
    }

    {
        // One thread tells the UIs of the sessions, so that what they are
        // told is in order and a burst of changes is one message.
        let session = session.clone();
        std::thread::Builder::new().name("sessions".into()).spawn(move || {
            let mut told = Vec::new();
            loop {
                // A shell changes its title or its directory without anything
                // being asked of the daemon, so look now and then as well.
                if let Err(mpsc::RecvTimeoutError::Disconnected) =
                    changes.recv_timeout(Duration::from_secs(1))
                {
                    return;
                }
                while changes.try_recv().is_ok() {}
                if session.clients.lock().unwrap().is_empty() {
                    continue;
                }
                let sessions = session.sessions();
                let frame = Frame::Control(Control::Sessions { sessions }).encode();
                if frame != told {
                    for outbox in session.clients.lock().unwrap().values() {
                        let _ = outbox.send(frame.clone());
                    }
                    told = frame;
                }
            }
        })?;
    }

    loop {
        match listener.accept() {
            Ok(connection) => {
                let session = session.clone();
                std::thread::spawn(move || serve(&session, connection));
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                log(format_args!("client refused: {error}"));
            }
            Err(error) => {
                log(format_args!("accept failed: {error}"));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn serve(session: &Arc<Session>, connection: Connection) {
    let id = session.next_client.fetch_add(1, Ordering::Relaxed);
    let began = std::time::Instant::now();
    let (outbox, queued) = mpsc::channel::<Vec<u8>>();
    // Why the writer closed the connection, when it did: the reader then
    // fails only because of that.
    let closed = Arc::new(Mutex::new(None::<String>));
    let writer = {
        let connection = connection.clone();
        let closed = closed.clone();
        std::thread::spawn(move || {
            let Ok(mut writer) = connection.writer() else { return };
            for frame in queued {
                if frame == CLOSE {
                    // Asked for: what came before it has been written.
                    *closed.lock().unwrap() = Some("the daemon closed the connection".into());
                    connection.close();
                    break;
                }
                if let Err(error) = writer.write_all(&frame) {
                    // Wake the reading side; this UI is gone.
                    *closed.lock().unwrap() = Some(format!("writing to it failed: {error}"));
                    connection.close();
                    break;
                }
            }
        })
    };

    let result = converse(session, &connection, id, &outbox);
    let why = match (closed.lock().unwrap().take(), result) {
        (Some(closed), _) => closed,
        (None, Ok(())) => "it closed the connection".to_owned(),
        (None, Err(error)) if error.kind() == io::ErrorKind::InvalidData => {
            format!("what it sent could not be read: {error}")
        }
        (None, Err(error)) => format!("reading from it failed: {error}"),
    };
    log(format_args!(
        "client {id} (pid {}) gone after {}: {why}",
        connection.peer_pid(),
        crate::log::duration(began.elapsed()),
    ));

    let last = {
        let mut clients = session.clients.lock().unwrap();
        clients.remove(&id);
        clients.is_empty()
    };
    // The panes it asked for and never started: nobody else can.
    session.waiting.lock().unwrap().retain(|_, waiting| waiting.client != id);
    let panes: Vec<_> = session.panes.lock().unwrap().values().cloned().collect();
    for pane in panes {
        let mut state = pane.state.lock().unwrap();
        state.shown.take_if(|(client, _)| *client == id);
        // The last UI has gone: an ended shell it left has nobody to close
        // it. Running ones wait for the next UI.
        if last && state.exited.is_some() {
            drop(state);
            session.panes.lock().unwrap().remove(&pane.id);
        }
    }
    // After it has left every pane, so no program finds it there.
    session.end_channels(|_, channel| channel.ui == id, false);
    session.pickers.end_where(|_, ui| ui == id, false);
    // What it showed is waiting now.
    session.sessions_changed();
    // With every sender gone the writer sends what is queued and ends.
    drop(outbox);
    let _ = writer.join();
    connection.close();
}

/// The first of two variables the environment has: Windows's name, then
/// another system's. Empty when it has neither.
fn either(name: &str, other: &str) -> String {
    std::env::var(name).or_else(|_| std::env::var(other)).unwrap_or_default()
}

/// This machine's name: `COMPUTERNAME` on Windows; elsewhere the system's
/// host name, which a shell does not export.
fn machine() -> String {
    #[cfg(unix)]
    {
        let mut name = [0u8; 256];
        if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } == 0 {
            let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
            if end > 0 {
                return String::from_utf8_lossy(&name[..end]).into_owned();
            }
        }
    }
    either("COMPUTERNAME", "HOSTNAME")
}

fn converse(
    session: &Arc<Session>,
    connection: &Connection,
    id: u64,
    outbox: &Outbox,
) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(1 << 16, connection.reader()?);
    let send = |control: Control| {
        let _ = outbox.send(Frame::Control(control).encode());
    };
    let fail = |request: Option<u32>, message: String| {
        send(Control::Error { request, message });
    };

    let first = match Frame::read(&mut reader) {
        Ok(frame) => frame,
        // Something only checked that the daemon is there.
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
        Err(error) => return Err(error),
    };
    if let Frame::Control(Control::Shell { pane }) = first {
        return relay(session, connection, &mut reader, pane, outbox);
    }
    if let Frame::Control(Control::Pick { pane }) = first {
        return pick(session, connection, &mut reader, pane, outbox);
    }
    let Frame::Control(Control::Hello { protocol, ghostty, snapshot }) = first else {
        fail(None, "expected hello".into());
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no hello"));
    };
    send(Control::Welcome {
        protocol: PROTOCOL_VERSION,
        ghostty: GHOSTTY_REVISION.to_owned(),
        snapshot: crate::vt::snapshot_version(),
        pid: std::process::id(),
        session: session.name.clone(),
        files: true,
        machine: machine(),
        user: either("USERNAME", "USER"),
    });
    if protocol != PROTOCOL_VERSION {
        fail(None, format!("protocol {protocol} is not supported; this daemon speaks {PROTOCOL_VERSION}"));
        return Err(io::Error::new(io::ErrorKind::InvalidData, "protocol version"));
    }
    log(format_args!(
        "client {id} (pid {}) connected, snapshot format {snapshot}, ghostty {ghostty}",
        connection.peer_pid()
    ));
    session.clients.lock().unwrap().insert(id, outbox.clone());
    // A UI starts from what there is, and hears of changes from then on.
    send(Control::Sessions { sessions: session.sessions() });

    loop {
        let frame = match Frame::read(&mut reader) {
            Ok(frame) => frame,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        };
        let control = match frame {
            Frame::Input { pane, bytes } => {
                if let Some(pane) = session.pane(pane) {
                    let _ = pane.input.send(bytes);
                }
                continue;
            }
            Frame::Control(control) => control,
            // Kept away from this thread, so the UI's typing is not held
            // up while a large file is written.
            Frame::File { request, extension, bytes } => {
                let outbox = outbox.clone();
                let keep = move || {
                    let answer = match crate::files::keep(&crate::files::directory(), &extension, &bytes) {
                        Ok(path) => {
                            log(format_args!("client {id}: kept {} bytes as {}", bytes.len(), path.display()));
                            Control::FileKept { request, path: path.to_string_lossy().into_owned() }
                        }
                        Err(message) => {
                            log(format_args!("client {id}: file not kept: {message}"));
                            Control::Error { request: Some(request), message }
                        }
                    };
                    let _ = outbox.send(Frame::Control(answer).encode());
                };
                if let Err(error) = std::thread::Builder::new().name("keep file".into()).spawn(keep) {
                    let message = format!("the file could not be kept: {error}");
                    fail(Some(request), message);
                }
                continue;
            }
            // Frames only the daemon sends.
            Frame::Shell { channel, bytes } => {
                let channels = session.channels.lock().unwrap();
                if let Some(to) = channels.get(&channel).filter(|c| c.ui == id) {
                    let _ = to.shell.send(Frame::Shell { channel: 0, bytes }.encode());
                }
                continue;
            }
            Frame::Output { .. }
            | Frame::Screen { .. }
            | Frame::Resized { .. }
            | Frame::Previewed { .. }
            | Frame::Snapshot { .. } => continue,
        };
        let missing = |request: Option<u32>, pane: PaneId| {
            fail(request, format!("no pane {pane}"));
        };
        if let Control::Picker { picker, said } = &control {
            session.pickers.from_ui(id, *picker, said);
            continue;
        }
        if let Control::FoldersAsk { ask, roots, depth } = &control {
            session.pickers.folders(id, outbox, *ask, roots, *depth);
            continue;
        }
        if let Control::PickerAsk { ask, pane, picker, params } = &control {
            let shows = session.pane(*pane).is_some_and(|pane| {
                pane.state.lock().unwrap().shown.as_ref().is_some_and(|(shown, _)| *shown == id)
            });
            let of = session.pane(*pane);
            let at_cursor = || match &of {
                Some(pane) => pane.state.lock().unwrap().terminal.at_cursor(),
                None => Default::default(),
            };
            session.pickers.asked(id, outbox, *ask, *pane, picker, params, shows, &at_cursor);
            continue;
        }
        match control {
            Control::Settings { settings } => {
                *session.settings.lock().unwrap() = settings.clone();
                let panes: Vec<_> = session.panes.lock().unwrap().values().cloned().collect();
                for pane in panes {
                    let refused = pane.state.lock().unwrap().terminal.apply(&settings);
                    if !refused.is_empty() {
                        log(format_args!("pane {}: settings refused: {refused:?}", pane.id));
                    }
                }
            }
            Control::Add { request, command, cwd, beside } => {
                let cwd = beside.and_then(|pane| session.folder_of(pane)).or(cwd);
                send(Control::Added { request, pane: session.add(id, command, cwd) });
            }
            Control::Start { request, pane, size } => {
                // Only the UI that asked for the pane starts it.
                let mut waiting = session.waiting.lock().unwrap();
                let Some(Waiting { command, cwd, .. }) =
                    waiting.remove(&pane).filter(|waiting| waiting.client == id)
                else {
                    drop(waiting);
                    fail(Some(request), format!("no pane {pane} waits to be started"));
                    continue;
                };
                drop(waiting);
                match session.start(pane, command, cwd, size) {
                    Ok(pane) => send(Control::Spawned { request, info: pane.info() }),
                    Err(message) => {
                        fail(Some(request), message);
                        // A pane with no shell is none of its workspace's.
                        session.left(pane);
                    }
                }
            }
            Control::Attach { request, pane: pane_id, size } => {
                let Some(pane) = session.pane(pane_id) else {
                    missing(Some(request), pane_id);
                    continue;
                };
                // The check, the resize, the screen and the subscription
                // under one lock: of two UIs that ask for a pane one is
                // refused, and the output that follows starts exactly
                // where the screen ends.
                let mut state = pane.state.lock().unwrap();
                if state.shown.as_ref().is_some_and(|(client, _)| *client != id) {
                    drop(state);
                    fail(Some(request), format!("pane {pane_id} is already shown"));
                    continue;
                }
                log(format_args!(
                    "pane {pane_id}: client {id} attaches at {}x{}, was {}x{}",
                    size.cols, size.rows, state.size.cols, state.size.rows
                ));
                state.resize(&pane, size);
                let mut info = pane.info_of(&mut state);
                info.attached = true;
                send(Control::Attached { request, info });
                state.shown =
                    state.send_screen(pane_id, outbox, true).then(|| (id, outbox.clone()));
                if let Some(code) = state.exited {
                    send(Control::Exited { pane: pane_id, code });
                }
                session.sessions_changed();
            }
            Control::Peek { pane: pane_id } => {
                // A pane that has gone is not an error to one only looking.
                // It asks again and again, so it is not sent pixels.
                if let Some(pane) = session.pane(pane_id) {
                    pane.state.lock().unwrap().send_screen(pane_id, outbox, false);
                }
            }
            Control::Detach { pane: pane_id } => {
                if let Some(pane) = session.pane(pane_id) {
                    pane.state.lock().unwrap().shown.take_if(|(client, _)| *client == id);
                }
                // After it has left the pane, so no program finds it there.
                session.end_channels(|_, c| c.pane == pane_id && c.ui == id, false);
                session.pickers.end_where(|pane, ui| pane == Some(pane_id) && ui == id, true);
                session.sessions_changed();
            }
            Control::LayoutChange { request, session: name, change } => {
                log(format_args!("workspace {name}: client {id} asks for {change:?}"));
                match session.change_layout(id, &name, change.clone()) {
                    Ok(changed) => {
                        for (name, changes, layout, added) in changed {
                            // The pane added is started here and now where
                            // the daemon knows its size: see `start_placed`.
                            let started = match added.map(|pane| session.start_placed(id, &name, &layout, pane)) {
                                Some(Err(message)) => {
                                    log(format_args!("workspace {name}: the pane added was not started: {message}"));
                                    fail(Some(request), message);
                                    continue;
                                }
                                Some(Ok(started)) => started,
                                None => None,
                            };
                            send(Control::LayoutChanged {
                                session: name,
                                changes,
                                layout,
                                request: Some(request),
                                change: Some(change.clone()),
                                added,
                                started,
                            });
                        }
                    }
                    Err(message) => {
                        log(format_args!("workspace {name}: that was not done: {message}"));
                        fail(Some(request), message)
                    }
                }
            }
            Control::Space { session: name, space } => {
                // Numbers no terminal could have are not gone by.
                let mut spaces = session.spaces.lock().unwrap();
                if space.sound() {
                    spaces.insert(name, space);
                } else {
                    log(format_args!("workspace {name}: client {id} says it is shown in {space:?}, which is not gone by"));
                    spaces.remove(&name);
                }
            }
            Control::Resize { pane: pane_id, size } => {
                let Some(pane) = session.pane(pane_id) else {
                    missing(None, pane_id);
                    continue;
                };
                let mut state = pane.state.lock().unwrap();
                if (size.cols, size.rows) != (state.size.cols, state.size.rows) {
                    log(format_args!(
                        "pane {pane_id}: resized to {}x{}, was {}x{}",
                        size.cols, size.rows, state.size.cols, state.size.rows
                    ));
                }
                state.resize(&pane, size);
                // Between the output before the resize and the output after,
                // so the UI resizes its copy at the same point and the copy
                // stays the same as this.
                let (cols, rows) = (state.size.cols, state.size.rows);
                state.send(Frame::Resized { pane: pane_id, cols, rows }.encode());
            }
            Control::Snapshot { request, pane: pane_id } => {
                let Some(pane) = session.pane(pane_id) else {
                    missing(Some(request), pane_id);
                    continue;
                };
                let bytes = pane.state.lock().unwrap().terminal.snapshot();
                let _ = outbox.send(Frame::Snapshot { request, bytes }.encode());
            }
            Control::Close { pane } => session.close(id, pane),
            Control::List { request } => {
                let mut panes: Vec<_> =
                    session.panes.lock().unwrap().values().cloned().collect();
                panes.sort_by_key(|pane| pane.id);
                let panes = panes.iter().map(|pane| pane.info()).collect();
                send(Control::Panes { request, panes });
            }
            Control::ShellClosed { channel } => {
                session.end_channels(|number, c| number == channel && c.ui == id, false);
            }
            Control::Shutdown => session.shutdown(),
            // A second hello, the daemon's own messages, or something newer.
            _ => {}
        }
    }
}

/// A program in a pane's shell. What it sends goes to the UI showing the
/// pane, until one of them is done or the UI leaves the pane.
fn relay(
    session: &Arc<Session>,
    connection: &Connection,
    reader: &mut impl io::Read,
    pane_id: PaneId,
    outbox: &Outbox,
) -> io::Result<()> {
    let refuse = |message: String| {
        log(format_args!("program {} refused for pane {pane_id}: {message}", connection.peer_pid()));
        let _ = outbox.send(Frame::Control(Control::Error { request: None, message }).encode());
        Ok(())
    };
    let Some(pane) = session.pane(pane_id) else {
        return refuse(format!("no pane {pane_id}"));
    };
    let number = session.next_channel.fetch_add(1, Ordering::Relaxed);
    let ui = {
        // Under the pane's lock, as leaving a pane is: a UI that leaves
        // either is not found here or finds the channel to end.
        let state = pane.state.lock().unwrap();
        let Some((ui, ui_outbox)) = state.shown.clone() else {
            drop(state);
            return refuse("no window is showing this pane".into());
        };
        session.channels.lock().unwrap().insert(
            number,
            Channel { pane: pane_id, ui, ui_outbox: ui_outbox.clone(), shell: outbox.clone() },
        );
        ui_outbox
    };
    let _ = ui.send(Frame::Control(Control::ShellOpen { channel: number, pane: pane_id }).encode());
    loop {
        match Frame::read(reader) {
            Ok(Frame::Shell { bytes, .. }) => {
                if ui.send(Frame::Shell { channel: number, bytes }.encode()).is_err() {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    // Still there: the program went first, and the UI has to be told.
    if session.channels.lock().unwrap().remove(&number).is_some() {
        let _ = ui.send(Frame::Control(Control::ShellClosed { channel: number }).encode());
    }
    Ok(())
}

/// A program in a pane's shell that wants a picker. The daemon runs it, and
/// the UI showing the pane shows it; see `crate::picker`.
fn pick(
    session: &Arc<Session>,
    connection: &Connection,
    reader: &mut impl io::Read,
    pane_id: PaneId,
    outbox: &Outbox,
) -> io::Result<()> {
    let Some(pane) = session.pane(pane_id) else {
        let message = format!("no pane {pane_id}");
        log(format_args!("program {} refused for pane {pane_id}: {message}", connection.peer_pid()));
        let _ = outbox.send(Frame::Control(Control::Error { request: None, message }).encode());
        return Ok(());
    };
    // The UI that shows the pane, if it is the one a picker was opened for.
    let shown_by = |ui: u64| {
        pane.state.lock().unwrap().shown.as_ref().is_some_and(|(shown, _)| *shown == ui)
    };
    // What the program says next: none once it has gone.
    let mut next = || loop {
        match Frame::read(&mut *reader) {
            Ok(Frame::Shell { bytes, .. }) => return Some(bytes),
            Ok(_) => {}
            Err(_) => return None,
        }
    };
    // Until it has a picker open.
    let mine = loop {
        let Some(bytes) = next() else { return Ok(()) };
        let mut ui = None;
        let showing = || {
            let (shown, ui_outbox) =
                pane.state.lock().unwrap().shown.clone().ok_or("no window is showing this pane")?;
            ui = Some(shown);
            Ok(Showing { pane: pane_id, ui: shown, ui_outbox, program: outbox.clone() })
        };
        let at_cursor = || pane.state.lock().unwrap().terminal.at_cursor();
        match session.pickers.opening(&bytes, showing, outbox, &at_cursor) {
            Opening::Opened(mine) => {
                // A UI that left the pane while the picker was being opened
                // did not find it to end.
                if let Some(ui) = ui
                    && !shown_by(ui)
                {
                    session.pickers.end_where(|of, by| of == Some(pane_id) && by == ui, true);
                }
                break mine;
            }
            Opening::NotYet => {}
            Opening::Over => return Ok(()),
        }
    };
    // And while it has.
    while let Some(bytes) = next() {
        if !session.pickers.said(&bytes, &mine, outbox) {
            break;
        }
    }
    session.pickers.program_gone(mine.number);
    Ok(())
}

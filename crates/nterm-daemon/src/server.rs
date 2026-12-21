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

/// The most panes a workspace is made with: see `Change::Make`. Their
/// shells are started one after another, and what the UI that asked next
/// asks a shell to be started for waits for them: so that wait has an end.
const MOST_MADE: usize = 32;

struct Session {
    name: String,
    panes: Mutex<HashMap<PaneId, Arc<Pane>>>,
    /// The web panes: panes of a workspace that have no shell, each
    /// numbered as a shell's pane is, and none with the number of one.
    /// See `Web`.
    webs: Mutex<HashMap<PaneId, Arc<Web>>>,

    next_pane: AtomicU32,
    /// What the next group of a workspace is known by: see
    /// `layout::GroupId`.
    next_group: AtomicU32,
    next_client: AtomicU64,
    /// What the UI last sent; new panes start from it.
    settings: Mutex<TerminalSettings>,
    /// The UIs' sessions, by the names the UIs gave them.
    sessions: Mutex<BTreeMap<String, Saved>>,
    /// Held from before a workspace is changed until its window has been
    /// sent the news of that, so the news comes in the order the changes
    /// were made: those made by a request, by a shell ending, and by a
    /// picker's float. Without it a window that took a workspace as one
    /// of its shells ended heard that the pane had gone before it heard
    /// the workspace was its, and then of the workspace as it was
    /// before, pane and all. Not under it: where a workspace is shown
    /// (`Control::Space`), a window or a client going, and the ending of
    /// a workspace that waits. Taken before `sessions`, never with it
    /// held. And never while a shell is started or a folder looked at: a
    /// disk that is slow to answer holds up the pane that waits for it,
    /// and no change to any workspace. See `start_shell`.
    news: Mutex<()>,

    /// Sent to when the sessions, or anything a UI is told of them, may have
    /// changed: the thread `run` starts tells them.
    sessions_changed: Sender<()>,
    clients: Mutex<HashMap<u64, Outbox>>,
    /// What each UI has a shell run when nothing names a command, and
    /// where it has one start when nothing says, by its client: see
    /// `Control::Hello`.
    defaults: Mutex<HashMap<u64, (Option<String>, Option<String>)>>,
    /// The conversations under way between programs in shells and UIs.
    channels: Mutex<HashMap<u32, Channel>>,
    next_channel: AtomicU32,
    /// The floats programs in shells asked for, by their panes: who is
    /// told when what one runs has ended, and the name it gave its
    /// request. See `float_for`.
    floats: Mutex<HashMap<PaneId, (Outbox, serde_json::Value)>>,
    /// The panes of floats the daemon added for a picker or a program
    /// while no float showed: none shows again once such a float has
    /// gone. See `went`.
    over_none: Mutex<std::collections::HashSet<PaneId>>,
    /// The pickers the daemon is running for programs in shells.
    pickers: Pickers,
    /// What the UIs were last told of the machine's prompts: see
    /// `tell_prompts`. Held while a UI that joins is told of them.
    prompts: Mutex<crate::configured::Prompts>,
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

/// One workspace: how it is laid out, which says the panes in it, and
/// which UI shows it.
struct Saved {
    /// The window that shows the workspace, and where: none when nothing
    /// shows it, and it waits. Only that window changes it, and its
    /// client is told how it is laid out.
    shown: Option<Shown>,
    layout: nterm_session::layout::Workspace,
    /// How many changes the daemon itself has made to the layout.
    changes: u64,
}

/// A window of a UI: the client, and the client's own number for the
/// window. A client's windows share its connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Who {
    client: u64,
    window: u64,
}

/// A workspace as it is shown: by the window that made it, or that took
/// it when nothing showed it, and in the space that window said then or
/// has since. Its panes have the sizes they have there.
#[derive(Clone, Copy)]
struct Shown {
    who: Who,
    space: nterm_session::layout::Space,
}

impl Saved {
    /// The window that shows the workspace.
    fn shows(&self) -> Option<Who> {
        self.shown.map(|shown| shown.who)
    }
}

/// A pane of a workspace that is a shell's: one that is starting, one
/// whose shell runs or has just ended, or one whose shell could not be
/// started. A pane is in its workspace's layout, and here, from when it
/// is asked for, and its shell is started after, with nothing held: the
/// folder it starts in may be on a disk that is slow to answer, and
/// nothing waits for that but the pane. The window that shows its
/// workspace is told of it as it is added, and again when its shell runs
/// or could not be started. One whose shell could not be stays, and says
/// why, until it is closed: what was asked for is where its user looks
/// for it. See `Session::start_shell`.
struct Pane {
    id: PaneId,
    /// What its shell runs, or is to run, as the pane is listed by it.
    /// The machine's own shell is known by its name here; a login shell
    /// is not run by its name, and is what is run with no command.
    command: String,
    /// The folder named for it to start in, and the pane beside which it
    /// was asked for: see `Session::starts_in`.
    cwd: Option<String>,
    beside: Option<PaneId>,
    /// The UI that asked for it, whose usual folder it starts in when
    /// nothing else says.
    client: u64,
    /// The size it had in its workspace when it was asked for.
    size: Size,
    phase: Mutex<Phase>,
}

/// What a pane has of its shell.
enum Phase {
    /// None yet: it is being started.
    Starting,
    /// It runs, or has ended and the pane is about to go.
    Running(Arc<Shell>),
    /// None, and it will have none: why it could not be started.
    Failed(String),
}

impl Pane {
    /// Its shell, once it has one.
    fn shell(&self) -> Option<Arc<Shell>> {
        match &*self.phase.lock().unwrap() {
            Phase::Running(shell) => Some(shell.clone()),
            _ => None,
        }
    }

    fn info(&self) -> PaneInfo {
        let failed = match &*self.phase.lock().unwrap() {
            Phase::Running(shell) => return shell.info(&self.command),
            Phase::Starting => None,
            Phase::Failed(why) => Some(why.clone()),
        };
        PaneInfo {
            pane: self.id,
            pid: 0,
            creation_time: 0,
            command: self.command.clone(),
            size: self.size,
            exited: None,
            title: None,
            pwd: self.cwd.clone(),
            web: None,
            starting: failed.is_none(),
            failed,
        }
    }
}

/// The shell of a pane, as it runs.
struct Shell {
    id: PaneId,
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
    /// The UI that is sent this pane's output, from the screen it asked
    /// for on: the one that shows the pane's workspace, once it has a
    /// terminal for the pane. What a program in the pane asks of a UI
    /// goes to it. Whose the pane is, is its workspace's to say: see
    /// `shown_by`.
    fed: Option<(u64, Outbox)>,
    exited: Option<u32>,
    /// The shell's output has ended. That it has before the shell did is
    /// what is left when the pseudoconsole goes on its own.
    silent: bool,
}

/// A web pane: a pane with no shell, which shows the page a program in
/// another pane's shell gave the daemon. It is in a workspace as any pane
/// is, and goes when it is closed: nothing of it ends by itself.
struct Web {
    id: PaneId,
    state: Mutex<Page>,
}

/// What a web pane shows.
struct Page {
    title: String,
    /// The page's files as they travel: see `nterm_session::web::Bundle`.
    files: Arc<Vec<u8>>,
    told: nterm_session::protocol::WebInfo,
    /// The UI that has been sent the files, and is sent those that take
    /// their place: the one that shows the pane's workspace, once it has
    /// said it is ready for the pane.
    fed: Option<(u64, Outbox)>,
}

/// What a web pane is made with, or shows from now on.
struct Shows {
    title: String,
    files: Vec<u8>,
    told: nterm_session::protocol::WebInfo,
}

impl Web {
    fn info(&self) -> PaneInfo {
        let page = self.state.lock().unwrap();
        PaneInfo {
            pane: self.id,
            pid: 0,
            creation_time: 0,
            command: String::new(),
            size: Size { cols: 0, rows: 0, cell_width: 0, cell_height: 0 },
            exited: None,
            title: Some(page.title.clone()),
            pwd: None,
            web: Some(page.told.clone()),
            starting: false,
            failed: None,
        }
    }
}

impl Page {
    /// Send the files to `to`, who is the one sent them from now on if
    /// they could be sent.
    fn feed(&mut self, pane: PaneId, client: u64, to: &Outbox) {
        self.fed = to.send(Frame::encode_web(pane, &self.files)).is_ok().then(|| (client, to.clone()));
    }
}

/// What a pane the daemon adds to a workspace is: see `change_layout`.
enum Runs {
    /// A shell that is to run this, started in this folder, or else
    /// where that of this pane is: see `Pane`.
    Shell(String, Option<String>, Option<PaneId>),
    Web(Shows),
}


/// Whether `change`, which a UI asks for, adds panes that are starting
/// when it is made, whose shells are started after: see
/// `Session::start_shell`. Not `Show`, which tells of panes there
/// already, one that is starting among them.
fn adds_panes(change: &nterm_session::layout::Change) -> bool {
    use nterm_session::layout::Change;
    matches!(change, Change::Make { .. } | Change::AddFloat { .. } | Change::AddPane { .. })
}

impl Shell {
    /// Its pane as it is now, which runs `command`: see `Pane::info`.
    fn info(&self, command: &str) -> PaneInfo {
        let state = &mut self.state.lock().unwrap();
        PaneInfo {
            title: state.terminal.title(),
            pwd: state.terminal.pwd(),
            pane: self.id,
            pid: self.process.pid,
            creation_time: self.process.creation_time,
            command: command.to_owned(),
            size: state.size,
            exited: state.exited,
            web: None,
            starting: false,
            failed: None,
        }
    }
}

impl State {
    /// Send a frame to the UI that shows the pane. One that cannot be sent
    /// to has gone, and no longer shows it.
    fn send(&mut self, frame: Vec<u8>) {
        self.fed.take_if(|(_, outbox)| outbox.send(frame).is_err());
    }

    /// Reflow the terminal, then tell the pseudoconsole, as the UI's own
    /// terminal did when it owned the shell.
    fn resize(&mut self, pane: &Shell, size: Size) {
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

    /// Send the screen to one that only looks, as its look `look`. It
    /// asks again and again, so it is not sent pixels.
    fn send_look(&mut self, look: u32, to: &Outbox) {
        let _ = to.send(Frame::Looked { look, bytes: self.terminal.screen(false) }.encode());
    }
}

/// `folder` with a `~` it starts with read as this machine's home folder.
fn in_home(folder: String) -> String {
    match crate::picker::in_home(folder.clone().into()) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => folder,
    }
}

impl Session {
    fn shell(&self, id: PaneId) -> Option<Arc<Shell>> {
        self.panes.lock().unwrap().get(&id)?.shell()
    }

    /// Web pane `id`, if that is one.
    fn web(&self, id: PaneId) -> Option<Arc<Web>> {
        self.webs.lock().unwrap().get(&id).cloned()
    }

    /// The shells that run, or have ended and whose panes are about to go.
    fn shells(&self) -> Vec<Arc<Shell>> {
        self.panes.lock().unwrap().values().filter_map(|pane| pane.shell()).collect()
    }

    /// Pane `id` as it is now: a shell's, whatever it has of its shell,
    /// or a web pane.
    fn described(&self, id: PaneId) -> Option<PaneInfo> {
        let pane = self.panes.lock().unwrap().get(&id).cloned();
        pane.map(|pane| pane.info()).or_else(|| self.web(id).map(|web| web.info()))
    }

    /// The folder pane `id`'s shell last reported, if there is one on this
    /// machine: where a shell started beside it starts.
    fn folder_of(&self, id: PaneId) -> Option<String> {
        let reported = self.shell(id)?.state.lock().unwrap().terminal.pwd()?;
        let folder = nterm_session::reported_folder(&reported);
        std::path::Path::new(&folder).is_dir().then_some(folder)
    }

    fn broadcast(&self, control: Control) {
        let frame = Frame::Control(control).encode();
        for outbox in self.clients.lock().unwrap().values() {
            let _ = outbox.send(frame.clone());
        }
    }

    /// Tells the UIs of the machine's prompts when they, or why its file
    /// could not be read, are not what the UIs were last told. Only the
    /// thread that tells of the sessions calls this, so a slow file holds
    /// up no UI that connects: see `serve`. A file saved again with the
    /// same error is not told of again.
    fn tell_prompts(&self) {
        let prompts = self.pickers.prompts();
        let mut told = self.prompts.lock().unwrap();
        if *told == prompts {
            return;
        }
        let frames = prompt_frames(&prompts);
        for outbox in self.clients.lock().unwrap().values() {
            for frame in &frames {
                let _ = outbox.send(frame.clone());
            }
        }
        *told = prompts;
    }

    /// The sessions may have changed; the UIs are told if they have. Nothing
    /// is worked out here, so this is safe under any lock.
    fn sessions_changed(&self) {
        let _ = self.sessions_changed.send(());
    }

    /// Every session with the shells of it that are running. A session
    /// with no running shell is not told of. It is not forgotten here: a
    /// session goes when its last pane leaves it (see `left`) or it is
    /// ended, which its window hears of in order with the rest (see
    /// `news`). Forgotten here, one taken as its last shell ended was
    /// granted with the pane and never said to have lost it. Every shell
    /// is in one: it was started as a pane of it.
    fn sessions(&self) -> Vec<SessionInfo> {
        // The sessions are held before the panes are looked at: a workspace
        // made meanwhile, whose pane was not yet there to see, would be
        // taken for one with no shell and left out of the list.
        let sessions = self.sessions.lock().unwrap();
        let panes: Vec<Arc<Pane>> = self.panes.lock().unwrap().values().cloned().collect();
        // A web pane is there until it is closed, and is listed as a shell
        // that runs is: a session is kept for it. And so with a pane that
        // is starting, or whose shell could not be started. Not one whose
        // shell has ended, which is about to go.
        let webs: Vec<Arc<Web>> = self.webs.lock().unwrap().values().cloned().collect();
        let running: BTreeMap<PaneId, PaneInfo> = panes
            .iter()
            .map(|pane| (pane.id, pane.info()))
            .filter(|(_, info)| info.exited.is_none())
            .chain(webs.iter().map(|web| (web.id, web.info())))
            .collect();
        let mut listed = Vec::new();
        for (id, saved) in sessions.iter() {
            let panes: Vec<PaneInfo> =
                saved.layout.members().iter().filter_map(|pane| running.get(pane).cloned()).collect();
            if !panes.is_empty() {
                listed.push(SessionInfo { id: id.clone(), panes, layout: saved.layout.clone(), shown: saved.shown.is_some() });
            }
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

    /// The client that shows the session pane `pane` is in: none when
    /// nothing shows it. A pane in no session is nobody's.
    fn shown_by(&self, pane: PaneId) -> Option<u64> {
        let sessions = self.sessions.lock().unwrap();
        holding(&sessions, pane).and_then(|name| sessions[name].shows()).map(|who| who.client)
    }

    /// The sessions shown by a window that `owned` picks are shown no
    /// more, and wait with their shells running: the one a window leaves,
    /// those of a window that has closed, and those of a client that has
    /// gone. What a program had under way with a pane of one is over.
    fn give_up(&self, owned: impl Fn(&str, Who) -> bool) {
        let mut left = Vec::new();
        for (name, saved) in self.sessions.lock().unwrap().iter_mut() {
            if let Some(shown) = saved.shown.take_if(|shown| owned(name, shown.who)) {
                log(format_args!("workspace {name}: window {} of client {} shows it no more", shown.who.window, shown.who.client));
                left.push((shown.who.client, saved.layout.members()));
            }
        }
        if left.is_empty() {
            return;
        }
        for (client, panes) in left {
            for pane in panes {
                self.release(client, pane);
            }
        }
        self.sessions_changed();
    }

    /// Tell the client of the window that shows session `name` how it is
    /// laid out now, and give its panes the sizes they have then. Nobody
    /// is told of one nothing shows.
    fn tell_layout(&self, shows: Option<Who>, name: &str, told: Control) {
        let outbox = shows.and_then(|who| self.clients.lock().unwrap().get(&who.client).cloned());
        if let Some(outbox) = outbox {
            let _ = outbox.send(Frame::Control(told).encode());
        }
        self.fit(name);
    }

    /// Client `client` shows pane `pane_id` no more. What a program in
    /// the pane's shell had under way with it is over.
    fn release(&self, client: u64, pane_id: PaneId) {
        if let Some(pane) = self.shell(pane_id) {
            pane.state.lock().unwrap().fed.take_if(|(shows, _)| *shows == client);
        }
        if let Some(web) = self.web(pane_id) {
            web.state.lock().unwrap().fed.take_if(|(shows, _)| *shows == client);
        }
        // After it has left the pane, so no program finds it there.
        self.end_channels(|_, c| c.pane == pane_id && c.ui == client, false);
        self.pickers.end_where(|pane, ui| pane == Some(pane_id) && ui == client, true);
    }

    /// Give each pane of session `name` the size it has where the UI that
    /// shows the session shows it, as the session is laid out now: after
    /// its layout has changed, or where it is shown has. The UI that shows
    /// a pane is told where in the pane's output its size changed.
    fn fit(&self, name: &str) {
        let kept = self.sessions.lock().unwrap().get(name).map(|saved| (saved.shown, saved.layout.clone()));
        let Some((Some(Shown { space, .. }), layout)) = kept else { return };
        for number in layout.members() {
            let (Some(pane), Some((cols, rows))) = (self.shell(number), layout.grid_of(number, &space)) else { continue };
            let size = Size { cols, rows, cell_width: space.cells.cell_width, cell_height: space.cells.cell_height };
            let mut state = pane.state.lock().unwrap();
            let was = (state.size.cols, state.size.rows);
            state.resize(&pane, size);
            // Between the output before the resize and the output after,
            // so the UI resizes its copy at the same point and the copy
            // stays the same as this.
            let now = (state.size.cols, state.size.rows);
            if now != was {
                log(format_args!("pane {number}: resized to {}x{}, was {}x{}", now.0, now.1, was.0, was.1));
                state.send(Frame::Resized { pane: number, cols: now.0, rows: now.1 }.encode());
            }
        }
    }

    /// What a pane client `client` asks for runs: see `Change::AddFloat`.
    /// Empty is the machine's own shell.
    fn runs(&self, client: u64, command: Option<String>) -> String {
        let usual = || self.defaults.lock().unwrap().get(&client).and_then(|(command, _)| command.clone());
        command.filter(|command| !command.trim().is_empty()).or_else(usual).unwrap_or_default()
    }

    /// Where the shell of a pane client `client` asks for starts: see
    /// `Change::AddFloat`. A folder that is named and is not there is
    /// refused: it was chosen, and another is not what was asked for.
    /// So is one that is not a whole path, or one from `~`: the daemon
    /// is in no folder a name could be read from. A folder the daemon
    /// comes to by itself that is not there is passed over for the next,
    /// and the last is the home folder. This is the folder the shell is
    /// started in: `start` takes it as it is. None when the machine says
    /// no home folder.
    fn starts_in(&self, client: u64, cwd: Option<String>, beside: Option<PaneId>) -> Result<Option<String>, String> {
        let whole = |folder: &str| std::path::Path::new(folder).is_absolute();
        let folder = |folder: &str| std::path::Path::new(folder).is_dir();
        if let Some(cwd) = cwd.filter(|cwd| !cwd.trim().is_empty()) {
            // `~` is this machine's home folder.
            let there = in_home(cwd.clone());
            if !whole(&there) {
                return Err(format!("a folder to start in is a whole path, not \"{cwd}\""));
            }
            if !folder(&there) {
                return Err(format!("there is no folder \"{cwd}\" here"));
            }
            return Ok(Some(there));
        }
        if let Some(beside) = beside.and_then(|pane| self.folder_of(pane)) {
            return Ok(Some(beside));
        }
        let usual = self.defaults.lock().unwrap().get(&client).and_then(|(_, directory)| directory.clone());
        if let Some(usual) = usual.filter(|usual| !usual.trim().is_empty()) {
            // As a remote's directory says it, `~` and all.
            let there = in_home(usual.clone());
            if whole(&there) && folder(&there) {
                return Ok(Some(there));
            }
            log(format_args!("client {client}: {usual:?} is no folder here: its shell starts in the home folder"));
        }
        // The user's own, not the daemon's, which is where the daemon
        // keeps its log. A window on another machine gives none: it knows
        // no directory of this one.
        Ok(std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok())
    }

    /// What a new group of a workspace is known by.
    fn new_group(&self) -> nterm_session::layout::GroupId {
        nterm_session::layout::GroupId(self.next_group.fetch_add(1, Ordering::Relaxed))
    }

    /// Pane `pane`, which is new in `layout`, is there from now on,
    /// starting: its shell is to run `command`, for client `client`, and
    /// has the size the pane has where that layout is shown in `space`.
    /// Its shell is not started here: see `start_shell`, which whoever
    /// asked for the pane has done once the pane's window has been told.
    fn starting(
        &self,
        layout: &nterm_session::layout::Workspace,
        pane: PaneId,
        space: &nterm_session::layout::Space,
        client: u64,
        (command, cwd, beside): (String, Option<String>, Option<PaneId>),
    ) -> Result<PaneInfo, String> {
        let (cols, rows) = layout.grid_of(pane, space).ok_or("the layout has not the pane it was to add")?;
        let size = Size { cols, rows, cell_width: space.cells.cell_width, cell_height: space.cells.cell_height };
        #[cfg(windows)]
        let command = if command.trim().is_empty() { conpty::shell() } else { command };
        let added = Pane { id: pane, command, cwd, beside, client, size, phase: Mutex::new(Phase::Starting) };
        let info = added.info();
        self.panes.lock().unwrap().insert(pane, Arc::new(added));
        Ok(info)
    }

    /// Start the shell of pane `pane`, which is starting: in the folder
    /// `starts_in` says, looked at here, and at the size the pane has in
    /// its workspace now. Nothing is held while the folder is looked at
    /// and the shell started: one on a disk that is slow to answer is
    /// waited for here, by whoever calls this, and by nothing else. Then,
    /// under `news`, the window that shows the pane's workspace is told
    /// what became of it: its shell runs, or could not be started and
    /// why, which the pane says from then on. A pane that was closed
    /// meanwhile, or went with its workspace, is in no layout: its shell
    /// is ended, and nobody is told. Why its shell did not start, if it
    /// did not.
    fn start_shell(self: &Arc<Self>, pane: PaneId) -> Result<(), String> {
        let asked = self.panes.lock().unwrap().get(&pane).cloned();
        // Closed before its shell was started: there is none to start.
        let Some(starting) = asked.filter(|pane| matches!(*pane.phase.lock().unwrap(), Phase::Starting)) else { return Ok(()) };
        let started = self.starts_in(starting.client, starting.cwd.clone(), starting.beside).and_then(|folder| {
            // Where its workspace is shown now, if it is: it may have
            // been laid out again since the pane was asked for.
            let size = {
                let sessions = self.sessions.lock().unwrap();
                let shown = holding(&sessions, pane).and_then(|name| Some((&sessions[name].layout, sessions[name].shown?.space)));
                shown.and_then(|(layout, space)| {
                    let (cols, rows) = layout.grid_of(pane, &space)?;
                    Some(Size { cols, rows, cell_width: space.cells.cell_width, cell_height: space.cells.cell_height })
                })
            };
            self.start(pane, starting.command.clone(), folder, size.unwrap_or(starting.size))
        });
        // What its shell's end waits for: see `start`. Let go once the
        // window has been told the shell runs, or nobody is to be.
        let (started, _told) = match started {
            Ok((shell, told)) => (Ok(shell), Some(told)),
            Err(error) => (Err(error), None),
        };
        let _in_order = self.news.lock().unwrap();
        let (name, shows) = {
            let sessions = self.sessions.lock().unwrap();
            let name = holding(&sessions, pane).cloned();
            let shows = name.as_ref().and_then(|name| sessions[name].shows());
            (name, shows)
        };
        // Closed meanwhile, which took it from here, or its workspace
        // was ended: it is in no workspace, and nobody's. A shell that
        // ended already is ended again to no effect.
        // Seen, and its shell made its, with the panes held: closing one
        // that has no shell takes it from them with them held too, so a
        // pane is not closed as one with no shell while it is given one.
        let mut panes = self.panes.lock().unwrap();
        let Some(name) = name.filter(|_| panes.contains_key(&pane)) else {
            panes.remove(&pane);
            drop(panes);
            if let Ok(shell) = &started {
                log(format_args!("pane {pane}: it was closed while its shell was started, which is ended"));
                shell.process.terminate();
            }
            return Ok(());
        };
        let outcome = match started {
            Ok(shell) => {
                *starting.phase.lock().unwrap() = Phase::Running(shell);
                Ok(())
            }
            Err(error) => {
                log(format_args!("pane {pane}: its shell was not started: {error}"));
                *starting.phase.lock().unwrap() = Phase::Failed(error.clone());
                Err(error)
            }
        };
        drop(panes);
        // Where its workspace is shown may have changed while it
        // started: it is told of at the size it has there now.
        if outcome.is_ok() {
            self.fit(&name);
        }
        let info = starting.info();
        let (changes, layout) = {
            let sessions = self.sessions.lock().unwrap();
            let Some(saved) = sessions.get(&name) else { return outcome };
            (saved.changes, saved.layout.clone())
        };
        let told = Control::LayoutChanged {
            session: name.clone(),
            window: shows.map_or(0, |who| who.window),
            changes,
            layout,
            request: None,
            change: None,
            panes: vec![info],
        };
        self.tell_layout(shows, &name, told);
        self.sessions_changed();
        outcome
    }

    /// Web pane `pane` is there from now on, showing `shows`: it is in a
    /// workspace's layout already.
    fn show(&self, pane: PaneId, shows: Shows) -> PaneInfo {
        let Shows { title, files, told } = shows;
        log(format_args!("pane {pane}: a web pane, {:?}, {} files of {} bytes", title, told.files, told.bytes));
        let web = Arc::new(Web { id: pane, state: Mutex::new(Page { title, files: Arc::new(files), told, fed: None }) });
        self.webs.lock().unwrap().insert(pane, web.clone());
        web.info()
    }

    /// Change the layout of session `name` for the window `who`. It is
    /// done only for the window that shows the session: see
    /// `Control::LayoutChange`. Returns how many changes the daemon has made to it, its
    /// layout after this one, and the panes of it that the window is told
    /// of first: those the change added, or every pane
    /// of a session it is let show (see `Control::LayoutChanged`). A
    /// pane a change adds is there at once, starting: its shell is not
    /// started here, and whoever asked starts it once the window has been
    /// told, with `start_shell`. So nothing here waits for a disk.
    /// With `web`, the pane the change adds is a web pane showing that,
    /// and has no shell: only the daemon asks for one, for a program.
    fn change_layout(
        self: &Arc<Self>,
        who: Who,
        name: &str,
        change: nterm_session::layout::Change,
        web: Option<Shows>,
    ) -> Result<(u64, nterm_session::layout::Workspace, Vec<PaneInfo>), String> {
        use nterm_session::layout::Change;
        let client = who.client;
        let unknown = || format!("there is no workspace {name:?} here");
        if web.is_some() && !matches!(change, Change::AddFloat { .. } | Change::AddPane { .. }) {
            return Err("a web pane is a pane that is added".into());
        }
        // A workspace is made with its panes, each of them starting.
        if let Change::Make { panes, note: _, mode, name: called, appearance, space } = change {
            if name.is_empty() {
                return Err("a workspace needs a name".into());
            }
            if !space.sound() {
                return Err(unsound(name, &space));
            }
            if panes.is_empty() {
                return Err("a workspace needs a pane".into());
            }
            if panes.len() > MOST_MADE {
                return Err(format!("a workspace is made with no more than {MOST_MADE} panes, not {}", panes.len()));
            }
            // What each pane runs, and where it was asked to start: the
            // folder is looked at when its shell is started.
            let shells: Vec<_> = panes.into_iter().map(|pane| (self.runs(client, pane.command), pane.cwd, pane.beside)).collect();
            let mut sessions = self.sessions.lock().unwrap();
            if sessions.contains_key(name) {
                return Err(format!("there is a workspace {name:?} here already"));
            }
            // The layout as it is with every pane, so that each has the
            // size it has among the others.
            let added: Vec<PaneId> = shells.iter().map(|_| self.next_pane.fetch_add(1, Ordering::Relaxed)).collect();
            let mut layout = nterm_session::layout::Workspace { name: called, appearance, ..nterm_session::layout::Workspace::new(self.new_group(), added[0], mode) };
            for pane in &added[1..] {
                layout.add_pane(*pane, layout.tiled.id, None, false)?;
            }
            debug_assert_eq!(layout.check(), Ok(()));
            // Each of them is starting: a workspace is kept for such a
            // pane as for one whose shell runs.
            let mut infos = Vec::with_capacity(added.len());
            for (pane, shell) in added.iter().zip(shells) {
                match self.starting(&layout, *pane, &space, client, shell) {
                    Ok(info) => infos.push(info),
                    Err(error) => {
                        // Not at all: it has no pane yet.
                        let mut panes = self.panes.lock().unwrap();
                        added.iter().for_each(|pane| drop(panes.remove(pane)));
                        return Err(error);
                    }
                }
            }
            let saved = Saved { shown: Some(Shown { who, space }), layout: layout.clone(), changes: 0 };
            sessions.insert(name.to_string(), saved);
            drop(sessions);
            self.sessions_changed();
            return Ok((0, layout, infos));
        }
        // Who shows it: the daemon says, and a UI asks.
        {
            let mut sessions = self.sessions.lock().unwrap();
            let saved = sessions.get_mut(name).ok_or_else(unknown)?;
            match (&change, saved.shows()) {
                (Change::Show { .. }, Some(_)) => return Err(format!("workspace {name:?} is shown already")),
                (Change::Show { space, .. }, None) => {
                    if !space.sound() {
                        return Err(unsound(name, space));
                    }
                    // Every pane of it as it is now, from the one view
                    // the layout is from: a pane is among the daemon's
                    // before it is in a layout and until after it has left
                    // one. One that is not is refused, with nothing changed.
                    let described = |pane: PaneId| {
                        let info = self.described(pane);
                        info.ok_or_else(|| format!("pane {pane} of workspace {name:?} has no shell here"))
                    };
                    let panes = saved.layout.members().into_iter().map(described).collect::<Result<Vec<_>, _>>()?;
                    saved.shown = Some(Shown { who, space: *space });
                    let answer = (saved.changes, saved.layout.clone(), panes);
                    drop(sessions);
                    self.sessions_changed();
                    return Ok(answer);
                }
                (_, shows) if shows != Some(who) => {
                    return Err(format!("workspace {name:?} is not shown by the window that asks"));
                }
                (Change::Leave, _) => {
                    let answer = (saved.changes, saved.layout.clone(), Vec::new());
                    drop(sessions);
                    self.give_up(|shown, shows| shown == name && shows == who);
                    return Ok(answer);
                }
                _ => {}
            }
        }
        // What is asked of the panes: what the shell of a pane the change
        // adds is to run, and where it was asked to start.
        let (shell, change) = match (change, web) {
            // A web pane runs nothing, and starts nowhere.
            (change, Some(web)) => (Some(Runs::Web(web)), change),
            (Change::AddFloat { command, cwd, beside }, None) => {
                let shell = Runs::Shell(self.runs(client, command), cwd.clone(), beside);
                (Some(shell), Change::AddFloat { command: None, cwd, beside })
            }
            (Change::AddPane { command, cwd, beside, group, after, focus }, None) => {
                let shell = Runs::Shell(self.runs(client, Some(command.clone())), cwd.clone(), beside);
                (Some(shell), Change::AddPane { command, cwd, beside, group, after, focus })
            }
            (change, None) => (None, change),
        };
        let mut sessions = self.sessions.lock().unwrap();
        // A pane has the size it has where its workspace is shown: by the
        // one that asks, or it would have been refused above. One that
        // has left it since is refused here.
        let space = sessions.get(name).and_then(|saved| saved.shown).filter(|shown| shown.who == who).map(|shown| shown.space);
        let made = match (sessions.get_mut(name), shell) {
            (None, _) => Err(unknown()),
            (Some(_), _) if space.is_none() => Err(format!("workspace {name:?} is not shown by the window that asks")),
            (Some(saved), Some(runs)) => {
                let space = space.expect("it is shown");
                // The layout as it is with the pane, which is in it from
                // now, starting.
                let mut layout = saved.layout.clone();
                let pane = self.next_pane.fetch_add(1, Ordering::Relaxed);
                let placed = match &change {
                    Change::AddPane { group, after, focus, .. } => layout.add_pane(pane, *group, *after, *focus),
                    _ => {
                        layout.add_float(pane, self.new_group());
                        Ok(())
                    }
                };
                let started = placed.and_then(|()| match runs {
                    Runs::Shell(command, cwd, beside) => self.starting(&layout, pane, &space, client, (command, cwd, beside)),
                    Runs::Web(shows) => Ok(self.show(pane, shows)),
                });
                started.map(|info| {
                    saved.layout = layout;
                    (saved, vec![info])
                })
            }
            (Some(saved), None) => {
                let space = space.expect("it is shown");
                // As with a pane: changed whole, or not at all.
                let mut layout = saved.layout.clone();
                let applied = match change {
                    Change::Close { pane } => {
                        self.went(&mut layout, pane, |layout| layout.apply(&change, &space, || self.new_group()))
                    }
                    _ => layout.apply(&change, &space, || self.new_group()),
                };
                applied.map(|()| {
                    saved.layout = layout;
                    (saved, Vec::new())
                })
            }
        };
        // A pane that has gone from the layout is none of the session's.
        let closed = match (&made, &change) {
            (Ok(_), Change::Close { pane }) => Some(*pane),
            _ => None,
        };
        match made {
            Ok((saved, panes)) => {
                debug_assert_eq!(saved.layout.check(), Ok(()));
                saved.changes += 1;
                let answer = (saved.changes, saved.layout.clone(), panes);
                // A workspace with no pane left, tiled or a float's, is
                // not kept.
                if saved.layout.is_empty() {
                    sessions.remove(name);
                }
                drop(sessions);
                if let Some(pane) = closed {
                    self.close(client, pane);
                }
                self.sessions_changed();
                Ok(answer)
            }
            Err(error) => Err(error),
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
                    if let Err(error) = self.add_float_beside(Some(client), over, command, cwd) {
                        failed("Could not open floating pane", error);
                    }
                }
                PaneStep::Pane { command, cwd } => {
                    if let Err(error) = self.add_pane_beside(Some(client), over, command, cwd, true) {
                        failed("Could not open pane", error);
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
                    let of = self.shell(over);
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
        let Some(pane) = self.shell(pane) else { return false };
        let bytes = bytes(&mut pane.state.lock().unwrap().terminal);
        bytes.is_empty() || pane.input.send(bytes).is_ok()
    }

    /// Add a float to the workspace pane `beside` is in, and tell the
    /// client that shows the workspace how it is laid out then: for a
    /// picker over that pane which client `client` shows, or, with none,
    /// for a program in the pane's shell. Its pane, or why not: no
    /// workspace has the pane, no window shows its workspace, a window of
    /// another client than `client` shows it, or the float could not be
    /// added.
    fn add_float_beside(
        self: &Arc<Self>,
        client: Option<u64>,
        beside: PaneId,
        command: Option<String>,
        cwd: Option<String>,
    ) -> Result<PaneId, String> {
        let change = nterm_session::layout::Change::AddFloat { command, cwd, beside: Some(beside) };
        self.add_beside(client, beside, true, None, |_| Ok(change))
    }

    /// Add a web pane showing `shows` to the workspace pane `beside` is
    /// in, for a program in that pane's shell: a float of its own, which
    /// shows, or a pane after `beside` among the panes that is among,
    /// which does not take focus from where its user types. The window
    /// that shows the workspace is told as of any pane added: see
    /// `add_float_beside`, which says too why it may not be added.
    fn add_web_beside(self: &Arc<Self>, beside: PaneId, float: bool, shows: Shows) -> Result<PaneId, String> {
        use nterm_session::layout::Change;
        self.add_beside(None, beside, float, Some(shows), |layout| {
            if float {
                return Ok(Change::AddFloat { command: None, cwd: None, beside: Some(beside) });
            }
            let group = std::iter::once(&layout.tiled)
                .chain(&layout.floats)
                .find(|group| group.arranged.panes.contains(&beside))
                .ok_or("the pane is among no panes of its workspace")?;
            Ok(Change::AddPane { command: String::new(), cwd: None, beside: Some(beside), group: group.id, after: Some(beside), focus: false })
        })
    }

    /// Web pane `pane` shows `shows` from now on, where it is: the UI
    /// that has its page is sent the files.
    fn show_instead(&self, pane: PaneId, shows: Shows) -> Result<(), String> {
        let web = self.web(pane).ok_or_else(|| format!("there is no web pane {pane}"))?;
        let Shows { title, files, mut told } = shows;
        let mut page = web.state.lock().unwrap();
        told.version = page.told.version + 1;
        log(format_args!("pane {pane}: its page is now {:?}, {} files of {} bytes", title, told.files, told.bytes));
        (page.title, page.files, page.told) = (title, Arc::new(files), told);
        if let Some((client, outbox)) = page.fed.clone() {
            page.feed(pane, client, &outbox);
        }
        drop(page);
        self.sessions_changed();
        Ok(())
    }

    /// Web pane `pane` goes, with nobody that shows it having asked: a
    /// program did. It goes from its workspace as a pane whose shell has
    /// ended does.
    fn unshow(&self, pane: PaneId) -> Result<(), String> {
        if self.webs.lock().unwrap().remove(&pane).is_none() {
            return Err(format!("there is no web pane {pane}"));
        }
        log(format_args!("pane {pane}: a program asks to close it"));
        self.left(pane);
        self.over_none.lock().unwrap().remove(&pane);
        self.sessions_changed();
        Ok(())
    }

    /// Add a pane to the workspace pane `beside` is in, for a picker over
    /// that pane which client `client` shows, or, with none, for a
    /// program in the pane's shell: among the panes `beside` is among,
    /// the tiled panes or those of a float, after it, and with focus
    /// there when `focus`. The client is told as of a float: see
    /// `add_float_beside`, which says too why it may not be added.
    fn add_pane_beside(
        self: &Arc<Self>,
        client: Option<u64>,
        beside: PaneId,
        command: Option<String>,
        cwd: Option<String>,
        focus: bool,
    ) -> Result<PaneId, String> {
        self.add_beside(client, beside, false, None, |layout| {
            let group = std::iter::once(&layout.tiled)
                .chain(&layout.floats)
                .find(|group| group.arranged.panes.contains(&beside))
                .ok_or("the pane is among no panes of its workspace")?;
            Ok(nterm_session::layout::Change::AddPane {
                // With none it runs what a new pane of the window's does.
                command: command.unwrap_or_default(),
                cwd,
                beside: Some(beside),
                group: group.id,
                after: Some(beside),
                focus,
            })
        })
    }

    /// Make the change `change` gives for the workspace pane `beside` is
    /// in, as it is laid out, which adds one pane: a float, when `float`.
    /// See `add_float_beside`.
    fn add_beside(
        self: &Arc<Self>,
        client: Option<u64>,
        beside: PaneId,
        float: bool,
        web: Option<Shows>,
        change: impl FnOnce(&nterm_session::layout::Workspace) -> Result<nterm_session::layout::Change, String>,
    ) -> Result<PaneId, String> {
        let what = if float { "float" } else { "pane" };
        let _in_order = self.news.lock().unwrap();
        // For the window that shows the pane's workspace, which the
        // picker is in: one of this client's.
        let (who, name, none_showed, change) = {
            let sessions = self.sessions.lock().unwrap();
            let name = holding(&sessions, beside).cloned().ok_or("the pane is in no workspace")?;
            let who = sessions[&name].shows().ok_or("no window shows the pane's workspace")?;
            if client.is_some_and(|client| who.client != client) {
                return Err("the pane's workspace is shown over another connection".into());
            }
            let none_showed = sessions[&name].layout.visible.is_none();
            let change = change(&sessions[&name].layout);
            (who, name, none_showed, change)
        };
        let change = change.inspect_err(|error| {
            log(format_args!("workspace {name}: the {what} was not added: {error}"));
        })?;
        let asks = if client.is_some() { "a picker over" } else { "a program in" };
        log(format_args!("workspace {name}: {asks} pane {beside} asks for {change:?}"));
        let (changes, layout, panes) = self.change_layout(who, &name, change.clone(), web).inspect_err(|error| {
            log(format_args!("workspace {name}: the {what} was not added: {error}"));
        })?;
        // One with a shell is starting, and its shell is started below.
        let starts = panes.iter().any(|info| info.starting);
        let told = Control::LayoutChanged {
            session: name.clone(),
            window: who.window,
            changes,
            layout,
            request: None,
            change: Some(change),
            panes,
        };
        let added = told_pane(&told).ok_or_else(|| format!("the {what} has no pane"))?;
        if float && none_showed {
            self.over_none.lock().unwrap().insert(added);
        }
        self.tell_layout(Some(who), &name, told);
        drop(_in_order);
        // Its shell, with nothing held: what asked for the pane waits for
        // it, and hears why if it does not start. It is whoever asked
        // that is told, which no window did: the pane does not stay to
        // say so, as one a window asked for does, and goes as one whose
        // shell ended does.
        if starts {
            self.start_shell(added).inspect_err(|error| {
                log(format_args!("workspace {name}: the shell of the {what} was not started: {error}"));
                self.panes.lock().unwrap().remove(&added);
                self.left(added);
            })?;
        }
        Ok(added)
    }

    /// Add a float beside pane `beside` for a program in that pane's
    /// shell, which called its request `request_id`: see
    /// `add_float_beside`. The program is told the float's pane, and, when
    /// what the float runs has ended, how: see `float_ended`.
    fn float_for(
        self: &Arc<Self>,
        beside: PaneId,
        command: Option<String>,
        cwd: Option<String>,
        program: &Outbox,
        request_id: &serde_json::Value,
    ) -> Result<PaneId, String> {
        let added = self.add_float_beside(None, beside, command, cwd)?;
        crate::picker::reply(program, serde_json::json!({"type": "floated", "request_id": request_id, "pane": added}));
        // Under the lock the thread that waits for the float's shell takes
        // once it has said how the shell ended: so it is said once, here
        // or there.
        let mut floats = self.floats.lock().unwrap();
        let ended = match self.shell(added) {
            Some(pane) => pane.state.lock().unwrap().exited.map(Some),
            None => Some(None),
        };
        match ended {
            None => {
                floats.insert(added, (program.clone(), request_id.clone()));
            }
            Some(code) => exited(program, request_id, code),
        }
        Ok(added)
    }

    /// What the float of pane `pane` ran has ended with `code`: the
    /// program that asked for the float is told.
    fn float_ended(&self, pane: PaneId, code: u32) {
        if let Some((program, request_id)) = self.floats.lock().unwrap().remove(&pane) {
            exited(&program, &request_id, Some(code));
        }
    }

    /// The program that asked for the float of pane `pane` is done with
    /// it, or has gone: what the float still runs is ended, and nobody is
    /// told how.
    fn float_left(&self, pane: PaneId) {
        if self.floats.lock().unwrap().remove(&pane).is_some()
            && let Some(pane) = self.shell(pane)
        {
            log(format_args!("pane {}: the program that asked for its float has gone", pane.id));
            pane.process.terminate();
        }
    }

    /// Take pane `pane` out of `layout` with `take`. A float that goes
    /// with it, and showed, leaves the float that showed before it
    /// showing: but none, when the daemon added the float while none
    /// showed. What asked for it is back where it was.
    fn went<T>(&self, layout: &mut nterm_session::layout::Workspace, pane: PaneId, take: impl FnOnce(&mut nterm_session::layout::Workspace) -> T) -> T {
        let showed = layout.floats.iter().any(|float| Some(float.id) == layout.visible && float.arranged.panes == [pane]);
        let taken = take(layout);
        if showed && !layout.contains(pane) && self.over_none.lock().unwrap().contains(&pane) && !layout.tiled.arranged.panes.is_empty() {
            layout.visible = None;
        }
        taken
    }

    /// Pane `pane` has no shell any more, and nobody asked for it to be
    /// closed: its shell ended, or could not be started for a program
    /// that asked for it. It goes from the
    /// workspace it is in, and the UI that shows the workspace is told
    /// how it is then. False when it is in none.
    fn left(&self, pane: PaneId) -> bool {
        let _in_order = self.news.lock().unwrap();
        let mut sessions = self.sessions.lock().unwrap();
        let Some(name) = holding(&sessions, pane).cloned() else { return false };
        let saved = sessions.get_mut(&name).expect("the session just found");
        self.went(&mut saved.layout, pane, |layout| {
            layout.remove(pane);
        });
        debug_assert_eq!(saved.layout.check(), Ok(()));
        saved.changes += 1;
        let shows = saved.shows();
        let told = Control::LayoutChanged {
            session: name.clone(),
            window: shows.map_or(0, |who| who.window),
            changes: saved.changes,
            layout: saved.layout.clone(),
            request: None,
            change: Some(nterm_session::layout::Change::Close { pane }),
            panes: Vec::new(),
        };
        // A workspace with no pane left, tiled or a float's, is not kept.
        if saved.layout.is_empty() {
            sessions.remove(&name);
        }
        drop(sessions);
        log(format_args!("workspace {name}: pane {pane} has gone from it"));
        self.tell_layout(shows, &name, told);
        self.sessions_changed();
        true
    }

    /// End every shell of session `name`, which client `client` asks for,
    /// if nothing shows the session: see `Control::EndSession`. Why not,
    /// when a window does. It is no session from then on, so that none
    /// takes it while its shells end.
    fn end(&self, client: u64, name: &str) -> Result<(), String> {
        let panes = {
            let mut sessions = self.sessions.lock().unwrap();
            match sessions.get(name) {
                Some(saved) if saved.shown.is_some() => {
                    return Err(format!("workspace {name:?} is shown by a window, which is the one to end it"));
                }
                // One that has gone already is ended.
                None => return Ok(()),
                Some(_) => {}
            }
            sessions.remove(name).map(|saved| saved.layout.members()).unwrap_or_default()
        };
        log(format_args!("workspace {name}: client {client} asks to end it"));
        for pane in panes {
            self.close(client, pane);
        }
        self.sessions_changed();
        Ok(())
    }

    /// End the shell of pane `pane_id` for client `client`: not one of a
    /// workspace another client shows.
    fn close(&self, client: u64, pane_id: PaneId) {
        if self.shown_by(pane_id).is_some_and(|shows| shows != client) {
            log(format_args!("pane {pane_id}: client {client} asks to close it, and does not show its workspace"));
            return;
        }
        // One that is starting, or whose shell could not be started, has
        // nothing to end, and is there no more: a shell being started for
        // it is ended once it has been. See `start_shell`.
        {
            let mut panes = self.panes.lock().unwrap();
            if panes.get(&pane_id).is_some_and(|pane| pane.shell().is_none()) {
                panes.remove(&pane_id);
                drop(panes);
                log(format_args!("pane {pane_id}: client {client} asks to close it, and it has no shell"));
                self.sessions_changed();
                return;
            }
        }
        // A web pane has nothing to end: it is there no more.
        if self.webs.lock().unwrap().remove(&pane_id).is_some() {
            log(format_args!("pane {pane_id}: client {client} asks to close it"));
            self.over_none.lock().unwrap().remove(&pane_id);
            self.sessions_changed();
            return;
        }
        let Some(pane) = self.shell(pane_id) else { return };
        // An exit that follows is this client's doing, and the log of a
        // lost shell says so.
        log(format_args!("pane {pane_id}: client {client} asks to close it"));
        // It is in no workspace from now: what its shell writes as it
        // ends is sent to no UI, and no program in it is shown a picker.
        // A shell that has ended already is ended again to no effect: the
        // thread that waited for it takes the pane from here.
        pane.state.lock().unwrap().fed = None;
        pane.process.terminate();
    }

    /// Start the shell of pane `id`, at the size it is shown at. It is
    /// not the pane's yet: see `start_shell`, which makes it so as it
    /// tells the pane's window. With it, what its end waits for: a shell
    /// that ends as soon as it has started is not said to have gone
    /// before its window has been told that it runs, and nothing of its
    /// end is done until what is returned with it is let go.
    fn start(
        self: &Arc<Self>,
        id: PaneId,
        command: String,
        cwd: Option<String>,
        size: Size,
    ) -> Result<(Arc<Shell>, Sender<()>), String> {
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
        let spawned = conpty::spawn(&command, cwd.as_deref(), &env, size.cols, size.rows)
            .map_err(|error| error.to_string())?;
        #[cfg(windows)]
        let conpty::Spawned { console, output, input, process, host } = spawned;
        #[cfg(not(windows))]
        let conpty::Spawned { console, output, input, process } = spawned;

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let pane = Arc::new(Shell {
            id,
            process,
            input: input_tx,
            state: Mutex::new(State {
                terminal,
                console: Some(console),
                size,
                fed: None,
                exited: None,
                silent: false,
            }),
        });
        log(format_args!(
            "pane {id}: pid {} {}x{} {:?}",
            pane.process.pid, size.cols, size.rows, command
        ));
        // Which process its pseudoconsole is, so that one that goes on its
        // own can be told from the others, in this log and in the system's.
        #[cfg(windows)]
        match &host {
            Some(host) => log(format_args!("pane {id}: its console's host is pid {}", host.pid)),
            None => log(format_args!("pane {id}: its console's host was not found")),
        }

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
                                // The pseudoconsole is closed here once the
                                // shell has ended. Output that ends while it
                                // is still open ended some other way.
                                let lost = {
                                    let mut state = pane.state.lock().unwrap();
                                    state.silent = true;
                                    state.console.is_some()
                                };
                                if lost {
                                    // What became of the host says why: a
                                    // code of the system's is a crash, and
                                    // any other is what ended it gave. Not
                                    // under the lock: a host that is ending
                                    // is waited for.
                                    #[cfg(windows)]
                                    let host = match &host {
                                        Some(host) => match host.ended(Duration::from_secs(1)) {
                                            Some(code) => format!(
                                                "; its console's host, pid {}, ended with {}",
                                                host.pid,
                                                conpty::code(code)
                                            ),
                                            None => format!("; its console's host, pid {}, is still running", host.pid),
                                        },
                                        None => String::new(),
                                    };
                                    #[cfg(not(windows))]
                                    let host = "";
                                    log(format_args!(
                                        "pane {}: output ended (error {}) with its shell still running{host}",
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
                        if state.fed.is_some() {
                            state.send(Frame::encode_output(pane.id, bytes));
                        }
                    }
                })
                .map_err(|error| error.to_string())?
        };

        let session = self.clone();
        let waiting = pane.clone();
        let (told, is_told) = mpsc::channel::<()>();
        thread("wait")
            .spawn(move || {
                let pane = waiting;
                let code = pane.process.wait();
                // Until its window has been told that it runs, or it is
                // nobody's: the other end is let go then, and nothing is
                // ever sent.
                let _ = is_told.recv();
                // Closing the pseudoconsole flushes what the shell last
                // wrote and ends the reader. Not under the lock: it blocks
                // until the reader, which takes the lock, has drained it.
                let (console, silent) = {
                    let mut state = pane.state.lock().unwrap();
                    (state.console.take(), state.silent)
                };
                drop(console);
                let _ = reader.join();
                pane.state.lock().unwrap().exited = Some(code);
                session.float_ended(pane.id, code);
                log(format_args!(
                    "pane {}: exited with {code}{}",
                    pane.id,
                    if silent { ", after its output had ended" } else { "" }
                ));
                session.end_channels(|_, channel| channel.pane == pane.id, true);
                session.pickers.end_where(|of, _| of == Some(pane.id), true);
                session.pickers.forget(pane.id);
                session.broadcast(Control::Exited { pane: pane.id, code });
                // It goes from its workspace, unless closing it took it
                // from there already, and from here: no UI has to ask.
                session.left(pane.id);
                session.panes.lock().unwrap().remove(&pane.id);
                session.over_none.lock().unwrap().remove(&pane.id);
                session.sessions_changed();
            })
            .map_err(|error| error.to_string())?;
        Ok((pane, told))
    }

    fn shutdown(&self) -> ! {
        log(format_args!("shutdown requested"));
        for pane in self.shells() {
            pane.process.terminate();
        }
        std::process::exit(0);
    }
}

/// Why a workspace is not shown in `space`: see `Space::sound`.
/// The pane a change to a layout added, as its client is told of it.
fn told_pane(told: &Control) -> Option<PaneId> {
    match told {
        Control::LayoutChanged { panes, .. } => panes.first().map(|info| info.pane),
        _ => None,
    }
}

/// Tell `program` that the float it called `request_id` ran what ended
/// with `code`: none when that was not learnt.
fn exited(program: &Outbox, request_id: &serde_json::Value, code: Option<u32>) {
    crate::picker::result(program, request_id, "exited", serde_json::json!({"code": code}));
}

fn unsound(name: &str, space: &nterm_session::layout::Space) -> String {
    format!("workspace {name:?} cannot be shown in {space:?}: no terminal has such a size")
}

/// The name of the session that has pane `pane`, if one has.
fn holding(sessions: &BTreeMap<String, Saved>, pane: PaneId) -> Option<&String> {
    sessions.iter().find(|(_, saved)| saved.layout.contains(pane)).map(|(name, _)| name)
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
        news: Mutex::default(),
        sessions_changed,
        name: options.session,
        panes: Mutex::default(),
        webs: Mutex::default(),


        defaults: Mutex::default(),
        next_pane: AtomicU32::new(1),
        next_group: AtomicU32::new(1),
        next_client: AtomicU64::new(1),
        settings: Mutex::default(),
        clients: Mutex::default(),
        channels: Mutex::default(),
        next_channel: AtomicU32::new(1),
        floats: Mutex::default(),
        over_none: Mutex::default(),
        pickers: Pickers::new(options.pickers.clone()),
        prompts: Mutex::default(),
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
                    || !session.webs.lock().unwrap().is_empty()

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
                // The machine's file may have changed what its prompts are.
                session.tell_prompts();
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

/// What a UI is told of the machine's prompts: the patterns, and with them
/// why the file could not be read, if it could not.
fn prompt_frames(prompts: &crate::configured::Prompts) -> Vec<Vec<u8>> {
    let mut frames = vec![Frame::Control(Control::Prompts { patterns: prompts.patterns.clone() }).encode()];
    if let Some(message) = &prompts.error {
        let title = Some(crate::configured::FILE.to_owned());
        let note = Control::Note { pane: None, title, message: message.clone(), duration_ms: None, error: true };
        frames.push(Frame::Control(note).encode());
    }
    frames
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

    session.clients.lock().unwrap().remove(&id);
    // The sessions its windows showed wait now: nothing shows them.
    session.give_up(|_, who| who.client == id);
    session.defaults.lock().unwrap().remove(&id);
    for pane in session.shells() {
        pane.state.lock().unwrap().fed.take_if(|(client, _)| *client == id);
    }
    let webs: Vec<_> = session.webs.lock().unwrap().values().cloned().collect();
    for web in webs {
        web.state.lock().unwrap().fed.take_if(|(client, _)| *client == id);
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

/// Start the thread that starts the shells of the panes UI `id` asks
/// for, each sent to it once its pane is in a workspace and its window
/// has been told: see `Session::start_shell`. They are started one after
/// another, in the order they were asked for, away from the thread that
/// reads what the UI sends: that one goes on to what is typed there and
/// to what else is asked, which a disk that is slow to answer does not
/// hold up. It ends once the UI has gone and every pane it asked for has
/// been seen to: a pane is in its workspace whether or not its UI is
/// there still, and is not left starting.
fn shell_starter(session: &Arc<Session>, id: u64) -> io::Result<Sender<PaneId>> {
    let (asks, asked) = mpsc::channel();
    let session = session.clone();
    std::thread::Builder::new().name(format!("client {id} shells")).spawn(move || {
        for pane in asked {
            // Why one did not start is said by its pane, and logged.
            let _ = session.start_shell(pane);
        }
    })?;
    Ok(asks)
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
        send(Control::Error { request, message, session: None, note: None, window: None });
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
    if let Frame::Control(Control::Web { pane, ask }) = first {
        return web(session, connection, &mut reader, pane, ask, outbox);
    }
    if let Frame::Control(Control::Split { pane, float, focus, command, cwd }) = first {
        return split(session, connection, pane, nterm_session::split::Split { float, focus, command, cwd }, outbox);
    }
    let Frame::Control(Control::Hello { protocol, ghostty, snapshot, command, directory }) = first else {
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
        nterm: nterm_session::REVISION.to_owned(),
    });
    if protocol != PROTOCOL_VERSION {
        fail(None, format!("protocol {protocol} is not supported; this daemon speaks {PROTOCOL_VERSION}"));
        return Err(io::Error::new(io::ErrorKind::InvalidData, "protocol version"));
    }
    log(format_args!(
        "client {id} (pid {}) connected, snapshot format {snapshot}, ghostty {ghostty}",
        connection.peer_pid()
    ));
    session.defaults.lock().unwrap().insert(id, (command, directory));
    // A UI starts from what there is, and hears of changes from then on:
    // the sessions, and then the machine's prompts as last read, which it
    // reads after them. The file is not read here: a daemon's first UI is
    // told of none, and then of the file's within a second. Under
    // `prompts`, so a reading told of meanwhile comes after these, once.
    let told = session.prompts.lock().unwrap();
    session.clients.lock().unwrap().insert(id, outbox.clone());
    send(Control::Sessions { sessions: session.sessions() });
    for frame in prompt_frames(&told) {
        let _ = outbox.send(frame);
    }
    drop(told);

    // Where the shells of the panes this UI asks for are started: see
    // `shell_starter`. There is none until it asks for a pane.
    let mut starter: Option<Sender<PaneId>> = None;
    loop {
        let frame = match Frame::read(&mut reader) {
            Ok(frame) => frame,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        };
        let control = match frame {
            Frame::Input { pane: number, bytes } => {
                // What is typed goes to a shell from the UI that shows its
                // workspace, and from no other: whether or not that UI
                // has asked for the pane's screen yet, as the shell is
                // there either way.
                if let Some(pane) = session.shell(number) {
                    if session.shown_by(number) == Some(id) {
                        let _ = pane.input.send(bytes);
                    } else {
                        log(format_args!("pane {number}: client {id} types {} bytes, and does not show it", bytes.len()));
                    }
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
                            Control::Error { request: Some(request), message, session: None, note: None, window: None }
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
            | Frame::Looked { .. }
            | Frame::Resized { .. }
            | Frame::Previewed { .. }
            | Frame::Web { .. }
            | Frame::Snapshot { .. } => continue,
        };
        let missing = |request: Option<u32>, pane: PaneId| {
            fail(request, format!("no pane {pane}"));
        };
        if let Control::Picker { picker, said } = &control {
            session.pickers.from_ui(id, *picker, said);
            continue;
        }
        if let Control::FoldersAsk { ask, roots, depth, drives } = &control {
            session.pickers.folders(id, outbox, *ask, roots, *depth, *drives);
            continue;
        }
        // What is at a pane's cursor, read now, after the input the UI sent
        // before asking has been passed on: what the shell has not echoed of
        // it yet is not on the screen.
        if let Control::AtCursorAsk { ask, pane } = control {
            send(match session.shell(pane) {
                Some(of) => {
                    Control::AtCursor { ask, at: of.state.lock().unwrap().terminal.at_cursor() }
                }
                None => Control::AtCursorRefused { ask, message: format!("the session daemon has no pane {pane}") },
            });
            continue;
        }
        if let Control::PickerResume { ask, pane } = &control {
            let shows = session.shell(*pane).is_some_and(|pane| {
                pane.state.lock().unwrap().fed.as_ref().is_some_and(|(shown, _)| *shown == id)
            });
            session.pickers.resumed(id, outbox, *ask, *pane, shows);
            continue;
        }
        if let Control::PickerAsk { ask, pane, picker, params } = &control {
            let shows = session.shell(*pane).is_some_and(|pane| {
                pane.state.lock().unwrap().fed.as_ref().is_some_and(|(shown, _)| *shown == id)
            });
            let of = session.shell(*pane);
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
                for pane in session.shells() {
                    let refused = pane.state.lock().unwrap().terminal.apply(&settings);
                    if !refused.is_empty() {
                        log(format_args!("pane {}: settings refused: {refused:?}", pane.id));
                    }
                }
            }
            Control::Ready { pane: pane_id } => {
                // A web pane's screen is its page's files, and what
                // follows them is the files that take their place.
                if let Some(web) = session.web(pane_id) {
                    if session.shown_by(pane_id) == Some(id) {
                        log(format_args!("pane {pane_id}: client {id} is ready for its page"));
                        web.state.lock().unwrap().feed(pane_id, id, outbox);
                    } else {
                        log(format_args!("pane {pane_id}: client {id} is ready for its page, and does not show its workspace"));
                    }
                    continue;
                }
                // Nothing is answered but the screen. One that is not
                // sent it has been told its workspace is not its, or that
                // the pane has gone, or is about to be: said here, where
                // a pane that stays empty in a window is looked for.
                let Some(pane) = session.shell(pane_id) else {
                    log(format_args!("pane {pane_id}: client {id} is ready for it, and there is no such pane"));
                    continue;
                };
                if session.shown_by(pane_id) != Some(id) {
                    log(format_args!("pane {pane_id}: client {id} is ready for it, and does not show its workspace"));
                    continue;
                }
                // The screen and the subscription under one lock: the
                // output that follows starts exactly where the screen
                // ends. Who shows the workspace was looked at before,
                // under another lock: that holds, as a client shows a
                // workspace no more only by what it says itself, on this
                // thread, or by going, which ends this thread. The
                // workspace itself can go meanwhile, as its last shell
                // ends: the pane's screen is sent all the same, before
                // or after the news that the pane has left, and either
                // way the window ends with the pane gone.
                let mut state = pane.state.lock().unwrap();
                log(format_args!(
                    "pane {pane_id}: client {id} is ready for it, at {}x{} of {}x{}",
                    state.size.cols, state.size.rows, state.size.cell_width, state.size.cell_height
                ));
                state.fed = state.send_screen(pane_id, outbox, true).then(|| (id, outbox.clone()));
            }
            Control::Peek { pane: pane_id, look } => {
                // A pane that has gone is not an error to one only looking.
                if let Some(pane) = session.shell(pane_id) {
                    pane.state.lock().unwrap().send_look(look, outbox);
                }
            }

            Control::WindowClosed { window } => {
                log(format_args!("client {id}: its window {window} has closed"));
                session.give_up(|_, who| who == Who { client: id, window });
            }
            Control::LayoutChange { request, session: name, change, window } => {
                let who = Who { client: id, window };
                log(format_args!("workspace {name}: window {window} of client {id} asks for {change:?}"));
                let _in_order = session.news.lock().unwrap();
                match session.change_layout(who, &name, change.clone(), None) {
                    Ok((changes, layout, panes)) => {
                        // The panes it added, which are starting.
                        let added: Vec<PaneId> = panes.iter().filter(|info| info.starting && adds_panes(&change)).map(|info| info.pane).collect();
                        let told = Control::LayoutChanged {
                            session: name.clone(),
                            window,
                            changes,
                            layout,
                            request: Some(request),
                            change: Some(change),
                            panes,
                        };
                        // The one that asked shows it, or has just left it.
                        session.tell_layout(Some(who), &name, told);
                        drop(_in_order);
                        // Their shells, away from this thread: the UI's
                        // typing is not held up while a disk answers, nor
                        // what else it asks. See `shell_starter`.
                        if !added.is_empty() && starter.is_none() {
                            starter = shell_starter(session, id)
                                .inspect_err(|error| log(format_args!("client {id}: no thread to start its shells on: {error}")))
                                .ok();
                        }
                        for pane in added {
                            // Handed to that thread. With none, or one
                            // that has gone, it is started here: a pane
                            // is not left starting.
                            let unsent = match &starter {
                                Some(starter) => starter.send(pane).err().map(|unsent| unsent.0),
                                None => Some(pane),
                            };
                            if let Some(pane) = unsent {
                                // Why one did not start is said by its
                                // pane, and logged.
                                let _ = session.start_shell(pane);
                            }
                        }
                    }
                    Err(message) => {
                        log(format_args!("workspace {name}: that was not done: {message}"));
                        // With whose it was: the workspace, the window
                        // that asked and its note.
                        let note = change.note().map(str::to_owned);
                        send(Control::Error { request: Some(request), message, session: Some(name), note, window: Some(window) })
                    }
                }
            }
            Control::Space { session: name, space, window } => {
                // Where a workspace is shown is for the window that shows
                // it to say, and numbers no terminal could have are not
                // gone by: it stays where it was.
                let who = Who { client: id, window };
                let mut sessions = session.sessions.lock().unwrap();
                let shown = sessions.get_mut(&name).and_then(|saved| saved.shown.as_mut()).filter(|shown| shown.who == who);
                match shown {
                    Some(shown) if space.sound() => {
                        shown.space = space;
                        drop(sessions);
                        // Its panes are the size they have there.
                        session.fit(&name);
                    }
                    Some(_) => log(format_args!("{}", unsound(&name, &space))),
                    None => log(format_args!("workspace {name}: window {window} of client {id} says where it is shown, and does not show it")),
                }
            }
            Control::Snapshot { request, pane: pane_id } => {
                let Some(pane) = session.shell(pane_id) else {
                    missing(Some(request), pane_id);
                    continue;
                };
                // A snapshot is at a point in the pane's output: nothing of
                // the pane is sent between taking it and sending it.
                let mut state = pane.state.lock().unwrap();
                let _ = outbox.send(Frame::Snapshot { request, bytes: state.terminal.snapshot() }.encode());
            }

            Control::EndSession { request, session: name, window } => {
                if let Err(message) = session.end(id, &name) {
                    log(format_args!("workspace {name}: window {window} of client {id} asks to end it: {message}"));
                    send(Control::Error { request: Some(request), message, session: Some(name), note: None, window: Some(window) })
                }
            }
            Control::List { request } => {
                // Those with a shell: one that is starting has nothing
                // that is asked of a pane listed here.
                let mut panes: Vec<Arc<Pane>> = session.panes.lock().unwrap().values().cloned().collect();
                panes.retain(|pane| pane.shell().is_some());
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
        let _ = outbox.send(Frame::Control(Control::Error { request: None, message, session: None, note: None, window: None }).encode());
        Ok(())
    };
    let Some(pane) = session.shell(pane_id) else {
        return refuse(format!("no pane {pane_id}"));
    };
    let number = session.next_channel.fetch_add(1, Ordering::Relaxed);
    let ui = {
        // Under the pane's lock, as leaving a pane is: a UI that leaves
        // either is not found here or finds the channel to end.
        let state = pane.state.lock().unwrap();
        let Some((ui, ui_outbox)) = state.fed.clone() else {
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

/// A program in a pane's shell that asks something of web panes: see
/// `Control::Web`. It is answered once, and the conversation is over.
fn web(
    session: &Arc<Session>,
    connection: &Connection,
    reader: &mut impl io::Read,
    pane_id: PaneId,
    ask: nterm_session::protocol::WebAsk,
    outbox: &Outbox,
) -> io::Result<()> {
    use nterm_session::protocol::{WebAsk, WebInfo};
    // The files an ask comes with, which are a page or are refused.
    let mut files = |title: Option<String>| -> Result<Shows, String> {
        let files = loop {
            match Frame::read(&mut *reader) {
                Ok(Frame::Web { bytes, .. }) => break bytes,
                Ok(_) => {}
                Err(error) => return Err(format!("the page's files did not come: {error}")),
            }
        };
        let bundle = nterm_session::web::Bundle::decode(&files)?;
        let title = title.map(|title| title.trim().to_owned()).filter(|title| !title.is_empty());
        let title = title.or_else(|| bundle.title()).unwrap_or_else(|| "Web page".to_owned());
        let told = WebInfo { files: bundle.files() as u32, bytes: bundle.size(), version: 1 };
        Ok(Shows { title, files, told })
    };
    let done = match ask {
        _ if session.shell(pane_id).is_none() => Err(format!("no pane {pane_id}")),
        WebAsk::Show { float, title } => files(title).and_then(|shows| session.add_web_beside(pane_id, float, shows)),
        WebAsk::Replace { web, title } => files(title).and_then(|shows| session.show_instead(web, shows)).map(|()| web),
        WebAsk::Close { web } => session.unshow(web).map(|()| web),
        WebAsk::Unknown => Err("this daemon does not know what was asked of web panes".into()),
    };
    let answer = match done {
        Ok(pane) => Control::WebShown { pane },
        Err(message) => {
            log(format_args!("program {} in pane {pane_id} is refused of web panes: {message}", connection.peer_pid()));
            Control::Error { request: None, message, session: None, note: None, window: None }
        }
    };
    let _ = outbox.send(Frame::Control(answer).encode());
    Ok(())
}

/// A program in a pane's shell that asks for a pane beside its own: see
/// `Control::Split`. It is answered once, and the conversation is over.
/// The pane is the workspace's from then on, as one its window added.
fn split(
    session: &Arc<Session>,
    connection: &Connection,
    pane_id: PaneId,
    split: nterm_session::split::Split,
    outbox: &Outbox,
) -> io::Result<()> {
    let nterm_session::split::Split { float, focus, command, cwd } = split;
    let done = match session.shell(pane_id) {
        None => Err(format!("no pane {pane_id}")),
        Some(_) if float => session.add_float_beside(None, pane_id, command, cwd),
        Some(_) => session.add_pane_beside(None, pane_id, command, cwd, focus),
    };
    let answer = match done {
        Ok(pane) => Control::SplitAdded { pane },
        Err(message) => {
            log(format_args!("program {} in pane {pane_id} is refused a pane beside it: {message}", connection.peer_pid()));
            Control::Error { request: None, message, session: None, note: None, window: None }
        }
    };
    let _ = outbox.send(Frame::Control(answer).encode());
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
    let Some(pane) = session.shell(pane_id) else {
        let message = format!("no pane {pane_id}");
        log(format_args!("program {} refused for pane {pane_id}: {message}", connection.peer_pid()));
        let _ = outbox.send(Frame::Control(Control::Error { request: None, message, session: None, note: None, window: None }).encode());
        return Ok(());
    };
    // The UI that shows the pane, if it is the one a picker was opened for.
    let shown_by = |ui: u64| {
        pane.state.lock().unwrap().fed.as_ref().is_some_and(|(shown, _)| *shown == ui)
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
                pane.state.lock().unwrap().fed.clone().ok_or("no window is showing this pane")?;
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
            // A float in place of a picker: the program is with it until
            // what it runs has ended, or the program has had enough.
            Opening::Float { request_id, command, cwd } => {
                match session.float_for(pane_id, command, cwd, outbox, &request_id) {
                    Ok(float) => {
                        while let Some(bytes) = next() {
                            if Pickers::cancels(&bytes) {
                                break;
                            }
                        }
                        session.float_left(float);
                    }
                    Err(message) => {
                        log(format_args!("program {} is refused a float beside pane {pane_id}: {message}", connection.peer_pid()));
                        let extra = serde_json::json!({"code": "refused", "message": message});
                        crate::picker::result(outbox, &request_id, "error", extra);
                    }
                }
                return Ok(());
            }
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

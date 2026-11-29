//! The UI's end of the session daemon.
//!
//! Every pane's shell runs in a session daemon, on this machine or a remote.
//! The pane's surface has no process of its own: it is a mirror that is given
//! the daemon's screen and then the shell's output, and that sends back only
//! what the user did. The daemon's terminal answers the program's queries.
//!
//! One connection serves every pane. It is made by a thread of its own, and
//! can be made again after it fails or is lost. While it lasts, one thread
//! reads it and hands each frame to the pane it names, and one writes what
//! the others queue for it, so that none of them waits on the pipe.
//!
//! Closing a pane ends its shell. Closing a window, or leaving nterm, does
//! not: the shells stay in the daemon, and the next nterm opens a pane on
//! each of them.

use crate::{
    ghostty_ffi::{self, Host, HostSettings, SurfaceSize},
    picker::pipe::{
        Event,
        relay::{self, Request},
    },
};
use crossbeam_channel::{Receiver, Sender};
use nfm_egui::fed::{Asked, Feed, Found, Page, Row, Rows};
use nterm_session::{
    DEFAULT_SESSION, GHOSTTY_REVISION,
    pipe::{self, Connection},
    protocol::{
        Control, CursorStyle, Frame, Identity, PROTOCOL_VERSION, PaneId, PaneInfo, PickerSaid,
        SessionInfo,
        TerminalSettings,
    },
};
use std::{
    collections::{HashMap, VecDeque},
    ffi::c_void,
    io,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

/// How long copy mode, search and the pickers wait for a pane's history.
/// The window does not draw meanwhile. A full history comes in well under a
/// tenth of a second, so this is only how long a daemon that is stuck holds
/// the window.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(1);

/// How long the window's log gets: it says a few lines for each connection.
const LOG_LIMIT: u64 = 1 << 20;
/// How long a lost connection's `ssh` gets to say why, as it goes.
const SAID_WAIT: Duration = Duration::from_secs(1);
/// How many of the last lines `ssh` said a lost connection's message shows.
const SAID_LINES: usize = 3;

/// Add a line to `window-SESSION.log`: how this window's connections to
/// daemons began and ended, for when one was lost.
fn log(message: std::fmt::Arguments<'_>) {
    let session = CHOSEN.lock().unwrap().clone().unwrap_or_else(|| DEFAULT_SESSION.to_owned());
    nterm_session::log::append(&format!("window-{session}.log"), LOG_LIMIT, message);
}

/// A line for `window-SESSION.log` from the window itself.
pub(crate) fn window_log(message: std::fmt::Arguments<'_>) {
    log(message);
}

/// What a log line calls `place`: this machine, or a remote and where it is.
fn place_logged(place: &Place) -> String {
    match place.remote() {
        Some(remote) => format!("{} ({})", remote.name, remote.address),
        None => place.name().map_or("this machine".to_owned(), str::to_owned),
    }
}

/// What an error of the connection says: in words, for a stream that ended
/// partway through a message, which `io` calls failing to fill a buffer.
fn connection_error(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => "the connection ended".to_owned(),
        _ => error.to_string(),
    }
}

/// What a lost connection's message says of what `ssh` said: its last
/// lines, which are where it says why.
fn said_shown(said: &str) -> Option<String> {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let last = &lines[lines.len().saturating_sub(SAID_LINES)..];
    (!last.is_empty()).then(|| last.join("\n"))
}


/// How long leaving nterm waits for what was queued to be written.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// The daemon session named on the command line, if one was.
static CHOSEN: Mutex<Option<String>> = Mutex::new(None);

/// `--session NAME`: use the daemon of that name, not the default one. The
/// shells of one session are not seen from another.
pub(crate) fn choose(session: String) {
    *CHOSEN.lock().unwrap() = Some(session);
}

/// The folder whose folders a daemon lists when it is not told which: its
/// machine's home folder. It is sent as it is, and each daemon reads it as
/// its own, so no folder of this machine is sent to another.
pub(crate) const HOME_ROOT: &str = "~";

/// A daemon on another machine, which `--remote NAME` asks for. The window
/// reaches it by running `ssh`, whose input and output are the connection:
/// see `nterm_session::relay`.
///
/// Such a window only shows and types. It starts no daemon here, and `ssh`
/// is what vouches for the one there. What that daemon sends is drawn and
/// nothing more: nothing here is run or opened because it asked. And what is
/// true of this machine only is not sent: its environment, its directories,
/// the command its shells are started with.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Remote {
    /// As the command line gave it.
    pub(crate) name: String,
    /// What `ssh` is given to find the machine.
    pub(crate) address: String,
    /// What a new shell there is started with.
    pub(crate) command: Option<String>,
    /// The daemon program there, when it is not found by name.
    pub(crate) daemon: Option<String>,
    /// Where a new shell there starts; the home directory without it.
    pub(crate) directory: Option<String>,
    /// Which of the daemons there, as `--session` says which here.
    pub(crate) session: Option<String>,
    /// The folders there a workspace can be started in, and how many
    /// levels inside them; this machine's number of levels without it.
    pub(crate) new_roots: Vec<String>,
    pub(crate) new_depth: Option<i32>,
    /// Whether a program in a shell there may read this machine's clipboard:
    /// see `read_clipboard`. Not without the configuration saying so.
    pub(crate) clipboard_read: bool,
}

/// What a new shell on another machine is started with when its remote
/// names nothing: nothing, which its daemon takes as that machine's own
/// shell, `cmd.exe` on Windows and the user's login shell elsewhere.
const REMOTE_COMMAND: &str = "";

impl Remote {
    /// What is wrong with it, if anything. Each part ends up on a command
    /// line: `ssh`'s here, and a shell's on the other machine.
    pub(crate) fn check(&self) -> Result<(), String> {
        let plain = |text: &str| !text.is_empty() && !text.chars().any(char::is_control);
        if !plain(&self.address) || self.address.contains(char::is_whitespace) {
            return Err("address must be one word, as ssh takes it".into());
        }
        // Or ssh would read it as one of its options.
        if self.address.starts_with('-') {
            return Err("address must not start with '-'".into());
        }
        if self.command.as_deref().is_some_and(|command| !plain(command)) {
            return Err("command must not be empty".into());
        }
        if self.directory.as_deref().is_some_and(|directory| !plain(directory)) {
            return Err("directory must not be empty".into());
        }
        if self.session.as_deref().is_some_and(|session| !nterm_session::is_session_name(session)) {
            return Err(format!("session: {}", nterm_session::SESSION_NAME_RULE));
        }
        // In double quotes on the command line there, which a Unix shell
        // reads `$` and `` ` `` in, and `\` before them.
        if self.daemon.as_deref().is_some_and(|daemon| !plain(daemon) || daemon.contains(['"', '$', '`'])) {
            return Err("daemon must be the path of a program, without quotes, $ or `".into());
        }
        Ok(())
    }

    /// What `ssh` runs on the other machine.
    fn relay(&self, session: &str) -> String {
        let daemon = match &self.daemon {
            Some(daemon) => format!("\"{daemon}\""),
            None => "nterm-daemon".into(),
        };
        format!("{daemon} --relay --session {session}")
    }

    /// The `ssh` that carries the connection. It asks nothing, as nobody
    /// would see the question: a machine whose key is not already known is
    /// refused, and so is one that wants a password. It forwards nothing.
    fn ssh(&self, session: &str) -> std::process::Command {
        let mut ssh = std::process::Command::new("ssh");
        ssh.arg("-T");
        for option in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            // A machine that does not answer is given up on, not waited for
            // as long as the system would.
            "ConnectTimeout=5",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
        ] {
            ssh.args(["-o", option]);
        }
        // `--`: what follows is the machine, whatever it looks like.
        ssh.arg("--").arg(&self.address).arg(self.relay(session));
        ssh
    }
}

/// Where a shell runs: in this machine's daemon, or in the daemon of a
/// remote, by its name. Each place has a connection of its own, made when
/// it is first wanted, and a pane belongs to the place it was made in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Place {
    #[default]
    Here,
    Remote(String),
}

impl Place {
    /// What is known of the remote, if it is one.
    fn remote(&self) -> Option<Remote> {
        match self {
            Place::Here => None,
            Place::Remote(name) => remotes().into_iter().find(|remote| remote.name == *name),
        }
    }

    /// What a row or the status line calls it; nothing for this machine.
    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Place::Here => None,
            Place::Remote(name) => Some(name),
        }
    }
}

/// A session a daemon holds: which place's daemon, and its name there. Two
/// places may each hold one of the same name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) place: Place,
    pub(crate) id: String,
}

#[cfg(test)]
impl From<&str> for Held {
    fn from(id: &str) -> Self {
        Held { place: Place::Here, id: id.to_owned() }
    }
}

/// Whether a program in a shell of this machine may read its clipboard:
/// `terminal.clipboard_read`. A remote's says it for the shells there.
static CLIPBOARD_READ: AtomicBool = AtomicBool::new(true);

/// Called with `terminal.clipboard_read` before the first pane is made.
pub(crate) fn set_clipboard_read(allowed: bool) {
    CLIPBOARD_READ.store(allowed, Ordering::Relaxed);
}

/// The configuration was reloaded: what it says of reading the clipboard,
/// here (`here`) and on each remote (`remotes`, by name; a remote it does not
/// name may not), holds from the next request. Nothing else of the remotes
/// changes, as nothing else of them is reloaded.
pub(crate) fn reload_clipboard_read(here: bool, remotes: &std::collections::BTreeMap<String, bool>) {
    set_clipboard_read(here);
    let allowed = |remote: &mut Remote| remote.clipboard_read = remotes.get(&remote.name).copied().unwrap_or(false);
    REMOTES.lock().unwrap().iter_mut().for_each(allowed);
    if let Some(remote) = REMOTE.lock().unwrap().as_mut() {
        allowed(remote);
    }
}

/// Whether a program in a shell of `place` may read the clipboard here, and
/// if not, the setting that would let it.
fn clipboard_read(place: &Place) -> Result<(), String> {
    clipboard_read_of(place, CLIPBOARD_READ.load(Ordering::Relaxed), place.remote())
}

/// As `clipboard_read`, with this machine's setting `here`, and what is
/// known of the remote `place` is, if it is one.
fn clipboard_read_of(place: &Place, here: bool, remote: Option<Remote>) -> Result<(), String> {
    match place {
        Place::Here if here => Ok(()),
        Place::Here => Err("terminal.clipboard_read is \"deny\"".into()),
        Place::Remote(name) => match remote {
            Some(remote) if remote.clipboard_read => Ok(()),
            _ => Err(format!("remotes.{name}.clipboard_read is not \"allow\"")),
        },
    }
}

/// The remotes the configuration names.
static REMOTES: Mutex<Vec<Remote>> = Mutex::new(Vec::new());

/// Called with the configuration's remotes before the first pane is made.
pub(crate) fn set_remotes(remotes: Vec<Remote>) {
    *REMOTES.lock().unwrap() = remotes;
}

/// Every remote a workspace can be on: those the configuration names, and
/// the one the window was started for if it is none of them.
pub(crate) fn remotes() -> Vec<Remote> {
    let mut remotes = REMOTES.lock().unwrap().clone();
    if let Some(started) = remote()
        && !remotes.iter().any(|remote| remote.name == started.name)
    {
        remotes.insert(0, started);
    }
    remotes
}

/// The place the window was started for: `--remote NAME`'s, or this machine.
pub(crate) fn home() -> Place {
    match remote() {
        Some(remote) => Place::Remote(remote.name),
        None => Place::Here,
    }
}

static REMOTE: Mutex<Option<Remote>> = Mutex::new(None);

/// `--remote NAME`: this window's shells are on that machine.
pub(crate) fn set_remote(remote: Remote) {
    *REMOTE.lock().unwrap() = Some(remote);
}

/// The other machine the window was started for, if it was for one.
pub(crate) fn remote() -> Option<Remote> {
    REMOTE.lock().unwrap().clone()
}

/// What the window is called: a remote one says where its shells are.
pub(crate) fn window_title() -> String {
    match remote() {
        Some(remote) => format!("nterm \u{2014} {}", remote.name),
        None => "nterm".into(),
    }
}

// Defined by the pane, which is what the surface tells of a title or a
// directory. `userdata` is the pane's `WakeState`.
unsafe extern "C" {
    fn nterm_title(userdata: *mut c_void, title: *const std::ffi::c_char);
    fn nterm_pwd(userdata: *mut c_void, pwd: *const std::ffi::c_char);
}

/// The shell a pane being made shows. A pane starts none: its daemon
/// starts a shell as it adds the pane to a workspace, and a pane is made
/// here for one that runs.
#[derive(Clone, Debug)]
pub(crate) enum Start {
    /// Take the one the daemon has added and started: see
    /// `Control::LayoutChanged`.
    Added(Box<Adopt>),
    /// Take this one, which the daemon is running with nothing showing it.
    Adopt(Box<Adopt>),
    /// Only look at this one, which the daemon is running: the pane is
    /// given its screen, and again when it asks. It has no shell, sends
    /// nothing typed, and the daemon does not count it as showing the
    /// shell. Its terminal sizes itself, as nothing is to stay in step.
    Look(Box<Adopt>),
}

/// A shell to take, as a listing gave it.
#[derive(Clone, Debug)]
pub(crate) struct Adopt {
    pub(crate) info: PaneInfo,
    /// The connection whose listing this came from.
    daemon: u64,
}

/// The sessions the daemon holds, as it gave them once. The daemon gives
/// them again whenever one changes, and `sessions` has the last.
#[derive(Clone, Debug, Default)]
pub(crate) struct Listing {
    pub(crate) sessions: Vec<SessionInfo>,
    /// The connection that gave it. Its pane numbers mean nothing to
    /// another daemon.
    daemon: u64,
    /// The place whose daemon holds them.
    pub(crate) place: Place,
}

/// What a pane needs to take the shell `info`, which the daemon of `place`
/// has just said it added. None when that daemon has gone.
pub(crate) fn added(place: &Place, info: PaneInfo) -> Option<Adopt> {
    Some(Adopt { info, daemon: daemon(place)?.number })
}

/// What a pane needs to take shell `pane` of a session the daemon of
/// `place` has just let this window show, when the list of its sessions
/// does not have the shell: the list comes apart from the grant, and may
/// be behind it. Its title and folder are not known until its shell says
/// them again. None when that daemon has gone.
pub(crate) fn granted(place: &Place, pane: PaneId) -> Option<Adopt> {
    let size = nterm_session::protocol::Size { cols: 0, rows: 0, cell_width: 0, cell_height: 0 };
    let info = PaneInfo {
        pane,
        pid: 0,
        creation_time: 0,
        command: String::new(),
        size,
        exited: None,
        attached: false,
        title: None,
        pwd: None,
    };
    Some(Adopt { info, daemon: daemon(place)?.number })
}

impl Listing {
    #[cfg(test)]
    pub(crate) fn of(sessions: Vec<SessionInfo>) -> Self {
        Self { sessions, ..Self::default() }
    }

    /// What a pane needs to take the shell `pane`. Whether it may is its
    /// daemon's to say: see `Change::Show`.
    pub(crate) fn adopt(&self, pane: PaneId) -> Option<Adopt> {
        let mut panes = self.sessions.iter().flat_map(|session| &session.panes);
        let info = panes.find(|info| info.pane == pane)?.clone();
        Some(Adopt { info, daemon: self.daemon })
    }
}

/// Ask a place's daemon to change the layout of one of its sessions, for
/// window `window` of this program: see `window_opened`. It says how the
/// session is laid out then: see `layout_changes`. One it refuses is
/// reported.
pub(crate) fn change_layout(
    place: &Place,
    window: u64,
    session: String,
    change: nterm_session::layout::Change,
) -> Option<Ticket> {
    let daemon = daemon(place)?;
    let request = daemon.next_request.fetch_add(1, Ordering::Relaxed);
    daemon.control(Control::LayoutChange { request, session, change, window });
    Some(Ticket { connection: daemon.number, request })
}

/// What `change_layout` gives for a change it asked for: the request, and
/// the connection it was asked over. Each connection numbers its requests
/// from one, so a request's number alone is another's too: that of another
/// place, or of the connection that comes after a lost one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Ticket {
    connection: u64,
    request: u32,
}

impl Ticket {
    /// Whether what was asked can still be answered: its connection is the
    /// one its place has. What was asked over a connection that is lost is
    /// never answered, which is as good as refused.
    pub(crate) fn awaited(&self) -> bool {
        let clients = CLIENTS.lock().unwrap().clone();
        clients.iter().any(|client| {
            matches!(&*client.state.lock().unwrap(), Conn::Connected(daemon)
                if daemon.number == self.connection && !daemon.gone.load(Ordering::Acquire))
        })
    }
}

/// Tell a place's daemon where window `window` shows one of its sessions:
/// see `Control::Space`. It starts a pane it adds to the session at the
/// size the pane has there. Gives the daemon told, by its number here:
/// another that takes its place knows nothing of it. None when no daemon
/// is there to be told.
pub(crate) fn show_space(
    place: &Place,
    window: u64,
    session: String,
    space: nterm_session::layout::Space,
) -> Option<u64> {
    let daemon = daemon(place)?;
    daemon.control(Control::Space { session, space, window });
    Some(daemon.number)
}

/// The number here of the daemon a place has now, if it has one.
pub(crate) fn daemon_number(place: &Place) -> Option<u64> {
    daemon(place).map(|daemon| daemon.number)
}

/// The layout changes window `window` asked of a place's daemon that it
/// has refused since this was last asked: they were not made.
pub(crate) fn refusals(place: &Place, window: u64) -> Vec<Refused> {
    let Some(daemon) = daemon(place) else { return Vec::new() };
    let mut refused = daemon.refused.lock().unwrap();
    let (taken, left): (Vec<Refused>, Vec<Refused>) =
        std::mem::take(&mut *refused).into_iter().partition(|refused| refused.window == window);
    *refused = left;
    taken
}

/// A layout change a daemon would not make, as it said it.
pub(crate) struct Refused {
    /// What was asked.
    pub(crate) ticket: Ticket,
    /// The window that asked.
    window: u64,
    pub(crate) message: String,
}

/// A session's layout after its daemon changed it.
pub(crate) struct LayoutNews {
    pub(crate) session: String,
    /// The window it is for, as the daemon says: the one that asked, or
    /// the one that shows the session.
    window: u64,
    pub(crate) layout: nterm_session::layout::Workspace,
    /// What `change_layout` gave for the change that was asked for.
    pub(crate) request: Option<Ticket>,
    /// The pane the change added, whose shell the daemon has started.
    pub(crate) added: Option<PaneInfo>,
    /// What was sent with the `Change::Make` or `Change::Show` that asked
    /// for the session, as its daemon sent it back.
    pub(crate) note: Option<String>,
    /// The daemon has let this program show the session, which waited:
    /// the answer to a `Change::Show`. Its shells are there to show.
    pub(crate) taken: bool,
}

/// The windows of this program that are open, by the numbers they ask
/// their daemons as, and the number the next one is given. Its windows
/// share a connection to each daemon, and a daemon says which window
/// shows a session and which its news is for: what one says for a window
/// that has closed is nobody's to hear. See `window_closed`.
static WINDOWS: Mutex<(u64, Vec<u64>)> = Mutex::new((1, Vec::new()));

/// A window has opened: the number it asks its daemons as.
pub(crate) fn window_opened() -> u64 {
    let mut windows = WINDOWS.lock().unwrap();
    let number = windows.0;
    windows.0 += 1;
    windows.1.push(number);
    number
}

/// Window `window` has closed. Every daemon is told, and the sessions the
/// window showed there wait: one a daemon let it show that it had yet to
/// hear of, too. Nothing a daemon has said for it is kept, or will be.
pub(crate) fn window_closed(window: u64) {
    // Held until the news is gone through, so that none for the window
    // is kept meanwhile: see where a `LayoutChanged` is heard.
    let mut windows = WINDOWS.lock().unwrap();
    windows.1.retain(|open| *open != window);
    for place in places() {
        let Some(daemon) = daemon(&place) else { continue };
        daemon.control(Control::WindowClosed { window });
        daemon.layouts.lock().unwrap().retain(|news| news.window != window);
        daemon.refused.lock().unwrap().retain(|refused| refused.window != window);
    }
}

/// Every place this program has had to do with: a window takes up what
/// each one's daemon has to say.
pub(crate) fn places() -> Vec<Place> {
    CLIENTS.lock().unwrap().iter().map(|client| client.place.clone()).collect()
}

/// The layouts a place's daemon has changed for window `window` since
/// this was last asked, in the order it changed them. What is for another
/// window is left for that one, which asks as often.
pub(crate) fn layout_changes(place: &Place, window: u64) -> Vec<LayoutNews> {
    let Some(daemon) = daemon(place) else { return Vec::new() };
    let mut layouts = daemon.layouts.lock().unwrap();
    let (taken, left): (Vec<LayoutNews>, Vec<LayoutNews>) =
        std::mem::take(&mut *layouts).into_iter().partition(|news| news.window == window);
    *layouts = left;
    taken
}

/// Ask a place's daemon to end a session that waits there, with every
/// shell of it. It does if nothing shows the session, which is its to
/// say: see `Control::EndSession`.
pub(crate) fn end_session(place: &Place, window: u64, session: String) {
    if let Some(daemon) = daemon(place) {
        let request = daemon.next_request.fetch_add(1, Ordering::Relaxed);
        daemon.control(Control::EndSession { request, session, window });
    }
}

/// The sessions the daemon holds, as it last gave them. `None` without a
/// connection.
pub(crate) fn sessions(place: &Place) -> Option<Arc<Listing>> {
    Some(daemon(place)?.sessions.lock().unwrap().clone())
}

/// The numbers this UI gives what it asks a daemon to show or find.
static NEXT_ASK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// How many folders a daemon is asked for at a time: the best for what is
/// typed. Typing finds the rest.
const FOLDERS_ASKED: u32 = 200;

/// A search of a place's folders that its daemon does for this UI, over no
/// pane: for the list of where a workspace can be started. The daemon says
/// what it finds for what is typed, as it finds it, each lot in place of
/// the last. It ends when this is dropped.
pub(crate) struct Folders {
    daemon: Arc<Daemon>,
    ask: u64,
    state: Mutex<FolderSearch>,
    /// Told the folders found, and whether no more are being looked for.
    found: Box<dyn Fn(Vec<String>, bool) + Send + Sync>,
}

#[derive(Default)]
struct FolderSearch {
    /// The daemon's number for it, once it has said.
    picker: Option<u32>,
    /// What was typed last, and its number.
    query: String,
    revision: u64,
}

/// Ask `place`'s daemon for the folders under `roots`, to `depth` levels.
/// None without a connection, or roots.
pub(crate) fn folders(
    place: &Place,
    roots: Vec<String>,
    depth: i32,
    found: impl Fn(Vec<String>, bool) + Send + Sync + 'static,
) -> Option<Arc<Folders>> {
    if roots.is_empty() {
        return None;
    }
    let daemon = daemon(place)?;
    let ask = NEXT_ASK.fetch_add(1, Ordering::Relaxed);
    let state = Mutex::new(FolderSearch { revision: 1, ..Default::default() });
    let folders = Arc::new(Folders { daemon: daemon.clone(), ask, state, found: Box::new(found) });
    daemon.folders.lock().unwrap().insert(ask, Arc::downgrade(&folders));
    daemon.control(Control::FoldersAsk { ask, roots, depth });
    Some(folders)
}

impl Folders {
    /// This is typed now.
    pub(crate) fn typed(&self, query: &str) {
        let mut state = self.state.lock().unwrap();
        if state.query == query {
            return;
        }
        state.query = query.to_owned();
        state.revision += 1;
        self.say(&state);
    }

    fn say(&self, state: &FolderSearch) {
        if let Some(picker) = state.picker {
            let (revision, query) = (state.revision, state.query.clone());
            self.daemon.control(Control::Picker { picker, said: PickerSaid::Query { revision, query, rows: FOLDERS_ASKED } });
        }
    }

    /// Whether the connection it was asked over is still the one to the
    /// place. When not, nothing more comes of it.
    pub(crate) fn live(&self) -> bool {
        daemon(&self.daemon.sessions.lock().unwrap().place).is_some_and(|now| Arc::ptr_eq(&now, &self.daemon))
    }

    /// The daemon has started it, as its picker `picker`.
    fn opened(&self, picker: u32) {
        let mut state = self.state.lock().unwrap();
        state.picker = Some(picker);
        self.say(&state);
    }

    /// The daemon found these for what was typed at `revision`.
    fn rows(&self, revision: u64, rows: Vec<String>, done: bool) {
        // Those for what is no longer typed are left: the ones for what
        // is are on their way.
        if self.state.lock().unwrap().revision == revision {
            (self.found)(rows, done);
        }
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        self.daemon.folders.lock().unwrap().remove(&self.ask);
        if let Some(picker) = self.state.lock().unwrap().picker {
            self.daemon.folder_searches.lock().unwrap().remove(&picker);
            self.daemon.control(Control::Picker { picker, said: PickerSaid::Close { refused: None } });
        }
    }
}

fn report(summary: &str, details: &str) {
    crate::error_log::error("session", summary, details);
}

/// Where the connection to the daemon stands.
enum Conn {
    Idle,
    Connecting,
    Connected(Arc<Daemon>),
    Unavailable(String),
    Lost,
}

/// The connection to one place, whatever state it is in.
struct Client {
    place: Place,
    state: Mutex<Conn>,
    /// Told of every change of `state`.
    changed: Condvar,
}

/// The connection of each place that has been asked after.
static CLIENTS: Mutex<Vec<Arc<Client>>> = Mutex::new(Vec::new());

/// Counts the connections made, to tell one from the next, whatever place
/// each was to.
static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Wakes the UI when something it may be waiting for arrives.
static UI: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

fn wake_ui() {
    if let Some(wake) = &*UI.lock().unwrap() {
        wake();
    }
}

/// The connection to `place`, which starts out not yet made.
fn client(place: &Place) -> Arc<Client> {
    let mut clients = CLIENTS.lock().unwrap();
    if let Some(client) = clients.iter().find(|client| client.place == *place) {
        return client.clone();
    }
    let client = Arc::new(Client {
        place: place.clone(),
        state: Mutex::new(Conn::Idle),
        changed: Condvar::new(),
    });
    clients.push(client.clone());
    client
}

impl Client {
    fn set(&self, state: Conn) {
        *self.state.lock().unwrap() = state;
        self.changed.notify_all();
        wake_ui();
    }
}

/// How to wake the UI when the connection changes or a listing arrives.
/// It is called from the session's threads, so it must draw every window
/// whichever thread asks. A repaint asked of the egui context does not: off
/// the UI thread it is asked of the root viewport, which no window is, and
/// egui passes on only the first such request until the root is next run.
pub(crate) fn set_ui(wake: impl Fn() + Send + 'static) {
    *UI.lock().unwrap() = Some(Box::new(wake));
}

/// Start connecting to `place`, unless that is under way or done. Returns at
/// once; the UI is woken when it has succeeded or failed. After a failure or
/// a loss this tries again.
pub(crate) fn connect(place: &Place) {
    connect_saying(place, true);
}

/// As `connect`, for a place nobody asked for: the picker of workspaces
/// looks at every remote for the sessions that wait there. One that cannot
/// be reached says so in its status, which its row shows, and in the log,
/// and is not reported as an error: nothing was asked of it.
pub(crate) fn look(place: &Place) {
    connect_saying(place, false);
}

fn connect_saying(place: &Place, reports: bool) {
    let client = client(place);
    {
        let mut state = client.state.lock().unwrap();
        if matches!(*state, Conn::Connecting | Conn::Connected(_)) {
            return;
        }
        *state = Conn::Connecting;
    }
    client.changed.notify_all();
    let connecting = client.clone();
    let connect = move || {
        let client = connecting;
        let number = CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1;
        let place = place_logged(&client.place);
        log(format_args!("connection {number} to {place}: connecting"));
        let began = std::time::Instant::now();
        client.set(match open(number, &client) {
            // Its reader may have found it ended already, before this
            // place had it to be told it was lost: it is lost, then, and
            // not a connection nothing can be asked over. The reader
            // marks it gone under the state's lock, as this reads it.
            Ok(daemon) => {
                let mut state = client.state.lock().unwrap();
                *state = if daemon.gone.load(Ordering::Acquire) { Conn::Lost } else { Conn::Connected(daemon) };
                drop(state);
                client.changed.notify_all();
                wake_ui();
                return;
            }
            Err(error) => {
                let error = connection_error(&error);
                let after = nterm_session::log::duration(began.elapsed());
                log(format_args!("connection {number} to {place}: failed after {after}: {error}"));
                if reports {
                    report("Session daemon unavailable", &error);
                }
                Conn::Unavailable(error)
            }
        });
    };
    let started = std::thread::Builder::new().name("session-connect".into()).spawn(connect);
    if let Err(error) = started {
        let error = error.to_string();
        if reports {
            report("Session daemon unavailable", &error);
        }
        client.set(Conn::Unavailable(error));
    }
}

/// Where the connection to the daemon stands, for a window to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// `connect` has not been called.
    Idle,
    Connecting,
    Connected,
    /// The daemon could not be reached or started, and why.
    Unavailable(String),
    /// The daemon was connected and has gone.
    Lost,
}

pub(crate) fn status(place: &Place) -> Status {
    match &*client(place).state.lock().unwrap() {
        Conn::Idle => Status::Idle,
        Conn::Connecting => Status::Connecting,
        Conn::Connected(_) => Status::Connected,
        Conn::Unavailable(error) => Status::Unavailable(error.clone()),
        Conn::Lost => Status::Lost,
    }
}

/// Leaving nterm: wait, briefly, until what was queued for each daemon has
/// been written. A shell's fate is in that queue.
pub(crate) fn flush() {
    let clients = CLIENTS.lock().unwrap().clone();
    let deadline = std::time::Instant::now() + FLUSH_WAIT;
    for client in clients {
        let Some(daemon) = daemon(&client.place) else { continue };
        log(format_args!(
            "connection {} to {}: closed after {}, as nterm is leaving",
            daemon.number,
            place_logged(&client.place),
            nterm_session::log::duration(daemon.connected.elapsed()),
        ));
        let (done, written) = mpsc::channel();
        if daemon.queue(Out::Flush(done)) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let _ = written.recv_timeout(left);
        }
    }
}

/// Who the daemon of `place` runs as and where, as `user@MACHINE`, while
/// the window is connected to it and if the daemon said.
pub(crate) fn who_at(place: &Place) -> Option<String> {
    daemon(place)?.who.clone()
}

/// `user@machine`, or what there is of it; nothing when there is neither.
fn who(user: &str, machine: &str) -> Option<String> {
    match (user.is_empty(), machine.is_empty()) {
        (true, true) => None,
        (false, false) => Some(format!("{user}@{machine}")),
        _ => Some(format!("{user}{machine}")),
    }
}

/// The connection to `place`, while there is one.
fn daemon(place: &Place) -> Option<Arc<Daemon>> {
    match &*client(place).state.lock().unwrap() {
        Conn::Connected(daemon) => Some(daemon.clone()),
        _ => None,
    }
}

/// Told, once, where the daemon kept a file sent to it, or why it did not.
pub(crate) type Kept = Box<dyn FnOnce(Result<String, String>) + Send>;

/// Something for the writer thread.
enum Out {
    Frame(Frame),
    /// Answer when everything before this has been written.
    Flush(mpsc::Sender<()>),
}

/// One connection to one daemon, and what is known of the daemon over it.
/// A pane's link belongs to the connection it was made on: pane numbers
/// mean nothing to another daemon.
struct Daemon {
    number: u64,
    /// Whose connection this is, to say so when it is lost.
    client: Arc<Client>,
    /// The other machine the daemon is on, if it is on one.
    remote: Option<Remote>,
    /// Who the daemon runs as, and where, as `user@MACHINE`, if it said.
    who: Option<String>,
    connection: Connection,
    /// The writer thread's queue; `None` once the connection is gone.
    outbox: Mutex<Option<mpsc::Sender<Out>>>,
    panes: Mutex<HashMap<PaneId, Arc<Link>>>,
    /// Links that only look at a pane, each by the number it asks for the
    /// pane's screen as: several may look at one pane, a window each.
    looking: Mutex<HashMap<u32, Arc<Link>>>,
    /// The layouts the daemon has changed, until the window takes them.
    layouts: Mutex<Vec<LayoutNews>>,
    /// The requests the daemon refused that nothing waited on.
    refused: Mutex<Vec<Refused>>,

    /// The programs in shells that are talking to panes here, by the
    /// daemon's number for each conversation.
    programs: Mutex<HashMap<u32, Program>>,
    /// Who waits for each snapshot asked for, by request.
    snapshots: Mutex<HashMap<u32, mpsc::Sender<Vec<u8>>>>,
    /// The pickers the daemon runs that are shown here, by its number for
    /// each.
    pickers: Mutex<HashMap<u32, Arc<Shown>>>,
    /// The panes that asked the daemon for a picker for themselves and have
    /// not been answered, by their number for what they asked.
    asks: Mutex<HashMap<u64, Arc<Link>>>,
    /// The searches of folders asked of the daemon for the UI itself: those
    /// not yet answered, by the number each was asked with, and those under
    /// way, by the daemon's number for each.
    folders: Mutex<HashMap<u64, std::sync::Weak<Folders>>>,
    folder_searches: Mutex<HashMap<u32, std::sync::Weak<Folders>>>,
    /// Whether the daemon said it keeps files sent to it.
    files: bool,
    /// Who waits to hear where a file sent was kept, by request.
    kept: Mutex<HashMap<u32, Kept>>,
    /// The sessions the daemon holds, as it last gave them.
    sessions: Mutex<Arc<Listing>>,
    next_request: AtomicU32,
    /// What the daemon was last told.
    settings: Mutex<TerminalSettings>,
    gone: AtomicBool,
    /// When the connection was made, and when the daemon was last heard
    /// from, in milliseconds after: for the log, when it is lost.
    connected: std::time::Instant,
    heard: AtomicU64,
}

impl Daemon {
    /// Queue something for the writer thread. Nothing is written here, so
    /// no caller waits on the pipe. False once the connection is gone.
    fn queue(&self, out: Out) -> bool {
        match &*self.outbox.lock().unwrap() {
            Some(outbox) => outbox.send(out).is_ok(),
            None => false,
        }
    }

    fn send(&self, frame: Frame) {
        self.queue(Out::Frame(frame));
    }

    fn control(&self, control: Control) {
        self.send(Frame::Control(control));
    }


    /// The pane's link, without holding the table while it is used.
    fn pane(&self, pane: PaneId) -> Option<Arc<Link>> {
        self.panes.lock().unwrap().get(&pane).cloned()
    }
}

/// How many frames for a pane found no link that has had its screen, by
/// the daemon they came from and the pane.
#[cfg(test)]
static UNHEARD: Mutex<std::collections::BTreeMap<(usize, PaneId), u64>> = Mutex::new(std::collections::BTreeMap::new());

/// What a daemon sends of a pane's terminal, to the link that shows the
/// pane: its screen, and then what follows the screen. Any other frame is
/// not its, and nothing is done with it.
fn to_pane(daemon: &Daemon, frame: Frame) {
    // A pane's output starts with its screen: what comes for a link that
    // has had none is of before it, and not its.
    let screened = |pane: PaneId| {
        let link = daemon.pane(pane).filter(|link| link.screened.load(Ordering::Acquire));
        #[cfg(test)]
        if link.is_none() {
            *UNHEARD.lock().unwrap().entry((daemon as *const Daemon as usize, pane)).or_default() += 1;
        }
        link
    };
    match frame {
        Frame::Output { pane, bytes } => {
            if let Some(link) = screened(pane) {
                link.with_host(|host| unsafe {
                    ghostty_ffi::nterm_host_output(host, bytes.as_ptr(), bytes.len());
                });
            }
        }
        Frame::Resized { pane, cols, rows } => {
            if let Some(link) = screened(pane) {
                link.with_host(|host| unsafe {
                    ghostty_ffi::nterm_host_resized(host, cols, rows);
                });
            }
        }
        Frame::Screen { pane, bytes } => {
            if let Some(link) = daemon.pane(pane) {
                link.screened.store(true, Ordering::Release);
                link.with_host(|host| unsafe {
                    ghostty_ffi::nterm_host_resync(host, bytes.as_ptr(), bytes.len());
                });
            }
        }
        _ => {}
    }
}

/// The session to connect to and the daemon program to start for it.
fn target() -> io::Result<(String, std::path::PathBuf)> {
    #[cfg(test)]
    if let Some(target) = tests::TARGET.lock().unwrap().clone() {
        return Ok(target);
    }
    let program = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "nterm-daemon.exe"
    } else {
        "nterm-daemon"
    });
    let session = CHOSEN.lock().unwrap().clone();
    Ok((session.unwrap_or_else(|| DEFAULT_SESSION.to_owned()), program))
}

/// Make connection `number`: find or start the daemon, greet it, and ask
/// what it holds. Runs on the connecting thread.
fn open(number: u64, client: &Arc<Client>) -> io::Result<Arc<Daemon>> {
    let began = std::time::Instant::now();
    let (session, program) = target()?;
    let other = |message: String| io::Error::other(message);
    // A daemon is used when it speaks this build's protocol and its library
    // writes the snapshot format this build's reads. Which ghostty revision
    // either was built from does not matter. A daemon that differs and has
    // no panes is replaced; one with panes is left alone and not used.
    let reads = unsafe { ghostty_ffi::ghostty_snapshot_format_version() };
    let remote = match &client.place {
        Place::Here => None,
        place => Some(place.remote().ok_or_else(|| other("that remote is not known".into()))?),
    };
    // A remote's daemon is the one its entry names. `--session` names this
    // machine's, and that of the remote the window was started for.
    let session = match &remote {
        Some(remote) if remote.session.is_some() => remote.session.clone().unwrap_or_default(),
        Some(_) if client.place != home() => DEFAULT_SESSION.to_owned(),
        _ => session,
    };
    for attempt in 0..2 {
        let connection = match &remote {
            Some(remote) => nterm_session::relay::connect(&mut remote.ssh(&session))?,
            None => pipe::connect_or_start(&session, &program)?,
        };
        let mut reader = io::BufReader::with_capacity(1 << 16, connection.reader()?);
        let mut writer = connection.writer()?;
        Frame::Control(Control::Hello {
            protocol: PROTOCOL_VERSION,
            ghostty: GHOSTTY_REVISION.to_owned(),
            snapshot: reads,
            // What a pane the daemon adds for this window runs when
            // nothing says: as `spawn_spec` has it, less what nterm was
            // started to run, which is one shell's.
            command: Some(match &remote {
                Some(remote) => remote.command.clone().unwrap_or_else(|| REMOTE_COMMAND.into()),
                None => usual_command().unwrap_or_default(),
            }),
            // And where one starts: a remote's own folder for them.
            directory: remote.as_ref().and_then(|remote| remote.directory.clone()),
        })
        .write(&mut writer)?;
        let Frame::Control(Control::Welcome {
            protocol,
            ghostty,
            snapshot,
            files,
            machine,
            user,
            pid,
            ..
        }) = Frame::read(&mut reader)?
        else {
            return Err(other("the daemon did not answer the greeting".into()));
        };
        // The daemon says what sessions it holds as soon as it has greeted.
        let sessions = loop {
            match Frame::read(&mut reader)? {
                Frame::Control(Control::Sessions { sessions }) => break sessions,
                Frame::Control(Control::Error { message, .. }) => return Err(other(message)),
                _ => {}
            }
        };
        if protocol != PROTOCOL_VERSION || snapshot != reads {
            let panes: usize = sessions.iter().map(|session| session.panes.len()).sum();
            // Another machine's daemon is its own build's, and the one that
            // took its place would be too.
            if let Some(remote) = &remote {
                return Err(other(format!(
                    "the nterm on {} is another build (protocol {protocol}, snapshot \
                     format {snapshot}; this build has protocol {PROTOCOL_VERSION}, \
                     snapshot format {reads})",
                    remote.name
                )));
            }
            if panes == 0 && attempt == 0 {
                Frame::Control(Control::Shutdown).write(&mut writer)?;
                // Wait for it to go, so the next connect starts a new one.
                while Frame::read(&mut reader).is_ok() {}
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            return Err(other(format!(
                "a daemon from another build is running with {panes} panes \
                 (protocol {protocol}, snapshot format {snapshot}; this build \
                 has protocol {PROTOCOL_VERSION}, snapshot format {reads})"
            )));
        }
        let how = if connection.relayed() {
            format!("through ssh (pid {})", connection.peer_pid())
        } else {
            "at the pipe".to_owned()
        };
        let who = who(&user, &machine);
        log(format_args!(
            "connection {number} to {}: connected {how} after {}, daemon pid {pid}{}, \
             protocol {protocol}, snapshot format {snapshot}, ghostty {ghostty}",
            place_logged(&client.place),
            nterm_session::log::duration(began.elapsed()),
            who.as_deref().map(|who| format!(" as {who}")).unwrap_or_default(),
        ));
        let (outbox, queued) = mpsc::channel();
        let daemon = Arc::new(Daemon {
            number,
            client: client.clone(),
            remote: remote.clone(),
            connection,
            outbox: Mutex::new(Some(outbox)),
            panes: Mutex::default(),
            looking: Mutex::default(),
            layouts: Mutex::default(),
            refused: Mutex::default(),

            programs: Mutex::default(),
            snapshots: Mutex::default(),
            pickers: Mutex::default(),
            asks: Mutex::default(),
            folders: Mutex::default(),
            folder_searches: Mutex::default(),
            files,
            who,
            kept: Mutex::default(),
            sessions: Mutex::new(Arc::new(Listing { sessions, daemon: number, place: client.place.clone() })),
            next_request: AtomicU32::new(1),
            settings: Mutex::default(),
            gone: AtomicBool::new(false),
            connected: std::time::Instant::now(),
            heard: AtomicU64::new(0),
        });
        let writing = daemon.clone();
        std::thread::Builder::new()
            .name("session-write".into())
            .spawn(move || write(&writing, writer, queued))?;
        let reading = daemon.clone();
        std::thread::Builder::new()
            .name("session".into())
            .spawn(move || read(&reading, reader))?;
        return Ok(daemon);
    }
    unreachable!("the second attempt returns")
}

/// The writer thread: the only one that writes to the pipe. Ends when the
/// queue is closed, or when a write fails, which closes the connection so
/// that the reader ends too.
fn write(daemon: &Daemon, mut writer: impl io::Write, queued: mpsc::Receiver<Out>) {
    for out in queued {
        match out {
            Out::Frame(frame) => {
                if frame.write(&mut writer).is_err() {
                    daemon.connection.close();
                    break;
                }
            }
            Out::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// A program in a pane's shell that is talking to the pane.
struct Program {
    link: Arc<Link>,
    /// What it asked, once it has.
    request: Option<Request>,
    /// Whether it is on another machine, whose daemon the connection is
    /// relayed to. It may only ask for the clipboard: a picker it asked for
    /// would run here, on this machine's files, with this machine's programs.
    relayed: bool,
    /// Whether it asked for the clipboard. That is all it asks.
    reading: bool,
}

impl Daemon {
    /// A conversation is over. `tell` when the daemon does not know: the
    /// picker answered, or the program broke the protocol.
    fn end_program(&self, channel: u32, tell: bool) {
        let Some(program) = self.programs.lock().unwrap().remove(&channel) else { return };
        if let Some(request) = &program.request {
            request.gone();
        }
        if tell {
            self.control(Control::ShellClosed { channel });
        }
        program.link.programs.fetch_sub(1, Ordering::AcqRel);
        program.link.wake_pane();
    }
}

/// What a program's message is to the window.
#[derive(Debug, PartialEq)]
enum Said {
    /// The first of the conversation, asking for the clipboard's text.
    Clipboard { request_id: String },
    /// One of a picker's: see `Request`.
    Picker,
    /// One it may not send: the conversation is ended.
    Broken,
    /// A picker, or a pane (`pane`), asked for by a program on another
    /// machine, which this window does not give it: it is told so, and
    /// the conversation is ended.
    Elsewhere { request_id: String, pane: bool },
}

/// What `bytes` is, from a program that is `relayed` or not, that has asked
/// for the clipboard (`reading`) or has asked for a picker (`asked`).
fn what_was_said(bytes: &[u8], relayed: bool, reading: bool, asked: bool) -> Said {
    if reading {
        // That was all it could ask.
        return Said::Broken;
    }
    if !asked
        && let Ok(crate::picker::pipe::Message::ClipboardRead { request_id }) = crate::picker::pipe::parse(bytes)
    {
        let fits = !request_id.is_empty() && request_id.len() <= 128;
        return if fits { Said::Clipboard { request_id } } else { Said::Broken };
    }
    // A picker it asked for would run here, on this machine's files.
    if !relayed {
        return Said::Picker;
    }
    // Only a request that is one is answered, by a number that is one.
    match crate::picker::pipe::parse(bytes) {
        Ok(crate::picker::pipe::Message::Open { request_id, request })
            if !request_id.is_empty() && request_id.len() <= 128 =>
        {
            Said::Elsewhere { request_id, pane: matches!(request, crate::picker::pipe::Open::Pane { .. }) }
        }
        _ => Said::Broken,
    }
}

/// What a program on another machine is told when it asks the window for
/// a picker or a pane: read in that machine's shell, so said from there.
fn elsewhere(request_id: &str, pane: bool) -> serde_json::Value {
    let message = if pane {
        "the window showing this shell is on another machine, and does not make a pane for a program here"
    } else {
        "the window showing this shell is on another machine, and a picker it ran would read that machine's files, not this one's. Ask this machine's daemon instead: `npick --daemon NAME`, or `cmd | npick --daemon --stdin items` for rows piped in"
    };
    serde_json::json!({"type":"result","request_id":request_id,"status":"error","code":"remote","message":message})
}

/// A message from a program in a shell.
fn said(daemon: &Arc<Daemon>, channel: u32, bytes: &[u8]) {
    let mut programs = daemon.programs.lock().unwrap();
    let Some(program) = programs.get_mut(&channel) else { return };
    let event = match what_was_said(bytes, program.relayed, program.reading, program.request.is_some()) {
        Said::Clipboard { request_id } => {
            program.reading = true;
            drop(programs);
            return read_clipboard(daemon.clone(), channel, request_id);
        }
        Said::Broken => Err(relay::Broken),
        Said::Elsewhere { request_id, pane } => {
            drop(programs);
            if let Ok(bytes) = serde_json::to_vec(&elsewhere(&request_id, pane)) {
                daemon.send(Frame::Shell { channel, bytes });
            }
            return daemon.end_program(channel, true);
        }
        Said::Picker => match &mut program.request {
            Some(request) => request.accept(bytes),
            None => Request::open(bytes).map(|(request, event, replies)| {
                program.request = Some(request);
                answer(daemon.clone(), channel, replies);
                Some(event)
            }),
        },
    };
    match event {
        Ok(Some(event)) => {
            let _ = program.link.requests.0.send(event);
            program.link.wake_pane();
        }
        Ok(None) => {}
        Err(_) => {
            drop(programs);
            daemon.end_program(channel, true);
        }
    }
}

/// The most of the clipboard's text a program is given: what its answer
/// can hold, as JSON, with room for the rest of the answer.
const CLIPBOARD_LIMIT: usize = crate::picker::pipe::MAX_FRAME - 1024;

/// Answer a program in `link`'s shell that asked for the clipboard's text,
/// as `nterm-daemon clipboard paste` does: from a thread of its own, as the
/// clipboard can be slow to open. Whether it may is the configuration's, by
/// where its shell runs.
fn read_clipboard(daemon: Arc<Daemon>, channel: u32, request_id: String) {
    let ending = daemon.clone();
    let read = move || {
        let allowed = clipboard_read(&daemon.client.place);
        let text = || {
            let clip = crate::clipboard::read(crate::clipboard::Kinds { text: true, ..Default::default() })?;
            // A clipboard of something else, or of nothing, has no text.
            Ok(clip.text.unwrap_or_default())
        };
        let reply = clipboard_reply(&request_id, allowed, text);
        if let Ok(bytes) = serde_json::to_vec(&reply) {
            daemon.send(Frame::Shell { channel, bytes });
        }
        daemon.end_program(channel, true);
    };
    if std::thread::Builder::new().name("clipboard read".into()).spawn(read).is_err() {
        // Unanswered: the program is told the conversation is over.
        ending.end_program(channel, true);
    }
}

/// The answer to request `request_id` for the clipboard. `text` is asked
/// for the clipboard's text only when `allowed`.
fn clipboard_reply(
    request_id: &str,
    allowed: Result<(), String>,
    text: impl FnOnce() -> Result<String, String>,
) -> serde_json::Value {
    let failed = |code: &str, message: String| {
        serde_json::json!({"type":"result","request_id":request_id,"status":"error","code":code,"message":message})
    };
    if let Err(setting) = allowed {
        return failed("denied", format!("reading the clipboard is not allowed: {setting}"));
    }
    match text() {
        Err(why) => failed("unavailable", why),
        Ok(text) if serde_json::to_string(&text).map_or(true, |json| json.len() > CLIPBOARD_LIMIT) => {
            failed("result_limit", format!("the clipboard's text is over {CLIPBOARD_LIMIT} bytes"))
        }
        Ok(text) => serde_json::json!({"type":"result","request_id":request_id,"status":"ok","text":text}),
    }
}

/// Pass a picker's replies to the program that asked, as they come. They
/// come from the UI thread and from the picker's own.
fn answer(daemon: Arc<Daemon>, channel: u32, replies: Receiver<serde_json::Value>) {
    let pass = move || {
        for reply in replies {
            let Ok(bytes) = serde_json::to_vec(&reply) else { break };
            daemon.send(Frame::Shell { channel, bytes });
            if relay::last(&reply) {
                break;
            }
        }
        // Answered, or dropped with no answer: either way it is over.
        daemon.end_program(channel, true);
    };
    let _ = std::thread::Builder::new().name("picker replies".into()).spawn(pass);
}

/// How many of the answers a picker was last given are kept, to say which
/// one a row was chosen from.
const KEPT_ANSWERS: usize = 8;

/// A picker the daemon runs for a program in a pane, shown here: the way
/// between the daemon, which finds the rows, and the page that draws them.
pub(crate) struct Shown {
    /// Says something to the daemon.
    tell: Box<dyn Fn(Control) + Send + Sync>,
    /// Has the pane drawn again.
    wake: Box<dyn Fn() + Send + Sync>,
    picker: u32,
    /// What it is a picker of, as the daemon names it.
    pub(crate) label: String,
    /// The query it starts with.
    pub(crate) query: String,
    /// Whether its rows have previews, and if so whether it opens showing
    /// them.
    pub(crate) preview: Option<bool>,
    /// Whether it is shown at the pane's cursor.
    pub(crate) at_cursor: bool,
    /// The pane's number for it, when the pane asked for it itself and no
    /// program did.
    pub(crate) asked: Option<u64>,
    /// The daemon opened it of itself, where another of its pickers was:
    /// see `Control::PickerOpen`.
    pub(crate) follows: bool,
    /// The keys the picker's own machine does something for.
    pub(crate) keys: Vec<nterm_session::protocol::PickerBinding>,
    /// With this it has no rows: it asks for a line of text, shown so.
    pub(crate) prompt: Option<nterm_session::protocol::PickerPrompt>,
    state: Mutex<Showing>,
}

/// What the daemon says shows for a row.
#[derive(Debug, PartialEq)]
pub(crate) struct Previewed {
    pub(crate) text: String,
    /// The name of the file the text is of, or none for text shown plain.
    pub(crate) name: Option<String>,
    pub(crate) truncated: bool,
    /// The line of the text, from one, to show in the middle and mark.
    pub(crate) line: Option<usize>,
    /// What shows where that is not text: what a program printed, or a
    /// picture.
    pub(crate) bytes: Option<(nterm_session::protocol::PreviewKind, Vec<u8>)>,
    /// How the text is coloured, in place of by its name: `PlainText`, or
    /// the name of a language.
    pub(crate) syntax: Option<String>,
    /// How the name of a file of the text ends, to colour it by.
    pub(crate) extension: Option<String>,
}

/// How long a preview is waited for.
const PREVIEW_WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Showing {
    /// Where the page is told what was found, once there is a page.
    feed: Option<Feed<Rows>>,
    /// Found before there was.
    early: Option<Found<Rows>>,
    /// The last answers, each with the daemon's number for it.
    answers: VecDeque<(Arc<Rows>, u64)>,
    /// Ended, from either side.
    over: bool,
    /// Ended by the daemon, with what went wrong if something did.
    closed: Option<Option<String>>,
    /// How many previews were asked for: the number of the last.
    previews: u64,
    /// Who waits for the last preview asked for.
    previewing: Option<(u64, mpsc::Sender<Result<Previewed, String>>)>,

    /// A row was chosen, and the daemon has yet to say what it is.
    awaiting: bool,
    /// What it said: what the row shows, and its value.
    chosen: Option<(String, String)>,
}

impl Shown {
    /// `tell` says something to the daemon, and `wake` has the pane drawn
    /// again; both are called from any thread.
    pub(crate) fn new(
        picker: u32,
        label: String,
        query: String,
        tell: impl Fn(Control) + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            tell: Box::new(tell),
            wake: Box::new(wake),
            picker,
            label,
            query,
            preview: None,
            at_cursor: false,
            asked: None,
            follows: false,
            keys: Vec::new(),
            prompt: None,
            state: Mutex::default(),
        }
    }

    /// What shows for `row` of the answer `rows`, asked of the daemon and
    /// waited for: for the thread that lays previews out, not the one that
    /// draws. Given up when `cancelled`, as it is when another row is
    /// selected, or when the picker ends.
    pub(crate) fn preview_of(
        &self,
        rows: &Arc<Rows>,
        row: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Previewed, String> {
        let (request, answer) = {
            let mut state = self.state.lock().unwrap();
            if state.over {
                return Err("The picker has ended".into());
            }
            let serial = state.answers.iter().find(|(answer, _)| Arc::ptr_eq(answer, rows));
            let Some(serial) = serial.map(|(_, serial)| *serial) else {
                return Err("The rows have changed".into());
            };
            state.previews += 1;
            let (said, answer) = mpsc::channel();
            state.previewing = Some((state.previews, said));
            (Control::Picker { picker: self.picker, said: PickerSaid::Preview { request: state.previews, serial, row: row as u64 } }, answer)
        };
        (self.tell)(request);
        let deadline = std::time::Instant::now() + PREVIEW_WAIT;
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(previewed) => return previewed,
                // Another was asked for in its place, or the picker ended.
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Preview cancelled".into()),
                Err(mpsc::RecvTimeoutError::Timeout) if cancelled() => return Err("Preview cancelled".into()),
                Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() >= deadline => {
                    return Err("The session daemon did not send the preview".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// The daemon's answer to the preview asked for with `request`.
    pub(crate) fn previewed(&self, request: u64, previewed: Result<Previewed, String>) {
        let mut state = self.state.lock().unwrap();
        if state.previewing.as_ref().is_some_and(|(asked, _)| *asked == request)
            && let Some((_, waiting)) = state.previewing.take()
        {
            let _ = waiting.send(previewed);
        }
    }

    /// The page wants this found.
    pub(crate) fn ask(&self, asked: Asked) {
        if self.state.lock().unwrap().over {
            return;
        }
        (self.tell)(Control::Picker {
            picker: self.picker,
            said: PickerSaid::Query {
                revision: asked.revision,
                query: asked.query,
                rows: asked.rows.min(u32::MAX as usize) as u32,
            },
        });
    }

    /// Where the page is told what was found.
    pub(crate) fn feed(&self, feed: Feed<Rows>) {
        let mut state = self.state.lock().unwrap();
        if let Some(found) = state.early.take() {
            feed.found(found);
        }
        state.feed = Some(feed);
    }

    pub(crate) fn found(&self, serial: u64, found: Found<Rows>) {
        let mut state = self.state.lock().unwrap();
        if state.over {
            return;
        }
        state.answers.push_back((found.source.clone(), serial));
        while state.answers.len() > KEPT_ANSWERS {
            state.answers.pop_front();
        }
        match &state.feed {
            Some(feed) => feed.found(found),
            None => state.early = Some(found),
        }
        drop(state);
        (self.wake)();
    }

    /// A row was chosen: `row` of the answer `rows`. The daemon is told
    /// which, and gives the program what the row is. False when the answer
    /// is not one of the last given, and nothing was chosen.
    pub(crate) fn accept(&self, rows: &Arc<Rows>, row: usize) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.over {
            return false;
        }
        let serial = state.answers.iter().find(|(answer, _)| Arc::ptr_eq(answer, rows));
        let Some(serial) = serial.map(|(_, serial)| *serial) else {
            return false;
        };
        state.over = true;
        // The daemon says what the row is, to a pane that asked for itself.
        state.awaiting = self.asked.is_some();
        drop(state);
        (self.tell)(Control::Picker { picker: self.picker, said: PickerSaid::Accept { serial, row: row as u64 } });
        true
    }

    /// `text` was typed and entered, in a picker that asks for text: the
    /// daemon is told it, and gives it to the program. False when the
    /// picker is over already.
    pub(crate) fn submit(&self, text: String) -> bool {
        if std::mem::replace(&mut self.state.lock().unwrap().over, true) {
            return false;
        }
        (self.tell)(Control::Picker { picker: self.picker, said: PickerSaid::Submit { text } });
        true
    }

    /// One of the picker's own keys was pressed on `row` of the answer
    /// `rows`: the daemon is told which, and says what is to be done. The
    /// picker stays as it is.
    pub(crate) fn key(&self, rows: &Arc<Rows>, row: usize, key: u32) {
        let state = self.state.lock().unwrap();
        if state.over {
            return;
        }
        let serial = state.answers.iter().find(|(answer, _)| Arc::ptr_eq(answer, rows)).map(|(_, serial)| *serial);
        drop(state);
        if let Some(serial) = serial {
            (self.tell)(Control::Picker { picker: self.picker, said: PickerSaid::Key { serial, row: row as u64, key } });
        }
    }

    /// The daemon says what the row chosen is: what it shows, and its value.
    pub(crate) fn chose(&self, text: String, value: String) {
        let mut state = self.state.lock().unwrap();
        state.awaiting = false;
        state.chosen = Some((text, value));
        drop(state);
        (self.wake)();
    }

    /// What the row chosen is, once the daemon has said, and once only.
    pub(crate) fn chosen(&self) -> Option<(String, String)> {
        self.state.lock().unwrap().chosen.take()
    }

    /// The picker is closed here with nothing chosen, or, with `refused`,
    /// is not shown at all.
    pub(crate) fn close(&self, refused: Option<String>) {
        if std::mem::replace(&mut self.state.lock().unwrap().over, true) {
            return;
        }
        (self.tell)(Control::Picker { picker: self.picker, said: PickerSaid::Close { refused } });
    }

    /// The daemon ended it: its program went, or the daemon did.
    pub(crate) fn ended(&self, message: Option<String>) {
        let mut state = self.state.lock().unwrap();
        // One that waits to be told what was chosen is over, and still
        // hears that it will not be.
        if std::mem::replace(&mut state.over, true) && !std::mem::take(&mut state.awaiting) {
            return;
        }
        state.closed = Some(message);
        // Whoever waits for a preview stops waiting.
        state.previewing = None;
        drop(state);
        (self.wake)();
    }

    /// Whether the daemon ended it, and with what message if it gave one.
    pub(crate) fn closed(&self) -> Option<Option<String>> {
        self.state.lock().unwrap().closed.clone()
    }
}

/// The reader thread.
fn read(daemon: &Arc<Daemon>, mut reader: impl io::Read) {
    let error = loop {
        let frame = match Frame::read(&mut reader) {
            Ok(frame) => frame,
            Err(error) => break error,
        };
        daemon.heard.store(daemon.connected.elapsed().as_millis() as u64, Ordering::Relaxed);
        match frame {
            frame @ (Frame::Output { .. } | Frame::Resized { .. } | Frame::Screen { .. }) => to_pane(&daemon, frame),
            Frame::Looked { look, bytes } => {
                // For the one that asked to look, and nothing that shows
                // the pane: that has its own screen, and what follows it.
                let link = daemon.looking.lock().unwrap().get(&look).cloned();
                if let Some(link) = link.filter(|link| link.fresh(&bytes)) {
                    link.with_host(|host| unsafe {
                        ghostty_ffi::nterm_host_resync(host, bytes.as_ptr(), bytes.len());
                    });
                }
            }
            Frame::Snapshot { request, bytes } => {
                if let Some(waiting) = daemon.snapshots.lock().unwrap().remove(&request) {
                    let _ = waiting.send(bytes);
                }
            }
            Frame::Control(Control::Sessions { sessions }) => {
                let mut held = daemon.sessions.lock().unwrap();
                // The daemon says again what it said at the greeting.
                if held.sessions != sessions {
                    *held = Arc::new(Listing { sessions, daemon: daemon.number, place: daemon.client.place.clone() });
                    drop(held);
                    wake_ui();
                }
            }
            Frame::Control(Control::LayoutChanged { session, window, layout, request, added, change, .. }) => {
                let request = request.map(|request| Ticket { connection: daemon.number, request });
                use nterm_session::layout::Change;
                // A session left is shown here no more: there is nothing
                // to take up of it.
                if matches!(change, Some(Change::Leave)) {
                    continue;
                }
                let note = change.as_ref().and_then(|change| change.note()).map(str::to_owned);
                let taken = matches!(change, Some(Change::Show { .. }));
                let news = LayoutNews { session, window, layout, request, added, note, taken };
                // It is for the window its daemon says, to take up. One
                // that has closed takes up nothing: its daemon has been
                // told, and the sessions it showed wait.
                let windows = WINDOWS.lock().unwrap();
                if !windows.1.contains(&window) {
                    continue;
                }
                daemon.layouts.lock().unwrap().push(news);
                drop(windows);
                wake_ui();
            }

            Frame::Control(Control::ShellOpen { channel, pane }) => match daemon.pane(pane) {
                // One on another machine may only ask for the clipboard; see
                // `said`.
                Some(link) => {
                    link.programs.fetch_add(1, Ordering::AcqRel);
                    link.wake_pane();
                    let relayed = daemon.connection.relayed();
                    let program = Program { link, request: None, relayed, reading: false };
                    daemon.programs.lock().unwrap().insert(channel, program);
                }
                // The pane went as the program came.
                None => daemon.control(Control::ShellClosed { channel }),
            },
            // The daemon runs a picker for a program in a pane and asks for
            // it to be shown. The daemon finds the rows, where the program
            // is; only what it sends is drawn here, so this is the same for
            // a daemon on another machine.
            Frame::Control(Control::PickerOpen { picker, pane, label, query, preview, at_cursor, ask, follows, keys, prompt }) => match pane.and_then(|pane| daemon.pane(pane)) {
                Some(link) => {
                    let (to, woken) = (daemon.clone(), link.clone());
                    let tell = move |control: Control| {
                        // Either ends it here: the daemon says no more of it,
                        // but for what the row chosen is, of one the pane
                        // asked for itself.
                        let ends = match control {
                            Control::Picker { said: PickerSaid::Accept { .. }, .. } => ask.is_none(),
                            Control::Picker { said: PickerSaid::Close { .. }, .. } | Control::Picker { said: PickerSaid::Submit { .. }, .. } => true,
                            _ => false,
                        };
                        if ends {
                            to.pickers.lock().unwrap().remove(&picker);
                        }
                        to.control(control);
                    };
                    let shown = Shown::new(picker, label, query, tell, move || woken.wake_pane());
                    let shown = Arc::new(Shown { preview, at_cursor, asked: ask, follows, keys, prompt, ..shown });
                    if let Some(ask) = ask {
                        daemon.asks.lock().unwrap().remove(&ask);
                    }
                    daemon.pickers.lock().unwrap().insert(picker, shown.clone());
                    let _ = link.requests.0.send(Event::Shown(shown));
                    link.wake_pane();
                }
                // No pane's: a search of folders the UI asked for itself,
                // if whoever asked still wants it.
                None if pane.is_none() => {
                    let asked = ask.and_then(|ask| daemon.folders.lock().unwrap().remove(&ask));
                    match asked.and_then(|asked| asked.upgrade()) {
                        Some(search) => {
                            daemon.folder_searches.lock().unwrap().insert(picker, Arc::downgrade(&search));
                            search.opened(picker);
                        }
                        None => daemon.control(Control::Picker { picker, said: PickerSaid::Close { refused: None } }),
                    }
                }
                // The pane went as the program asked.
                None => {
                    let refused = Some("the pane is not shown".to_owned());
                    daemon.control(Control::Picker { picker, said: PickerSaid::Close { refused } });
                }
            },
            Frame::Control(Control::PickerRows {
                picker,
                serial,
                revision,
                query,
                matched_against,
                header,
                rows,
                matched,
                total,
                skipped,
                done,
                version,
                append_only,
            }) => {
                let shown = daemon.pickers.lock().unwrap().get(&picker).cloned();
                let search = daemon.folder_searches.lock().unwrap().get(&picker).and_then(std::sync::Weak::upgrade);
                if let Some(search) = search {
                    // A search of folders for the UI itself, not a picker.
                    daemon.control(Control::Picker { picker, said: PickerSaid::Seen { serial } });
                    search.rows(revision, rows.into_iter().map(|row| row.text).collect(), done);
                    wake_ui();
                } else if let Some(shown) = shown {
                    // Said as it is taken, so that the daemon sends the next
                    // no faster than they arrive.
                    daemon.control(Control::Picker { picker, said: PickerSaid::Seen { serial } });
                    let rows = rows
                        .into_iter()
                        .map(|row| Row { index: row.index as usize, text: row.text, fields: None })
                        .collect();
                    let page = Page { version, rows, matched_against, header, template: None };
                    let (source, results) = page.into_rows();
                    shown.found(
                        serial,
                        Found {
                            revision,
                            query,
                            source: Arc::new(source),
                            epoch: 0,
                            append_only,
                            results,
                            matched: matched as usize,
                            total: total as usize,
                            skipped: skipped as usize,
                            done,
                        },
                    );
                }
            }
            Frame::Previewed { picker, request, kind, line, bytes } => {
                let shown = daemon.pickers.lock().unwrap().get(&picker).cloned();
                if let Some(shown) = shown {
                    let previewed =
                        Previewed {
                            text: String::new(),
                            name: None,
                            truncated: false,
                            line: line.map(|line| line as usize),
                            bytes: Some((kind, bytes)),
                            syntax: None,
                            extension: None,
                        };
                    shown.previewed(request, Ok(previewed));
                }
            }
            Frame::Control(Control::PickerPreviewed { picker, request, text, name, truncated, line, syntax, extension, error }) => {
                let shown = daemon.pickers.lock().unwrap().get(&picker).cloned();
                if let Some(shown) = shown {
                    shown.previewed(
                        request,
                        match error {
                            Some(error) => Err(error),
                            None => Ok(Previewed {
                                text,
                                name,
                                truncated,
                                line: line.and_then(|line| usize::try_from(line).ok()).filter(|line| *line > 0),
                                bytes: None,
                                syntax,
                                extension,
                            }),
                        },
                    );
                }
            }
            // A note for the pane to show; one of no pane here is kept
            // with what went wrong.
            Frame::Control(Control::Note { pane, title, message, duration_ms, error }) => {
                match pane.and_then(|pane| daemon.pane(pane)) {
                    Some(link) => {
                        let _ = link.requests.0.send(Event::Note { title, message, duration_ms, error });
                        link.wake_pane();
                    }
                    None => report(title.as_deref().unwrap_or("The session daemon says"), &message),
                }
            }
            Frame::Control(Control::PickerChosen { picker, text, value, .. }) => {
                daemon.folder_searches.lock().unwrap().remove(&picker);
                let shown = daemon.pickers.lock().unwrap().remove(&picker);
                if let Some(shown) = shown {
                    shown.chose(text, value);
                }
            }
            Frame::Control(Control::PickerRefused { ask, message }) => {
                if daemon.folders.lock().unwrap().remove(&ask).is_some() {
                    report("The folders to start a workspace in were not listed", &message);
                }
                let link = daemon.asks.lock().unwrap().remove(&ask);
                if let Some(link) = link {
                    let _ = link.requests.0.send(Event::Refused { ask, message });
                    link.wake_pane();
                }
            }
            Frame::Control(Control::PickerClosed { picker, message }) => {
                daemon.folder_searches.lock().unwrap().remove(&picker);
                let shown = daemon.pickers.lock().unwrap().remove(&picker);
                if let Some(shown) = shown {
                    shown.ended(message);
                }
            }
            Frame::Shell { channel, bytes } => said(daemon, channel, &bytes),
            Frame::Control(Control::ShellClosed { channel }) => daemon.end_program(channel, false),
            Frame::Control(Control::Exited { pane, .. }) => {
                if let Some(link) = daemon.pane(pane) {
                    link.close_pane();
                }
            }
            Frame::Control(Control::FileKept { request, path }) => {
                let kept = daemon.kept.lock().unwrap().remove(&request);
                if let Some(kept) = kept {
                    kept(Ok(path));
                }
            }
            Frame::Control(Control::Error { request, message, session, window, .. }) => {
                // Dropping the sender tells whoever waits for a snapshot.
                if let Some(id) = request {
                    daemon.snapshots.lock().unwrap().remove(&id);
                    let kept = daemon.kept.lock().unwrap().remove(&id);
                    if let Some(kept) = kept {
                        kept(Err(message));
                        continue;
                    }
                }
                // A layout change that was not made is said by the window
                // it was for: see `refusals`.
                if session.is_none() {
                    report("Session daemon error", &message);
                }
                // It is the window's that asked, as its daemon says: one
                // that has closed since hears nothing.
                let windows = WINDOWS.lock().unwrap();
                let open = window.filter(|window| windows.1.contains(window));
                if let Some((request, window)) = request.zip(open) {
                    let ticket = Ticket { connection: daemon.number, request };
                    daemon.refused.lock().unwrap().push(Refused { ticket, window, message });
                }
                drop(windows);
                wake_ui();
            }
            _ => {}
        }
    };
    // The daemon is gone and its shells with it. Its place has this
    // connection no more, from before the connection's links say they are
    // lost: nothing is asked of it or taken from it for a pane that has
    // no number now. Only if this is still the connection in use: a later
    // one is not lost.
    // Marked gone under the same lock: one that ends before its place has
    // it is seen to have, by who gives it to the place. See `connect`.
    {
        let mut state = daemon.client.state.lock().unwrap();
        daemon.gone.store(true, Ordering::Release);
        if matches!(&*state, Conn::Connected(current) if current.number == daemon.number) {
            *state = Conn::Lost;
        }
    }
    // Closing the queue ends the writer thread.
    *daemon.outbox.lock().unwrap() = None;
    daemon.connection.close();
    // Through ssh, why: what it says as it goes, once its input is closed.
    let said = daemon.connection.said(SAID_WAIT).unwrap_or_default();
    let error = connection_error(&error);
    let connected = daemon.connected.elapsed();
    let heard = connected.saturating_sub(Duration::from_millis(daemon.heard.load(Ordering::Relaxed)));
    log(format_args!(
        "connection {} to {}: lost after {}, last heard from the daemon {} before: {error}{}",
        daemon.number,
        place_logged(&daemon.client.place),
        nterm_session::log::duration(connected),
        nterm_session::log::duration(heard),
        if said.is_empty() {
            String::new()
        } else {
            let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            format!("; ssh said: {}", lines.join(" | "))
        },
    ));
    let error = match said_shown(&said) {
        Some(said) => format!("{error}\n\nssh said:\n{said}"),
        None => error,
    };
    daemon.snapshots.lock().unwrap().clear();
    daemon.looking.lock().unwrap().clear();
    let programs: Vec<u32> = daemon.programs.lock().unwrap().keys().copied().collect();
    for channel in programs {
        daemon.end_program(channel, false);
    }
    let pickers: Vec<Arc<Shown>> =
        daemon.pickers.lock().unwrap().drain().map(|(_, shown)| shown).collect();
    for shown in pickers {
        shown.ended(None);
    }
    let kept: Vec<Kept> = daemon.kept.lock().unwrap().drain().map(|(_, kept)| kept).collect();
    for kept in kept {
        kept(Err("the connection to the session daemon was lost".into()));
    }
    let asks: Vec<(u64, Arc<Link>)> = daemon.asks.lock().unwrap().drain().collect();
    for (ask, link) in asks {
        let message = "the session daemon is gone".to_owned();
        let _ = link.requests.0.send(Event::Refused { ask, message });
    }
    let links: Vec<Arc<Link>> = daemon.panes.lock().unwrap().drain().map(|(_, l)| l).collect();
    if !links.is_empty() {
        match &daemon.remote {
            Some(remote) => report(
                &format!("The connection to {} was lost", remote.name),
                &format!("{error}\n\nIts workspaces here are closed. Its shells run on there."),
            ),
            None => {
                report("The session daemon went away", &format!("{error}\n\nIts panes are closed."))
            }
        }
    }
    daemon.client.changed.notify_all();
    wake_ui();
    for link in links {
        link.close_pane();
    }
}

/// What a daemon is asked to start a shell with. None of it comes from
/// the terminal library, its files or its flags.
///
/// The command is, first, the one the pane was made with: by the Lua API,
/// a pipe, or a step of a picker. Else what nterm was started with after
/// `-e` or `--`, which is for the first shell its first window starts,
/// wherever that is: it is for no other once a daemon has been asked for
/// that shell, or that window has opened a session that was waiting,
/// which it says. That is a program and its arguments, `args`, and its
/// daemon writes them as its machine reads a line. Else, on another
/// machine, its remote's `command`; on this one, `--command` or the Lua
/// `terminal.command`. Else none, which a daemon takes as its machine's
/// own shell.
///
/// The folder is the one the pane was made with: on another machine, the
/// folder there it was listed with, before that. With none, the daemon
/// starts the shell where the pane beside it is, or where this window
/// said its shells start as it connected, a remote's `directory`, or in
/// the home folder: see `layout::Change::AddFloat`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpawnSpec {
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<String>,
}

/// The commands nterm was started or configured with: see `SpawnSpec`.
#[derive(Default)]
struct Commands {
    /// For every shell of this machine with no command of its own.
    usual: Option<String>,
    /// For the first shell the first window starts, here or on another
    /// machine: a program and its arguments.
    first: Option<Vec<String>>,
}

static COMMANDS: Mutex<Commands> = Mutex::new(Commands { usual: None, first: None });

/// Say what a shell is started with when its pane names no command:
/// `usual` on this machine, and `first` before that: see `SpawnSpec`.
pub(crate) fn set_commands(usual: Option<String>, first: Option<Vec<String>>) {
    *COMMANDS.lock().unwrap() = Commands { usual, first };
}

/// What a shell of this machine is started with when nothing else says.
pub(crate) fn usual_command() -> Option<String> {
    COMMANDS.lock().unwrap().usual.clone()
}

/// What nterm was started to run was for its first window's first shell,
/// and is for no other: a daemon has been asked for that shell, or the
/// window has opened a session that was waiting.
pub(crate) fn first_shell_started() {
    COMMANDS.lock().unwrap().first = None;
}

/// What nterm was started to run, while it is for a shell yet to be asked
/// for: as it is said to the user.
pub(crate) fn first_command() -> Option<String> {
    COMMANDS.lock().unwrap().first.as_ref().map(|first| first.join(" "))
}

/// What a shell is started with, and whether that is what nterm was
/// started to run: see `SpawnSpec`.
fn spawn_spec(
    remote: Option<Remote>,
    command: Option<String>,
    cwd: Option<String>,
    there: Option<String>,
    commands: &Commands,
) -> (SpawnSpec, bool) {
    let cwd = there.or(cwd);
    if let Some(command) = command {
        return (SpawnSpec { command, args: Vec::new(), cwd }, false);
    }
    if let Some(first) = &commands.first {
        return (SpawnSpec { command: String::new(), args: first.clone(), cwd }, true);
    }
    let command = match remote {
        Some(remote) => remote.command.unwrap_or_else(|| REMOTE_COMMAND.into()),
        None => commands.usual.clone().unwrap_or_default(),
    };
    (SpawnSpec { command, args: Vec::new(), cwd }, false)
}

/// What the daemon of `place` is asked to start a shell with, for a pane
/// made with `command`, `cwd` and `there`, and whether that is what nterm
/// was started to run: see `SpawnSpec`. None while that daemon is not
/// reached.
pub(crate) fn spawn_request(
    place: &Place,
    command: Option<String>,
    cwd: Option<String>,
    there: Option<String>,
) -> Option<(SpawnSpec, bool)> {
    let daemon = daemon(place)?;
    let commands = COMMANDS.lock().unwrap();
    Some(spawn_spec(daemon.remote.clone(), command, cwd, there, &commands))
}

/// What a link does once its surface has a size.
enum Want {
    /// Take a shell the daemon is running.
    Adopt(PaneInfo),
    /// Only look at a shell the daemon is running.
    Look(PaneInfo),
}

/// Where a link is. It moves down this list, or from anywhere to `Closed`.
enum Phase {
    /// The surface is being made, or for a link that only looks, laid
    /// out. `grid` is its grid at the last layout, to tell when it has
    /// settled.
    Sizing { want: Want, grid: Option<(u16, u16)> },

    /// The daemon has been told this link's terminal is ready for `pane`:
    /// its screen and then its output come here, and input goes to it.
    Attached { pane: PaneId },
    /// This link only looks at `pane`, whose screen it has asked for. It
    /// is not attached: nothing follows the screen, and nothing is sent.
    Looking { pane: PaneId, look: u32 },
    /// Over: the pane was closed, or the daemon refused or went away.
    Closed,
}

struct State {
    phase: Phase,

    /// The screen a link that only looks was last given.
    looked: Vec<u8>,
}

impl State {
    /// The daemon's pane, once the daemon has been asked for it.
    fn pane(&self) -> Option<PaneId> {
        match self.phase {
            Phase::Attached { pane, .. } => Some(pane),
            _ => None,
        }
    }
}

/// One pane's tie to the daemon. The surface's callbacks arrive here from
/// its IO thread; frames arrive from the session thread; the pane calls
/// from the UI thread.
pub(crate) struct Link {
    daemon: Arc<Daemon>,
    /// Whether the daemon has sent the pane's screen: see `Frame::Output`
    /// in the reader.
    screened: AtomicBool,
    /// Whether this link only looks at a pane: see `Start::Look`.
    looks: bool,
    /// What programs in the shell ask of the pane, for the pane to take.
    requests: (Sender<Event>, Receiver<Event>),
    /// How many programs in the shell are talking to the pane.
    programs: AtomicUsize,
    /// The pane's `WakeState`, for telling the UI the shell has ended.
    wake: usize,
    /// The surface, or zero before it exists and after it is destroyed. Held
    /// while the surface is fed, so it cannot be destroyed underneath.
    host: Mutex<usize>,
    state: Mutex<State>,
}

impl Link {
    /// Where the shell runs.
    pub(crate) fn place(&self) -> Place {
        self.daemon.client.place.clone()
    }

    fn with_host(&self, feed: impl FnOnce(*mut Host)) {
        let host = self.host.lock().unwrap();
        if *host != 0 {
            feed(*host as *mut Host);
        }
    }

    /// A link for a pane that shows a shell its daemon runs, at `place`.
    /// The pane's surface is then created with the link's `backend`,
    /// which makes it a mirror of the daemon's pane. `wake` is the pane's
    /// `WakeState`. `Err` when the daemon cannot be reached, or is not
    /// the one the shell was listed by.
    pub(crate) fn prepare(wake: *mut c_void, start: &Start, place: &Place) -> Result<Arc<Link>, String> {
        let Some(daemon) = daemon(place) else {
            return Err("the session daemon cannot be reached".into());
        };
        let (Start::Added(shell) | Start::Adopt(shell) | Start::Look(shell)) = start;
        if shell.daemon != daemon.number {
            let pane = shell.info.pane;
            return Err(format!("shell {pane} was in a daemon that has gone"));
        }
        let want = match start {
            Start::Added(_) | Start::Adopt(_) => Want::Adopt(shell.info.clone()),
            Start::Look(_) => Want::Look(shell.info.clone()),
        };
        let link = Arc::new(Link {
            daemon,
            screened: AtomicBool::new(false),
            looks: matches!(want, Want::Look(_)),
            requests: crossbeam_channel::unbounded(),
            programs: AtomicUsize::new(0),
            wake: wake as usize,
            host: Mutex::new(0),
            state: Mutex::new(State {
                phase: Phase::Sizing { want, grid: None },
                looked: Vec::new(),
            }),
        });
        Ok(link)
    }

    /// What the surface is created with: the callbacks that make it this
    /// link's mirror. The surface copies it. The callbacks borrow the
    /// pane's reference to the link, so the pane keeps that reference until
    /// the surface is destroyed.
    pub(crate) fn backend(self: &Arc<Self>) -> ghostty_ffi::HostBackend {
        ghostty_ffi::HostBackend {
            userdata: Arc::as_ptr(self).cast_mut().cast(),
            write: on_write,
            resize: on_resize,
            spawn: None,
            settings: on_settings,
            // The daemon says where in the output its terminal changed
            // size, and the copy changes there.
            ordered: !self.looks,
        }
    }

    /// The surface exists. A link that takes a shell asks its daemon for
    /// it now, whether or not the pane has been drawn: the terminal is
    /// the size the daemon's is, which the daemon says with the screen
    /// and from then on, and a pane that is not drawn hears what its
    /// shell writes as one that is.
    pub(crate) fn attach(self: &Arc<Self>, host: *mut Host) {
        *self.host.lock().unwrap() = host as usize;
        let state = self.state.lock().unwrap();
        if let Phase::Sizing { want: Want::Adopt(info), .. } = &state.phase {
            let info = info.clone();
            self.ready(state, &info);
        }
    }

    /// Called at every layout. A link that only looks asks for the screen
    /// once its terminal has the grid the shell's has, and this returns
    /// true while its grid is still changing. One that takes its shell
    /// waits for nothing here.
    pub(crate) fn layout(self: &Arc<Self>, surface: SurfaceSize) -> bool {
        let mut state = self.state.lock().unwrap();
        let Phase::Sizing { want, grid } = &mut state.phase else {
            return false;
        };
        let now = (surface.columns, surface.rows);
        if let Want::Look(info) = want {
            // The screen is asked for once this terminal has the grid the
            // shell's has, so that nothing of it is reflowed.
            let pane = info.pane;
            if now != (info.size.cols, info.size.rows) {
                let changed = *grid != Some(now);
                *grid = Some(now);
                return changed;
            }
            let look = self.daemon.next_request.fetch_add(1, Ordering::Relaxed);
            state.phase = Phase::Looking { pane, look };
            drop(state);
            self.daemon.looking.lock().unwrap().insert(look, self.clone());
            self.daemon.control(Control::Peek { pane, look });
            return false;
        }
        false
    }

    /// The daemon's pane is known and the terminal for it exists: the
    /// daemon is told. It answers with the pane's screen, and with what
    /// the shell writes from then on. Nothing else is answered: a pane
    /// whose workspace is not this window's by then gets nothing, and the
    /// window is told that of the workspace.
    fn ready(self: &Arc<Self>, mut state: std::sync::MutexGuard<'_, State>, info: &PaneInfo) {
        let pane = info.pane;
        state.phase = Phase::Attached { pane };
        drop(state);
        // What the shell told the terminal before this UI was there.
        let wake = self.wake as *mut c_void;
        // The daemon has the URL the shell wrote; the terminal here would
        // have told the path in it.
        let pwd = info.pwd.as_deref().map(url_path);
        for (text, tell) in [
            (&info.title, nterm_title as unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char)),
            (&pwd, nterm_pwd),
        ] {
            if let Some(text) = text.as_deref().and_then(|text| std::ffi::CString::new(text).ok()) {
                unsafe { tell(wake, text.as_ptr()) };
            }
        }
        // TODO: every pane is sent what its shell writes, and its
        // terminal here reads and draws it, whether or not the pane is
        // seen: one in a deck behind another, a hidden float, one of a
        // workspace not gone to. A take is sent every pane's screen at
        // once, pictures and all. If that proves heavy, the terminal can
        // be told which panes are hidden, which needs a guard in the
        // ghostty fork first (src/termio/Termio.zig, where a surface
        // that is not visible still wakes its renderer).
        // Registered before the daemon is told, so its screen finds us.
        self.daemon.panes.lock().unwrap().insert(pane, self.clone());
        self.daemon.control(Control::Ready { pane });
        // Checked after the link is where the reader looks when the
        // daemon goes, so one of the two sees it: there is no answer to
        // wait for that would not come.
        if self.daemon.gone.load(Ordering::Acquire) {
            let mut panes = self.daemon.panes.lock().unwrap();
            if panes.get(&pane).is_some_and(|link| Arc::ptr_eq(link, self)) {
                panes.remove(&pane);
                drop(panes);
                report("The shell could not be shown", "The session daemon has gone.");
                self.state.lock().unwrap().phase = Phase::Closed;
                self.close_pane();
            }
        }
    }

    /// Ask for the screen of the pane looked at again. Does nothing before
    /// the first was asked for, or for a link that does not only look.
    pub(crate) fn look_again(&self) {
        if let Phase::Looking { pane, look } = self.state.lock().unwrap().phase {
            self.daemon.control(Control::Peek { pane, look });
        }
    }

    /// Whether a screen the daemon sent is to be shown. A link that only
    /// looks asks for the screen over and over, and one the same as the
    /// last is left alone: the terminal is not rebuilt and nothing redraws.
    fn fresh(&self, screen: &[u8]) -> bool {
        if !self.looks {
            return true;
        }
        let mut state = self.state.lock().unwrap();
        if state.looked == screen {
            return false;
        }
        state.looked = screen.to_vec();
        true
    }

    /// Whether the connection this link was made on has been lost. Its
    /// pane's number then means nothing: the connection its place has
    /// next is another's, to a daemon that may have given the number to
    /// another shell.
    ///
    /// A link stays with the connection it was made on, and what a window
    /// asks about a pane is asked over the connection the pane's place has
    /// then. The two are the same connection for as long as this is false:
    /// a place has another only after the one before is lost, and that
    /// one's links say so from then on. So a pane whose link is not lost
    /// can be asked about by its number, and one whose link is lost has
    /// nothing more to show and is closed.
    pub(crate) fn lost(&self) -> bool {
        self.daemon.gone.load(Ordering::Acquire)
    }

    /// The daemon's pane: known at once for a shell taken over, and once
    /// the daemon has answered for one this pane started.
    pub(crate) fn pane_id(&self) -> Option<PaneId> {
        let state = self.state.lock().unwrap();
        match &state.phase {
            Phase::Sizing { want: Want::Adopt(info), .. } => Some(info.pane),
            _ => state.pane(),
        }
    }

    /// The pane's whole terminal as the daemon holds it, history included.
    /// The surface keeps only its screen, so anything that reads history
    /// asks here. Waits for the answer. `Ok(None)` before the shell has
    /// started, when there is no history; `Err` when the daemon did not
    /// answer.
    pub(crate) fn snapshot(&self) -> Result<Option<Vec<u8>>, ()> {
        let Some(pane) = self.state.lock().unwrap().pane() else {
            return Ok(None);
        };
        if self.daemon.gone.load(Ordering::Acquire) {
            return Err(());
        }
        let request = self.daemon.next_request.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        self.daemon.snapshots.lock().unwrap().insert(request, sender);
        self.daemon.control(Control::Snapshot { request, pane });
        let bytes = receiver.recv_timeout(SNAPSHOT_WAIT).ok();
        if bytes.is_none() {
            self.daemon.snapshots.lock().unwrap().remove(&request);
        }
        bytes.map(Some).ok_or(())
    }

    /// Have the pane's window draw: a program in the shell has asked
    /// something, or has gone.
    fn wake_pane(&self) {
        if *self.host.lock().unwrap() != 0 {
            crate::terminal::wake_pane_from_session(self.wake as *mut c_void);
        }
    }

    /// What a program in the shell asks next, if anything.
    pub(crate) fn request(&self) -> Option<Event> {
        self.requests.1.try_recv().ok()
    }

    /// Ask the daemon to run its picker `picker` over this pane, for the
    /// pane itself. Returns the number the answer comes with: `Event::Shown`
    /// of a picker asked for with it, or `Event::Refused`. None before the
    /// pane has a shell.
    pub(crate) fn ask_picker(
        self: &Arc<Self>,
        picker: String,
        params: std::collections::BTreeMap<String, String>,
    ) -> Option<u64> {
        let pane = self.state.lock().unwrap().pane()?;
        let ask = NEXT_ASK.fetch_add(1, Ordering::Relaxed);
        self.daemon.asks.lock().unwrap().insert(ask, self.clone());
        self.daemon.control(Control::PickerAsk { ask, pane, picker, params });
        Some(ask)
    }

    /// Send `bytes` to the daemon to keep as a file on its machine, whose
    /// name ends `.extension`. `kept` is told where, or why not, once: on
    /// the session thread, or here when it cannot be sent.
    pub(crate) fn send_file(&self, extension: String, bytes: Vec<u8>, kept: Kept) {
        if !self.daemon.files {
            return kept(Err("the session daemon there is older than this window".into()));
        }
        if self.state.lock().unwrap().pane().is_none() {
            return kept(Err("the pane's shell has not started".into()));
        }
        let request = self.daemon.next_request.fetch_add(1, Ordering::Relaxed);
        self.daemon.kept.lock().unwrap().insert(request, kept);
        self.daemon.send(Frame::File { request, extension, bytes });
        // Gone before or as it was sent: nothing will answer.
        if self.daemon.gone.load(Ordering::Acquire) {
            let kept = self.daemon.kept.lock().unwrap().remove(&request);
            if let Some(kept) = kept {
                kept(Err("the connection to the session daemon was lost".into()));
            }
        }
    }

    /// Whether a program in the shell is talking to the pane.
    pub(crate) fn has_program(&self) -> bool {
        self.programs.load(Ordering::Acquire) > 0
    }

    /// Tell the UI this pane's shell is gone. The pane then closes, which
    /// comes back here as `detach`.
    fn close_pane(&self) {
        if *self.host.lock().unwrap() != 0 {
            crate::terminal::close_pane_from_session(self.wake as *mut c_void);
        }
    }

    /// The surface is about to be destroyed: stop feeding it. The daemon
    /// is told nothing. A shell ends when its workspace's window asks for
    /// its pane to be closed, and a pane's output stops coming when its
    /// workspace is this window's no more: neither is for a pane that
    /// goes from the window to say.
    pub(crate) fn detach(&self) {
        *self.host.lock().unwrap() = 0;
        let phase = std::mem::replace(&mut self.state.lock().unwrap().phase, Phase::Closed);
        let pane = match phase {
            Phase::Looking { look, .. } => {
                // The daemon keeps nothing of one that looks.
                self.daemon.looking.lock().unwrap().remove(&look);
                return;
            }
            Phase::Attached { pane, .. } => pane,
            _ => return,
        };
        // What programs had under way with this link is over.
        let programs: Vec<u32> = {
            let programs = self.daemon.programs.lock().unwrap();
            let mine = programs.iter().filter(|(_, p)| std::ptr::eq(&*p.link, self));
            mine.map(|(channel, _)| *channel).collect()
        };
        for channel in programs {
            self.daemon.end_program(channel, false);
        }
        // The pane's news comes to this link no more, while it is this
        // link it comes to: another has the pane when a window took its
        // workspace as this one's window gave it back.
        let mut panes = self.daemon.panes.lock().unwrap();
        if panes.get(&pane).is_some_and(|link| std::ptr::eq(Arc::as_ptr(link), self)) {
            panes.remove(&pane);
        }
    }
}

fn link<'a>(userdata: *mut c_void) -> &'a Link {
    unsafe { &*userdata.cast::<Link>() }
}

/// Bytes for the shell: what the user did, encoded by the surface.
extern "C" fn on_write(userdata: *mut c_void, bytes: *const u8, len: usize) {
    crate::native_error::ffi_boundary("send input to the session daemon", || {
        let link = link(userdata);
        let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
        let state = link.state.lock().unwrap();
        // The shell is there, and its workspace this window's, from
        // before there was a terminal to type in.
        if let Phase::Attached { pane } = state.phase {
            drop(state);
            link.daemon.send(Frame::Input { pane, bytes: bytes.to_vec() });
        }
    });
}

/// The surface has a new size. Its terminal keeps the old one until the
/// daemon says where in the output the size changed: the daemon knows
/// where the window shows the pane's workspace (see `show_space`), and
/// resizes the shell itself. Nothing is asked of it here.
extern "C" fn on_resize(_userdata: *mut c_void, _cols: u16, _rows: u16, _width: u32, _height: u32) {}

pub(crate) use nterm_session::url_path;

/// The surface's terminal settings, at creation and on every change. The
/// daemon's terminals must match or the two screens drift apart.
extern "C" fn on_settings(userdata: *mut c_void, settings: *const HostSettings) {
    crate::native_error::ffi_boundary("send terminal settings to the session daemon", || {
        let link = link(userdata);
        let from = unsafe { &*settings };
        let text = |bytes: &[u8]| {
            let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..end]).into_owned()
        };
        let mut last = link.daemon.settings.lock().unwrap();
        let mut settings = TerminalSettings {
            foreground: Some(from.foreground),
            background: Some(from.background),
            cursor: from.has_cursor.then_some(from.cursor),
            palette: from.palette.to_vec(),
            cursor_style: Some(match from.cursor_style {
                0 => CursorStyle::Bar,
                2 => CursorStyle::Underline,
                3 => CursorStyle::BlockHollow,
                _ => CursorStyle::Block,
            }),
            cursor_blink: (from.cursor_blink >= 0).then_some(from.cursor_blink > 0),
            image_storage_limit: Some(from.image_storage_limit),
            dark: Some(from.dark),
            identity: Some(Identity {
                xtversion: text(&from.xtversion),
                enquiry: text(&from.enquiry),
                conformance: from.da_conformance,
                features: from.da_features[..(from.da_features_len as usize).min(4)].to_vec(),
                secondary: from.da_secondary,
            }),
            // Known only when a surface is created; kept across changes.
            scrollback_bytes: last.scrollback_bytes,
            scrollback_lines: last.scrollback_lines,
            grapheme_cluster: last.grapheme_cluster,
        };
        if from.has_creation {
            settings.scrollback_bytes = Some(from.scrollback_bytes);
            settings.scrollback_lines = Some(from.scrollback_lines);
            settings.grapheme_cluster = Some(from.grapheme_cluster);
        }
        if *last != settings {
            *last = settings.clone();
            link.daemon.control(Control::Settings { settings });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session and daemon program a test connects to, in place of the
    /// user's own. Setting it also turns the session daemon on.
    pub(super) static TARGET: Mutex<Option<(String, std::path::PathBuf)>> = Mutex::new(None);

    const WAIT: Duration = Duration::from_secs(20);

    #[test]
    fn the_clipboard_is_read_here_unless_denied_and_for_a_remote_only_when_allowed() {
        assert_eq!(clipboard_read_of(&Place::Here, true, None), Ok(()));
        let denied = clipboard_read_of(&Place::Here, false, None).unwrap_err();
        assert!(denied.contains("terminal.clipboard_read"), "{denied}");

        // This machine's setting says nothing of another's shells.
        let vm = Place::Remote("vm".into());
        let remote = |allowed| Some(Remote { name: "vm".into(), clipboard_read: allowed, ..Remote::default() });
        assert_eq!(clipboard_read_of(&vm, false, remote(true)), Ok(()));
        let denied = clipboard_read_of(&vm, true, remote(false)).unwrap_err();
        assert!(denied.contains("remotes.vm.clipboard_read"), "{denied}");
        // Nor is one the configuration does not know.
        assert!(clipboard_read_of(&vm, true, None).is_err());
    }

    #[test]
    fn a_program_asks_for_the_clipboard_once_and_one_on_another_machine_only_that() {
        let clipboard = br#"{"type":"clipboard_read","request_id":"c"}"#;
        let picker = br#"{"type":"open","request_id":"p","request":{"kind":"stream","options":{}}}"#;
        let asked = Said::Clipboard { request_id: "c".into() };
        // First, from here or from another machine.
        assert_eq!(what_was_said(clipboard, false, false, false), asked);
        assert_eq!(what_was_said(clipboard, true, false, false), asked);
        // A picker, from here only.
        assert_eq!(what_was_said(picker, false, false, false), Said::Picker);
        // From another machine it is told why not, by the number it
        // asked with: a picker one thing, a pane another.
        assert_eq!(what_was_said(picker, true, false, false), Said::Elsewhere { request_id: "p".into(), pane: false });
        let pane = br#"{"type":"open","request_id":"n","request":{"kind":"pane"}}"#;
        assert_eq!(what_was_said(pane, true, false, false), Said::Elsewhere { request_id: "n".into(), pane: true });
        let told = elsewhere("p", false);
        assert_eq!((told["request_id"].as_str(), told["code"].as_str()), (Some("p"), Some("remote")));
        assert!(told["message"].as_str().unwrap().contains("npick --daemon"));
        assert!(!elsewhere("n", true)["message"].as_str().unwrap().contains("npick"));
        // And nothing is said to what is no request, or has no number
        // that could be one.
        assert_eq!(what_was_said(b"{}", true, false, false), Said::Broken);
        let unnumbered = br#"{"type":"open","request_id":"","request":{"kind":"stream","options":{}}}"#;
        assert_eq!(what_was_said(unnumbered, true, false, false), Said::Broken);
        let long = format!(r#"{{"type":"open","request_id":"{}","request":{{"kind":"stream","options":{{}}}}}}"#, "x".repeat(129));
        assert_eq!(what_was_said(long.as_bytes(), true, false, false), Said::Broken);
        // Nothing after the clipboard, and no clipboard partway through a
        // picker: what the picker makes of it is its own.
        assert_eq!(what_was_said(clipboard, false, true, false), Said::Broken);
        assert_eq!(what_was_said(picker, false, true, false), Said::Broken);
        assert_eq!(what_was_said(clipboard, false, false, true), Said::Picker);
        // A request's number as a picker's must be.
        let long = format!(r#"{{"type":"clipboard_read","request_id":"{}"}}"#, "x".repeat(129));
        assert_eq!(what_was_said(long.as_bytes(), false, false, false), Said::Broken);
        assert_eq!(what_was_said(br#"{"type":"clipboard_read","request_id":""}"#, false, false, false), Said::Broken);
    }

    #[test]
    fn the_clipboard_is_answered_with_its_text_or_why_not() {
        let reply = clipboard_reply("c", Ok(()), || Ok("a\r\nb".into()));
        assert_eq!(reply, serde_json::json!({"type":"result","request_id":"c","status":"ok","text":"a\r\nb"}));
        // Denied: the clipboard is not even opened.
        let reply = clipboard_reply("c", Err("the setting".into()), || panic!("read when denied"));
        assert_eq!((reply["status"].as_str(), reply["code"].as_str()), (Some("error"), Some("denied")));
        assert!(reply["message"].as_str().unwrap().ends_with("the setting"));
        let reply = clipboard_reply("c", Ok(()), || Err("held".into()));
        assert_eq!((reply["code"].as_str(), reply["message"].as_str()), (Some("unavailable"), Some("held")));
        // More than an answer holds.
        let reply = clipboard_reply("c", Ok(()), || Ok("x".repeat(CLIPBOARD_LIMIT)));
        assert_eq!(reply["code"].as_str(), Some("result_limit"));
        let reply = clipboard_reply("c", Ok(()), || Ok("x".repeat(CLIPBOARD_LIMIT - 2)));
        assert_eq!(reply["status"], "ok");
    }

    #[test]
    fn a_lost_connection_shows_the_last_lines_ssh_said() {
        assert_eq!(said_shown(""), None);
        assert_eq!(said_shown("\r\n  \r\n"), None);
        assert_eq!(
            said_shown("Connection to vm closed by remote host.\r\n").as_deref(),
            Some("Connection to vm closed by remote host.")
        );
        let said = "Warning: one\r\n\r\ntwo\r\nthree\r\nclient_loop: send disconnect: Connection reset\r\n";
        assert_eq!(
            said_shown(said).as_deref(),
            Some("two\nthree\nclient_loop: send disconnect: Connection reset")
        );
    }

    #[test]
    fn a_remote_is_reached_by_an_ssh_that_asks_and_forwards_nothing() {
        let mut remote = Remote { name: "vm".into(), address: "me@host".into(), ..Remote::default() };
        let args = |remote: &Remote| -> Vec<String> {
            let ssh = remote.ssh("work");
            assert_eq!(ssh.get_program(), "ssh");
            ssh.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect()
        };
        assert_eq!(
            args(&remote),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=5",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-o",
                "ClearAllForwardings=yes",
                "--",
                "me@host",
                "nterm-daemon --relay --session work",
            ]
        );
        remote.daemon = Some(r"C:\Program Files\nterm\nterm-daemon.exe".into());
        assert_eq!(
            args(&remote).last().unwrap(),
            r#""C:\Program Files\nterm\nterm-daemon.exe" --relay --session work"#
        );
    }

    #[test]
    fn a_daemon_is_said_to_be_its_user_at_its_machine_or_what_it_said_of_them() {
        assert_eq!(who("ClaudeCode", "WIN11DEV").as_deref(), Some("ClaudeCode@WIN11DEV"));
        assert_eq!(who("", "WIN11DEV").as_deref(), Some("WIN11DEV"));
        assert_eq!(who("ClaudeCode", "").as_deref(), Some("ClaudeCode"));
        // A daemon from before it said: the remote's name is used instead.
        assert_eq!(who("", ""), None);
    }

    #[test]
    fn a_shell_is_started_with_what_nterm_says_in_the_order_it_says_it() {
        let text = |text: &str| Some(text.to_owned());
        let first = vec!["nvim".to_owned(), "my notes;x".to_owned()];
        let mut commands = Commands { usual: text("pwsh.exe"), first: Some(first.clone()) };
        let line = |command: &str, cwd: Option<&str>| SpawnSpec {
            command: command.into(),
            args: Vec::new(),
            cwd: cwd.map(str::to_owned),
        };
        let words = |cwd: Option<&str>| SpawnSpec { command: String::new(), args: first.clone(), cwd: cwd.map(str::to_owned) };
        let spec = |commands: &Commands, command: Option<&str>, cwd: Option<&str>| {
            spawn_spec(None, command.map(str::to_owned), cwd.map(str::to_owned), None, commands)
        };
        // The pane's own command, and its folder.
        assert_eq!(spec(&commands, Some("htop"), Some(r"C:\src")), (line("htop", Some(r"C:\src")), false));
        // Then what nterm was started to run, as the words it is: its
        // daemon writes the line. No folder: the daemon's to say.
        assert_eq!(spec(&commands, None, None), (words(None), true));

        // On another machine it is that first too; then the pane's
        // remote's. This machine's usual command is not that one's, and
        // the remote's folder is said as the window connects, not here.
        let remote = Remote {
            name: "vm".into(),
            address: "vm".into(),
            command: text("bash -l"),
            daemon: None,
            directory: text("~/work"),
            session: None,
            new_roots: Vec::new(),
            new_depth: None,
            clipboard_read: false,
        };
        assert_eq!(spawn_spec(Some(remote.clone()), None, None, None, &commands), (words(None), true));

        // Once it has been asked for: what is configured.
        commands.first = None;
        assert_eq!(spec(&commands, None, None), (line("pwsh.exe", None), false));
        assert_eq!(spawn_spec(Some(remote.clone()), None, None, None, &commands), (line("bash -l", None), false));
        // With nothing said, none: the machine's own shell.
        assert_eq!(spec(&Commands::default(), None, None), (line("", None), false));
        let bare = Remote { command: None, directory: None, ..remote.clone() };
        assert_eq!(spawn_spec(Some(bare), None, None, None, &commands), (line("", None), false));

        // The folder there it was listed with, before the one it was made with.
        let own = spawn_spec(Some(remote.clone()), text("htop"), text("/srv/x"), text("/there"), &commands);
        assert_eq!(own, (line("htop", Some("/there")), false));
        let made = spawn_spec(Some(remote), None, text("/srv/x"), None, &commands);
        assert_eq!(made, (line("bash -l", Some("/srv/x")), false));
    }

    #[test]
    fn a_remote_that_would_say_more_than_it_seems_to_is_refused() {
        let remote = |address: &str, command: Option<&str>, daemon: Option<&str>| Remote {
            name: "x".into(),
            address: address.into(),
            command: command.map(str::to_owned),
            daemon: daemon.map(str::to_owned),
            directory: None,
            session: None,
            ..Remote::default()
        };
        assert!(remote("me@host", Some("pwsh.exe -NoLogo"), Some(r"C:\a b\d.exe")).check().is_ok());
        for bad in [
            remote("", None, None),
            remote("-oProxyCommand=calc", None, None),
            remote("host -oProxyCommand=calc", None, None),
            remote("host\n", None, None),
            remote("host", Some(""), None),
            remote("host", None, Some("")),
            remote("host", None, Some("d.exe\" & calc & \"")),
            remote("host", None, Some("d.exe\ncalc")),
            remote("host", None, Some("/home/$(calc)/nterm-daemon")),
            remote("host", None, Some("/home/`calc`/nterm-daemon")),
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// One test, because there is one connection for the process: it is
    /// made off the calling thread, the sessions are there as soon as it is
    /// and follow what the daemon is told, a lost daemon is noticed, and
    /// connecting again reaches a new one.
    #[test]
    #[cfg(windows)]
    fn connects_follows_the_sessions_and_connects_again() {
        // The daemon binary is built beside the tests' directory.
        let program = std::env::current_exe().unwrap();
        let program = program.parent().unwrap().parent().unwrap().join("nterm-daemon.exe");
        assert!(program.exists(), "build nterm-daemon first: {}", program.display());
        let session = format!("test-client-{}", std::process::id());
        *TARGET.lock().unwrap() = Some((session, program));

        // Once connected, what the daemon holds is known.
        let here = &Place::Here;
        let (daemon, sessions) = (|| daemon(here), || sessions(here));
        assert_eq!(status(here), Status::Idle);
        assert!(sessions().is_none());
        connect(here);
        until("the connection", || (status(here) == Status::Connected).then_some(()));
        let held = sessions().expect("the daemon was started");
        assert!(held.sessions.is_empty());
        let first = daemon().unwrap().number;

        // A shell is started, and the list follows without being asked for.
        let daemon_now = daemon().unwrap();
        // The daemon starts it as it makes a workspace around it, at the
        // size it has where the workspace is said to be shown.
        let _ = &daemon_now;
        let rect = |width: f32, height: f32| nterm_session::arrange::Rect { left: 0.0, top: 0.0, right: width, bottom: height };
        let space = nterm_session::layout::Space {
            cells: nterm_session::arrange::Cells { scale: 1.0, cell_width: 9, cell_height: 18, edge_x: 0, edge_y: 0, padding: 0.0 },
            bounds: rect(720.0, 432.0),
            outer_gap: 0.0,
            inner_gap: 0.0,
            float: rect(360.0, 216.0),
        };
        let make = nterm_session::layout::Change::Make {
            command: "cmd.exe /d /q /k".into(),
            args: Vec::new(),
            note: None,
            cwd: None,
            beside: None,
            mode: Default::default(),
            name: None,
            appearance: None,
            space,
        };
        let maker = window_opened();
        let asked = change_layout(here, maker, "made".into(), make).unwrap();
        assert!(asked.awaited());
        let listed = until("the shell", || sessions().filter(|held| !held.sessions.is_empty()));
        let pane = listed.sessions[0].panes[0].pane;
        assert_eq!(listed.sessions[0].id, "made");
        assert_eq!((listed.sessions[0].panes[0].size.cols, listed.sessions[0].panes[0].size.rows), (80, 24));
        // Nothing shows it, so it is there to take; no other shell is.
        assert!(listed.adopt(pane).is_some());
        assert!(listed.adopt(pane + 1).is_none());
        // A session is shown by a window, and what its daemon says of it
        // is for that window: another window of this program, on the same
        // connection, hears none of it and changes nothing of it.
        {
            use nterm_session::layout::Change;
            let shown = |shown: bool| {
                until("who shows the session", || sessions().filter(|held| held.sessions[0].shown == shown));
            };
            let other = window_opened();
            let made = until("the answer", || Some(layout_changes(here, maker)).filter(|news| !news.is_empty()));
            assert_eq!((made.len(), made[0].session.as_str()), (1, "made"));
            assert!(layout_changes(here, other).is_empty());
            change_layout(here, other, "made".into(), Change::SetName { name: Some("theirs".into()) });
            let refused = until("the refusal", || Some(refusals(here, other)).filter(|refused| !refused.is_empty()));
            assert_eq!(refused.len(), 1);
            assert!(refusals(here, maker).is_empty());
            // One that is left is another's to show. What its daemon said
            // of it for the window that showed it before is that
            // window's still, and none of it the one's that shows it now.
            let show = || Change::Show { note: Some("0:1".into()), space };
            change_layout(here, maker, "made".into(), Change::SetName { name: Some("before".into()) });
            change_layout(here, maker, "made".into(), Change::Leave);
            shown(false);
            change_layout(here, other, "made".into(), show());
            shown(true);
            let theirs = until("the grant", || Some(layout_changes(here, other)).filter(|news| !news.is_empty()));
            assert!(theirs.len() == 1 && theirs[0].taken);
            let before = layout_changes(here, maker);
            assert!(before.len() == 1 && !before[0].taken && before[0].layout.name.as_deref() == Some("before"));
            // It waits again when that window closes: its daemon is told,
            // and nothing it has said for the window is kept.
            window_closed(other);
            shown(false);
            assert!(layout_changes(here, other).is_empty());
            // And so does one a window asks for as it closes, which its
            // daemon lets it show a moment before it hears of that: the
            // first window can show it after, and not until then.
            let closing = window_opened();
            change_layout(here, closing, "made".into(), show());
            window_closed(closing);
            until("the session waiting again", || {
                change_layout(here, maker, "made".into(), show());
                std::thread::sleep(Duration::from_millis(20));
                let granted = layout_changes(here, maker);
                granted.iter().any(|news| news.taken).then_some(())
            });
            shown(true);
            assert!(layout_changes(here, closing).is_empty() && refusals(here, closing).is_empty());
            // What the first asked for while it was not shown was refused.
            let _ = refusals(here, maker);
        }
        // A link that is to take it knows its number, on this connection.
        let take = Start::Adopt(Box::new(listed.adopt(pane).unwrap()));
        let link = Link::prepare(std::ptr::null_mut(), &take, here).unwrap();
        assert_eq!((link.pane_id(), link.lost()), (Some(pane), false));
        // Two that only look at the pane, as two windows' pickers do,
        // are each sent its screen: a look is answered to the one that
        // asked, and one does not take the other's place.
        let looks: Vec<Arc<Link>> = (0..2)
            .map(|_| {
                let shell = listed.adopt(pane).unwrap();
                let size = shell.info.size;
                let look = Link::prepare(std::ptr::null_mut(), &Start::Look(Box::new(shell)), here).unwrap();
                let surface = SurfaceSize {
                    columns: size.cols,
                    rows: size.rows,
                    width_px: 0,
                    height_px: 0,
                    cell_width_px: 0,
                    cell_height_px: 0,
                };
                assert!(!look.layout(surface));
                look
            })
            .collect();
        until("both looks", || looks.iter().all(|look| !look.state.lock().unwrap().looked.is_empty()).then_some(()));

        // A pane of a workspace this window was granted is taken by its
        // number alone, whatever the list has of it. Its link is where
        // the pane's news comes from the moment its terminal is made, and
        // the daemon is told it is ready then: the screen comes.
        let ready = |pane: PaneId| {
            let take = Start::Adopt(Box::new(granted(here, pane).unwrap()));
            let link = Link::prepare(std::ptr::null_mut(), &take, here).unwrap();
            assert_eq!(link.pane_id(), Some(pane));
            link.attach(std::ptr::null_mut());
            link
        };
        let held = |link: &Arc<Link>| {
            daemon_now.panes.lock().unwrap().get(&pane).is_some_and(|held| Arc::ptr_eq(held, link))
        };
        let shown = ready(pane);
        assert!(held(&shown));
        until("its screen", || shown.screened.load(Ordering::Acquire).then_some(()));
        // A pane's screen is its link's, and none of what only looks at
        // the pane: a look is sent what it asked for, by its number.
        for look in &looks {
            look.state.lock().unwrap().looked.clear();
        }
        let after = ready(pane);
        assert!(held(&after) && !held(&shown));
        until("the screen of the link that has it now", || after.screened.load(Ordering::Acquire).then_some(()));
        assert!(looks.iter().all(|look| look.state.lock().unwrap().looked.is_empty()));
        // A link another has taken the place of takes nothing from that
        // one as it goes. And a link that goes says nothing to the
        // daemon: the pane's shell runs, and the pane is sent here still.
        shown.detach();
        assert!(held(&after));
        after.detach();
        assert!(daemon_now.panes.lock().unwrap().is_empty());
        // What comes for a pane before its screen is of before it, and is
        // not given to its link; after the screen it is. A pane the
        // daemon has none of, so that nothing comes for it but this.
        let other: PaneId = pane + 1000;
        let early = Link::prepare(std::ptr::null_mut(), &Start::Adopt(Box::new(granted(here, other).unwrap())), here).unwrap();
        daemon_now.panes.lock().unwrap().insert(other, early.clone());
        let unheard = || UNHEARD.lock().unwrap().get(&(Arc::as_ptr(&daemon_now) as usize, other)).copied().unwrap_or(0);
        to_pane(&daemon_now, Frame::Output { pane: other, bytes: b"early".to_vec() });
        to_pane(&daemon_now, Frame::Resized { pane: other, cols: 10, rows: 5 });
        assert_eq!(unheard(), 2);
        assert!(!early.screened.load(Ordering::Acquire));
        to_pane(&daemon_now, Frame::Screen { pane: other, bytes: Vec::new() });
        assert!(early.screened.load(Ordering::Acquire));
        to_pane(&daemon_now, Frame::Output { pane: other, bytes: b"after".to_vec() });
        to_pane(&daemon_now, Frame::Resized { pane: other, cols: 10, rows: 5 });
        assert_eq!(unheard(), 2);
        // And what comes for a pane with no link goes nowhere.
        daemon_now.panes.lock().unwrap().remove(&other);
        to_pane(&daemon_now, Frame::Output { pane: other, bytes: b"late".to_vec() });
        assert_eq!(unheard(), 3);
        change_layout(here, maker, "made".into(), nterm_session::layout::Change::SetName { name: Some("after the links".into()) });
        let listed_after = until("the list after", || {
            sessions().filter(|held| {
                let layout = held.sessions.first().and_then(|session| session.layout.as_ref());
                layout.and_then(|layout| layout.name.as_deref()) == Some("after the links")
            })
        });
        let info = listed_after.sessions[0].panes.iter().find(|info| info.pane == pane).expect("the pane");
        assert!(info.attached);
        assert!(info.exited.is_none());
        let _ = layout_changes(here, maker);
        for look in &looks {
            look.look_again();
        }
        until("both looks again", || looks.iter().all(|look| !look.state.lock().unwrap().looked.is_empty()).then_some(()));
        // A look is sent what it asked for itself: one looks again, and
        // the other, of the same pane, is sent nothing. What the daemon
        // sends comes in order, so had it sent the other anything, that
        // would be here by now.
        for look in &looks {
            look.state.lock().unwrap().looked.clear();
        }
        looks[1].look_again();
        until("the one that looked again", || (!looks[1].state.lock().unwrap().looked.is_empty()).then_some(()));
        // And once more, so that anything sent the other with the first
        // answer has had an answer come after it.
        let seen = std::mem::take(&mut looks[1].state.lock().unwrap().looked);
        looks[1].look_again();
        until("the one that looked a second time", || (looks[1].state.lock().unwrap().looked == seen).then_some(()));
        assert!(looks[0].state.lock().unwrap().looked.is_empty());
        // And one that has gone takes no more, with the other still: the
        // daemon is asked for it by its number all the same, and what
        // it answers finds nothing looking by that number.
        let Phase::Looking { pane: looked_at, look: gone } = looks[0].state.lock().unwrap().phase else {
            panic!("it looks")
        };
        looks[0].detach();
        daemon_now.control(Control::Peek { pane: looked_at, look: gone });
        looks[1].state.lock().unwrap().looked.clear();
        looks[1].look_again();
        until("the look that is left", || (looks[1].state.lock().unwrap().looked == seen).then_some(()));
        assert!(looks[0].state.lock().unwrap().looked.is_empty());
        assert!(daemon_now.looking.lock().unwrap().len() == 1);
        looks[1].detach();
        assert!(daemon_now.looking.lock().unwrap().is_empty() && daemon_now.panes.lock().unwrap().is_empty());

        // What is asked of the session is done to it, and heard of.
        let name = |name: &str| nterm_session::layout::Change::SetName { name: Some(name.into()) };
        change_layout(here, maker, "made".into(), name("a layout"));
        change_layout(here, maker, "made".into(), name("another"));
        let listed = until("the name", || {
            sessions().filter(|held| {
                let layout = held.sessions.first().and_then(|session| session.layout.as_ref());
                layout.and_then(|layout| layout.name.as_deref()) == Some("another")
            })
        });
        assert_eq!(listed.sessions.len(), 1);

        // The daemon goes away: the connection is lost, and nothing is
        // known of its sessions.
        daemon_now.control(Control::Shutdown);
        // What is asked after that is asked of nobody.
        let unanswered = change_layout(here, maker, "two".into(), nterm_session::layout::Change::SetName { name: None });
        until("the loss", || (status(here) == Status::Lost).then_some(()));
        assert!(unanswered.is_some_and(|asked| !asked.awaited()));
        // The link was that connection's, and is lost with it.
        until("the link to hear", || link.lost().then_some(()));
        assert!(daemon().is_none());
        assert!(sessions().is_none());
        // And what was asked of it will not be answered.
        assert!(!asked.awaited());

        // Connecting again starts a new daemon, which holds nothing.
        connect(here);
        until("the new connection", || daemon().map(|_| ()));
        assert_ne!(daemon().unwrap().number, first);
        let held = sessions().unwrap();
        assert!(held.sessions.is_empty());
        // Its requests are numbered from one again, and are not the lost
        // connection's for that.
        let again = change_layout(here, maker, "none".into(), nterm_session::layout::Change::SetName { name: None }).unwrap();
        assert_eq!(again.request, asked.request);
        assert_ne!(again, asked);
        assert!(again.awaited() && !asked.awaited());
        // The link is no more this connection's than it was.
        assert!(link.lost());
        // Nor is the shell there for another to take as the old listing has it.
        let stale = Start::Adopt(Box::new(listed.adopt(pane).unwrap()));
        assert!(Link::prepare(std::ptr::null_mut(), &stale, here).is_err());

        // Leaving waits for the queue to be written.
        daemon().unwrap().control(Control::Shutdown);
        flush();
        until("the end", || daemon().is_none().then_some(()));
        *TARGET.lock().unwrap() = None;
    }
}

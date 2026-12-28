//! Drives the real daemon binary over its pipe, as a UI would.
//!
//! What is typed in a pane, and the programs a picker runs, are written for
//! `cmd.exe` on Windows and for `sh` elsewhere: see `os!`.

use nfm_copy_mode::copy_mode::{CellPosition, CellRange};
use nfm_copy_mode::keys::{self, Key, Modifiers};
use nterm_session::{
    GHOSTTY_REVISION,
    copying::{Copying, Found, Mark, Said, Search, Selects, Shown, Start},
    held::Part,
    input::{Button, Input, Mods, Mouse, MouseAct, Picture},
    lines::{self, Text},
    pipe::{self, Connection, Writer},
    relay,
    protocol::{
        Control, CopyLists, Frame, PROTOCOL_VERSION, PaneId, PaneInfo, PickerSaid, PreviewKind, SessionInfo, Size,
        TerminalSettings,
    },
    screen::{Change, Piece, Screen},
};
use std::{
    io::Write,
    path::Path,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const DAEMON: &str = env!("CARGO_BIN_EXE_nterm-daemon");
const WAIT: Duration = Duration::from_secs(20);

fn size(cols: u16, rows: u16) -> Size {
    Size { cols, rows, cell_width: 9, cell_height: 18 }
}

/// The text of a row, without the blank at its end.
fn row_text(line: &lines::Line) -> String {
    let mut row = String::new();
    for span in &line.spans {
        match &span.text {
            Text::Narrow(text) | Text::Wide(text) | Text::Cluster { text, .. } => row += text,
            Text::Blank(cells) => row.extend(std::iter::repeat_n(' ', usize::from(*cells))),
            Text::Filler => {}
        }
    }
    row.truncate(row.trim_end().len());
    row
}

/// The one pane a change's answer tells of, if it tells of one.
fn one(panes: &[PaneInfo]) -> Option<PaneInfo> {
    // Every pane of the session is told of each time, and a pane is
    // numbered after every pane there was before it.
    panes.iter().max_by_key(|info| info.pane).cloned()
}

/// Where a UI shows a workspace whose one pane is `size`, and a float of
/// it is too: nothing is kept clear, and there are no gaps.
fn space(size: Size) -> nterm_session::layout::Space {
    use nterm_session::arrange::{Cells, Rect};
    let all = Rect {
        left: 0.0,
        top: 0.0,
        right: (size.cols as u32 * size.cell_width) as f32,
        bottom: (size.rows as u32 * size.cell_height) as f32,
    };
    let cells =
        Cells { scale: 1.0, cell_width: size.cell_width, cell_height: size.cell_height, edge_x: 0, edge_y: 0, padding: 0.0 };
    nterm_session::layout::Space { cells, bounds: all, outer_gap: 0.0, inner_gap: 0.0, float: all }
}

/// What `Ui::started` calls the workspace it has a shell's pane made in.
const OWN: &str = "its own ";

/// The one of two that is for this platform: for `cmd.exe`, or for `sh`.
macro_rules! os {
    ($windows:expr, $unix:expr $(,)?) => {
        if cfg!(windows) { $windows } else { $unix }
    };
}

/// What a test's panes run: a shell whose prompt is `> `, that runs what it
/// is typed and shows what it runs.
const SHELL: &str = os!("cmd.exe /d /q /k prompt $G$S", "PS1='> ' exec /bin/sh");

/// What is typed for a line in which `^` stands for what the shell leaves out:
/// what it prints is then not what was typed.
fn typed(line: &str) -> String {
    line.replace('^', os!("^", "\\"))
}

/// A path under a folder as this platform writes it, given with `/`.
fn native(path: &str) -> String {
    path.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// The programs a file of pickers runs, written for `cmd.exe`, as they are
/// run where there is none: the same output.
fn lua_programs(text: &str) -> String {
    if cfg!(windows) {
        return text.to_owned();
    }
    [
        (r#""cmd.exe", "/c", "echo", "{word}""#, r#""echo", "{word}""#),
        (r#""cmd.exe", "/c", "echo", params.word"#, r#""echo", params.word"#),
        (r#""cmd.exe", "/c", "ping -n 30 127.0.0.1 > nul""#, r#""sleep", "30""#),
        (r#""cmd.exe", "/c", "type", "rows.txt""#, r#""cat", "rows.txt""#),
        (r#""cmd.exe", "/c", "ver""#, r#""uname""#),
    ]
    .into_iter()
    .fold(text.to_owned(), |text, (windows, unix)| text.replace(windows, unix))
}

/// With `NTERM_TEST_RELAY=1`, every UI in every test here reaches its daemon
/// through a relay, so the whole suite says whether a relay carries all that
/// the pipe does. Without it, one test does (`a_ui_through_a_relay`).
///
/// With `NTERM_TEST_RELAY_VIA` as well, the relay is run by that command, as
/// a UI on another machine would run it: `ssh -T -o BatchMode=yes HOST`,
/// where HOST is this machine and this account, reached with no password.
fn relayed() -> bool {
    std::env::var_os("NTERM_TEST_RELAY").is_some_and(|value| value == "1")
}

/// The relay to a session's daemon: this build's, run here or by the
/// command in `NTERM_TEST_RELAY_VIA`.
fn relay_command(session: &str) -> std::process::Command {
    let via = std::env::var("NTERM_TEST_RELAY_VIA").unwrap_or_default();
    let mut via = via.split_whitespace();
    let Some(program) = via.next() else {
        let mut relay = std::process::Command::new(DAEMON);
        relay.args(["--relay", "--session", session]);
        return relay;
    };
    let mut relay = std::process::Command::new(program);
    let quote = if cfg!(windows) { '"' } else { '\'' };
    relay.args(via).arg(format!("{quote}{DAEMON}{quote} --relay --session {session}"));
    relay
}

/// A session name no other test or run uses.
fn session(test: &str) -> String {
    format!("test-{test}-{}", std::process::id())
}

/// The pseudoconsole nterm ships, when this checkout has built it. It hands
/// a program's queries to the terminal; the system's answers some itself.
fn sidecar() -> Option<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/bin/conpty.dll");
    path.exists().then(|| path.to_str().unwrap().to_owned())
}

/// Start a daemon for the session with the chosen pseudoconsole and wait
/// until it serves.
fn start(session: &str, conpty: Option<&str>) -> std::process::Child {
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", session]);
    match conpty {
        Some(path) => command.env("NTERM_CONPTY_DLL", path),
        None => command.env_remove("NTERM_CONPTY_DLL"),
    };
    let child = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}

/// Both pseudoconsoles, the shipped one only where it exists.
fn each_conpty(test: &str, run: impl Fn(&str)) {
    // Each run ends by telling its daemon to shut down.
    let system = session(&format!("{test}-system"));
    let mut daemon = start(&system, None);
    run(&system);
    assert!(daemon.wait().unwrap().success());
    match sidecar() {
        Some(path) => {
            let shipped = session(&format!("{test}-shipped"));
            let mut daemon = start(&shipped, Some(&path));
            run(&shipped);
            assert!(daemon.wait().unwrap().success());
        }
        None if cfg!(windows) => {
            eprintln!("{test}: out/bin/conpty.dll is not built; ran with the system's only")
        }
        // A pseudoterminal is the only one.
        None => {}
    }
}

/// A UI: one connection, with what the daemon sends arriving on a channel.
thread_local! {
    static DIRECTORY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

struct Ui {
    connection: Connection,
    writer: Writer,
    frames: Receiver<Frame>,
    welcome: Control,
    /// The pane this UI shows, and its copy of the screen: see `show`.
    shown: Option<(PaneId, Screen)>,
    /// What it watches that pane by.
    watch: u32,
    /// The last number that it watched a pane by.
    numbered: u32,
    /// The sessions as the daemon last gave them.
    sessions: Option<Vec<SessionInfo>>,
    /// The workspace `started` had each pane made in.
    own: std::collections::HashMap<PaneId, String>,
    /// The number this UI was last told of each session with: see
    /// `absorb`.
    told: std::collections::HashMap<String, u64>,
    /// What this UI was first told with each pane no longer starting:
    /// the layout and its panes. See `ran`.
    run: std::collections::HashMap<PaneId, (nterm_session::layout::Workspace, Vec<PaneInfo>)>,
    /// The pieces of pictures it was sent, none of them answered.
    pieces: std::collections::VecDeque<Piece>,
    /// What came for those that watch a pane, by their number, until they take
    /// it.
    unseen: std::collections::VecDeque<(u32, Vec<u8>)>,
    /// The pixels it was told are gone.
    gone: Vec<u64>,
}

impl Ui {
    /// Connect as nterm does: the daemon is started if the session has none.
    /// Through a relay when every test is asked to (see `relayed`).
    fn connect(session: &str) -> Self {
        if relayed() {
            return Self::through_relay(session);
        }
        Self::over(pipe::connect_or_start(session, Path::new(DAEMON)).expect("connect"))
    }

    /// Connect as a UI on another machine does: through `nterm-daemon
    /// --relay`, whose input and output stand for the pipe.
    fn through_relay(session: &str) -> Self {
        Self::over(relay::connect(&mut relay_command(session)).expect("connect through a relay"))
    }

    /// Where a UI connected from this thread next says its shells start
    /// when nothing else does: see `Control::Hello`.
    fn starting_in(directory: &str) {
        DIRECTORY.with(|said| *said.borrow_mut() = Some(directory.to_owned()));
    }

    fn over(connection: Connection) -> Self {
        let mut reader = connection.reader().unwrap();
        let (tx, frames) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(frame) = Frame::read(&mut reader) {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        let mut ui = Self {
            writer: connection.writer().unwrap(),
            connection,
            frames,
            welcome: Control::Unknown,
            shown: None,
            watch: 0,
            numbered: 1000,
            sessions: None,
            own: Default::default(),
            told: Default::default(),
            run: Default::default(),
            pieces: Default::default(),
            unseen: Default::default(),
            gone: Vec::new(),
        };
        ui.send(Control::Hello {
            protocol: PROTOCOL_VERSION,
            ghostty: GHOSTTY_REVISION.into(),
            command: None,
            directory: DIRECTORY.with(|said| said.borrow().clone()),
        });
        ui.welcome = ui.control(|control| matches!(control, Control::Welcome { .. }));
        ui
    }

    fn send(&mut self, control: Control) {
        Frame::Control(control).write(&mut self.writer).expect("send");
    }

    fn input(&mut self, pane: PaneId, text: &str) {
        self.done(pane, Input::Type(text.to_owned()));
    }

    fn done(&mut self, pane: PaneId, input: Input) {
        Frame::Done { pane, bytes: input.encode() }.write(&mut self.writer).unwrap();
    }

    /// Take the pane, as the UI that shows its workspace, and watch it: the
    /// copy of its screen is kept up to date by whatever reads frames.
    fn show(&mut self, pane: PaneId) {
        if let Some((pane, _)) = self.shown.replace((pane, Screen::blank())) {
            self.send(Control::Unwatch { pane, watch: self.watch });
        }
        self.watch = self.number();
        self.send(Control::Ready { pane });
        let number = self.watch;
        self.send(Control::Watch { pane, watch: number, copy: true });
        self.frame(|frame| matches!(frame, Frame::Changed { watch, .. } if *watch == number));
    }

    /// A number to watch a pane by, each time another, as in a window: what was sent by
    /// the last and is still on its way is no change to a new copy.
    fn number(&mut self) -> u32 {
        self.numbered += 1;
        self.numbered
    }

    /// The rows of the pane this UI shows, one line per row.
    fn text(&self) -> String {
        self.shown.iter().flat_map(|(_, screen)| &screen.page.lines).map(|line| row_text(line) + "\n").collect()
    }

    /// Keep what this UI knows up to date with a frame, as a window would.
    fn absorb(&mut self, frame: &Frame) {
        match frame {
            Frame::Changed { watch, bytes } if *watch == self.watch => {
                let (pane, copy) = self.shown.as_mut().expect("a pane that is shown");
                copy.take(Change::decode(bytes).unwrap()).unwrap();
                let pane = *pane;
                self.send(Control::Took { pane, watch: self.watch });
            }
            Frame::Control(Control::Sessions { sessions }) => {
                self.sessions = Some(sessions.clone());
            }
            // What is said of a session comes in the order it was
            // changed, each change counted: the count goes up. And each
            // is the whole of it: every pane told of is one of the
            // layout it is told with.
            Frame::Control(Control::LayoutChanged { session, changes, layout, panes, .. }) => {
                // One made by a name a workspace that has gone had is
                // another, counted from nothing: a test makes such, and a
                // window names each as no other was named.
                if *changes == 0 {
                    self.told.remove(session);
                }
                let last = self.told.insert(session.clone(), *changes);
                assert!(last.is_none_or(|last| last < *changes), "{session} was told of with {changes} after {last:?}");
                assert!(panes.iter().all(|info| layout.contains(info.pane)), "{panes:?} of {layout:?}");
                for info in panes.iter().filter(|info| !info.starting) {
                    self.run.entry(info.pane).or_insert_with(|| (layout.clone(), panes.clone()));
                }
            }
            Frame::Picture { bytes, .. } => self.pieces.push_back(Piece::decode(bytes).unwrap()),
            Frame::Changed { watch, bytes } => self.unseen.push_back((*watch, bytes.clone())),
            Frame::Control(Control::PicturesGone { pixels, .. }) => self.gone.extend(pixels),
            _ => {}
        }
    }

    /// The next frame that `wanted` accepts. Everything before it is applied
    /// and otherwise dropped.
    fn frame(&mut self, mut wanted: impl FnMut(&Frame) -> bool) -> Frame {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let frame = self.frames.recv_timeout(left).expect("the daemon went quiet");
            self.absorb(&frame);
            if wanted(&frame) {
                return frame;
            }
        }
    }

    /// What differs between the copy of the screen, once nothing more comes for
    /// it, and the whole screen as one that starts to watch is sent it.
    fn differs_from_daemon(&mut self) -> Option<String> {
        let (pane, _) = self.shown.as_ref()?;
        let shown = |screen: &Screen| {
            let page = &screen.page;
            (page.columns, page.rows, page.cursor.at, page.lines.iter().map(row_text).collect::<Vec<_>>())
        };
        let (pane, deadline) = (*pane, Instant::now() + Duration::from_secs(5));
        loop {
            let watch = self.number();
            let mut whole = Watched::new(self, pane, watch);
            whole.next(self, true);
            self.send(Control::Unwatch { pane, watch });
            let (theirs, ours) = (shown(&whole.copy), shown(&self.shown.as_ref()?.1));
            if theirs == ours {
                return None;
            }
            if Instant::now() > deadline {
                return Some(format!("the daemon has {theirs:?}, and the copy is {ours:?}"));
            }
        }
    }

    /// The next control that `wanted` accepts.
    fn control(&mut self, mut wanted: impl FnMut(&Control) -> bool) -> Control {
        match self.frame(|frame| matches!(frame, Frame::Control(control) if wanted(control))) {
            Frame::Control(control) => control,
            _ => unreachable!(),
        }
    }

    /// Read until the text of the shown pane satisfies `done`.
    fn until_text(&mut self, what: &str, mut done: impl FnMut(&str) -> bool) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = self.text();
            if done(&text) {
                return text;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(frame) => self.absorb(&frame),
                Err(_) => panic!("never saw {what}; the screen is:\n{text}"),
            }
        }
    }

    fn until_size(&mut self, cols: u16, rows: u16) {
        while !self.shown.as_ref().is_some_and(|(_, screen)| (screen.page.columns, screen.page.rows) == (cols, rows)) {
            let number = self.watch;
            self.frame(|frame| matches!(frame, Frame::Changed { watch, .. } if *watch == number));
        }
    }

    /// The sessions, once the daemon has given them as `wanted` has them.
    fn sessions(&mut self, what: &str, wanted: impl Fn(&[SessionInfo]) -> bool) -> Vec<SessionInfo> {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(sessions) = self.sessions.as_ref().filter(|sessions| wanted(sessions)) {
                return sessions.clone();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(frame) => self.absorb(&frame),
                Err(_) => panic!("never told of {what}; the sessions are {:#?}", self.sessions),
            }
        }
    }

    /// Have a shell started at `size`, as a UI does: it says where a
    /// workspace is shown, with room for one pane of that size, and asks
    /// for the workspace to be made around the shell. The workspace is
    /// the shell's own. Returns the pane as it runs, or what the daemon
    /// refused with.
    fn started(
        &mut self,
        request: u32,
        command: &str,
        cwd: Option<&str>,
        beside: Option<PaneId>,
        size: Size,
    ) -> Result<PaneInfo, Control> {
        let name = self.start(request, command, cwd, beside, size);
        let answer = self.control(|c| match c {
            Control::LayoutChanged { request: r, .. } | Control::Error { request: r, .. } => *r == Some(request),
            _ => false,
        });
        match answer {
            Control::LayoutChanged { panes, .. } if panes.len() == 1 => {
                let info = one(&panes).expect("the one pane");
                // The workspace is there with its pane, which is starting.
                assert!(info.starting && info.pid == 0 && info.failed.is_none(), "{info:?}");
                self.own.insert(info.pane, name.clone());
                // As it runs; or why it does not, as the daemon would say
                // of what it refused: the pane is there still, and says it.
                self.ran(info).map_err(|message| Control::Error { request: Some(request), message, session: Some(name), window: Some(0) })
            }
            other => Err(other),
        }
    }

    /// Ask as `started` does, and wait for nothing: the workspace asked
    /// for, which is the shell's own.
    fn start(&mut self, request: u32, command: &str, cwd: Option<&str>, beside: Option<PaneId>, size: Size) -> String {
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = format!("{OWN}{}", MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let change = nterm_session::layout::Change::Make {
            panes: vec![nterm_session::layout::Start { command: Some(command.into()), cwd: cwd.map(Into::into), beside }],
            mode: Default::default(),
            name: None,
            appearance: None,
            space: space(size),
        };
        self.send(Control::LayoutChange { request, session: name.clone(), change, window: 0 });
        name
    }

    /// Have pane `pane`, which `started` started, be `size`, as a UI does:
    /// it says its workspace is shown where one pane has that size.
    fn resize(&mut self, pane: PaneId, size: Size) {
        let session = self.own[&pane].clone();
        self.send(Control::Space { session, space: space(size), window: 0 });
    }

    /// Make workspace `name` as a window does: ask for it with one pane
    /// of `SHELL`, which is given with the group its tiled panes are, and
    /// say where it is shown.
    fn workspace(&mut self, name: &str, size: Size) -> (PaneId, nterm_session::layout::GroupId) {
        use nterm_session::layout::Change;
        let make = Change::Make {
            panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), cwd: None, beside: None }],
            mode: Default::default(),
            name: None,
            appearance: None,
            space: space(size),
        };
        let (pane, layout) = self.made(name, make);
        (pane, layout.tiled.id)
    }
    /// Ask for `change`, which adds a pane to workspace `name`: the pane.
    fn added(&mut self, name: &str, change: nterm_session::layout::Change) -> PaneId {
        self.made(name, change).0
    }
    /// Ask for `change`, which adds a pane to workspace `name`: the pane,
    /// and how the workspace is laid out with it.
    fn made(&mut self, name: &str, change: nterm_session::layout::Change) -> (PaneId, nterm_session::layout::Workspace) {
        self.send(Control::LayoutChange { request: 900, session: name.into(), change, window: 0 });
        let answer = self.control(|c| match c {
            Control::LayoutChanged { request: r, .. } | Control::Error { request: r, .. } => *r == Some(900),
            _ => false,
        });
        let Control::LayoutChanged { panes, layout, .. } = answer else { panic!("no pane was added: {answer:?}") };
        let info = one(&panes).unwrap_or_else(|| panic!("no pane was added: {panes:?}"));
        self.own.insert(info.pane, name.into());
        let info = self.ran(info).unwrap_or_else(|why| panic!("its shell was not started: {why}"));
        (info.pane, layout)
    }
    /// Ask for `change`, which adds a pane to workspace `name` whose
    /// shell cannot be started: the pane is there all the same, and says
    /// why, which is what this gives. It is closed then, as its user
    /// closes it, and its workspace goes with it if it was all of it.
    fn fails(&mut self, name: &str, change: nterm_session::layout::Change) -> String {
        use nterm_session::layout::Change;
        let answer = self.asked(name, change);
        let Control::LayoutChanged { panes, .. } = answer else { panic!("no pane was added: {answer:?}") };
        // Whichever of the panes it added: the others' shells run.
        assert!(panes.iter().any(|info| info.starting), "{panes:?}");
        let news = self.control(|c| match c {
            Control::LayoutChanged { request: None, panes, .. } => panes.iter().any(|info| info.failed.is_some()),
            _ => false,
        });
        let Control::LayoutChanged { panes: said, .. } = news else { unreachable!() };
        let info = said.into_iter().find(|info| info.failed.is_some()).expect("the pane that says why");
        assert!(panes.iter().any(|added| added.pane == info.pane) && !info.starting && info.pid == 0, "{info:?}");
        let why = info.failed.clone().expect("why");
        // It is listed with its workspace, as it says it is.
        let pane = info.pane;
        let failed = |told: &[SessionInfo]| told.iter().any(|told| told.panes.iter().any(|info| info.pane == pane && info.failed.is_some()));
        self.sessions("the pane with no shell", failed);
        self.send(Control::LayoutChange { request: 905, session: name.into(), change: Change::Close { pane }, window: 0 });
        let closed = self.control(|c| matches!(c, Control::LayoutChanged { request: Some(905), .. } | Control::Error { request: Some(905), .. }));
        assert!(matches!(&closed, Control::LayoutChanged { layout, .. } if !layout.contains(pane)), "{closed:?}");
        why
    }
    /// Pane `told`, which a change added, as its shell runs: it is in
    /// its workspace from when it is asked for, starting, and the window
    /// that shows the workspace is told again once the shell runs, or why
    /// it could not be started. One with no shell to start is as it was
    /// told of.
    fn ran(&mut self, told: PaneInfo) -> Result<PaneInfo, String> {
        if !told.starting {
            return Ok(told);
        }
        let pane = told.pane;
        // Told already, with another pane's news, or yet to be: the
        // shells of panes asked for together start together, and each
        // time a workspace is told of it is the whole of it.
        if !self.run.contains_key(&pane) {
            self.control(|c| match c {
                Control::LayoutChanged { panes, .. } => panes.iter().any(|info| info.pane == pane && !info.starting),
                _ => false,
            });
        }
        let (layout, panes) = self.run[&pane].clone();
        // It is a pane of the layout it is told of with, among the rest.
        assert!(layout.contains(pane), "{layout:?}");
        assert_eq!(panes.iter().map(|info| info.pane).collect::<Vec<_>>(), layout.members());
        let info = panes.into_iter().find(|info| info.pane == pane).expect("the pane");
        match info.failed.clone() {
            Some(why) => {
                // It has no shell, and says what it was to be.
                assert_eq!((info.pid, &info.command, info.exited), (0, &told.command, None));
                Err(why)
            }
            None => {
                assert_ne!(info.pid, 0);
                Ok(info)
            }
        }
    }
    /// Ask for `change` to workspace `name`: what the daemon answers.
    fn asked(&mut self, name: &str, change: nterm_session::layout::Change) -> Control {
        self.send(Control::LayoutChange { request: 901, session: name.into(), change, window: 0 });
        self.control(|c| match c {
            Control::LayoutChanged { request: r, .. } | Control::Error { request: r, .. } => *r == Some(901),
            _ => false,
        })
    }
    /// Ask to show the workspace pane `pane` is in, as a window does
    /// before it shows a pane of one that waits. Whether the daemon lets it.
    fn take(&mut self, pane: PaneId) -> bool {
        let has = |told: &SessionInfo| told.panes.iter().any(|info| info.pane == pane);
        let told = self.sessions("the pane's workspace", |told| told.iter().any(has));
        let of = told.iter().find(|told| has(told)).expect("the workspace");
        // Where its one pane is the size the pane is.
        let size = of.panes.iter().find(|info| info.pane == pane).expect("the pane").size;
        self.take_at(pane, size)
    }
    /// Ask to show the workspace pane `pane` is in, where its one pane
    /// is `size`: a pane is the size its workspace is shown at.
    fn take_at(&mut self, pane: PaneId, size: Size) -> bool {
        let has = |told: &SessionInfo| told.panes.iter().any(|info| info.pane == pane);
        let told = self.sessions("the pane's workspace", |told| told.iter().any(has));
        let name = told.iter().find(|told| has(told)).expect("the workspace").id.clone();
        self.own.insert(pane, name.clone());
        let show = nterm_session::layout::Change::Show { space: space(size) };
        match self.asked(&name, show) {
            // A take's answer says every pane of what it shows.
            Control::LayoutChanged { layout, panes, .. } => {
                assert_eq!(panes.iter().map(|info| info.pane).collect::<Vec<_>>(), layout.members());
                true
            }
            _ => false,
        }
    }
    /// Ask for `change` to the workspace pane `pane` is in, and wait for
    /// no answer: what is waited for next may come before it.
    fn change(&mut self, pane: PaneId, change: nterm_session::layout::Change) {
        let name = self.own[&pane].clone();
        self.send(Control::LayoutChange { request: 902, session: name, change, window: 0 });
    }
    /// Ask for pane `pane` to be closed, as the window that shows its
    /// workspace does.
    fn close(&mut self, pane: PaneId) {
        self.change(pane, nterm_session::layout::Change::Close { pane });
    }
    /// Show the workspace pane `pane` is in no more.
    fn leave(&mut self, pane: PaneId) {
        let name = self.own[&pane].clone();
        let answer = self.asked(&name, nterm_session::layout::Change::Leave);
        assert!(matches!(answer, Control::LayoutChanged { .. }), "{answer:?}");
    }
    fn spawn(&mut self, command: &str, size: Size) -> PaneInfo {
        self.started(1, command, None, None, size).unwrap_or_else(|other| panic!("spawn failed: {other:?}"))
    }

    fn panes(&mut self) -> Vec<PaneInfo> {
        self.send(Control::List { request: 7 });
        match self.control(|c| matches!(c, Control::Panes { .. })) {
            Control::Panes { panes, .. } => panes,
            _ => unreachable!(),
        }
    }

    /// The pane's screen as the daemon has it, shown or not, once `done` says it
    /// has what is waited for.
    fn until_shown(&mut self, pane: PaneId, what: &str, done: impl Fn(&str) -> bool) -> String {
        let watch = self.number();
        let mut watched = Watched::new(self, pane, watch);
        watched.until(self, what, |watched| done(&watched.text()));
        self.send(Control::Unwatch { pane, watch });
        watched.text()
    }

    /// Wait until the daemon has pane `pane` no more.
    fn until_gone(&mut self, pane: PaneId) {
        let deadline = Instant::now() + WAIT;
        while self.panes().iter().any(|listed| listed.pane == pane) {
            assert!(Instant::now() < deadline, "pane {pane} never went");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Have the daemon end, and see it go. A UI that went as soon as it
    /// had asked could be written to first: the daemon then finds it gone
    /// and reads no more of what it sent.
    fn shutdown(mut self) {
        self.send(Control::Shutdown);
        let deadline = Instant::now() + WAIT;
        while self.frames.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok() {}
    }
}

/// A test that fails does not reach where it ends its daemon: the daemon
/// is ended for it. A UI that only goes leaves its daemon as it is.
impl Drop for Ui {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = Frame::Control(Control::Shutdown).write(&mut self.writer);
        }
    }
}

fn daemon_pid(ui: &Ui) -> u32 {
    match &ui.welcome {
        Control::Welcome { pid, .. } => *pid,
        other => panic!("not a welcome: {other:?}"),
    }
}

#[test]
fn spawn_type_resize_disconnect_reconnect_history() {
    each_conpty("lifecycle", lifecycle);
}

fn lifecycle(session: &str) {
    let session = session.to_owned();
    let mut ui = Ui::connect(&session);
    let Control::Welcome { protocol, ghostty, pid, session: named, files, machine, user, nterm } =
        ui.welcome.clone()
    else {
        panic!("no welcome");
    };
    // The commit it was built from, which is this test's.
    assert_eq!(nterm, nterm_session::REVISION);
    assert!(files, "the daemon says it keeps files");
    // And where it is: this machine, as this user, here or through a relay.
    if cfg!(windows) {
        assert_eq!(machine, std::env::var("COMPUTERNAME").unwrap());
        assert_eq!(user, std::env::var("USERNAME").unwrap());
    } else {
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        assert_eq!(machine, host.trim());
        assert_eq!(user, std::env::var("USER").unwrap());
    }
    assert_eq!((protocol, ghostty.as_str(), named.as_str()), (PROTOCOL_VERSION, GHOSTTY_REVISION, session.as_str()));
    // Through a relay the peer is the relay, which is not the daemon.
    assert_eq!(pid == ui.connection.peer_pid(), !ui.connection.relayed());

    ui.send(Control::Settings {
        settings: TerminalSettings { scrollback_bytes: Some(1 << 26), ..Default::default() },
    });
    let pane = ui.spawn(SHELL, size(80, 24));
    assert_ne!(pane.pid, 0);
    assert_ne!(pane.creation_time, 0);
    assert_eq!(pane.exited, None);

    // Ready for its screen, then type.
    ui.show(pane.pane);
    ui.prompt();
    ui.input(pane.pane, "echo first-marker\r");
    ui.until_text("the echoed line", |text| text.contains("\nfirst-marker"));

    // Resize: the screen has another size, and the shell sees the new width.
    ui.resize(pane.pane, size(100, 30));
    ui.until_size(100, 30);
    ui.prompt();
    ui.input(pane.pane, os!("mode con\r", "stty size\r"));
    ui.until_text("the new width", |text| {
        text.lines().any(|line| {
            let line = line.trim_end();
            os!(line.contains("Columns:") && line.ends_with("100"), line == "30 100")
        })
    });
    assert_eq!(ui.panes()[0].size, size(100, 30));

    // Leave. The shell keeps running and keeps being parsed.
    ui.prompt();
    ui.input(
        pane.pane,
        os!(
            "for /l %i in (1,1,300) do @echo while-away-%i\r",
            "i=1; while [ $i -le 300 ]; do echo while-away-$i; i=$((i+1)); done\r",
        ),
    );
    ui.connection.close();
    drop(ui);

    let mut ui = Ui::connect(&session);
    assert_eq!(daemon_pid(&ui), pid, "the same daemon");
    let panes = ui.panes();
    assert_eq!(panes.len(), 1);
    assert_eq!((panes[0].pid, panes[0].creation_time), (pane.pid, pane.creation_time));

    // The loop ends though nobody was attached.
    ui.until_shown(pane.pane, "the end of the loop", |text| text.contains("\nwhile-away-300"));

    // Its workspace waits, with nothing showing it, and is taken.
    // Shown at another size, which its pane is then.
    assert!(ui.take_at(pane.pane, size(90, 20)));
    ui.show(pane.pane);
    ui.until_size(90, 20);
    ui.until_text("the end of the loop", |text| text.contains("while-away-300"));
    ui.prompt();
    // The whole history is there.
    ui.done(pane.pane, Input::Copying(Copying::Open { number: 1, size: [90, 20] }));
    ui.done(pane.pane, Input::Copying(Copying::Start(Start { number: 1, wheel: false, padding: 0, words: Vec::new() })));
    for text in ["first-marker", "while-away-1"] {
        for search in [
            Search::Open { backward: false },
            Search::Query { text: format!("^{text}$"), regex: true },
            Search::Accept,
        ] {
            ui.done(pane.pane, Input::Copying(Copying::Search(search)));
        }
        ui.until_text("a row of the history", |shown| shown.lines().any(|line| line.trim_end() == text));
    }
    ui.done(pane.pane, Input::Copying(Copying::Close));
    ui.input(pane.pane, "echo after-reattach\r");
    ui.until_text("output after reattach", |text| text.contains("\nafter-reattach"));

    // The shell ending is reported with its exit code, and the pane goes
    // from its workspace and from the daemon: nobody has to close it.
    ui.input(pane.pane, "exit 7\r");
    let exited = ui.control(|c| matches!(c, Control::Exited { .. }));
    assert_eq!(exited, Control::Exited { pane: pane.pane, code: 7 });
    ui.until_gone(pane.pane);
    assert!(ui.panes().is_empty());
    ui.shutdown();
}

#[test]
fn a_ui_through_a_relay() {
    let session = session("ui-relay");
    // The relay starts the daemon, as a UI at the pipe would.
    let mut ui = Ui::through_relay(&session);
    assert!(ui.connection.relayed());
    let pid = daemon_pid(&ui);
    assert_ne!(pid, ui.connection.peer_pid(), "the peer is the relay");

    let pane = ui.spawn(SHELL, size(80, 24));
    ui.show(pane.pane);
    ui.prompt();
    ui.input(pane.pane, "echo through-the-relay\r");
    ui.until_text("the echoed line", |text| text.contains("\nthrough-the-relay"));
    ui.until_shown(pane.pane, "it to one more that watches", |text| text.contains("\nthrough-the-relay"));

    // The UI goes: the relay goes with it, and the daemon and shell stay.
    let relay = ui.connection.peer_pid();
    ui.connection.close();
    drop(ui);
    let deadline = Instant::now() + WAIT;
    while running(relay) {
        assert!(Instant::now() < deadline, "the relay outlived its UI");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The relay said how it began and how it ended, in its own log. Through
    // ssh, the process here is ssh, and the relay is on the other side.
    if std::env::var_os("NTERM_TEST_RELAY_VIA").is_none() {
        let relayed = std::fs::read_to_string(
            nterm_daemon::log::directory().join(format!("relay-{session}.log")),
        )
        .unwrap_or_default();
        let lines: Vec<&str> = relayed.lines().filter(|line| line.contains(&format!(" {relay} "))).collect();
        assert_eq!(lines.len(), 2, "{relayed}");
        assert!(
            lines[0].ends_with(&format!("relaying to daemon pid {pid}; started the session's daemon")),
            "{relayed}"
        );
        assert!(lines[1].contains(": ended after "), "{relayed}");
        assert!(lines[1].contains(": its input ended: the SSH session closed it; "), "{relayed}");
        assert!(lines[1].contains(" in, ") && lines[1].contains(" out; last input "), "{relayed}");
        // And the daemon, why the relay was gone.
        let gone = format!("(pid {relay}) gone after ");
        let log = logged(&session, "that the relay went", |log| log.contains(&gone));
        let line = log.lines().find(|line| line.contains(&gone)).unwrap();
        assert!(line.ends_with(": it closed the connection"), "{line}");
    }

    // At the pipe, the same daemon still has the pane.
    let mut ui = Ui::over(pipe::connect(&session).expect("the daemon is still there"));
    assert_eq!(daemon_pid(&ui), pid, "the same daemon");
    let panes = ui.panes();
    assert_eq!(panes.len(), 1);
    assert_eq!((panes[0].pid, panes[0].exited), (pane.pid, None));
    ui.shutdown();
}

#[test]
fn a_file_sent_is_kept_and_its_path_said() {
    let session = session("files");
    let mut ui = Ui::connect(&session);
    // Large enough to take many reads, through a relay as well.
    let bytes: Vec<u8> = (0..3_000_000u32).map(|n| (n * 7 % 251) as u8).collect();
    Frame::File { request: 5, extension: "png".into(), bytes: bytes.clone() }.write(&mut ui.writer).unwrap();
    let Control::FileKept { request, path } = ui.control(|c| matches!(c, Control::FileKept { .. } | Control::Error { .. })) else {
        panic!("not kept");
    };
    assert_eq!(request, 5);
    let kept = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(path.ends_with(".png") && path.contains("pasted"), "{path}");
    assert!(kept == bytes, "the file is what was sent");

    // Refused, with the request it was sent with, and the daemon carries on.
    Frame::File { request: 6, extension: "../x".into(), bytes: vec![1] }.write(&mut ui.writer).unwrap();
    let error = ui.control(|c| matches!(c, Control::FileKept { .. } | Control::Error { .. }));
    assert!(matches!(error, Control::Error { request: Some(6), .. }), "{error:?}");
    assert!(ui.panes().is_empty());
    ui.shutdown();
}

/// Whether a process is still running.
fn running(pid: u32) -> bool {
    if cfg!(windows) {
        let list = std::process::Command::new("tasklist")
            .args(["/fi", &format!("PID eq {pid}"), "/fo", "csv", "/nh"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&list.stdout).contains(&format!("\"{pid}\""))
    } else {
        // One that has ended and not yet been waited for is not running.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
    }
}

/// A relay to a daemon that cannot be started says why and ends.
#[test]
fn a_relay_that_cannot_reach_a_daemon_says_so() {
    let mut relay = std::process::Command::new(DAEMON);
    relay.args(["--relay", "--session", "not a name"]);
    let error = relay::connect(&mut relay).err().expect("no connection").to_string();
    assert!(error.contains("ended before it was ready"), "{error}");
    assert!(error.contains("a session name is letters"), "{error}");
}

#[test]
fn a_query_with_nothing_attached_does_not_hang() {
    each_conpty("query", query);
}

fn query(session: &str) {
    let mut ui = Ui::connect(session);
    // PowerShell asks the terminal where the cursor is and waits for the
    // answer. No UI is attached to the pane, so with the shipped
    // pseudoconsole only the daemon's terminal can give it. The console
    // hands the program that answer, `ESC [ 1 ; 1 R`, either as its
    // characters or as the F3 key it also spells.
    let script = "$e=[char]27; [Console]::Write(\"$e[6n\"); \
                  do { $k=[Console]::ReadKey($true) } until ($k.KeyChar -eq 'R' -or $k.Key -eq 'F3'); \
                  [Console]::WriteLine('answered'); Start-Sleep 60";
    // Under a pseudoterminal: the answer, `ESC [ 1 ; 1 R`, is six bytes.
    let command = os!(
        format!("powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"{}\"", script.replace('"', "\\\"")),
        "stty raw -echo; printf '\\033[6n'; head -c 6 > /dev/null; stty sane; echo answered; exec sleep 60".to_owned(),
    );
    let pane = ui.spawn(&command, size(80, 24));
    ui.until_shown(pane.pane, "the answer taken", |text| text.contains("answered"));
    ui.shutdown();
}

#[test]
fn a_pane_goes_from_one_ui_to_another() {
    let session = session("shared");
    let mut first = Ui::connect(&session);
    let mut second = Ui::connect(&session);
    assert_eq!(daemon_pid(&first), daemon_pid(&second));

    let pane = first.spawn(SHELL, size(80, 24));
    first.show(pane.pane);
    first.prompt();
    first.input(pane.pane, "echo seen-by-first\r");
    first.until_text("the first UI's copy", |text| text.contains("\nseen-by-first"));

    // The one that takes the pane starts from its screen.
    first.leave(pane.pane);
    assert!(second.take(pane.pane));
    second.show(pane.pane);
    second.until_text("the screen it starts from", |text| text.contains("\nseen-by-first"));
    second.prompt();
    second.input(pane.pane, "echo only-second\r");
    second.until_text("output after the attach", |text| text.contains("\nonly-second"));

    // Closing a running pane ends its shell: for the UI that shows its
    // workspace, and not for another.
    first.close(pane.pane);
    first.panes();
    second.prompt();
    second.input(pane.pane, "echo still-here\r");
    second.until_text("a shell another UI asked to close", |text| text.contains("\nstill-here"));
    second.close(pane.pane);
    first.control(|c| matches!(c, Control::Exited { .. }));
    first.until_gone(pane.pane);
    assert!(first.panes().is_empty());
    first.shutdown();
}

#[test]
fn errors_are_reported_and_the_daemon_carries_on() {
    let session = session("errors");
    let mut ui = Ui::connect(&session);
    // A command that does not start: its pane is there, and says so.
    ui.start(9, "no-such-program-nterm.exe", None, None, size(80, 24));
    let answered = |c: &Control| {
        matches!(c, Control::LayoutChanged { request: Some(9), .. } | Control::Error { request: Some(9), .. })
    };
    if cfg!(windows) {
        let answer = ui.control(answered);
        let Control::LayoutChanged { panes, .. } = answer else { panic!("{answer:?}") };
        let failed = ui.ran(one_of(&panes));
        assert!(failed.is_err(), "{failed:?}");
    } else {
        // A command line is run by `sh`, which starts, and says why it ends:
        // as soon as it starts, so before the answer or after it.
        let (mut answer, mut exited) = (None, None);
        while answer.is_none() || exited.is_none() {
            match ui.control(|c| answered(c) || matches!(c, Control::Exited { .. })) {
                exit @ Control::Exited { .. } => exited = Some(exit),
                refused @ Control::Error { .. } => panic!("{refused:?}"),
                other => answer = Some(other),
            }
        }
        let Some(Control::LayoutChanged { panes, .. }) = answer else { panic!("{answer:?}") };
        let info = one(&panes).expect("the pane that was added");
        assert_eq!(exited, Some(Control::Exited { pane: info.pane, code: 127 }));
        // The pane goes once its shell has: it is listed until then.
        ui.until_gone(info.pane);
    }

    // A pane has the size it has where its workspace is shown: none is
    // made where no terminal could be.
    let mut nowhere = space(size(80, 24));
    nowhere.cells.cell_width = 0;
    let make = nterm_session::layout::Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), cwd: None, beside: None }],
        mode: Default::default(),
        name: None,
        appearance: None,
        space: nowhere,
    };
    ui.send(Control::LayoutChange { request: 12, session: "unsaid".into(), change: make, window: 0 });
    let error = ui.control(|c| {
        matches!(c, Control::LayoutChanged { request: Some(12), .. } | Control::Error { request: Some(12), .. })
    });
    assert!(matches!(error, Control::Error { request: Some(12), .. }), "{error:?}");
    let panes = ui.panes();
    assert!(panes.is_empty(), "nothing was started: {panes:?}");

    // The directory the UI names is the shell's, and its environment is the
    // daemon's own, which here is this test's.
    let answer = ui.started(
        11,
        os!("cmd.exe /d /q /k echo %CARGO_PKG_NAME% in %CD%", "echo $CARGO_PKG_NAME in $(pwd); exec sleep 60"),
        Some(os!(r"C:\Windows", "/usr")),
        None,
        size(80, 24),
    );
    let info = answer.unwrap_or_else(|other| panic!("{other:?}"));
    let text = ui.until_shown(info.pane, "what the shell says", |text| text.contains(" in "));
    assert!(text.contains(os!(r"nterm-daemon in C:\Windows", "nterm-daemon in /usr")), "{text}");
    ui.shutdown();
}

#[test]
fn a_float_the_daemon_adds_runs_and_a_workspace_is_made_once() {
    use nterm_session::layout::Change;
    let session = session("float");
    let mut ui = Ui::connect(&session);
    let make = Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), cwd: None, beside: None }],
        mode: Default::default(),
        name: None,
        appearance: None,
        space: space(size(60, 20)),
    };
    let new = || Control::LayoutChange { request: 19, session: "w".into(), change: make.clone(), window: 0 };
    ui.send(new());
    let made = ui.control(|c| matches!(c, Control::LayoutChanged { .. }));
    let Control::LayoutChanged { changes: 0, request: Some(19), panes, .. } = &made else { panic!("{made:?}") };
    let first = one(panes).expect("the pane the workspace is made around");
    let a = ui.ran(first).expect("its shell").pane;
    // What a UI asked for, and what the daemon did unasked: not what is
    // said of a pane whose shell has started.
    let asked = |c: &Control| matches!(c, Control::LayoutChanged { request: Some(_), .. });
    let unasked = |floats: usize| move |c: &Control| matches!(c, Control::LayoutChanged { request: None, layout, .. } if layout.floats.len() == floats);
    let float = |command: Option<&str>| Change::AddFloat { command: command.map(Into::into), cwd: None, beside: Some(a) };

    // A workspace the daemon does not keep has nothing to add to.
    ui.send(Control::LayoutChange { request: 20, session: "none".into(), change: float(None), window: 0 });
    let error = ui.control(|c| matches!(c, Control::Error { .. }));
    assert!(matches!(error, Control::Error { request: Some(20), .. }), "{error:?}");

    // The daemon adds the float, starts its shell at the size a float has
    // where the workspace is shown, and says how the workspace is laid
    // out then.
    let says = os!("cmd.exe /d /q /c echo floated", "echo floated");
    ui.send(Control::LayoutChange { request: 21, session: "w".into(), change: float(Some(says)), window: 0 });
    let changed = ui.control(asked);
    let Control::LayoutChanged { session: of, changes, layout, request, panes: added, .. } = changed else { unreachable!() };
    assert_eq!((of.as_str(), changes, request), ("w", 2, Some(21)));
    let info = one(&added).expect("the float's pane, which is starting");
    let (added, floated) = (layout.floats[0].arranged.panes[0], layout.floats[0].id);
    assert_eq!((info.pane, info.size.cols, info.size.rows), (added, 60, 20));
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.floats[0].arranged.panes.len(), layout.visible), (vec![a], 1, Some(floated)));
    assert_ne!(floated, layout.tiled.id);
    // Its shell runs, which the UI is told before anything else of it.
    // Then it ends, and the pane goes from the workspace: no UI asked.
    assert_eq!(ui.ran(info.clone()).expect("its shell").size, info.size);
    let gone = ui.control(unasked(0));
    let Control::LayoutChanged { changes, layout, request, .. } = gone else { unreachable!() };
    assert_eq!((changes, request, layout.contains(added)), (4, None, false));
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.floats.len(), layout.visible), (vec![a], 0, None));
    let floats = |sessions: &[SessionInfo]| {
        sessions.iter().find(|session| session.id == "w").map(|session| session.layout.floats.len())
    };
    ui.sessions("the float gone", |sessions| floats(sessions) == Some(0));

    // A workspace is made once: there is one of that name.
    ui.send(new());
    let refused = ui.control(|c| matches!(c, Control::LayoutChanged { .. } | Control::Error { .. }));
    assert!(matches!(refused, Control::Error { request: Some(19), .. }), "{refused:?}");

    // With no command the float runs the machine's own shell, this UI
    // having said nothing of what its shells run: not what the pane
    // beside it runs.
    ui.send(Control::LayoutChange { request: 23, session: "w".into(), change: float(None), window: 0 });
    let changed = ui.control(asked);
    let Control::LayoutChanged { changes, layout, panes: added, .. } = changed else { unreachable!() };
    assert_eq!(changes, 5);
    let runs = ui.ran(one_of(&added)).expect("its shell").command;
    assert_ne!(runs, SHELL);
    assert!(if cfg!(windows) { runs.to_ascii_lowercase().ends_with("cmd.exe") } else { runs.is_empty() }, "{runs:?}");

    // A float whose shell ends while it shows: the float that showed last
    // before it shows then, and nobody asked for that.
    let stays = layout.floats[0].id;
    ui.send(Control::LayoutChange { request: 24, session: "w".into(), change: float(Some(says)), window: 0 });
    let shown = ui.control(asked);
    let Control::LayoutChanged { layout, request: Some(24), .. } = shown else { panic!("{shown:?}") };
    assert_eq!((layout.floats.len(), layout.floats[0].id, layout.visible == Some(stays)), (2, stays, false));
    let gone = ui.control(unasked(1));
    let Control::LayoutChanged { layout, request: None, .. } = gone else { panic!("{gone:?}") };
    assert_eq!((layout.floats.len(), layout.visible), (1, Some(stays)));
    ui.shutdown();
}

#[test]
fn a_workspace_is_made_around_new_panes_and_one_with_no_shell_goes_with_it() {
    use nterm_session::layout::{Change, Mode};
    let session = session("make");
    let mut ui = Ui::connect(&session);
    let make = |command: &str| Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(command.into()), cwd: None, beside: None }],
        mode: Mode::Grid,
        name: Some("called".into()),
        appearance: None,
        space: space(size(80, 24)),
    };
    // Not what is said of another workspace meanwhile, such as that its shell runs.
    let answer = |to: u32| move |c: &Control| matches!(c, Control::LayoutChanged { request, .. } | Control::Error { request, .. } if *request == Some(to));
    ui.send(Control::LayoutChange { request: 1, session: "w".into(), change: make(SHELL), window: 0 });
    let Control::LayoutChanged { session: of, changes, layout, request, panes: added, .. } = ui.control(answer(1)) else { panic!() };
    let first = one(&added).expect("the pane the workspace is made around").pane;
    assert_eq!((of.as_str(), changes, request), ("w", 0, Some(1)));
    let tiled = &layout.tiled.arranged;
    assert_eq!((tiled.panes.clone(), tiled.focused, tiled.layout), (vec![first], Some(first), Mode::Grid));
    assert_eq!((layout.name.as_deref(), layout.check()), (Some("called"), Ok(())));
    // There is one of a name.
    ui.send(Control::LayoutChange { request: 2, session: "w".into(), change: make(SHELL), window: 0 });
    let refused = ui.control(answer(2));
    assert!(matches!(refused, Control::Error { .. }), "{refused:?}");
    // It is listed: a shell of it runs.
    ui.sessions("the workspace listed", |sessions| sessions.iter().any(|session| session.id == "w"));

    // A workspace whose only shell ends goes. One whose shell cannot be
    // started is made all the same, around a pane that says why, and
    // goes when that pane is closed.
    let says = os!("cmd.exe /d /q /c echo gone", "echo gone");
    for (request, name, command) in [(4, "ends", says), (6, "never", "no-such-program-here")] {
        // On a machine whose shell runs a command line, that shell
        // starts whatever the line is.
        if name == "never" && cfg!(windows) {
            let why = ui.fails(name, make(command));
            assert!(!why.is_empty());
        } else {
            ui.send(Control::LayoutChange { request, session: name.into(), change: make(command), window: 0 });
            let Control::LayoutChanged { panes: added, .. } = ui.control(answer(request)) else { panic!("not made") };
            let pane = one(&added).expect("its pane").pane;
            let gone = ui.control(|c| matches!(c, Control::LayoutChanged { session, layout, .. } if session == name && !layout.contains(pane)));
            let Control::LayoutChanged { session: of, layout, request, .. } = gone else { unreachable!() };
            assert_eq!((of.as_str(), request), (name, None));
            assert!(layout.is_empty(), "{layout:?}");
        }
        // No workspace of the name is left to change.
        ui.send(Control::LayoutChange { request: 9, session: name.into(), change: Change::Focus { pane: 1 }, window: 0 });
        let refused = ui.control(answer(9));
        assert!(matches!(refused, Control::Error { .. }), "{refused:?}");
    }
    ui.shutdown();
}

#[test]
fn a_pane_is_started_as_it_is_added_at_the_size_it_is_shown_at() {
    use nterm_session::arrange::{Cells, Rect};
    use nterm_session::layout::{Change, Mode, Space};
    let session = session("space");
    let mut ui = Ui::connect(&session);
    // The answer to a change that is to be made: why not, if it is not.
    // Not what is said of a pane once its shell has started.
    let answered = |c: &Control| match c {
        Control::LayoutChanged { request, .. } => request.is_some(),
        Control::Error { .. } => panic!("refused: {c:?}"),
        _ => false,
    };
    // Cells of 10 by 20 pixels, 4 pixels kept clear across and down: the
    // tiled panes in 1004 by 604, a float in 404 by 304.
    let space = Space {
        cells: Cells { scale: 1.0, cell_width: 10, cell_height: 20, edge_x: 4, edge_y: 4, padding: 0.0 },
        bounds: Rect { left: 0.0, top: 0.0, right: 1004.0, bottom: 604.0 },
        outer_gap: 0.0,
        inner_gap: 0.0,
        float: Rect { left: 100.0, top: 100.0, right: 504.0, bottom: 404.0 },
    };
    let make_in = |mode: Mode, space: Space| Change::Make { panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), ..Default::default() }], mode, name: None, appearance: None, space };
    let make = |mode: Mode| make_in(mode, space);

    // The workspace's first pane has the whole space it is made in, and
    // the UI hears of it before its shell runs, and again once it does.
    ui.send(Control::LayoutChange { request: 1, session: "w".into(), change: make(Mode::Grid), window: 0 });
    let Control::LayoutChanged { panes: added, layout, .. } = ui.control(answered) else { panic!() };
    let info = one(&added).expect("the pane, which is starting");
    let (first, tiled) = (info.pane, layout.tiled.id);
    assert_eq!((info.size.cols, info.size.rows, info.size.cell_width, info.size.cell_height), (100, 30, 10, 20));
    assert_eq!(ui.ran(info.clone()).expect("its shell").size, info.size);
    // It is the UI's to take then, as any shell that runs is.
    ui.show(first);

    // A second shares the space with it, and is the size it has there.
    let add = |focus: bool| Change::AddPane { command: SHELL.into(), cwd: None, beside: Some(first), group: tiled, after: None, focus };
    ui.send(Control::LayoutChange { request: 4, session: "w".into(), change: add(true), window: 0 });
    let Control::LayoutChanged { layout, panes: added, .. } = ui.control(answered) else { panic!() };
    let info = one(&added).expect("the pane as it runs");
    assert_eq!(Some((info.size.cols, info.size.rows)), layout.grid_of(info.pane, &space));
    assert_eq!((info.size.cols, info.size.rows), (49, 30));
    // The first has less room, and the daemon makes it the size it has
    // now: the UI that shows it is asked nothing.
    ui.until_size(49, 30);
    // And so when the UI shows the workspace somewhere else.
    let narrower = Space { bounds: Rect { right: 804.0, ..space.bounds }, ..space };
    ui.send(Control::Space { session: "w".into(), space: narrower, window: 0 });
    ui.until_size(39, 30);
    ui.send(Control::Space { session: "w".into(), space, window: 0 });
    ui.until_size(49, 30);
    // And a float is the size of the space a float has.
    let float = Change::AddFloat { command: None, cwd: None, beside: Some(first) };
    ui.send(Control::LayoutChange { request: 5, session: "w".into(), change: float, window: 0 });
    let Control::LayoutChanged { panes: added, .. } = ui.control(answered) else { panic!() };
    let info = one(&added).expect("the float's pane as it runs");
    assert_eq!((info.size.cols, info.size.rows), (40, 15));

    // One the layout keeps behind another is the size it will be shown at.
    ui.send(Control::LayoutChange { request: 6, session: "one at a time".into(), change: make(Mode::Monocle), window: 0 });
    let Control::LayoutChanged { panes: added, layout, .. } = ui.control(answered) else { panic!() };
    let shown = one(&added).expect("the pane as it runs").pane;
    let behind = Change::AddPane { command: SHELL.into(), cwd: None, beside: None, group: layout.tiled.id, after: None, focus: false };
    ui.send(Control::LayoutChange { request: 7, session: "one at a time".into(), change: behind, window: 0 });
    let Control::LayoutChanged { layout, panes: added, .. } = ui.control(answered) else { panic!() };
    let info = one(&added).expect("the pane as it runs");
    assert_eq!((layout.tiled.arranged.focused, info.size.cols, info.size.rows), (Some(shown), 100, 30));

    // What no terminal could be is not gone by: the workspace is shown
    // where it was, and a pane added to it has the size it has there.
    let wrong = Space { cells: Cells { cell_width: 0, ..space.cells }, ..space };
    ui.send(Control::Space { session: "w".into(), space: wrong, window: 0 });
    ui.send(Control::LayoutChange { request: 8, session: "w".into(), change: add(false), window: 0 });
    let Control::LayoutChanged { layout, panes: added, .. } = ui.control(answered) else { panic!() };
    let info = one(&added).expect("the pane as it runs");
    assert_eq!(Some((info.size.cols, info.size.rows)), layout.grid_of(info.pane, &space));
    // And no workspace is made there.
    ui.send(Control::LayoutChange { request: 9, session: "nowhere".into(), change: make_in(Mode::Grid, wrong), window: 0 });
    let refused = ui.control(|c| matches!(c, Control::LayoutChanged { session, .. } if session == "nowhere") || matches!(c, Control::Error { .. }));
    assert!(matches!(refused, Control::Error { request: Some(9), .. }), "{refused:?}");
    ui.shutdown();
}

/// A session's panes are those of its layout, and are listed as it has
/// them: the tiled ones in their order, then each float's. And a pane of
/// a float that does not show is the workspace's as any other is.
#[test]
fn a_session_is_listed_with_its_panes_as_they_are_laid_out_and_a_hidden_floats_pane_is_its() {
    use nterm_session::arrange::Act;
    use nterm_session::layout::Change;
    let session = session("order");
    let mut ui = Ui::connect(&session);
    // A tiled pane, then a float, then another tiled pane, which is made
    // the main one: made in the order a, f, b and laid out b, a, and f.
    let (a, tiled) = ui.workspace("w", size(80, 24));
    let f = ui.added("w", Change::AddFloat { command: Some(SHELL.into()), cwd: None, beside: Some(a) });
    let hidden = ui.asked("w", Change::ShowFloat { float: None });
    assert!(matches!(hidden, Control::LayoutChanged { .. }), "{hidden:?}");
    let b = ui.added("w", Change::AddPane { command: SHELL.into(), cwd: None, beside: Some(a), group: tiled, after: None, focus: true });
    let Control::LayoutChanged { layout, .. } = ui.asked("w", Change::Act { group: tiled, act: Act::MoveToMain }) else {
        panic!("not moved")
    };
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.visible), (vec![b, a], None));
    let told = ui.sessions("the three panes", |told| told.iter().any(|session| session.panes.len() == 3 && session.panes[0].pane == b));
    let listed: Vec<PaneId> = told[0].panes.iter().map(|info| info.pane).collect();
    assert_eq!(listed, vec![b, a, f]);

    // The float does not show, and its pane is the workspace's: what is
    // typed reaches it.
    ui.show(f);
    ui.input(f, "echo hidden-float\r");
    ui.until_shown(f, "what was typed into the float", |text| text.contains("hidden-float"));

    // The last tiled panes go and the float is left: the workspace is
    // kept, and listed with it.
    ui.change(a, Change::Close { pane: a });
    ui.change(b, Change::Close { pane: b });
    let told = ui.sessions("the float alone", |told| told.iter().any(|session| session.panes.len() == 1));
    assert_eq!(told[0].panes[0].pane, f);
    ui.shutdown();
}

/// A pane whose shell has ended is gone from its workspace when the
/// daemon says so, and a close asked for it after that is refused: the
/// window that asked has been told already what became of the workspace.
#[test]
fn a_close_asked_for_a_pane_the_daemon_said_had_gone_is_refused() {
    use nterm_session::layout::Change;
    let session = session("late-close");
    let mut ui = Ui::connect(&session);
    let (a, tiled) = ui.workspace("w", size(80, 24));
    let (f, with_float) = ui.made("w", Change::AddFloat { command: Some(SHELL.into()), cwd: None, beside: Some(a) });
    // The tiled pane's shell ends: the float's pane is the tiled one.
    ui.input(a, "exit\r");
    let gone = ui.control(|c| matches!(c, Control::LayoutChanged { request: None, layout, .. } if !layout.contains(a)));
    let Control::LayoutChanged { layout, .. } = gone else { unreachable!() };
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.floats.len(), layout.visible), (vec![f], 0, None));
    // The float is the tiled panes, and the group it was; the group the
    // tiled panes were is no more, and what asks for it is refused.
    assert_eq!((layout.tiled.id, layout.tiled.id == tiled), (with_float.floats[0].id, false));
    let stale = ui.asked("w", Change::Act { group: tiled, act: nterm_session::arrange::Act::MoveToMain });
    assert!(matches!(&stale, Control::Error { message, .. } if message.contains("has no group")), "{stale:?}");
    let answer = ui.asked("w", Change::Close { pane: a });
    assert!(matches!(answer, Control::Error { .. }), "{answer:?}");
    // And the workspace is as it was said to be: the float's pane alone.
    ui.sessions("the float's pane alone", |told| told.iter().any(|session| session.panes.len() == 1 && session.panes[0].pane == f));
    ui.shutdown();
}

#[test]
fn a_group_is_known_by_one_number_whichever_workspace_it_is_in_and_whoever_shows_it() {
    use nterm_session::layout::Change;
    let session = session("groups");
    let mut ui = Ui::connect(&session);
    let float = |beside| Change::AddFloat { command: Some(SHELL.into()), cwd: None, beside: Some(beside) };
    // Two workspaces, each with a float: four groups, no two the same.
    let (a, first) = ui.workspace("w", size(80, 24));
    let (_, with_float) = ui.made("w", float(a));
    let (b, second) = ui.workspace("v", size(80, 24));
    let (_, other) = ui.made("v", float(b));
    let mut ids = vec![first, with_float.floats[0].id, second, other.floats[0].id];
    assert_eq!((with_float.tiled.id, other.tiled.id), (first, second));
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "{ids:?}");
    // A workspace that is left, and shown again, is laid out as it was:
    // its groups are the groups they were.
    let left = ui.asked("w", Change::Leave);
    assert!(matches!(left, Control::LayoutChanged { .. }), "{left:?}");
    let listed = ui.sessions("the workspace waiting", |told| told.iter().any(|told| told.id == "w" && !told.shown));
    assert_eq!(listed.iter().find(|told| told.id == "w").unwrap().layout, with_float);
    let shown = ui.asked("w", Change::Show { space: space(size(80, 24)) });
    let Control::LayoutChanged { layout, panes, .. } = shown else { panic!("{shown:?}") };
    assert_eq!(layout, with_float);
    // With every pane of it as it runs, the tiled ones and the float's.
    assert_eq!(panes.iter().map(|info| info.pane).collect::<Vec<_>>(), with_float.members());
    assert!(panes.len() > 1 && panes.iter().all(|info| info.exited.is_none()), "{panes:?}");
    ui.shutdown();
}

#[test]
fn focus_goes_where_a_ui_asks_and_the_daemon_says_so() {
    use nterm_session::layout::Change;
    let session = session("focus");
    let mut ui = Ui::connect(&session);
    // Two tiled panes and a float, the first with focus and no float
    // showing.
    let (a, tiled) = ui.workspace("w", size(80, 24));
    let b = ui.added("w", Change::AddPane { command: SHELL.into(), cwd: None, beside: Some(a), group: tiled, after: None, focus: false });
    let (c, with_float) = ui.made("w", Change::AddFloat { command: Some(SHELL.into()), cwd: None, beside: Some(a) });
    let float = with_float.floats[0].id;
    ui.send(Control::LayoutChange { request: 28, session: "w".into(), change: Change::ShowFloat { float: None }, window: 0 });
    ui.control(|c| matches!(c, Control::LayoutChanged { request: Some(28), .. }));
    ui.send(Control::LayoutChange { request: 29, session: "w".into(), change: Change::Focus { pane: a }, window: 0 });
    let Control::LayoutChanged { changes: base, layout, .. } = ui.control(|c| matches!(c, Control::LayoutChanged { request: Some(29), .. })) else {
        unreachable!()
    };
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.tiled.arranged.focused, layout.visible), (vec![a, b], Some(a), None));
    let focus = |ui: &mut Ui, request: u32, pane: PaneId| {
        ui.send(Control::LayoutChange { request, session: "w".into(), change: Change::Focus { pane }, window: 0 });
        ui.control(|c| matches!(c, Control::LayoutChanged { .. } | Control::Error { .. }))
    };

    let Control::LayoutChanged { changes, layout, request, .. } = focus(&mut ui, 30, b) else { panic!() };
    assert_eq!((changes, request), (base + 1, Some(30)));
    assert_eq!((layout.tiled.arranged.focused, layout.visible), (Some(b), None));

    // A pane of a float: the float shows, and the tiled pane that had
    // focus has it still when the float is put away.
    let Control::LayoutChanged { changes, layout, .. } = focus(&mut ui, 31, c) else { panic!() };
    assert_eq!((changes, layout.tiled.arranged.focused, layout.visible), (base + 2, Some(b), Some(float)));

    // A pane the workspace does not hold.
    let refused = focus(&mut ui, 32, 99);
    assert!(matches!(refused, Control::Error { request: Some(32), .. }), "{refused:?}");

    // How a group is arranged: the tiled panes, or a float's. What cannot
    // be is refused, and counts as no change.
    let ask = |ui: &mut Ui, request: u32, change: Change| {
        ui.send(Control::LayoutChange { request, session: "w".into(), change, window: 0 });
        ui.control(|c| matches!(c, Control::LayoutChanged { .. } | Control::Error { .. }))
    };
    use nterm_session::arrange::{Act, Motion};
    let right = Change::Act { group: tiled, act: Act::Navigate { motion: Motion::Right, moving: true } };
    ui.send(Control::LayoutChange { request: 30, session: "w".into(), change: Change::Focus { pane: a }, window: 0 });
    ui.control(|c| matches!(c, Control::LayoutChanged { .. }));
    let Control::LayoutChanged { changes, layout, .. } = ask(&mut ui, 33, right) else { panic!() };
    assert_eq!((changes, layout.tiled.arranged.panes.clone(), layout.tiled.arranged.focused), (base + 4, vec![b, a], Some(a)));
    let refused = Change::Act { group: nterm_session::layout::GroupId(99), act: Act::MoveFar { motion: Motion::Left } };
    let refused = ask(&mut ui, 34, refused);
    assert!(matches!(refused, Control::Error { request: Some(34), .. }), "{refused:?}");
    let mode = Change::Act { group: float, act: Act::SetMode { mode: nterm_session::layout::Mode::Grid } };
    let Control::LayoutChanged { changes, layout, .. } = ask(&mut ui, 35, mode) else { panic!() };
    assert_eq!((changes, layout.floats[0].arranged.layout, layout.floats[0].id), (base + 5, nterm_session::layout::Mode::Grid, float));

    // Another workspace, which there is then.
    let mut ask = |ui: &mut Ui, request: u32, session: &str, change: Change| {
        ui.send(Control::LayoutChange { request, session: session.into(), change, window: 0 });
        ui.control(|c| matches!(c, Control::LayoutChanged { .. } | Control::Error { .. }))
    };
    let (_, other) = ui.workspace("v", size(80, 24));
    // No group of it is a group of the first: the daemon gives each its
    // own number.
    assert!(other != tiled && other != float);
    // What is refused is said with whose it was: the workspace it was
    // asked of.
    let noted = Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(String::new()), cwd: None, beside: None }],
        mode: Default::default(),
        name: None,
        appearance: None,
        space: space(size(80, 24)),
    };
    let refused = ask(&mut ui, 56, "v", noted);
    assert!(
        matches!(&refused, Control::Error { request: Some(56), session: Some(s), window: Some(0), .. } if s == "v"),
        "{refused:?}"
    );
    let named = Change::SetName { name: Some("called".into()) };
    let Control::LayoutChanged { layout, .. } = ask(&mut ui, 55, "v", named) else { panic!() };
    assert_eq!(layout.name.as_deref(), Some("called"));
    // Out of the float and into one, in the workspace they were made in.
    let Control::LayoutChanged { layout, .. } = ask(&mut ui, 40, "w", Change::Tile { pane: c }) else { panic!() };
    assert_eq!((layout.tiled.arranged.panes.len(), layout.tiled.arranged.focused, layout.floats.len()), (3, Some(c), 0));
    // The float went with its pane: what names it still is refused, to
    // arrange it or to show it, and so is showing the tiled panes.
    for (request, stale) in [
        (42, Change::Act { group: float, act: Act::MoveToMain }),
        (43, Change::ShowFloat { float: Some(float) }),
        (44, Change::ShowFloat { float: Some(tiled) }),
        (45, Change::AddPane { command: SHELL.into(), cwd: None, beside: None, group: float, after: None, focus: true }),
    ] {
        let refused = ask(&mut ui, request, "w", stale);
        assert!(matches!(refused, Control::Error { request: Some(r), .. } if r == request), "{refused:?}");
    }
    assert_eq!(ui.panes().len(), 4);
    // A float made then is not the group the one that went was.
    let Control::LayoutChanged { layout, .. } = ask(&mut ui, 41, "w", Change::Float { pane: a }) else { panic!() };
    let made = layout.floats[0].id;
    assert_eq!((layout.tiled.arranged.panes.contains(&a), layout.visible), (false, Some(made)));
    assert!(made != float && made != tiled && layout.tiled.id == tiled, "{layout:?}");
    ui.shutdown();
}

#[test]
fn the_share_folder_is_never_one_the_daemon_was_started_with() {
    // A profile loads code from NTERM_SHARE, so it is only ever the folder
    // beside or above the daemon, and not one the daemon found in its own
    // environment, as one started in a shell of another nterm does. The
    // test daemon has no share folder, so the shell has none.
    let session = session("share");
    let mut daemon = std::process::Command::new(DAEMON)
        .args(["--session", &session])
        .env("NTERM_SHARE", "from-outside")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let says = os!("cmd.exe /d /q /k echo [%NTERM_SHARE%]", "echo [$NTERM_SHARE]; exec sleep 60");
    let info = ui.spawn(says, size(80, 24));
    let text = ui.until_shown(info.pane, "what the shell says", |text| text.contains(']'));
    assert!(text.contains(os!("[%NTERM_SHARE%]", "[]")), "{text}");
    assert!(!text.contains("from-outside"), "{text}");
    ui.shutdown();
    daemon.wait().unwrap();
}

#[test]
fn a_shell_started_beside_a_pane_starts_in_the_folder_that_pane_reported() {
    let session = session("beside");
    let (named, inside, usual) =
        os!((r"C:\Windows", r"C:\Windows\System32", r"C:\Windows\Fonts"), ("/usr", "/usr/share", "/usr/bin"));
    Ui::starting_in(usual);
    let mut ui = Ui::connect(&session);
    // A shell whose prompt reports a folder, as a profile's would; on Unix
    // one that reports it once and waits.
    let reporting = |ui: &mut Ui, request, folder: &str| {
        let command = os!(
            format!("cmd.exe /d /q /k prompt $E]7;file://localhost/{folder}$E\\$G"),
            format!("printf '\\033]7;file://localhost{folder}\\033\\\\'; exec sleep 60"),
        );
        let answer = ui.started(request, &command, None, None, size(80, 24));
        let info = answer.unwrap_or_else(|other| panic!("{other:?}"));
        info.pane
    };
    let there = reporting(&mut ui, 1, os!("C:/Windows/System32", "/usr/share"));
    let gone = reporting(&mut ui, 2, os!("C:/no-such-folder-nterm", "/no-such-folder-nterm"));
    let deadline = Instant::now() + WAIT;
    while !ui.panes().iter().filter(|p| p.pane == there || p.pane == gone).all(|p| p.pwd.is_some()) {
        assert!(Instant::now() < deadline, "the shells never reported their folders");
        std::thread::sleep(Duration::from_millis(50));
    }
    // In the folder named, whatever it is beside. With none named: beside
    // a pane, in its folder; beside one whose folder is not here, or one
    // there is not, or none, where this UI said its shells start.
    let cases = [
        (3, Some(named), Some(there), named),
        (4, None, Some(there), inside),
        (5, None, Some(gone), usual),
        (6, None, Some(999), usual),
        (7, None, None, usual),
    ];
    for (request, cwd, beside, wanted) in cases {
        let wanted = format!("in {wanted}");
        let command = os!("cmd.exe /d /q /k echo in %CD%", "echo in $(pwd); exec sleep 60");
        let answer = ui.started(request, command, cwd, beside, size(80, 24));
        let info = answer.unwrap_or_else(|other| panic!("{other:?}"));
        let text = ui.until_shown(info.pane, "where the shell is", |text| text.lines().any(|line| line.starts_with("in ")));
        let line = text.lines().find(|line| line.starts_with("in ")).unwrap_or_default().trim_end();
        assert!(line.eq_ignore_ascii_case(&wanted), "in {cwd:?} beside {beside:?}: {text}");
    }
    ui.shutdown();
}

#[test]
fn a_shell_is_not_started_in_a_folder_that_is_named_and_is_not_there() {
    use nterm_session::layout::Change;
    let session = session("no-folder");
    let mut ui = Ui::connect(&session);
    let gone = os!(r"C:\no-such-folder-nterm", "/no-such-folder-nterm");
    // What a pane says of its shell, which did not start: the pane is
    // there, where it was asked for, until it is closed.
    let fails = |ui: &mut Ui, name: &str, change: Change, why: &str| {
        let said = ui.fails(name, change);
        assert!(said.contains(why), "{said}");
    };
    // A workspace asked for in it is made around a pane that says so,
    // and no shell runs.
    let make = |cwd: &str| Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), cwd: Some(cwd.into()), beside: None }],
        mode: Default::default(),
        name: None,
        appearance: None,
        space: space(size(80, 24)),
    };
    fails(&mut ui, "none", make(gone), "there is no folder");
    // Nor in what is a file, or is not a whole path: the daemon is in no
    // folder a name could be read from.
    let file = std::env::current_exe().unwrap();
    fails(&mut ui, "none", make(file.to_str().unwrap()), "there is no folder");
    for part in ["src", os!(r"\Windows", "usr/share"), os!("C:Windows", "./usr")] {
        fails(&mut ui, "none", make(part), "a folder to start in is a whole path");
    }
    assert!(ui.panes().is_empty());
    // Nor does the shell of a pane or a float added to one that is
    // there: beside a pane or not, what is named is what was asked for.
    // The workspace is as it was once the pane that says so is closed.
    let (a, tiled) = ui.workspace("w", size(80, 24));
    let pane = Change::AddPane { command: SHELL.into(), cwd: Some(gone.into()), beside: Some(a), group: tiled, after: None, focus: true };
    fails(&mut ui, "w", pane, "there is no folder");
    let float = Change::AddFloat { command: Some(SHELL.into()), cwd: Some(gone.into()), beside: Some(a) };
    fails(&mut ui, "w", float, "there is no folder");
    assert_eq!(ui.panes().iter().map(|pane| pane.pane).collect::<Vec<_>>(), [a]);
    let listed = ui.sessions("the one workspace", |told| told.len() == 1 && told[0].layout.floats.is_empty());
    let layout = &listed[0].layout;
    assert_eq!((listed[0].id.as_str(), layout.tiled.arranged.panes.clone(), layout.floats.len()), ("w", vec![a], 0));
    ui.shutdown();
}

#[test]
fn a_shell_starts_in_the_home_folder_when_it_is_named_or_nothing_else_is_there() {
    let session = session("home-folder");
    // As a shell says where it is: with no link in it.
    let home = std::fs::canonicalize(std::env::var(os!("USERPROFILE", "HOME")).unwrap()).unwrap();
    let home = home.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    // Where this UI says its shells start is not there.
    Ui::starting_in(os!(r"C:\no-such-folder-nterm", "/no-such-folder-nterm"));
    let mut ui = Ui::connect(&session);
    // `~` is the home folder, and so a whole path. With none named, and
    // the UI's own not there, it is the home folder too.
    for (request, cwd) in [(1, Some("~")), (2, None)] {
        let command = os!("cmd.exe /d /q /k echo in %CD%", "echo in $(pwd -P); exec sleep 60");
        let answer = ui.started(request, command, cwd, None, size(80, 24));
        let info = answer.unwrap_or_else(|other| panic!("{other:?}"));
        let text = ui.until_shown(info.pane, "where the shell is", |text| text.lines().any(|line| line.starts_with("in ")));
        let line = text.lines().find(|line| line.starts_with("in ")).unwrap_or_default().trim_end();
        assert!(line.eq_ignore_ascii_case(&format!("in {home}")), "in {cwd:?}: {text}");
    }
    ui.shutdown();
}

#[test]
fn an_idle_daemon_exits_and_a_second_one_defers() {
    let session = session("idle");
    let mut daemon = std::process::Command::new(DAEMON)
        .args(["--session", &session, "--idle-seconds", "1"])
        .spawn()
        .unwrap();
    // Wait for it to serve, then start a rival: it must stand down at once.
    // Connecting as a UI does would start a daemon if this one were not
    // serving yet, and that one would have the session.
    let deadline = Instant::now() + WAIT;
    while pipe::connect(&session).is_err() {
        assert!(Instant::now() < deadline, "the daemon never served");
        std::thread::sleep(Duration::from_millis(20));
    }
    let ui = Ui::connect(&session);
    assert_eq!(daemon_pid(&ui), daemon.id());
    let rival = std::process::Command::new(DAEMON)
        .args(["--session", &session])
        .status()
        .unwrap();
    assert!(rival.success());

    // With a UI connected it stays; without, it goes.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(daemon.try_wait().unwrap().is_none(), "left while a UI was connected");
    ui.connection.close();
    drop(ui);
    let deadline = Instant::now() + WAIT;
    while daemon.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the idle daemon never left");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::io::stdout().flush();
}

#[test]
fn a_pane_is_the_uis_that_shows_it() {
    let session = session("exclusive");
    let mut first = Ui::connect(&session);
    let mut second = Ui::connect(&session);
    let pane = first.spawn(SHELL, size(80, 24));
    let named = |ui: &mut Ui| ui.control(|control| matches!(control, Control::Named { pane: of, .. } if *of == pane.pane));

    // No such pane: nothing is said.
    first.send(Control::Ready { pane: pane.pane + 100 });
    logged(&session, "that there is none", |log| log.contains("is ready for it, and there is no such pane"));

    // The UI that shows the pane's workspace is told its name, and again when
    // it says it is ready again.
    first.send(Control::Ready { pane: pane.pane });
    named(&mut first);
    first.show(pane.pane);

    // A second UI is told nothing, nothing is taken from the first, and what is
    // typed there reaches no shell.
    second.send(Control::Ready { pane: pane.pane });
    logged(&session, "that it is not the second's", |log| log.contains("is ready for it, and does not show its workspace"));
    second.input(pane.pane, "echo the-seconds\r");
    second.panes();
    first.prompt();
    first.input(pane.pane, "echo still-the-firsts\r");
    let text = first.until_text("what follows", |text| text.contains("\nstill-the-firsts"));
    assert!(!text.contains("the-seconds"), "{text}");

    // Nor is it given the pane's workspace, which the first shows.
    assert!(!second.take(pane.pane));

    // Once the first has left the workspace, the second can have it:
    // once, and the first not again while it does. The pane is the
    // second's to be ready for then, and not the first's.
    first.leave(pane.pane);
    assert!(second.take(pane.pane));
    assert!(!second.take(pane.pane));
    assert!(!first.take(pane.pane));
    second.send(Control::Ready { pane: pane.pane });
    named(&mut second);
    assert_eq!(second.panes()[0].size, size(80, 24));
    second.shutdown();
}

#[test]
fn a_workspace_is_changed_by_the_ui_that_shows_it_and_no_other() {
    use nterm_session::layout::Change;
    let session = session("shown-by-one");
    let mut first = Ui::connect(&session);
    let mut second = Ui::connect(&session);
    let shown = |ui: &mut Ui, what: &str, shown: bool| {
        ui.sessions(what, |told| told.iter().any(|told| told.id == "w" && told.shown == shown));
    };
    let add = |group| Change::AddPane { command: SHELL.into(), cwd: None, beside: None, group, after: None, focus: false };
    let panes = |answer: Control| match answer {
        Control::LayoutChanged { layout, .. } => layout.tiled.arranged.panes,
        other => panic!("{other:?}"),
    };

    // The UI that made a workspace shows it, and every UI is told so.
    let (a, tiled) = first.workspace("w", size(80, 24));
    shown(&mut second, "a workspace that is shown", true);

    // Where it is shown is said with what asks to show it, and goes for
    // nothing when that is refused: its panes are the size they were,
    // whoever asked, the UI that shows it too.
    let elsewhere = || Change::Show { space: space(size(40, 10)) };
    let refused = |answer: Control| matches!(answer, Control::Error { request: Some(901), .. });
    assert!(refused(first.asked("w", elsewhere())));
    assert!(refused(second.asked("w", elsewhere())));
    // Its panes are fitted again when it changes, and where it was.
    let granted = |answer: Control| assert!(matches!(answer, Control::LayoutChanged { .. }), "{answer:?}");
    // The size the pane's shell has, once it is `wanted` or after a
    // while: a shell is given its size after what changed it is done.
    let fitted = |ui: &mut Ui, wanted: Size| {
        let deadline = Instant::now() + WAIT;
        loop {
            let has = ui.panes().iter().find(|pane| pane.pane == a).expect("the pane").size;
            if has == wanted || Instant::now() > deadline {
                return has;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    granted(first.asked("w", Change::SetName { name: Some("fitted".into()) }));
    assert_eq!(fitted(&mut first, size(80, 24)), size(80, 24));
    // One that waits is not shown where no terminal could be, and is
    // shown where the UI it lets show it says: not where it was before.
    granted(first.asked("w", Change::Leave));
    let mut nowhere = space(size(80, 24));
    nowhere.cells.cell_width = 0;
    assert!(refused(first.asked("w", Change::Show { space: nowhere })));
    assert_eq!(fitted(&mut first, size(80, 24)), size(80, 24));
    granted(first.asked("w", Change::Show { space: space(size(60, 20)) }));
    assert_eq!(fitted(&mut first, size(60, 20)), size(60, 20));
    // And where the one that shows it says after.
    first.send(Control::Space { session: "w".into(), space: space(size(80, 24)), window: 0 });
    assert_eq!(fitted(&mut first, size(80, 24)), size(80, 24));
    // Another changes nothing of it: not its layout, nor its panes, nor
    // where it is shown, which is the first's to say.
    let refused = |answer: Control| matches!(answer, Control::Error { request: Some(901), .. });
    assert!(refused(second.asked("w", Change::SetName { name: Some("theirs".into()) })));
    second.send(Control::Space { session: "w".into(), space: space(size(40, 10)), window: 0 });
    assert!(refused(second.asked("w", add(tiled))));
    assert!(refused(second.asked("w", Change::Close { pane: a })));
    assert!(refused(second.asked("w", Change::Leave)));
    let b = first.added("w", add(tiled));
    let sizes: Vec<u16> = first.panes().iter().map(|pane| pane.size.rows).collect();
    assert!(sizes.iter().all(|rows| *rows > 10), "{sizes:?}");

    // What the daemon changes unasked is told to the UI that shows the
    // workspace: a shell that ends goes from it.
    first.show(b);
    first.input(b, "exit\r");
    let gone = first.control(|c| matches!(c, Control::LayoutChanged { request: None, .. }));
    assert_eq!(panes(gone), vec![a]);

    // The other is told of the workspace it is left, and that it waits:
    // it takes it then, and it is the one that changes it.
    first.leave(a);
    shown(&mut second, "a workspace that waits", false);
    assert!(second.take(a));
    shown(&mut first, "a workspace that is shown again", true);
    assert!(refused(first.asked("w", Change::SetName { name: Some("mine".into()) })));
    let c = second.added("w", add(tiled));
    // Nothing of that was told to the first: the next it hears of a
    // layout is its own refusal.
    first.send(Control::LayoutChange { request: 902, session: "w".into(), change: Change::Focus { pane: c }, window: 0 });
    let heard = first.control(|c| matches!(c, Control::LayoutChanged { .. } | Control::Error { .. }));
    assert!(matches!(heard, Control::Error { request: Some(902), .. }), "{heard:?}");

    // A UI that goes leaves what it showed to wait.
    second.connection.close();
    drop(second);
    shown(&mut first, "a workspace whose UI has gone", false);
    assert!(first.take(a));
    assert_eq!(panes(first.asked("w", Change::Focus { pane: c })), vec![a, c]);
    first.shutdown();
}

#[test]
fn a_workspace_is_a_windows_and_not_another_window_of_its_ui() {
    use nterm_session::layout::Change;
    let session = session("shown-by-a-window");
    let mut ui = Ui::connect(&session);
    let mut other = Ui::connect(&session);
    let shown = |ui: &mut Ui, what: &str, shown: bool| {
        ui.sessions(what, |told| told.iter().any(|told| told.id == "w" && told.shown == shown));
    };
    // What window `window` of a UI asks of the workspace, and the answer.
    let ask = |ui: &mut Ui, window: u64, change: Change| {
        ui.send(Control::LayoutChange { request: 903, session: "w".into(), change, window });
        ui.control(|c| match c {
            Control::LayoutChanged { request: r, .. } | Control::Error { request: r, .. } => *r == Some(903),
            _ => false,
        })
    };
    let named = || Change::SetName { name: Some("theirs".into()) };
    let add = |group| Change::AddPane { command: SHELL.into(), cwd: None, beside: None, group, after: None, focus: false };

    // The window that made a workspace shows it: the UI's window 0 here.
    // Another window of the same UI changes nothing of it, on the same
    // connection, and it is that window the refusal is for.
    let (a, tiled) = ui.workspace("w", size(80, 24));
    let refused = ask(&mut ui, 7, named());
    assert!(matches!(refused, Control::Error { window: Some(7), .. }), "{refused:?}");
    for change in [Change::Close { pane: a }, Change::Leave, add(tiled)] {
        let refused = ask(&mut ui, 7, change);
        assert!(matches!(refused, Control::Error { window: Some(7), .. }), "{refused:?}");
    }
    // Nor does it say where the workspace is shown, or take it with it
    // when it closes.
    ui.send(Control::Space { session: "w".into(), space: space(size(40, 10)), window: 7 });
    ui.send(Control::WindowClosed { window: 7 });
    assert_eq!(ui.panes().iter().find(|pane| pane.pane == a).expect("the pane").size, size(80, 24));
    // What the window that shows it asks is done, and answered to it.
    let answer = ask(&mut ui, 0, named());
    assert!(matches!(answer, Control::LayoutChanged { window: 0, .. }), "{answer:?}");

    // One that is left is the other window's to show, and it is that
    // window's from then on: the first changes nothing of it.
    assert!(matches!(ask(&mut ui, 0, Change::Leave), Control::LayoutChanged { window: 0, .. }));
    let show = || Change::Show { space: space(size(60, 20)) };
    let taken = ask(&mut ui, 7, show());
    assert!(matches!(taken, Control::LayoutChanged { window: 7, .. }), "{taken:?}");
    let refused = ask(&mut ui, 0, named());
    assert!(matches!(refused, Control::Error { window: Some(0), .. }), "{refused:?}");
    // What the daemon changes unasked is told for the window that shows
    // the workspace: a shell that ends goes from it.
    let Control::LayoutChanged { panes, .. } = ask(&mut ui, 7, add(tiled)) else { panic!("no pane was added") };
    let info = one(&panes).expect("the pane that was added");
    let b = ui.ran(info).expect("its shell").pane;
    ui.show(b);
    ui.input(b, "exit\r");
    let gone = ui.control(|c| matches!(c, Control::LayoutChanged { request: None, layout, .. } if !layout.contains(b)));
    assert!(matches!(&gone, Control::LayoutChanged { window: 7, layout, .. } if layout.tiled.arranged.panes == [a]), "{gone:?}");

    // A window that closes leaves what it showed to wait, and every UI
    // is told. The first window can show it then.
    shown(&mut other, "a workspace a window shows", true);
    ui.send(Control::WindowClosed { window: 7 });
    shown(&mut other, "a workspace whose window has closed", false);
    let taken = ask(&mut ui, 0, show());
    assert!(matches!(taken, Control::LayoutChanged { window: 0, .. }), "{taken:?}");
    // And one a window made, as one it took: with its window gone it
    // waits, and is not the UI's other windows' for that.
    let make = Change::Make {
        panes: vec![nterm_session::layout::Start { command: Some(SHELL.into()), cwd: None, beside: None }],
        mode: Default::default(),
        name: None,
        appearance: None,
        space: space(size(80, 24)),
    };
    let made = |told: &[SessionInfo], shown: bool| told.iter().any(|told| told.id == "made" && told.shown == shown);
    ui.send(Control::LayoutChange { request: 904, session: "made".into(), change: make, window: 9 });
    other.sessions("a workspace a window made", |told| made(told, true));
    ui.send(Control::WindowClosed { window: 9 });
    other.sessions("a workspace whose maker has closed", |told| made(told, false));

    // A session is ended whole only while nothing shows it, whoever
    // asks: the daemon knows, and a UI may have heard otherwise.
    // The window that asked is told it was not.
    for asker in [&mut ui, &mut other] {
        asker.send(Control::EndSession { request: 905, session: "w".into(), window: 3 });
        let refused = asker.control(|c| matches!(c, Control::Error { request: Some(905), .. }));
        assert!(matches!(refused, Control::Error { window: Some(3), .. }), "{refused:?}");
    }
    assert!(ui.panes().iter().any(|pane| pane.pane == a && pane.exited.is_none()));
    // One that is ended is no session at once, with its shell ending
    // yet: nothing takes it.
    other.send(Control::EndSession { request: 906, session: "made".into(), window: 3 });
    let take = Change::Show { space: space(size(80, 24)) };
    other.send(Control::LayoutChange { request: 907, session: "made".into(), change: take, window: 3 });
    let refused = other.control(|c| matches!(c, Control::LayoutChanged { request: Some(907), .. } | Control::Error { request: Some(907), .. }));
    assert!(matches!(refused, Control::Error { .. }), "{refused:?}");
    other.sessions("a session that waited, ended", |told| !told.iter().any(|told| told.id == "made"));
    assert!(ui.panes().iter().any(|pane| pane.pane == a && pane.exited.is_none()));
    ui.shutdown();
}

/// The number that a miniature watches with, which sees no copy of the rows.
const MINIATURE: u32 = 77;

/// What watches a pane, as a window does: its copy of the screen.
struct Watched {
    pane: PaneId,
    watch: u32,
    copy: Screen,
    /// How many changes came, and how many bytes.
    changes: usize,
    bytes: usize,
}

impl Watched {
    fn new(ui: &mut Ui, pane: PaneId, watch: u32) -> Self {
        ui.send(Control::Watch { pane, watch, copy: watch != MINIATURE });
        Self { pane, watch, copy: Screen::blank(), changes: 0, bytes: 0 }
    }

    /// Take the next change, and say so unless `quiet`.
    fn next(&mut self, ui: &mut Ui, quiet: bool) {
        let watch = self.watch;
        let bytes = loop {
            if let Some(at) = ui.unseen.iter().position(|(of, _)| *of == watch) {
                break ui.unseen.remove(at).unwrap().1;
            }
            ui.frame(|frame| matches!(frame, Frame::Changed { .. }));
        };
        self.copy.take(Change::decode(&bytes).unwrap()).unwrap();
        self.changes += 1;
        self.bytes += bytes.len();
        if !quiet {
            self.took(ui);
        }
    }

    fn took(&self, ui: &mut Ui) {
        ui.send(Control::Took { pane: self.pane, watch: self.watch });
    }

    fn text(&self) -> String {
        self.copy.page.lines.iter().map(|line| row_text(line) + "\n").collect()
    }

    fn until(&mut self, ui: &mut Ui, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(self) {
            assert!(Instant::now() < deadline, "never saw {what}:\n{}", self.text());
            self.next(ui, false);
        }
    }
}

#[test]
fn those_that_watch_a_pane_are_sent_what_changes_as_fast_as_they_take_it() {
    let session = session("watch");
    let mut ui = Ui::connect(&session);
    let mut other = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(80, 24)).pane;
    ui.send(Control::Ready { pane });
    let mut shown = Watched::new(&mut ui, pane, 1);
    // One that does not show it, and that takes nothing yet.
    let mut slow = Watched::new(&mut other, pane, 1);
    slow.next(&mut other, true);
    shown.until(&mut ui, "a prompt", |shown| !shown.text().trim().is_empty());
    ui.input(pane, &typed("echo wat^ched\r"));
    ui.input(pane, os!("for /l %i in (1,1,3000) do @echo line %i\r", "i=1; while [ $i -le 3000 ]; do echo line $i; i=$((i+1)); done\r"));
    // The prompt after it too, which may come as a change of its own.
    let through = |shown: &Watched| shown.text().split_once("\nline 3000\n").is_some_and(|(_, after)| !after.trim().is_empty());
    shown.until(&mut ui, "the last line", through);
    // It was not sent every line, and no screen whole again.
    assert!(shown.changes < 3000 && shown.bytes < 3000 * 60, "{} changes, {} bytes", shown.changes, shown.bytes);

    // The other is sent the last screen and nothing of those in between.
    slow.took(&mut other);
    slow.next(&mut other, false);
    assert!(slow.text().contains("\nline 3000\n"), "{}", slow.text());
    // The same screen is not sent twice.
    other.send(Control::List { request: 5 });
    let next = other.frame(|frame| matches!(frame, Frame::Changed { .. } | Frame::Control(Control::Panes { .. })));
    assert!(matches!(next, Frame::Control(_)));

    // Another size is a change as any other, and is the shown one's to say.
    ui.resize(pane, size(60, 10));
    shown.until(&mut ui, "another size", |shown| (shown.copy.page.columns, shown.copy.page.rows) == (60, 10));
    slow.until(&mut other, "another size", |slow| (slow.copy.page.columns, slow.copy.page.rows) == (60, 10));

    // One that has stopped is sent nothing, and the whole when it starts again.
    other.send(Control::Unwatch { pane, watch: 1 });
    ui.input(pane, &typed("echo after^wards\r"));
    shown.until(&mut ui, "what was typed last", |shown| shown.text().contains("\nafterwards\n"));
    let mut again = Watched::new(&mut other, pane, 2);
    again.next(&mut other, false);
    assert!(again.text().contains("\nafterwards\n"));
    ui.shutdown();
}

/// The next picture sent, by its last piece, and its pixels.
fn picture(ui: &mut Ui, pane: PaneId) -> (Piece, Vec<u8>) {
    let mut file = Vec::new();
    loop {
        while ui.pieces.is_empty() {
            ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
        }
        let piece = ui.pieces.pop_front().unwrap();
        ui.send(Control::PieceTaken { pane });
        assert_eq!(piece.from as usize, file.len());
        file.extend(&piece.bytes);
        if file.len() == piece.length as usize {
            let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut pixels).unwrap();
            return (piece, pixels);
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (threes, []) = bytes.as_chunks::<3>() else { panic!("not in threes") };
    let digits = threes.iter().flat_map(|[a, b, c]| {
        let bits = u32::from_be_bytes([0, *a, *b, *c]);
        [18, 12, 6, 0].map(|by| char::from(DIGITS[(bits >> by & 63) as usize]))
    });
    digits.collect()
}

#[test]
fn the_pictures_of_a_pane_are_sent_once_and_beside_what_it_prints() {
    // The system's pseudoconsole lets no pictures through.
    let shipped = sidecar();
    if cfg!(windows) && shipped.is_none() {
        eprintln!("out/bin/conpty.dll is not built; not run");
        return;
    }
    let session = session("pictures");
    let _daemon = start(&session, shipped.as_deref());
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pictures-{session}")));
    std::fs::create_dir_all(&folder.0).unwrap();
    // Noise, which nothing packs small: more than is sent at a time.
    let mut seed = 1u32;
    let mut noise = |count: usize| -> Vec<u8> {
        let next = |_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as u8
        };
        (0..count).map(next).collect()
    };
    let (large, small) = (noise(400 * 300 * 3), noise(20 * 20 * 3));
    let show = |id: u32, [width, height]: [u32; 2], pixels: &[u8]| {
        let chunks: Vec<String> = pixels.chunks(3072).map(base64).collect();
        let mut out = String::new();
        for (at, chunk) in chunks.iter().enumerate() {
            let head = if at == 0 { format!("a=T,q=2,C=1,i={id},f=24,s={width},v={height},") } else { String::new() };
            out += &format!("\x1b_G{head}m={};{chunk}\x1b\\", u8::from(at + 1 < chunks.len()));
        }
        out
    };
    let file = |name: &str, text: String| {
        let path = folder.0.join(name);
        std::fs::write(&path, text).unwrap();
        format!("{} {}\r", os!("type", "cat"), path.display())
    };
    let both = file("both", show(1, [400, 300], &large) + &show(2, [20, 20], &small));
    let gone = file("gone", "\x1b_Ga=d,d=I,i=1\x1b\\".into());
    let others: [Vec<u8>; 2] = [(); 2].map(|()| noise(400 * 300 * 3));
    let [other_one, other_two] = [0, 1].map(|i| file(&format!("other{i}"), show(1, [400, 300], &others[i])));

    let mut ui = Ui::connect(&session);
    let mut other = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(80, 24)).pane;
    ui.send(Control::Ready { pane });
    let mut shown = Watched::new(&mut ui, pane, 1);
    shown.until(&mut ui, "a prompt", |shown| !shown.text().trim().is_empty());
    ui.input(pane, &both);
    shown.until(&mut ui, "the pictures", |shown| shown.copy.pictures.placed.len() == 2);
    // While a few pieces are on their way no more are sent, and what is typed
    // is seen.
    ui.input(pane, &typed("echo mean^while\r"));
    shown.until(&mut ui, "what was typed", |shown| shown.text().contains("\nmeanwhile"));
    while ui.pieces.len() < 4 {
        ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
    }
    ui.panes();
    assert_eq!(ui.pieces.len(), 4);
    let (first, pixels) = picture(&mut ui, pane);
    assert!(first.image == 1 && pixels == large);
    let (second, pixels) = picture(&mut ui, pane);
    assert!(second.image == 2 && pixels == small);

    // Whoever watches again has them, and so has another.
    ui.send(Control::Unwatch { pane, watch: 1 });
    let mut shown = Watched::new(&mut ui, pane, 2);
    shown.next(&mut ui, false);
    assert_eq!(shown.copy.pictures.placed.len(), 2);
    let mut elsewhere = Watched::new(&mut other, pane, 1);
    elsewhere.next(&mut other, false);
    assert_eq!(elsewhere.copy.pictures.placed.len(), 2);
    let [first_again, second_again] = [(); 2].map(|()| picture(&mut other, pane).1);
    assert!(first_again == large && second_again == small);
    other.send(Control::Unwatch { pane, watch: 1 });

    // It has other pixels, and others again while those are sent: the first go
    // once the second have been sent, though the third are there by then.
    let pixels_of = |shown: &Watched| shown.copy.pictures.placed.iter().find(|placed| placed.image == 1).map(|placed| placed.pixels);
    ui.input(pane, &other_one);
    shown.until(&mut ui, "other pixels", |shown| pixels_of(shown).is_some_and(|now| now != first.pixels));
    let second = pixels_of(&shown).unwrap();
    while ui.pieces.len() < 4 {
        ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
    }
    ui.input(pane, &other_two);
    shown.until(&mut ui, "others again", |shown| pixels_of(shown).is_some_and(|now| now > second));
    ui.panes();
    assert!(ui.gone.is_empty());
    let (piece, pixels) = picture(&mut ui, pane);
    assert!(piece.pixels == second && pixels == others[0]);
    while ui.pieces.is_empty() {
        ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
    }
    assert_eq!(ui.gone, [first.pixels]);
    let (third, pixels) = picture(&mut ui, pane);
    assert!(Some(third.pixels) == pixels_of(&shown) && pixels == others[1]);
    while ui.gone.len() < 2 {
        ui.frame(|frame| matches!(frame, Frame::Control(Control::PicturesGone { .. })));
    }
    assert_eq!(std::mem::take(&mut ui.gone), [first.pixels, second]);

    // The one that goes is taken away. Nothing was sent again.
    ui.input(pane, &gone);
    shown.until(&mut ui, "one picture less", |shown| shown.copy.pictures.placed.len() == 1);
    while ui.gone.is_empty() {
        ui.frame(|frame| matches!(frame, Frame::Control(Control::PicturesGone { .. })));
    }
    assert!(ui.gone == [third.pixels] && ui.pieces.is_empty());

    // So are those of a shell that ends while one is being sent.
    ui.input(pane, &both);
    shown.until(&mut ui, "both again", |shown| shown.copy.pictures.placed.len() == 2);
    while ui.pieces.len() < 4 {
        ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
    }
    ui.gone.clear();
    ui.input(pane, "exit\r");
    let last = ui.pieces[0].pixels;
    while !ui.gone.contains(&last) {
        ui.frame(|frame| matches!(frame, Frame::Control(Control::PicturesGone { .. })));
    }
    ui.shutdown();
}

/// What is done at a pane with the mouse, so many pixels from its left and in a
/// row.
fn mouse(x: f32, row: usize, act: MouseAct) -> Input {
    let picture = Picture { size: [80 * 8, 24 * 16], edges: [0, 0] };
    Input::Mouse(Mouse { act, mods: Mods::default(), at: [x, row as f32 * 16.0 + 8.0], picture })
}

#[test]
fn what_is_selected_at_a_pane_shows_and_is_given_to_the_one_that_shows_it() {
    let session = session("select");
    let mut ui = Ui::connect(&session);
    let mut other = Ui::connect(&session);
    let pane = ui.spawn(SHELL, Size { cell_width: 8, cell_height: 16, ..size(80, 24) }).pane;
    ui.send(Control::Ready { pane });
    let mut shown = Watched::new(&mut ui, pane, 1);
    shown.until(&mut ui, "a prompt", |shown| !shown.text().trim().is_empty());
    ui.input(pane, &typed("echo sel^ected\r"));
    shown.until(&mut ui, "what is to be selected", |shown| shown.text().contains("\nselected\n"));
    let y = shown.text().lines().position(|line| line == "selected").unwrap();

    let done = |ui: &mut Ui, input: Input| Frame::Done { pane, bytes: input.encode() }.write(&mut ui.writer).unwrap();
    let button = Button::Left;
    // Nobody else does anything there.
    for (ui, expected) in [(&mut other, ""), (&mut ui, "sel")] {
        let (press, release) = (MouseAct::Press { button, link: None }, MouseAct::Release { button, followed: false });
        for (x, act) in [(1.0, press), (23.0, MouseAct::Move), (23.0, release)] {
            done(ui, mouse(x, y, act));
        }
        if !expected.is_empty() {
            shown.until(ui, "what is selected", |shown| shown.copy.page.lines.get(y).is_some_and(|line| line.selected == Some([0, 2])));
        }
        ui.send(Control::SelectedAsk { ask: 7, pane });
        let Control::Selected { text, .. } = ui.control(|control| matches!(control, Control::Selected { ask: 7, .. })) else { unreachable!() };
        assert_eq!(text, expected);
    }
    assert!(shown.copy.modes.selected);
    done(&mut ui, mouse(0.0, 0, MouseAct::Press { button: Button::Right, link: None }));
    let Control::Copied { text, .. } = ui.control(|control| matches!(control, Control::Copied { .. })) else { unreachable!() };
    assert_eq!(text, "sel");
    ui.shutdown();
}

/// Keys as a window types them while it has copy mode on: each says what it is
/// there, and to the shell.
fn keys(typed: &str) -> impl Iterator<Item = Input> {
    typed.chars().map(|typed| {
        let key = match typed {
            letter if letter.is_ascii_alphabetic() => Key::Letter(letter.to_ascii_uppercase()),
            digit if digit.is_ascii_digit() => Key::Digit(digit as u8 - b'0'),
            '\x1b' => Key::Escape,
            '\r' => Key::Enter,
            '/' => Key::Slash,
            '*' => Key::Digit(8),
            _ => Key::Other,
        };
        let modifiers = Modifiers { shift: typed.is_ascii_uppercase() || typed == '*', ..Modifiers::NONE };
        let mut keys = vec![keys::Event::Key { key, modifiers }];
        keys.extend((!typed.is_control()).then(|| keys::Event::Text(typed.into())));
        Input::Typed { number: 0, keys, or: vec![Input::Type(typed.into())] }
    })
}

/// A pane with copy mode on, as the window that shows it has it.
struct Copied {
    ui: Ui,
    pane: PaneId,
    /// Of what was typed last, or of the start of copy mode after it.
    number: u32,
    shown: Watched,
}

impl Copied {
    /// A pane that has printed "line 1" to "line 100", with no copy yet.
    fn new(session: &str) -> Self {
        let mut ui = Ui::connect(session);
        let pane = ui.spawn(SHELL, size(80, 24)).pane;
        ui.send(Control::Ready { pane });
        let mut shown = Watched::new(&mut ui, pane, 1);
        shown.until(&mut ui, "a prompt", |shown| !shown.text().trim().is_empty());
        ui.input(pane, os!("for /l %i in (1,1,100) do @echo line %i\r", "i=1; while [ $i -le 100 ]; do echo line $i; i=$((i+1)); done\r"));
        shown.until(&mut ui, "the last line", |shown| shown.text().contains("\nline 100\n") && shown.text().trim_end().ends_with('>'));
        Self { ui, pane, number: 0, shown }
    }

    fn does(&mut self, what: Copying) {
        self.ui.done(self.pane, Input::Copying(what));
    }

    fn open(&mut self, number: u32) {
        self.does(Copying::Open { number, size: [80, 24] });
        self.start(false);
    }

    fn start(&mut self, wheel: bool) {
        self.number += 1;
        self.does(Copying::Start(Start { number: self.number, wheel, padding: 0, words: vec![r"\S+".into()] }));
    }

    fn types(&mut self, typed: &str) {
        for mut input in keys(typed) {
            self.number += 1;
            if let Input::Typed { number, .. } = &mut input {
                *number = self.number;
            }
            self.ui.done(self.pane, input);
        }
    }

    /// What is seen of the copy once that is as `wanted`.
    fn seen(&mut self, what: &str, wanted: impl Fn(&Shown) -> bool) -> Shown {
        self.shown.until(&mut self.ui, what, |shown| shown.copy.copy.as_ref().is_some_and(&wanted));
        self.shown.copy.copy.clone().unwrap()
    }

    fn said(&mut self) -> Said {
        let Control::Copying { said, .. } = self.ui.control(|control| matches!(control, Control::Copying { .. })) else { unreachable!() };
        said
    }

    /// The row on the screen that reads `text`.
    fn row(&self, text: &str) -> u64 {
        let row = self.shown.text().lines().position(|line| line == text).unwrap_or_else(|| panic!("no {text}:\n{}", self.shown.text()));
        self.shown.copy.copy.as_ref().unwrap().top + row as u64
    }

    fn copied(&mut self) -> String {
        let Control::Copied { text, .. } = self.ui.control(|control| matches!(control, Control::Copied { .. })) else { unreachable!() };
        text
    }
}

fn cursor(shown: &Shown) -> CellPosition {
    shown.mode.as_ref().expect("copy mode").cursor
}

#[test]
fn copy_mode_is_on_a_copy_that_only_the_window_with_it_sees() {
    let session = session("copy");
    let mut one = Copied::new(&session);
    let mut other = Ui::connect(&session);
    let mut live = Watched::new(&mut other, one.pane, 1);
    let mut small = Watched::new(&mut one.ui, one.pane, MINIATURE);
    // What is typed right after is for it, before there is anything to see.
    one.open(1);
    one.types("gg");
    let shown = one.seen("the first rows", |shown| shown.mode.is_some() && shown.top == 0);
    assert_eq!((shown.number, cursor(&shown).y), (1, 0));
    assert_eq!(shown.marks.iter().map(|(mark, _)| *mark).collect::<Vec<_>>(), [Mark::Cursor]);
    let first = one.row("line 1");

    // What is not typed in it goes to the shell, and is not seen there.
    let pane = one.pane;
    one.ui.input(pane, &typed("echo else^where\r"));
    live.until(&mut other, "what was typed elsewhere", |live| live.text().contains("\nelsewhere\n"));
    small.until(&mut one.ui, "that in the miniature", |small| small.text().contains("\nelsewhere\n"));
    assert!(live.copy.copy.is_none() && small.copy.copy.is_none());
    one.types("G");
    let last = one.seen("the last row", |shown| shown.top > 0);
    assert!(!one.shown.text().contains("elsewhere"), "{}", one.shown.text());

    // Two lines from a count, copied where they are typed.
    one.types(&format!("{}G0Vj", first + 1));
    let shown = one.seen("a selection of lines", |shown| cursor(shown).y == first + 1);
    assert_eq!(shown.mode.unwrap().selects, Some(Selects::Lines));
    one.ui.send(Control::SelectedAsk { ask: 7, pane });
    let Control::Selected { text, .. } = one.ui.control(|control| matches!(control, Control::Selected { ask: 7, .. })) else { unreachable!() };
    assert_eq!(text, "line 1\nline 2\n");
    one.types("y");
    assert_eq!(one.copied(), "line 1\nline 2\n");
    let yanked = |shown: &Shown| shown.marks.iter().any(|(mark, _)| matches!(mark, Mark::Yanked(_)));
    one.seen("the yank", yanked);
    one.seen("no yank", |shown| !yanked(shown));

    // What is at both cursors.
    one.ui.send(Control::AtCursorAsk { ask: 8, pane });
    let Control::AtCursor { at, .. } = one.ui.control(|control| matches!(control, Control::AtCursor { .. })) else { unreachable!() };
    assert_eq!((at.copy_line.as_str(), at.copy_line_before.as_str()), ("line 2", ""));
    assert!(at.line.ends_with('>'), "{at:?}");

    // What is typed after the key that leaves is for the shell.
    one.types(&typed("\x1becho af^ter\r"));
    assert!(matches!(one.said(), Said::Ended { .. }));
    one.shown.until(&mut one.ui, "the shell again", |shown| shown.copy.copy.is_none() && shown.text().contains("\nafter\n"));
    // Another copy has what there is by then, and goes when the window says.
    one.open(2);
    one.seen("another copy", |shown| shown.number == 2 && shown.top > last.top);
    assert!(one.shown.text().contains("\nafter\n"));
    one.does(Copying::Close);
    one.shown.until(&mut one.ui, "the shell", |shown| shown.copy.copy.is_none());
    one.ui.shutdown();
}

#[test]
fn a_search_in_a_copy_is_picked_from_in_the_bar_that_a_key_opens() {
    let session = session("copy-search");
    let mut one = Copied::new(&session);
    one.open(1);
    one.types("gg/6");
    // The bar's, once the window says that it has the keys.
    assert_eq!(one.said(), Said::Search { typed: one.number - 1, backward: false });
    one.does(Copying::Search(Search::Open { backward: false }));
    one.does(Copying::TakenUp);
    one.does(Copying::Search(Search::Query { text: r"line \d5$".into(), regex: true }));
    let found = |shown: &Shown| shown.mode.as_ref()?.found.clone();
    let shown = one.seen("the matches", |shown| found(shown).is_some_and(|found| found.matches == 9));
    let mark = |shown: &Shown, wanted| shown.marks.iter().find(|(mark, _)| *mark == wanted).map(|(_, ranges)| ranges.clone());
    // The first from the top, which the cursor goes to only once it is accepted.
    let picked = one.row("line 15");
    assert_eq!((found(&shown), cursor(&shown).y), (Some(Found { matches: 9, picked: Some(8), error: None }), 0));
    assert_eq!(mark(&shown, Mark::Picked).unwrap()[0].start, CellPosition { x: 0, y: picked });
    assert_eq!(mark(&shown, Mark::Cursor), None);

    // It is accepted before the matches of what was typed last are there, and
    // what comes after is done from there.
    one.does(Copying::Search(Search::Query { text: "line 2".into(), regex: false }));
    one.does(Copying::Search(Search::Accept));
    one.types("nj");
    let shown = one.seen("the match after", |shown| shown.mode.as_ref().unwrap().found.is_none() && cursor(shown).y > 0);
    assert_eq!(cursor(&shown).y, one.row("line 21"));

    // One that is canceled leaves the last, and the cursor.
    one.does(Copying::Search(Search::Open { backward: true }));
    one.does(Copying::Search(Search::Query { text: "(".into(), regex: true }));
    one.seen("what is wrong with it", |shown| found(shown).is_some_and(|found| found.error.is_some()));
    one.does(Copying::Search(Search::Cancel));
    let shown = one.seen("the last search", |shown| found(shown).is_none() && mark(shown, Mark::Found).is_some());
    assert_eq!(cursor(&shown).y, one.row("line 21"));

    // A narrower one has the same lines, found again.
    one.does(Copying::Resize([4, 24]));
    let shown = one.seen("the narrower copy", |shown| cursor(shown).y > 40 && mark(shown, Mark::Found).is_some());
    assert_eq!(one.shown.copy.page.columns, 4);
    assert_eq!(cursor(&shown).y % 2, one.row("line") % 2);
    one.ui.shutdown();
}

#[test]
fn a_copy_is_hinted_scrolled_and_split() {
    let session = session("copy-hints");
    let mut one = Copied::new(&session);
    // A quick select over the shell needs no copy mode.
    one.does(Copying::Open { number: 1, size: [80, 24] });
    one.does(Copying::Hints { patterns: vec![r"9\d$".into(), "(".into()] });
    let hints = |said| if let Said::Hints(hints) = said { hints } else { panic!("{said:?}") };
    let found = hints(one.said());
    let shown = one.seen("the hints", |shown| shown.hints == Some(found.number));
    assert_eq!((shown.mode, shown.top, found.typed, found.origin), (None, found.top, None, None));
    let texts: Vec<_> = found.hints.iter().map(|hint| hint.text.as_str()).collect();
    assert_eq!(texts, ["90", "91", "92", "93", "94", "95", "96", "97", "98", "99"]);
    one.does(Copying::PageHints { down: false });
    assert!(hints(one.said()).top < found.top);

    // Copy mode lands on one, and yanks from there to a line that is hinted.
    let target = found.hints[2].range.start;
    one.start(true);
    one.does(Copying::Land { cell: target, columns: 80 });
    one.types("Yab");
    let found = hints(one.said());
    assert_eq!((found.typed, found.origin), (Some(one.number - 2), Some(target)));
    let to = found.hints.iter().find(|hint| hint.range.start.y == target.y + 2).unwrap().range.start;
    one.does(Copying::TakenUp);
    one.does(Copying::YankTo(to));
    assert_eq!(one.copied(), "line 92\nline 93\nline 94\n");

    // The wheel, which opened it, leaves it at the end.
    one.does(Copying::Scroll { rows: -9, down: false });
    let shown = one.seen("rows further up", |shown| shown.mode.is_some() && shown.hints.is_none() && shown.top < found.top);
    one.does(Copying::Scroll { rows: 1, down: true });
    one.seen("one down", |now| now.top == shown.top + 1);
    one.does(Copying::Scroll { rows: 99, down: true });
    assert_eq!(one.said(), Said::Ended { after: one.number });
    one.ui.shutdown();
}

/// A window that is far away does much before it hears what came of a key: here
/// it hears nothing until all is done.
#[test]
fn what_a_window_does_before_it_hears_of_a_key_is_done_as_if_it_had() {
    let session = session("copy-ahead");
    let mut one = Copied::new(&session);
    one.open(1);
    // What was typed after the key that leaves, behind a search that is waited
    // for, is the shell's.
    one.does(Copying::Search(Search::Open { backward: false }));
    one.does(Copying::Search(Search::Query { text: "line".into(), regex: false }));
    one.does(Copying::Search(Search::Accept));
    // The first Escape only clears what was found.
    one.types("\x1b\x1b");
    let left = one.number;
    one.types(&typed("echo af^ter\r"));
    assert_eq!(one.said(), Said::Ended { after: left });
    one.shown.until(&mut one.ui, "the shell", |shown| shown.copy.copy.is_none() && shown.text().contains("\nafter\n"));

    // Copy mode that is started again is on the rows as they are by then.
    one.start(false);
    one.types("\x1b");
    let left = one.number;
    one.types(&typed("echo mo^re\r"));
    one.start(false);
    one.types("gg0");
    one.does(Copying::Scroll { rows: 0, down: false });
    assert_eq!(one.said(), Said::Ended { after: left });
    assert!(left < one.number);
    let shown = one.seen("copy mode again", |shown| shown.mode.is_some() && shown.top == 0);
    assert_eq!((shown.number, cursor(&shown)), (1, CellPosition { x: 0, y: 0 }));

    // What a search that is still going on finds does not move the rows that are
    // hinted, nor does the wheel; the cursor goes there after.
    let first = one.row("line 1");
    one.types(&format!("{}G0Y", first + 1));
    one.does(Copying::CloseHints);
    one.does(Copying::TakenUp);
    one.types("*Y");
    one.does(Copying::Scroll { rows: 50, down: true });
    one.does(Copying::ScrollLine { down: true });
    let hints = |said| if let Said::Hints(hints) = said { hints } else { panic!("{said:?}") };
    one.said();
    let found = hints(one.said());
    let shown = one.seen("the hints", |shown| shown.hints == Some(found.number));
    assert_eq!((shown.top, cursor(&shown)), (found.top, CellPosition { x: 0, y: first }));
    one.does(Copying::CloseHints);
    one.does(Copying::TakenUp);
    one.seen("the next line", |shown| shown.hints.is_none() && cursor(shown).y > first);

    // A window can have no room at all for a moment.
    one.does(Copying::Resize([0, 0]));
    one.does(Copying::Resize([80, 24]));
    one.types("gg");
    one.seen("the first rows", |shown| shown.top == 0 && cursor(shown).y == 0);
    one.ui.shutdown();
}

#[test]
fn a_picker_lists_what_a_copy_has_and_its_rows_are_found_in_it_at_another_width() {
    let session = session("copy-picker");
    let mut one = Copied::new(&session);
    let lists = CopyLists { regex: r"^line \d+".into(), prompts: false, unique: true, source_order: false };
    let pane = one.pane;
    let ask = |ask, copy| Control::CopyPickerAsk { ask, pane, copy, lists: lists.clone() };
    // Of no copy there is none.
    one.ui.send(ask(1, 1));
    one.ui.control(|control| matches!(control, Control::PickerRefused { ask: 1, .. }));
    one.does(Copying::Open { number: 1, size: [80, 24] });
    one.ui.send(ask(2, 1));
    let opened = one.ui.control(|control| matches!(control, Control::PickerOpen { ask: Some(2), .. }));
    let Control::PickerOpen { picker, .. } = opened else { unreachable!() };
    // What is printed after the copy was made is not in it.
    one.ui.input(pane, "echo line 991\r");
    let found = one.ui.query(picker, 0, "");
    assert_eq!((found.matched, found.rows[0].1.as_str(), found.rows[99].1.as_str()), (100, "line 100", "line 1"));
    let found = one.ui.query(picker, 1, "line 99");
    assert_eq!((found.matched, found.rows[0].1.as_str()), (1, "line 99"));

    // The rows around it show for it.
    let said = PickerSaid::Preview { request: 7, serial: found.serial, row: found.rows[0].0 };
    one.ui.send(Control::Picker { picker, said });
    let previewed = one.ui.frame(|frame| matches!(frame, Frame::Previewed { request: 7, .. }));
    let Frame::Previewed { kind: PreviewKind::Rows, bytes, .. } = previewed else { panic!("{previewed:?}") };
    let part = Part::decode(&bytes).unwrap();
    let first = part.first;
    let rows = part.rows().unwrap();
    let cell = found.ranges[0].start;
    assert_eq!(rows.row(cell.y - first).unwrap().text, "line 99");
    assert_eq!(rows.row(cell.y - first + 1).unwrap().text, "line 100");

    // The copy is laid out anew meanwhile: "line" and " 99" are two rows of it.
    one.does(Copying::Resize([4, 24]));
    one.start(false);
    one.does(Copying::Land { cell: CellPosition { x: 5, ..cell }, columns: 80 });
    one.types("yiw");
    assert_eq!(one.copied(), "99");
    assert!(cursor(&one.seen("the cell", |shown| shown.mode.is_some())).y > cell.y);
    one.ui.shutdown();
}

/// A program that never ends its hold on the screen (mode 2026) holds it for a
/// second.
#[test]
fn a_screen_that_is_held_for_good_shows_all_the_same() {
    let session = session("hold");
    let mut ui = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(80, 24)).pane;
    ui.send(Control::Ready { pane });
    let mut shown = Watched::new(&mut ui, pane, 1);
    shown.until(&mut ui, "a prompt", |shown| !shown.text().trim().is_empty());
    // Every prompt begins a hold, and what is typed after it is held.
    ui.input(pane, os!("prompt $E[?2026hheld$G\r", "PS1=$(printf '\\033[?2026hheld>')\r"));
    shown.until(&mut ui, "the prompt that holds", |shown| shown.text().contains("\nheld>\n"));
    ui.input(pane, "echo typed");
    shown.until(&mut ui, "what was typed", |shown| shown.text().contains("held>echo typed"));
    ui.shutdown();
}

/// Set in a pane's shell to make this test program stand in for one that
/// talks to the UI, such as npick. See `a_program_in_a_shell`.
const PROGRAM: &str = "NTERM_TEST_PROGRAM";

/// Not a test of its own: run from a pane's shell by the tests below. It
/// sends `ask`, then prints what comes back, and leaves when told `quit`.
#[test]
fn a_program_in_a_shell() {
    use nterm_session::shell::{Event, Program};
    if std::env::var_os(PROGRAM).is_none() {
        return;
    }
    let mut program = Program::from_environment().expect("in a pane").expect("connect");
    // A daemon that refuses says so and closes, before this is sent or
    // after: what it said is read all the same.
    let _ = program.send(b"ask");
    loop {
        match program.receive(WAIT).expect("nothing came") {
            Event::Message(bytes) if bytes == b"quit" => std::process::exit(0),
            Event::Message(bytes) => println!("got:{}", String::from_utf8_lossy(&bytes)),
            Event::Closed => break println!("was:closed"),
            Event::Refused(why) => break println!("was:refused:{why}"),
            Event::Lost => break println!("was:lost"),
        }
    }
    std::process::exit(0);
}

impl Ui {
    /// A shell in a new pane, shown by this UI.
    /// A pane of `SHELL`, shown, at its prompt: what is typed after it is
    /// read by the shell, and shows after the prompt.
    fn shell(&mut self) -> PaneId {
        let pane = self.spawn(SHELL, size(200, 24)).pane;
        self.show(pane);
        self.prompt();
        pane
    }

    /// Read until the shell of the pane this UI shows is at its prompt.
    /// What is typed before then shows before the prompt, and what the
    /// shell answers follows the prompt on its line.
    fn prompt(&mut self) {
        self.until_text("the prompt", |text| text.trim_end().ends_with('>'));
    }

    /// Start the program in the pane's shell.
    fn run_program(&mut self, pane: PaneId) {
        let this = std::env::current_exe().unwrap();
        let line = os!(
            format!("set {PROGRAM}=1&\"{}\" --exact a_program_in_a_shell --nocapture\r", this.display()),
            format!("{PROGRAM}=1 '{}' --exact a_program_in_a_shell --nocapture\r", this.display()),
        );
        self.input(pane, &line);
    }

    /// Start the program and take its conversation as far as its first
    /// message.
    fn program(&mut self, pane: PaneId) -> u32 {
        self.run_program(pane);
        let Control::ShellOpen { channel, pane: opened } =
            self.control(|c| matches!(c, Control::ShellOpen { .. }))
        else {
            unreachable!()
        };
        assert_eq!(opened, pane);
        assert_eq!(self.said(), (channel, "ask".to_owned()));
        channel
    }

    /// The program's next message.
    fn said(&mut self) -> (u32, String) {
        match self.frame(|frame| matches!(frame, Frame::Shell { .. })) {
            Frame::Shell { channel, bytes } => (channel, String::from_utf8(bytes).unwrap()),
            _ => unreachable!(),
        }
    }

    fn say(&mut self, channel: u32, text: &str) {
        Frame::Shell { channel, bytes: text.as_bytes().to_vec() }.write(&mut self.writer).unwrap();
    }

    fn sees(&mut self, text: &str) {
        self.until_text(text, |screen| screen.contains(text));
    }

    fn closed(&mut self, channel: u32) {
        self.control(|c| matches!(c, Control::ShellClosed { channel: n } if *n == channel));
    }
}

#[test]
fn a_program_and_the_ui_showing_its_pane_talk_until_either_is_done() {
    let session = session("relay");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    // The shell is told where it is.
    ui.input(
        pane,
        os!(
            "echo at:%NTERM_DAEMON%:%NTERM_PANE%:%NTERM_DAEMON_PIPE%\r",
            "echo at:$NTERM_DAEMON:$NTERM_PANE:$NTERM_DAEMON_PIPE\r",
        ),
    );
    ui.sees(&format!("at:{session}:{pane}:{}", pipe::name(&session).unwrap()));

    // Both ways, and the UI is done first: the program is told.
    let channel = ui.program(pane);
    ui.say(channel, "answer");
    ui.sees("got:answer");
    ui.send(Control::ShellClosed { channel });
    ui.sees("was:closed");

    // The program is done first: the UI is told.
    let next = ui.program(pane);
    assert_ne!(next, channel);
    ui.say(next, "quit");
    ui.closed(next);

    // Nothing is passed to a conversation that is over.
    ui.say(next, "late");
    ui.panes();
    ui.shutdown();
}

#[test]
fn a_program_is_told_when_the_ui_leaves_its_pane() {
    let session = session("relay-leave");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    // The UI shows the pane's workspace no more.
    ui.program(pane);
    ui.leave(pane);
    ui.panes();
    assert!(ui.take(pane));
    ui.show(pane);
    ui.sees("was:closed");

    // The UI goes altogether.
    ui.input(pane, os!("cls\r", "printf '\\033[3J\\033[H\\033[2J'\r"));
    ui.until_text("a cleared screen", |screen| !screen.contains("was:closed"));
    ui.program(pane);
    // The pipe closes with the last handle to it.
    ui.connection.close();
    drop(ui);
    let mut ui = Ui::connect(&session);
    // Once the daemon has found the first gone.
    ui.sessions("a workspace left to wait", |told| told.iter().all(|told| !told.shown));
    assert!(ui.take(pane));
    ui.show(pane);
    ui.sees("was:closed");

    // The shell is ended under the program: the UI is told that too.
    let mut other = Ui::connect(&session);
    let second = other.shell();
    let channel = other.program(second);
    other.close(second);
    other.closed(channel);
    ui.shutdown();
}

#[test]
fn a_program_is_refused_for_no_pane_or_with_no_ui() {
    use nterm_session::shell::{Event, Program};
    let session = session("relay-refuse");
    let mut ui = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(200, 24)).pane;

    let nowhere = Program::connect(&session, pane + 100).unwrap();
    assert!(matches!(nowhere.receive(WAIT), Some(Event::Refused(_))));

    // Nothing shows the pane once its program is typed: what is typed
    // is taken from the UI that shows a pane. Its screen is read without
    // showing it.
    ui.show(pane);
    ui.run_program(pane);
    ui.change(pane, nterm_session::layout::Change::Leave);
    ui.until_shown(pane, "that it was refused", |text| text.contains("was:refused:no window is showing this pane"));
    ui.shutdown();
}

#[test]
fn a_shell_pastes_the_clipboard_of_the_ui_showing_its_pane() {
    let session = session("clipboard");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    // The daemon's own program, which the shell is told of, as an editor
    // there runs it.
    let paste = os!(
        "\"%NTERM_DAEMON_PROGRAM%\" clipboard paste --lf && echo :ok || echo :failed\r",
        "\"$NTERM_DAEMON_PROGRAM\" clipboard paste --lf && echo :ok || echo :failed\r",
    );
    let ask = |ui: &mut Ui| {
        ui.input(pane, paste);
        let Control::ShellOpen { channel, pane: opened } =
            ui.control(|c| matches!(c, Control::ShellOpen { .. }))
        else {
            unreachable!()
        };
        assert_eq!(opened, pane);
        let (said, asked) = ui.said();
        assert_eq!(said, channel);
        let asked: serde_json::Value = serde_json::from_str(&asked).unwrap();
        assert_eq!(asked, serde_json::json!({"type": "clipboard_read", "request_id": "clipboard"}));
        channel
    };

    // The text the UI gives is printed as it is, and nothing after it.
    let channel = ask(&mut ui);
    ui.say(channel, r#"{"type":"result","request_id":"clipboard","status":"ok","text":"from-the-window"}"#);
    ui.send(Control::ShellClosed { channel });
    ui.sees("from-the-window:ok");

    // Refused: said why, and failed.
    let channel = ask(&mut ui);
    let refused = r#"{"type":"result","request_id":"clipboard","status":"error","code":"denied","message":"not here"}"#;
    ui.say(channel, refused);
    ui.send(Control::ShellClosed { channel });
    ui.sees("nterm-daemon clipboard paste: not here");
    // A line of its own: the command typed has it too.
    ui.until_text("the paste failing", |text| text.lines().any(|line| line.trim() == ":failed"));

    // A UI that ends it without a word, as one from before this does.
    let channel = ask(&mut ui);
    ui.send(Control::ShellClosed { channel });
    ui.sees("it may be older than this daemon");
    ui.shutdown();
}

#[test]
fn uis_are_told_of_the_sessions_as_they_change() {
    let session = session("sessions");
    let mut ui = Ui::connect(&session);
    assert!(ui.sessions("none at first", |_| true).is_empty());

    // A shell is in the workspace that was made around it.
    let shell = SHELL;
    let lone = ui.spawn(shell, size(80, 24)).pane;
    let told = ui.sessions("a workspace", |told| told.len() == 1);
    let own = |session: &SessionInfo| session.id.starts_with(OWN) && session.panes.len() == 1 && session.layout.members() == [session.panes[0].pane];
    assert!(told.iter().all(own), "{told:?}");

    // A workspace is known by its name here, and by what it is called.
    // Its panes come in the order its layout has them.
    use nterm_session::layout::Change;
    let called = |session: &SessionInfo| session.layout.name.clone().unwrap_or_default();
    let panes = |told: &SessionInfo| told.panes.iter().map(|pane| pane.pane).collect::<Vec<_>>();
    let (b, tiled) = ui.workspace("two", size(80, 24));
    let a = ui.added("two", Change::AddPane { command: shell.into(), cwd: None, beside: Some(b), group: tiled, after: None, focus: false });
    ui.send(Control::LayoutChange { request: 1, session: "two".into(), change: Change::SetName { name: Some("second layout".into()) }, window: 0 });
    let told = ui.sessions("a session, and the other shell's", |told| {
        told.len() == 2 && told.iter().any(|session| session.id == "two" && called(session) == "second layout")
    });
    // They come by name.
    let (others, two) = (&told[0], &told[1]);
    assert_eq!((panes(two), panes(others)), (vec![b, a], vec![lone]));
    assert!(own(others), "{others:?}");

    // A workspace left with no pane is forgotten.
    let alone = told[0].id.clone();
    ui.send(Control::LayoutChange { request: 2, session: alone, change: Change::Close { pane: lone }, window: 0 });
    let told = ui.sessions("one session", |told| told.len() == 1 && told[0].id == "two");
    assert_eq!((panes(&told[0]), called(&told[0])), (vec![b, a], "second layout".to_owned()));

    // Another UI starts from what there is, and hears of what this one does.
    let mut other = Ui::connect(&session);
    let told = other.sessions("what there is", |told| told.len() == 1);
    assert!(told[0].shown);
    // A workspace that is left is shown by nothing.
    assert!(matches!(ui.asked("two", Change::Leave), Control::LayoutChanged { .. }));
    other.sessions("the leaving", |told| told.len() == 1 && !told[0].shown);
    let again = Change::Show { space: space(size(80, 24)) };
    assert!(matches!(ui.asked("two", again), Control::LayoutChanged { .. }));

    // A shell whose screen nobody asked for changes its title: nothing was
    // asked of the daemon, and the UIs are told. It is typed by the UI that
    // shows the pane's workspace, which need not have asked for the pane's
    // screen: what another types goes nowhere.
    other.input(b, "exit\r");
    ui.input(b, os!("title later\r", "printf '\\033]0;later\\007'\r"));
    other.sessions("the title", |told| {
        let titled = |pane: &PaneInfo| pane.title.as_deref().is_some_and(|title| title.contains("later"));
        told[0].panes.iter().any(titled)
    });

    // A session is told without its shells that have ended, and with none
    // left it is forgotten.
    ui.send(Control::LayoutChange { request: 3, session: "two".into(), change: Change::Close { pane: a }, window: 0 });
    let told = other.sessions("one shell", |told| told.len() == 1 && told[0].panes.len() == 1);
    assert_eq!((told[0].id.as_str(), panes(&told[0])), ("two", vec![b]));
    ui.send(Control::LayoutChange { request: 4, session: "two".into(), change: Change::Close { pane: b }, window: 0 });
    other.sessions("none", |told| told.is_empty());
    ui.shutdown();
}
#[test]
fn a_copy_resized_in_order_stays_the_same_as_the_daemon() {
    each_conpty("ordered", ordered_resizes);
}

/// A UI's copy of the screen is never given the whole again. After every step it
/// must be what the daemon has.
fn ordered_resizes(name: &str) {
    let session = session(name);
    let mut ui = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(80, 24));
    ui.show(pane.pane);
    ui.prompt();
    // More than a screen of lines, some of them longer than the screen is
    // wide, so there is history and there are wrapped lines.
    ui.input(
        pane.pane,
        os!(
            "for /l %i in (1,1,60) do @echo line-%i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\
             bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-%i\r",
            "i=1; while [ $i -le 60 ]; do echo line-$i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\
             bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-$i; i=$((i+1)); done\r",
        ),
    );
    ui.until_text("the lines", |text| text.contains("b-60\n"));
    ui.prompt();
    ui.input(pane.pane, "echo settled\r");
    ui.until_text("the prompt", |text| text.contains("\nsettled"));

    let mut failures = Vec::new();
    let steps: [(u16, u16); 12] = [
        (80, 40),
        (80, 12),
        (60, 12),
        (120, 30),
        (40, 10),
        (200, 50),
        (80, 24),
        (81, 24),
        (79, 24),
        (30, 60),
        (160, 8),
        (80, 24),
    ];
    for (at, (cols, rows)) in steps.into_iter().enumerate() {
        ui.resize(pane.pane, size(cols, rows));
        ui.until_size(cols, rows);
        if let Some(what) = ui.differs_from_daemon() {
            failures.push(format!("step {at} to {cols}x{rows}, at once: {what}"));
        }
        let marker = format!("step-{at}-done");
        ui.prompt();
        ui.input(pane.pane, &format!("echo {marker}\r"));
        ui.until_text("the step's echo", |text| text.contains(&format!("\n{marker}")));
        if let Some(what) = ui.differs_from_daemon() {
            failures.push(format!("step {at} to {cols}x{rows}, after output: {what}"));
        }
    }
    // Several sizes with no time between them, as a dragged edge sends.
    for cols in (60..=120).step_by(3) {
        ui.resize(pane.pane, size(cols, 30));
    }
    ui.prompt();
    ui.input(pane.pane, "echo dragged\r");
    ui.until_text("the echo after the drag", |text| text.contains("\ndragged"));
    std::thread::sleep(Duration::from_millis(500));
    if let Some(what) = ui.differs_from_daemon() {
        failures.push(format!("after a drag: {what}"));
    }
    ui.shutdown();
    assert!(failures.is_empty(), "{name}:\n{}", failures.join("\n"));
}

/// What the daemon's log says of the session, once it says what is wanted.
fn logged(session: &str, what: &str, wanted: impl Fn(&str) -> bool) -> String {
    let path = nterm_daemon::log::directory().join(format!("daemon-{session}.log"));
    let deadline = Instant::now() + WAIT;
    loop {
        let log = std::fs::read_to_string(&path).unwrap_or_default();
        if wanted(&log) {
            return log;
        }
        assert!(Instant::now() < deadline, "the log never said {what}:\n{log}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Of a pseudoconsole's host, a process of its own on Windows only.
#[cfg(windows)]
#[test]
fn a_pseudoconsole_that_goes_on_its_own_is_logged() {
    each_conpty("console-gone", |session| {
        let mut ui = Ui::connect(session);
        let pane = ui.shell();
        ui.input(pane, "echo ready\r");
        ui.until_text("the shell's echo", |text| text.contains("\nready"));
        // What runs a pseudoconsole is a process the daemon started, and
        // said which when the pane started.
        let said = format!("pane {pane}: its console's host is pid ");
        let log = logged(session, "the console's host", |log| log.contains(&said));
        let host = log.lines().find_map(|line| line.split_once(&said)).unwrap().1.to_owned();
        let ended = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("Stop-Process -Id {host} -Force -ErrorAction Stop"))
            .output()
            .unwrap();
        assert!(ended.status.success(), "{ended:?}");
        // Its output ends before the shell is known to have, and is said to,
        // with what became of the host: the code that what ended it gave,
        // which is -1 of `Stop-Process`.
        let ended = format!("pane {pane}: output ended (error ");
        let log = logged(session, "that the output ended", |log| log.contains(&ended));
        let became =
            format!("with its shell still running; its console's host, pid {host}, ended with 0xFFFFFFFF\n");
        assert!(log.contains(&became), "{log}");
        // Nothing more is taken for the shell, which is said as well. The
        // first bytes after may still be taken, so more than one are sent.
        // A shell the system ends with its host has no input to refuse.
        let refused = format!("pane {pane}: input not taken (error ");
        let exited = format!("pane {pane}: exited with ");
        let deadline = Instant::now() + WAIT;
        loop {
            let log = logged(session, "anything", |_| true);
            if log.contains(&refused) || log.contains(&exited) {
                break;
            }
            assert!(Instant::now() < deadline, "input was never refused");
            ui.input(pane, "echo more\r");
            std::thread::sleep(Duration::from_millis(50));
        }
        eprintln!("{session}:\n{}", logged(session, "anything", |_| true));
        ui.shutdown();
    });
}

/// What a picker the daemon runs said was found.
struct Rows {
    /// The names of its columns, of a picker that has them.
    header: Option<String>,
    serial: u64,
    query: String,
    matched_against: String,
    rows: Vec<(u64, String)>,
    /// The cells of those of a copy.
    ranges: Vec<CellRange>,
    matched: u64,
}
impl Rows {
    fn texts(&self) -> Vec<&str> {
        let mut texts: Vec<&str> = self.rows.iter().map(|(_, text)| text.as_str()).collect();
        texts.sort();
        texts
    }
}

/// A folder of a few files and folders, removed when dropped.
struct Tree(std::path::PathBuf);
impl Tree {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!("nterm-pick-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in ["a/alpha.txt", "a/beta.txt", "b/gamma.rs", "top.md"] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file).unwrap();
        }
        Self(root)
    }
    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program that has asked the daemon for a picker.
struct Asker(nterm_session::shell::Program);
impl Asker {
    fn ask(session: &str, pane: PaneId, picker: &str, params: serde_json::Value) -> Self {
        let mut program = nterm_session::shell::Program::pick(session, pane).expect("connect");
        let open = serde_json::json!({
            "type": "open", "request_id": "r1", "picker": picker, "params": params,
        });
        // Refused already for a pane there is not, and nothing more is read.
        let _ = program.send(open.to_string().as_bytes());
        Self(program)
    }
    /// What the daemon says next.
    fn told(&self) -> serde_json::Value {
        use nterm_session::shell::Event;
        match self.0.receive(WAIT).expect("the daemon said nothing") {
            Event::Message(bytes) => serde_json::from_slice(&bytes).unwrap(),
            Event::Closed => serde_json::json!({"type": "closed"}),
            Event::Refused(why) => serde_json::json!({"type": "refused", "message": why}),
            Event::Lost => serde_json::json!({"type": "lost"}),
        }
    }
    /// How the picker ended: its status, and the rest of the result.
    fn result(&self) -> (String, serde_json::Value) {
        let told = self.told();
        assert_eq!((&told["type"], &told["request_id"]), (&"result".into(), &"r1".into()), "{told}");
        (told["status"].as_str().unwrap().to_owned(), told)
    }
}

impl Ui {
    /// A program asks for a picker over `pane`, and this UI is asked to
    /// show it.
    fn picker(
        &mut self,
        session: &str,
        pane: PaneId,
        name: &str,
        params: serde_json::Value,
    ) -> (Asker, u32) {
        let asker = Asker::ask(session, pane, name, params);
        let Control::PickerOpen { picker, pane: Some(over), .. } =
            self.control(|c| matches!(c, Control::PickerOpen { .. }))
        else {
            unreachable!()
        };
        assert_eq!(over, pane);
        let opened = asker.told();
        assert_eq!((&opened["type"], &opened["request_id"]), (&"opened".into(), &"r1".into()));
        (asker, picker)
    }

    /// Ask a picker for `query`, and take what it finds until its source
    /// has all it will have.
    fn query(&mut self, picker: u32, revision: u64, query: &str) -> Rows {
        self.send(Control::Picker { picker, said: PickerSaid::Query { revision, query: query.into(), rows: 200 } });
        loop {
            let found = self
                .control(|c| matches!(c, Control::PickerRows { picker: of, .. } if *of == picker));
            let Control::PickerRows {
                serial, revision: of, query, matched_against, rows, matched, done, header, ..
            } = found
            else {
                unreachable!()
            };
            self.send(Control::Picker { picker, said: PickerSaid::Seen { serial } });
            if of == revision && done {
                let ranges = rows.iter().filter_map(|row| row.range).collect();
                let rows = rows.into_iter().map(|row| (row.index, row.text)).collect();
                return Rows { serial, query, matched_against, rows, ranges, matched, header };
            }
        }
    }
}

#[test]
fn a_program_is_run_a_picker_of_files_and_given_the_one_chosen() {
    let session = session("pick-files");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("files");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = serde_json::json!({"cwd": tree.path()});
    let (asker, picker) = ui.picker(&session, pane, "Files", params);

    // Everything under the folder, said from there, and not the folders.
    let all = ui.query(picker, 0, "");
    assert_eq!(all.texts(), [native("a/alpha.txt"), native("a/beta.txt"), native("b/gamma.rs"), "top.md".into()]);
    assert_eq!(all.matched, 4);

    let some = ui.query(picker, 1, "gam");
    assert_eq!((some.query.as_str(), some.matched_against.as_str()), ("gam", "gam"));
    assert_eq!(some.texts(), [native("b/gamma.rs")]);

    // The UI says only which row; the program is given what it is.
    let (row, _) = some.rows[0];
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row } });
    let (status, result) = asker.result();
    assert_eq!(status, "accepted");
    assert_eq!(result["query"], "gam");
    assert_eq!(result["selected"][0]["text"], native("b/gamma.rs"));
    let whole = tree.0.join("b").join("gamma.rs");
    assert_eq!(result["selected"][0]["value"], whole.to_string_lossy().as_ref());
    // The conversation is over, and the daemon closed it.
    assert!(matches!(asker.told()["type"].as_str(), Some("closed" | "lost")));
    // Nothing is said of a picker that is over.
    ui.send(Control::Picker { picker, said: PickerSaid::Query { revision: 2, query: "a".into(), rows: 200 } });
    ui.panes();
    ui.shutdown();
}

#[test]
fn a_picker_of_folders_and_the_ways_a_ui_ends_one() {
    let session = session("pick-folders");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("folders");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = || {
        let roots = serde_json::to_string(&[tree.path()]).unwrap();
        serde_json::json!({"roots": roots, "query": "b"})
    };

    // It starts with the query it was asked for with.
    let asker = Asker::ask(&session, pane, "Directories", params());
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, label, query, .. } = opened else { unreachable!() };
    assert_eq!((label.as_str(), query.as_str()), ("Directories", "b"));
    assert_eq!(asker.told()["type"], "opened");
    assert_eq!(ui.query(picker, 0, "b").texts(), ["b"]);
    // With nothing typed, the folder it looks under too: `.`, as its
    // rows are from it.
    assert_eq!(ui.query(picker, 1, "").texts(), [".", "a", "b"]);

    // Closed with nothing chosen.
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // Not shown at all.
    let (asker, picker) = ui.picker(&session, pane, "Directories", params());
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: Some("busy".into()), row: None } });
    let (status, result) = asker.result();
    assert_eq!(status, "error");
    assert_eq!((&result["code"], &result["message"]), (&"refused".into(), &"busy".into()));

    // A row it was not sent.
    let (asker, picker) = ui.picker(&session, pane, "Directories", params());
    let found = ui.query(picker, 0, "");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: 9999 } });
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["code"]), ("error", &"no_such_row".into()));
    ui.shutdown();
}

#[test]
fn a_picker_ends_when_its_program_or_its_ui_goes() {
    let session = session("pick-ends");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("ends");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = || serde_json::json!({"cwd": tree.path()});
    let closed = |ui: &mut Ui, picker: u32| {
        ui.control(|c| matches!(c, Control::PickerClosed { picker: of, .. } if *of == picker));
    };

    // The program says it is done with it.
    let (mut asker, picker) = ui.picker(&session, pane, "Files", params());
    asker.0.send(b"{\"type\":\"cancel\"}").unwrap();
    closed(&mut ui, picker);
    assert_eq!(asker.result().0, "cancelled");

    // The program goes.
    let (asker, picker) = ui.picker(&session, pane, "Files", params());
    drop(asker);
    closed(&mut ui, picker);

    // The UI shows the pane's workspace no more.
    let (asker, picker) = ui.picker(&session, pane, "Files", params());
    ui.change(pane, nterm_session::layout::Change::Leave);
    closed(&mut ui, picker);
    assert_eq!(asker.result().0, "cancelled");
    assert!(ui.take(pane));
    ui.show(pane);

    // The shell of the pane ends.
    let (asker, picker) = ui.picker(&session, pane, "Files", params());
    let mut other = Ui::connect(&session);
    let second = other.shell();
    let (theirs, _) = other.picker(&session, second, "Files", params());
    ui.close(pane);
    closed(&mut ui, picker);
    assert_eq!(asker.result().0, "cancelled");

    // The UI goes altogether.
    other.connection.close();
    drop(other);
    assert_eq!(theirs.result().0, "cancelled");
    ui.shutdown();
}

#[test]
fn what_a_program_says_before_its_picker_opens_and_a_second_it_asks_for() {
    let session = session("pick-order");
    let _pickers = with_pickers(&session);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let program = || Asker(nterm_session::shell::Program::pick(&session, pane).expect("connect"));

    // Rows given before a picker is asked for are left unanswered, and go
    // nowhere.
    let mut asker = program();
    asker.0.send(b"{\"type\":\"items\",\"request_id\":\"r0\",\"sequence\":0,\"items\":[{\"text\":\"early\"}]}").unwrap();
    asker.0.send(b"{\"type\":\"end_items\",\"request_id\":\"r0\"}").unwrap();
    // So is what is not understood, and a picker is opened after it all the
    // same: the next the program is told is that it is.
    asker.0.send(b"not a message").unwrap();
    asker.0.send(b"{\"type\":\"of a newer program\"}").unwrap();
    let opened = asker.say(serde_json::json!({"type": "open", "request_id": "r1", "picker": "items", "params": {}}));
    assert_eq!((&opened["type"], &opened["request_id"]), (&"opened".into(), &"r1".into()));
    let Control::PickerOpen { picker, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };

    // A second picker it asks for is not opened, and is left unanswered:
    // the next it is told is of the rows it gives the first.
    asker.0.send(b"{\"type\":\"open\",\"request_id\":\"r2\",\"picker\":\"items\",\"params\":{}}").unwrap();
    let ack = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"text": "late"},
    ]}));
    assert_eq!((&ack["type"], &ack["request_id"]), (&"ack".into(), &"r1".into()));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    assert_eq!(ui.query(picker, 0, "").texts(), ["late"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // A program that says it is done before it has asked for a picker is
    // let go, and no picker is ended for it.
    let mut asker = program();
    asker.0.send(b"{\"type\":\"cancel\"}").unwrap();
    assert_eq!(asker.told()["type"], "lost");

    // The next picker is the one after the first: none was opened between.
    let (asker, next) = ui.picker(&session, pane, "items", serde_json::json!({}));
    assert_eq!(next, picker + 1);
    drop(asker);
    ui.shutdown();
}

#[test]
fn a_picker_is_refused_for_what_cannot_be_shown_or_is_not_one() {
    let session = session("pick-refuse");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("refuse");
    let mut ui = Ui::connect(&session);
    let pane = ui.spawn(SHELL, size(200, 24)).pane;
    let params = serde_json::json!({"cwd": tree.path()});

    let nowhere = Asker::ask(&session, pane + 100, "Files", params.clone());
    assert_eq!(nowhere.told()["type"], "refused");

    // Nothing shows the pane.
    let (status, result) = Asker::ask(&session, pane, "Files", params.clone()).result();
    assert_eq!((status.as_str(), &result["code"]), ("error", &"no_window".into()));

    ui.show(pane);
    let missing = tree.0.join("none").to_string_lossy().into_owned();
    for (name, params) in [
        ("themes", params),
        ("Files", serde_json::json!({})),
        ("Files", serde_json::json!({"cwd": missing})),
    ] {
        let (status, result) = Asker::ask(&session, pane, name, params).result();
        assert_eq!((status.as_str(), &result["code"]), ("error", &"bad_request".into()), "{result}");
    }
    ui.shutdown();
}

#[test]
fn a_client_that_comes_and_goes_before_it_is_waited_for_does_not_stop_the_next() {
    // The daemon's own listener, held here so that nothing waits on it
    // while the first client comes and goes.
    let session = session("came-and-went");
    let mut listener = pipe::Listener::bind(&session).unwrap();
    drop(pipe::connect(&session).unwrap());
    let first = listener.accept();
    if cfg!(windows) {
        let refused = first.err().expect("the client that went was not one");
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    }
    // On Unix it is taken, and its connection is already over.
    let client = std::thread::spawn({
        let session = session.clone();
        move || pipe::connect(&session).map(drop)
    });
    listener.accept().expect("the next client is taken");
    client.join().unwrap().unwrap();
}

impl Ui {
    /// Ask what shows for a row of an answer, and take the answer to that.
    fn preview(&mut self, picker: u32, request: u64, serial: u64, row: u64) -> Control {
        self.send(Control::Picker { picker, said: PickerSaid::Preview { request, serial, row } });
        self.control(
            |c| matches!(c, Control::PickerPreviewed { request: of, .. } if *of == request),
        )
    }
}

#[test]
fn a_ui_is_sent_what_shows_for_a_row_of_a_picker() {
    let session = session("pick-preview");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("preview");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    // Files: hidden, as nterm.files makes them, and the file as it is.
    let asker = Asker::ask(&session, pane, "Files", serde_json::json!({"cwd": tree.path()}));
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, preview, .. } = opened else { unreachable!() };
    assert_eq!(preview, Some(false));
    assert_eq!(asker.told()["type"], "opened");
    let found = ui.query(picker, 0, "gam");
    let (row, _) = found.rows[0];
    let shown = ui.preview(picker, 1, found.serial, row);
    let Control::PickerPreviewed { text, name, truncated, error, .. } = shown else { unreachable!() };
    // The tree's files hold their own names.
    assert_eq!((text.as_str(), name.as_deref()), ("b/gamma.rs", Some("gamma.rs")));
    assert_eq!((truncated, error), (false, None));

    // A row that is not one of an answer's is said to be none, and the
    // picker goes on.
    let shown = ui.preview(picker, 2, found.serial, 9999);
    let Control::PickerPreviewed { error, .. } = shown else { unreachable!() };
    assert!(error.is_some());
    assert_eq!(ui.query(picker, 1, "alp").texts(), [native("a/alpha.txt")]);

    // A picture is sent as the file it is, and not as text. It is made
    // after the picker opened: what is listed is found again by asking.
    let picture = [137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 255];
    std::fs::write(std::path::Path::new(&tree.path()).join("top.md"), picture).unwrap();
    std::fs::rename(
        std::path::Path::new(&tree.path()).join("top.md"),
        std::path::Path::new(&tree.path()).join("Top.PNG"),
    )
    .unwrap();
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");
    let (asker, picker) = ui.picker(&session, pane, "Files", serde_json::json!({"cwd": tree.path()}));
    let found = ui.query(picker, 0, "top");
    assert_eq!(found.texts(), ["Top.PNG"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Preview { request: 7, serial: found.serial, row: found.rows[0].0 } });
    let sent = ui.frame(|frame| matches!(frame, Frame::Previewed { .. }));
    let Frame::Previewed { picker: of, request, kind, bytes, .. } = sent else { unreachable!() };
    assert_eq!((of, request, kind), (picker, 7, nterm_session::protocol::PreviewKind::Image));
    assert_eq!(bytes, picture);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // Folders: what is in the one selected.
    let params = serde_json::json!({"cwd": tree.path()});
    let asker = Asker::ask(&session, pane, "Directories", params);
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, preview, .. } = opened else { unreachable!() };
    assert_eq!(preview, Some(false));
    assert_eq!(asker.told()["type"], "opened");
    let found = ui.query(picker, 0, "a");
    let (row, _) = found.rows.iter().find(|(_, text)| text == "a").unwrap().clone();
    let shown = ui.preview(picker, 1, found.serial, row);
    let Control::PickerPreviewed { text, name, .. } = shown else { unreachable!() };
    assert_eq!((text.as_str(), name), ("alpha.txt\nbeta.txt", None));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");
    ui.shutdown();
}

impl Asker {
    /// Say something more to the daemon, and take what it answers.
    fn say(&mut self, what: serde_json::Value) -> serde_json::Value {
        self.0.send(what.to_string().as_bytes()).expect("send");
        self.told()
    }
}

#[test]
fn a_picker_of_what_was_typed_lists_the_last_first_and_gives_a_command_whole() {
    let session = session("pick-history");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("history");
    // The second command is of two lines, and the first was typed twice.
    let typed = tree.0.join("history.txt");
    std::fs::write(&typed, "git status\r\nls`\r\n  -Force\r\ngit status\r\ncargo build\r\n").unwrap();
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    let params = serde_json::json!({"history": typed.to_string_lossy(), "query": "g", "position": "cursor"});
    let asker = Asker::ask(&session, pane, "History", params);
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, label, query, preview, at_cursor, .. } = opened else { unreachable!() };
    // No previews, and where the cursor is.
    assert_eq!((label.as_str(), query.as_str(), preview, at_cursor), ("History", "g", None, true));
    assert_eq!(asker.told()["type"], "opened");

    // The last typed first, each once, and a command of two lines as one.
    let all = ui.query(picker, 0, "");
    let texts: Vec<&str> = all.rows.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["cargo build", "git status", "ls`   -Force"]);
    // What matches stays in that order, whichever matches best.
    let some = ui.query(picker, 1, "s");
    let texts: Vec<&str> = some.rows.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["git status", "ls`   -Force"]);
    // There is nothing to show for a row.
    let (row, _) = some.rows[1];
    let Control::PickerPreviewed { error, .. } = ui.preview(picker, 1, some.serial, row) else { unreachable!() };
    assert!(error.is_some());

    // The program is given the command as it was typed, on its two lines.
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row } });
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["query"]), ("accepted", &"s".into()));
    assert_eq!(result["selected"][0]["text"], "ls`   -Force");
    assert_eq!(result["selected"][0]["value"], "ls\n  -Force");

    // A file there is not is refused, with no picker shown.
    let asker = Asker::ask(&session, pane, "History", serde_json::json!({"history": tree.0.join("none").to_string_lossy()}));
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["code"]), ("error", &"bad_request".into()));
    ui.shutdown();
}

#[test]
fn a_picker_of_rows_its_program_gives_and_what_the_program_is_told_of_one() {
    let session = session("pick-items");
    let _pickers = with_pickers(&session);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    let mut asker = Asker::ask(&session, pane, "items", serde_json::json!({"label": "Completions"}));
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, label, preview, at_cursor, .. } = opened else { unreachable!() };
    assert_eq!((label.as_str(), preview, at_cursor), ("Completions", None, false));
    // It takes the program's rows, and says so.
    let opened = asker.told();
    assert_eq!((&opened["type"], &opened["rows"]), (&"opened".into(), &true.into()));

    // Each lot of rows is answered by its number.
    let ack = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"id": "a", "text": "Get-Item", "value": "Get-Item"},
        {"id": "b", "text": "Get-ChildItem", "value": {"x": 1}},
    ]}));
    assert_eq!((&ack["type"], &ack["request_id"], &ack["sequence"]), (&"ack".into(), &"r1".into(), &0.into()));
    // They are found before the program has given them all.
    ui.send(Control::Picker { picker, said: PickerSaid::Query { revision: 0, query: String::new(), rows: 200 } });
    loop {
        let found = ui.control(|c| matches!(c, Control::PickerRows { .. }));
        let Control::PickerRows { serial, rows, done, .. } = found else { unreachable!() };
        ui.send(Control::Picker { picker, said: PickerSaid::Seen { serial } });
        if rows.len() == 2 {
            assert!(!done);
            break;
        }
    }
    // A row with no name or value of its own: its place, and what it shows.
    let ack = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 1, "items": [
        {"text": "two\nlines"},
    ]}));
    assert_eq!((&ack["type"], &ack["sequence"]), (&"ack".into(), &1.into()));
    let ended = asker.say(serde_json::json!({"type": "end_items", "request_id": "r1", "last_sequence": 1}));
    assert_eq!((&ended["type"], &ended["request_id"]), (&"input_complete".into(), &"r1".into()));
    // Rows given after the last are not taken, and are answered all the same.
    let ack = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 2, "items": [
        {"text": "late"},
    ]}));
    assert_eq!(ack["type"], "ack");

    let all = ui.query(picker, 1, "");
    assert_eq!(all.texts(), ["Get-ChildItem", "Get-Item", "two lines"]);
    // The program is told its own name for the row chosen, and its value.
    let some = ui.query(picker, 2, "child");
    assert_eq!(some.texts(), ["Get-ChildItem"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row: some.rows[0].0 } });
    let (status, result) = asker.result();
    assert_eq!(status, "accepted");
    let chosen = &result["selected"][0];
    assert_eq!((&chosen["id"], &chosen["text"]), (&"b".into(), &"Get-ChildItem".into()));
    assert_eq!(chosen["value"], serde_json::json!({"x": 1}));

    let (mut asker, picker) = ui.picker(&session, pane, "items", serde_json::json!({}));
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"text": "one"}, {"text": "two\nlines"},
    ]}));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    let some = ui.query(picker, 0, "lines");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row: some.rows[0].0 } });
    let chosen = asker.result().1["selected"][0].clone();
    assert_eq!((&chosen["id"], &chosen["text"], &chosen["value"]), (&"1".into(), &"two lines".into(), &"two\nlines".into()));

    // Told at once that there are none, it is empty, and done.
    let (mut asker, picker) = ui.picker(&session, pane, "items", serde_json::json!({}));
    let ended = asker.say(serde_json::json!({"type": "end_items", "request_id": "r1", "last_sequence": null}));
    assert_eq!(ended["type"], "input_complete");
    let none = ui.query(picker, 0, "");
    assert_eq!((none.matched, none.texts().len()), (0, 0));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // A picker that lists something else says it takes no rows. Rows given
    // it all the same end it: what they were for would be lost.
    let tree = Tree::new("items");
    let mut asker = Asker::ask(&session, pane, "Files", serde_json::json!({"cwd": tree.path()}));
    let Control::PickerOpen { picker, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    let opened = asker.told();
    assert_eq!((&opened["type"], &opened["rows"]), (&"opened".into(), &false.into()));
    let refused = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [{"text": "x"}]}));
    assert_eq!((&refused["type"], &refused["status"], &refused["code"]), (&"result".into(), &"error".into(), &"bad_request".into()));
    assert_eq!(refused["message"], "this picker takes no rows");
    let closed = ui.control(|c| matches!(c, Control::PickerClosed { picker: of, .. } if *of == picker));
    let Control::PickerClosed { message, .. } = closed else { unreachable!() };
    assert_eq!(message.as_deref(), Some("this picker takes no rows"));
    ui.shutdown();
}

#[test]
fn a_picker_that_asks_for_text_gives_its_program_what_was_typed() {
    use nterm_session::protocol::PickerPrompt;
    let session = session("pick-prompt");
    let _pickers = with_pickers(&session);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    // The UI is told it is one, what to show with it, and what it opens with.
    let params = serde_json::json!({
        "prompt": " Grep: ", "placeholder": "<pattern>", "query": "fn", "position": "cursor",
    });
    let asker = Asker::ask(&session, pane, "prompt", params);
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, query, preview, at_cursor, prompt, keys, .. } = opened else { unreachable!() };
    let asks = PickerPrompt { prompt: Some("Grep:".into()), placeholder: "<pattern>".into() };
    assert_eq!(prompt, Some(asks));
    assert_eq!((query.as_str(), preview, at_cursor, keys.len()), ("fn", None, true, 0));
    assert_eq!(asker.told()["type"], "opened");

    // The program is given what was typed, as it is given a row.
    ui.send(Control::Picker { picker, said: PickerSaid::Submit { text: "fn \"main\" ".into() } });
    let (status, result) = asker.result();
    assert_eq!(status, "accepted");
    assert_eq!(result["query"], "fn \"main\" ");
    let chosen = &result["selected"][0];
    assert_eq!((&chosen["text"], &chosen["value"]), (&"fn \"main\" ".into(), &"fn \"main\" ".into()));
    assert!(matches!(asker.told()["type"].as_str(), Some("closed" | "lost")));

    // With nothing said of it, it shows nothing of its own; closed, nothing
    // was typed.
    let (asker, picker) = ui.picker(&session, pane, "prompt", serde_json::json!({}));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // Text is nothing to a picker of rows, which goes on.
    let (asker, picker) = ui.picker(&session, pane, "items", serde_json::json!({}));
    ui.send(Control::Picker { picker, said: PickerSaid::Submit { text: "typed".into() } });
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // It is a program's to ask for: a UI has its own.
    ui.send(Control::PickerAsk { ask: 5, pane, picker: "prompt".into(), params: Default::default() });
    let refused = ui.control(|c| matches!(c, Control::PickerRefused { .. }));
    let Control::PickerRefused { ask, message } = refused else { unreachable!() };
    assert_eq!(ask, 5);
    assert!(message.contains("for a program"), "{message}");
    ui.shutdown();
}

#[test]
fn a_picker_of_the_machines_file_takes_the_rows_its_program_gives_and_shows_what_it_said_of_them() {
    let session = session("pick-completions");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local completions = require("nterm.completions")
        return { pickers = {
          Completions = completions.powershell(),
          Help = completions.powershell { preview = completions.help() },
        } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let rows = serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"id": "0", "text": "-Path", "value": "-Path", "description": "[string[]] Path"},
        {"id": "1", "text": "-Recurse", "value": "-Recurse"},
    ]});
    let shows = |ui: &mut Ui, picker, request, query: &str| {
        let found = ui.query(picker, request, query);
        let Control::PickerPreviewed { text, error, .. } = ui.preview(picker, request, found.serial, found.rows[0].0) else {
            unreachable!()
        };
        (text, error)
    };

    // What the program said of a row, and of one it said nothing of, what it is.
    let params = serde_json::json!({"commandName": "Get-ChildItem", "position": "cursor"});
    let (mut asker, picker) = ui.picker(&session, pane, "Completions", params.clone());
    asker.say(rows.clone());
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    assert_eq!(shows(&mut ui, picker, 1, "path"), ("[string[]] Path".to_owned(), None));
    assert_eq!(shows(&mut ui, picker, 2, "recurse"), ("-Recurse".to_owned(), None));
    // The program is told the one chosen, as of the daemon's own.
    let some = ui.query(picker, 3, "path");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row: some.rows[0].0 } });
    assert_eq!(asker.result().1["selected"][0]["value"], "-Path");

    // Get-Help of the parameter, of the command it was opened with: what it
    // says of one, with or without the help text downloaded. It is run by
    // pwsh.exe, which is of Windows here.
    if cfg!(windows) {
        let (mut asker, picker) = ui.picker(&session, pane, "Help", params);
        asker.say(rows);
        asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
        let (text, error) = shows(&mut ui, picker, 1, "path");
        assert!(error.is_none() && text.contains("-Path <string[]>") && text.contains("Required?"), "{text} {error:?}");
        ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
        assert_eq!(asker.result().0, "cancelled");
    }
    ui.shutdown();
}

#[test]
fn a_program_says_what_shows_for_a_row_it_gave_as_one_to_ask_it_of() {
    let session = session("pick-asks");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local places = require("nterm.places")
        return { pickers = { Places = places.picker() } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    // Opened with a layout of the window's own, as a plugin's picker may be.
    let params = serde_json::json!({"label": "Find Usages", "position": "decompiled"});
    let mut asker = Asker::ask(&session, pane, "Places", params);
    let Control::PickerOpen { picker, preview, layout, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
    else {
        unreachable!()
    };
    assert!(preview.is_some());
    assert_eq!(layout.as_deref(), Some("decompiled"));
    // The program is told that it will be asked.
    let opened = asker.told();
    assert_eq!((&opened["rows"], &opened["previews"]), (&true.into(), &true.into()), "{opened}");
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"id": "seven", "text": "Decompiled", "value": "0", "asks": true},
        {"id": "plain", "text": "Said", "value": "just text"},
    ]}));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    let answer = |asker: &mut Asker, what: serde_json::Value| asker.0.send(what.to_string().as_bytes()).expect("send");
    let any = |c: &Control| matches!(c, Control::PickerPreviewed { .. });
    let rest = |ui: &mut Ui, request, serial, row| {
        ui.send(Control::Picker { picker, said: PickerSaid::Preview { request, serial, row } })
    };

    // The row that asks: its program is asked, by its own name for the row,
    // and what it answers is what shows.
    let found = ui.query(picker, 1, "decompiled");
    let (serial, asks) = (found.serial, found.rows[0].0);
    rest(&mut ui, 1, serial, asks);
    let asked = asker.told();
    assert_eq!(asked, serde_json::json!({"type": "preview", "request_id": "r1", "preview": 1, "id": "seven"}));
    answer(&mut asker, serde_json::json!({
        "type": "previewed", "request_id": "r1", "preview": 1,
        "text": "class A {}", "name": "A.cs", "extension": "cs", "syntax": "Auto", "line": 1,
    }));
    let Control::PickerPreviewed { request, text, name, line, syntax, extension, error, .. } = ui.control(any) else {
        unreachable!()
    };
    assert_eq!((request, text.as_str(), name.as_deref(), line), (1, "class A {}", Some("A.cs"), Some(1)));
    assert_eq!((syntax.as_deref(), extension.as_deref(), error), (Some("Auto"), Some("cs"), None));

    // Asked twice before it answers, only the last answer is passed on; and
    // it may say that it has nothing to show, and why.
    rest(&mut ui, 2, serial, asks);
    rest(&mut ui, 3, serial, asks);
    assert_eq!((&asker.told()["preview"], &asker.told()["preview"]), (&2.into(), &3.into()));
    answer(&mut asker, serde_json::json!({"type": "previewed", "request_id": "r1", "preview": 2, "text": "too late"}));
    answer(&mut asker, serde_json::json!({"type": "previewed", "request_id": "r1", "preview": 3, "error": "It could not be decompiled"}));
    let Control::PickerPreviewed { request, error, .. } = ui.control(any) else { unreachable!() };
    assert_eq!((request, error.as_deref()), (3, Some("It could not be decompiled")));

    // A row that does not ask shows what the picker's file says, and the
    // program is asked nothing. What it says of a row left is not shown.
    let found = ui.query(picker, 2, "said");
    rest(&mut ui, 4, found.serial, asks);
    assert_eq!(asker.told()["preview"], 4);
    let said = found.rows[0].0;
    rest(&mut ui, 5, found.serial, said);
    let Control::PickerPreviewed { request, text, .. } = ui.control(any) else { unreachable!() };
    assert_eq!((request, text.as_str()), (5, "just text"));
    answer(&mut asker, serde_json::json!({"type": "previewed", "request_id": "r1", "preview": 4, "text": "left"}));
    rest(&mut ui, 6, found.serial, said);
    let Control::PickerPreviewed { request, text, .. } = ui.control(any) else { unreachable!() };
    assert_eq!((request, text.as_str()), (6, "just text"));

    // The program is told the row chosen, as of any picker.
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: asks } });
    assert_eq!(asker.result().1["selected"][0]["id"], "seven");
    ui.shutdown();
}

#[test]
fn a_picker_of_rows_its_program_gives_shows_them_in_the_columns_its_file_names() {
    let session = session("pick-given-columns");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local places = require("nterm.places")
        return { pickers = {
          Symbols = places.picker { columns = { "Kind", "Name", "Where" } },
          Both = { type = "Items", items = { { text = "a", value = "a" } }, columns = { "A" } },
        } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let (mut asker, picker) = ui.picker(&session, pane, "Symbols", serde_json::json!({}));
    // A row with fewer columns than there are, and one with none: its text.
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"text": "[Function] main  src/main.rs:3", "value": "src/main.rs:3:1:",
         "columns": ["Function", "main", "src/main.rs:3"]},
        {"text": "[Struct] Configuration", "value": "src/lib.rs:9:1:", "columns": ["Struct", "Configuration"]},
        {"text": "plain", "value": "p"},
    ]}));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    // Lined up under the names, as the lines a command prints are.
    let found = ui.query(picker, 0, "");
    assert_eq!(found.header.as_deref(), Some("Kind      Name           Where"));
    let shown: Vec<&str> = found.texts().into_iter().map(str::trim_end).collect();
    assert_eq!(shown, ["Function  main           src/main.rs:3", "Struct    Configuration", "plain"]);
    // What is typed is looked for in them, and the row is what was given.
    let found = ui.query(picker, 1, "config");
    assert_eq!(found.rows.len(), 1);
    // It shows as the picker's file says, by what the row is.
    let Control::PickerPreviewed { error, .. } = ui.preview(picker, 1, found.serial, found.rows[0].0) else {
        unreachable!()
    };
    assert!(error.is_some_and(|error| error.contains("lib.rs")), "its file, which is not there, was not looked for");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(asker.result().1["selected"][0]["value"], "src/lib.rs:9:1:");

    // Columns are for rows a program gives.
    let asker = Asker::ask(&session, pane, "Both", serde_json::json!({}));
    let (status, refused) = asker.result();
    assert_eq!((status.as_str(), &refused["code"]), ("error", &"bad_request".into()));
    assert!(refused["message"].as_str().unwrap().contains("columns are for rows a program gives"), "{refused}");
    ui.shutdown();
}

/// Rows in columns that come while something is typed are looked for in as
/// they come, from where the search had got to, and those found before
/// are lined up with those found after.
#[test]
fn rows_in_columns_given_while_something_is_typed_are_found_as_they_come() {
    let session = session("pick-given-columns-typed");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"return { pickers = { Symbols = { type = "Items", columns = { "Kind", "Name" } } } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let (mut asker, picker) = ui.picker(&session, pane, "Symbols", serde_json::json!({}));
    ui.send(Control::Picker { picker, said: PickerSaid::Query { revision: 1, query: "main".into(), rows: 200 } });
    // What is found of `main` once `until` says it is all there.
    let found = |ui: &mut Ui, until: &dyn Fn(u64, bool) -> bool| -> (Option<String>, Vec<String>) {
        loop {
            let Control::PickerRows { serial, revision, rows, matched, done, header, .. } =
                ui.control(|c| matches!(c, Control::PickerRows { picker: of, .. } if *of == picker))
            else {
                unreachable!()
            };
            ui.send(Control::Picker { picker, said: PickerSaid::Seen { serial } });
            if revision == 1 && until(matched, done) {
                let mut texts: Vec<String> = rows.into_iter().map(|row| row.text.trim_end().to_owned()).collect();
                texts.sort();
                return (header, texts);
            }
        }
    };
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"text": "a", "columns": ["Fn", "main"]},
        {"text": "b", "columns": ["Fn", "other"]},
    ]}));
    let (header, texts) = found(&mut ui, &|matched, _| matched == 1);
    assert_eq!((header.as_deref(), texts), (Some("Kind  Name"), vec!["Fn    main".to_owned()]));
    // A wider row comes: the one found before is under the same columns.
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 1, "items": [
        {"text": "c", "columns": ["Function", "main_window"]},
        {"text": "d", "columns": ["Struct", "Configuration"]},
    ]}));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    let (header, texts) = found(&mut ui, &|_, done| done);
    assert_eq!(header.as_deref(), Some("Kind      Name"));
    assert_eq!(texts, ["Fn        main", "Function  main_window"]);
    ui.shutdown();
}

/// A function of the machine's file gives a picker its rows, which show
/// as they come: the picker is open and searched while it goes on, it is
/// stopped when the picker ends, and it is run each time the picker opens.
#[test]
fn a_function_of_the_machines_file_gives_a_picker_its_rows_as_it_goes() {
    let session = session("pick-produced");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"return { pickers = {
          Places = { type = "Items", columns = { "Name", "Where" }, sort = "Source",
            items = function(params, emit)
              emit({ { text = "one", columns = { "one", "here" }, value = { name = "one" } },
                     { text = "two", columns = { "two", "there" }, value = { name = "two" } } })
              -- The rest once the test says.
              local go repeat go = io.open(params.cwd .. "/go") until go
              go:close()
              emit({ text = "three", columns = { "three", "elsewhere" }, value = { name = "three" } })
            end,
            action = function(app, item) app:send_text("echo chose " .. nterm.json_parse(item.value).name) end },
          Fails = { type = "Items", items = function() error("no such thing", 0) end },
          Endless = { type = "Items", items = function(params, emit) emit({ text = "first" }) while true do end end },
        } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let cwd = folder.path();
    let open = |ui: &mut Ui, ask: u64, name: &str| -> u32 {
        let given = [("cwd".to_owned(), cwd.clone())].into_iter().collect();
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: given });
        let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
        let Control::PickerOpen { picker, .. } = opened else { panic!("{name}: {opened:?}") };
        picker
    };
    // What a picker lists, asked for once, when `until` says of how many
    // are found and whether they are all it will have.
    let found = |ui: &mut Ui, picker: u32, until: &dyn Fn(u64, bool) -> bool| -> (u64, Vec<(u64, String)>) {
        ui.send(Control::Picker { picker, said: PickerSaid::Query { revision: 1, query: String::new(), rows: 200 } });
        loop {
            let Control::PickerRows { serial, revision, rows, matched, done, .. } =
                ui.control(|c| matches!(c, Control::PickerRows { picker: of, .. } if *of == picker))
            else {
                unreachable!()
            };
            ui.send(Control::Picker { picker, said: PickerSaid::Seen { serial } });
            if revision == 1 && until(matched, done) {
                return (serial, rows.into_iter().map(|row| (row.index, row.text.trim_end().to_owned())).collect());
            }
        }
    };
    let texts = |rows: &[(u64, String)]| -> Vec<String> { rows.iter().map(|(_, text)| text.clone()).collect() };

    // The first rows show while the function waits to give the rest.
    let picker = open(&mut ui, 1, "Places");
    let (_, rows) = found(&mut ui, picker, &|matched, done| matched == 2 && !done);
    assert_eq!(texts(&rows), ["one   here", "two   there"]);
    std::fs::write(folder.0.join("go"), "").unwrap();
    let (serial, rows) = found(&mut ui, picker, &|_, done| done);
    assert_eq!(texts(&rows), ["one    here", "two    there", "three  elsewhere"]);
    // A row is what the function said it is, which the file's action is given.
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial, row: rows[2].0 } });
    ui.control(|c| matches!(c, Control::PickerClosed { picker: of, .. } if *of == picker));
    ui.until_text("what the action typed", |text| text.contains("echo chose three"));
    // It is not kept to be shown again: its function is run each time.
    ui.send(Control::PickerResume { ask: 2, pane });
    let Control::PickerRefused { message, .. } = ui.control(|c| matches!(c, Control::PickerRefused { .. })) else {
        unreachable!()
    };
    assert!(message.contains("no picker to bring back"), "{message}");

    // A program that asks for it gives it no rows: the function does.
    let asker = Asker::ask(&session, pane, "Places", serde_json::json!({"cwd": cwd}));
    let Control::PickerOpen { picker, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    assert_eq!(asker.told()["rows"], false);
    let (_, rows) = found(&mut ui, picker, &|_, done| done);
    assert_eq!(rows.len(), 3);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // A function that fails with nothing given ends its picker, saying why.
    let picker = open(&mut ui, 3, "Fails");
    let closed = ui.control(|c| matches!(c, Control::PickerClosed { picker: of, .. } if *of == picker));
    let Control::PickerClosed { message: Some(message), .. } = closed else { panic!("{closed:?}") };
    assert!(message.contains("no such thing"), "{message}");

    // One that never ends is stopped when its picker is closed.
    let picker = open(&mut ui, 4, "Endless");
    let (_, rows) = found(&mut ui, picker, &|matched, _| matched == 1);
    assert_eq!(texts(&rows), ["first"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    let stopped = format!("picker {picker}: the function that gives its rows was stopped, with 1 given");
    logged(&session, "that the function was stopped", |log| log.contains(&stopped));
    ui.shutdown();
}

/// Neovim, where there is one, opens a picker with the modules that come
/// with nterm and says what shows for a row of it: `lua/nterm/pipe.lua`
/// speaks to the pipe itself on Windows, which is where this is run.
#[test]
fn neovim_gives_a_picker_rows_and_says_what_shows_for_one_that_asks() {
    if !cfg!(windows) || std::process::Command::new("nvim").arg("--version").output().is_err() {
        return;
    }
    struct Ends(std::process::Child);
    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let session = session("pick-neovim");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local places = require("nterm.places")
        return { pickers = { Places = places.picker() } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    let lua = |path: &std::path::Path| path.to_string_lossy().replace('\\', "/");
    let (chosen, script) = (folder.0.join("chosen.txt"), folder.0.join("ask.lua"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // What it says comes later, as what has to be worked out does.
    let asks = format!(
        r#"vim.opt.rtp:append("{root}")
        local ended = function(lines) vim.fn.writefile(lines, "{chosen}") vim.cmd("qa!") end
        -- The first row chosen has the picker shown again, as the daemon
        -- kept it; the second ends it.
        local first
        local function open(picker)
          local shown = require("nterm.places").show {{
            picker = picker,
            rows = true,
            preview = function(row, answer)
              vim.defer_fn(function()
                answer {{ lines = {{ "class A", "decompiled " .. row.value }}, name = "A.cs", extension = "cs", line = 2 }}
              end, 20)
            end,
            choose = function(value, spec)
              if first then
                ended({{ first[1], first[2], value, spec.query }})
                return
              end
              first = {{ value, spec.query }}
              vim.schedule(require("nterm.places").resume)
            end,
            on_cancel = function() ended({{ "cancelled" }}) end,
            fallback = function() ended({{ "refused" }}) end,
            -- A picker the daemon has not got: the one it has, in its place.
            refused = picker and function(_, code)
              if code ~= "bad_request" then return false end
              open(nil)
              return true
            end or nil,
          }}
          shown.rows({{
            {{ text = "Decompiled", value = "7", asks = true, columns = {{ "no", "columns", "here" }} }},
            {{ text = "Said", value = "just text" }},
          }})
        end
        open("Symbols")"#,
        root = lua(&root),
        chosen = lua(&chosen),
    );
    std::fs::write(&script, asks).unwrap();
    let mut neovim = std::process::Command::new("nvim");
    neovim.args(["--headless", "--clean", "-c"]).arg(format!("luafile {}", lua(&script)));
    neovim.env("NTERM_DAEMON_PIPE", pipe::name(&session).unwrap()).env("NTERM_PANE", pane.to_string());
    neovim.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut neovim = Ends(neovim.spawn().unwrap());

    let Control::PickerOpen { picker, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    let found = ui.query(picker, 1, "decomp");
    let (serial, row) = (found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, name, line, syntax, extension, error, .. } = ui.preview(picker, 1, serial, row)
    else {
        unreachable!()
    };
    assert_eq!((text.as_str(), name.as_deref(), line, error), ("class A\ndecompiled 7", Some("A.cs"), Some(2), None));
    assert_eq!((syntax.as_deref(), extension.as_deref()), (Some("Auto"), Some("cs")));
    // The row it did not say to ask of shows as the picker's file says.
    let other = ui.query(picker, 2, "said");
    let Control::PickerPreviewed { text, .. } = ui.preview(picker, 2, other.serial, other.rows[0].0) else {
        unreachable!()
    };
    assert_eq!(text, "just text");

    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial, row } });
    // Neovim asks for it again, as the daemon kept it: it gives no rows,
    // and says what shows for the one that asks as it did.
    let Control::PickerOpen { picker: again, query, resumes, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
    else {
        unreachable!()
    };
    assert_eq!((query.as_str(), resumes), ("said", Some(picker)));
    let found = ui.query(again, 1, "decomp");
    let (serial, row) = (found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, .. } = ui.preview(again, 1, serial, row) else { unreachable!() };
    assert_eq!(text, "class A\ndecompiled 7");
    ui.send(Control::Picker { picker: again, said: PickerSaid::Accept { serial, row } });
    let deadline = Instant::now() + WAIT;
    while neovim.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "Neovim was not told the row chosen");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Each with what was typed when it was chosen.
    assert_eq!(std::fs::read_to_string(&chosen).unwrap().lines().collect::<Vec<_>>(), ["7", "said", "7", "decomp"]);
    ui.shutdown();
}

/// A daemon serving `session` with pickers of files, of folders and of what
/// was typed, made with the modules that come with nterm as a machine's
/// file makes them. A row of files or folders is said from the folder
/// looked under. It ends as any daemon of a test does, when told to.
fn with_pickers(session: &str) -> (std::process::Child, Tree) {
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local files = require("nterm.files")
        local history = require("nterm.history")
        return { pickers = {
          Files = files.files { relative = true },
          Directories = files.directories { relative = true },
          History = history.powershell(),
        } }"#;
    (daemon_with_file(session, &folder.0, text), folder)
}

/// A daemon serving `session` whose file of pickers, in `folder`, is
/// `text`, with the modules that come with nterm beside it.
fn daemon_with_file(session: &str, folder: &std::path::Path, text: &str) -> std::process::Child {
    let modules = folder.join("nterm");
    std::fs::create_dir_all(&modules).unwrap();
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lua/nterm");
    for module in std::fs::read_dir(shipped).unwrap() {
        let module = module.unwrap().path();
        std::fs::copy(&module, modules.join(module.file_name().unwrap())).unwrap();
    }
    let file = folder.join("nterm-daemon.lua");
    std::fs::write(&file, text).unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    // It holds nothing of the test's, so that a test that fails ends.
    command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    daemon
}

#[test]
fn the_claude_sessions_of_a_mailbox_are_a_picker_that_opens_one_here_or_asks_how() {
    let session = session("pick-claude");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    let mailbox = folder.0.join("mailbox");
    // A folder with a ' in its name, which the hook writes twice.
    let quoted = folder.0.join("it's here");
    std::fs::create_dir_all(&mailbox).unwrap();
    std::fs::create_dir_all(&quoted).unwrap();
    let (here, there) = (folder.path(), quoted.to_string_lossy().into_owned());
    let resume = |cwd: &str, id: &str| format!("Set-Location -LiteralPath '{}'; claude --resume {id}", cwd.replace('\'', "''"));
    let (newest, running, unnamed) = (
        "11111111-aaaa-bbbb-cccc-000000000001",
        "22222222-aaaa-bbbb-cccc-000000000002",
        "33333333-aaaa-bbbb-cccc-000000000003",
    );
    let (other, large) = ("44444444-aaaa-bbbb-cccc-000000000004", "66666666-aaaa-bbbb-cccc-000000000006");
    let write = |name: &str, said: serde_json::Value| std::fs::write(mailbox.join(name), said.to_string()).unwrap();
    let entry = |id: &str| format!("claude-{id}.json");
    write(&entry(running), serde_json::json!({ "title": "Port the parser", "time": 1_700_000_000, "kind": "claude",
        "resume": resume(&there, running) }));
    // A process the hook noted that is gone, as of a Claude whose window
    // was closed: the session does not run.
    write(&entry(newest), serde_json::json!({ "title": "Fix the picker", "time": 1_700_090_000,
        "resume": resume(&here, newest), "attached": "4242:134412640965715858",
        "log": folder.0.join(format!("{newest}.jsonl")).to_string_lossy() }));
    // Its transcript, as Claude Code keeps one: a line for each thing that
    // happened, of which what was asked and answered is what shows. Not
    // what was thought, what a tool gave back, what Claude Code put in
    // itself, what an agent it started said, a line that is no JSON, or
    // one of a kind not known.
    let said = |kind: &str, content: serde_json::Value| {
        serde_json::json!({ "type": kind, "isSidechain": false, "message": { "role": kind, "content": content } }).to_string()
    };
    let transcript = [
        serde_json::json!({ "type": "mode", "mode": "normal" }).to_string(),
        said("user", serde_json::json!("why does the picker flicker?")),
        said("assistant", serde_json::json!([{ "type": "thinking", "thinking": "hidden thought" }])),
        said("assistant", serde_json::json!([{ "type": "text", "text": "Looking at it." }])),
        said("assistant", serde_json::json!([{ "type": "tool_use", "name": "Read", "input": {} }])),
        said("user", serde_json::json!([{ "type": "tool_result", "content": "what the tool gave back" }])),
        said("assistant", serde_json::json!([{ "type": "tool_use", "name": "Read", "input": {} }, { "type": "tool_use", "name": "Grep", "input": {} }])),
        said("assistant", serde_json::json!([{ "type": "text", "text": "It redraws **twice**.\n\n```rust\nfn draw() {}\n```" }])),
        said("user", serde_json::json!("<system-reminder>put in by Claude Code</system-reminder>")),
        serde_json::json!({ "type": "user", "isSidechain": true, "message": { "role": "user", "content": "an agent's own turn" } }).to_string(),
        "{ \"type\":\"user\", not json".to_owned(),
        said("user", serde_json::json!([{ "type": "text", "text": "fix it" }])),
        said("assistant", serde_json::json!([{ "type": "tool_use", "name": "Edit", "input": {} }])),
    ];
    std::fs::write(folder.0.join(format!("{newest}.jsonl")), transcript.join("\n") + "\n").unwrap();
    write(&entry(unnamed), serde_json::json!({ "time": 1_600_000_000, "resume": resume(&here, unnamed) }));
    // A name is what the session was last asked, which may be long and of
    // more than one line.
    let long = "bbbbbbbb-aaaa-bbbb-cccc-00000000000b";
    write(&entry(long), serde_json::json!({ "title": format!("é\nx{}", "é".repeat(100)), "time": 1_500_000_000,
        "resume": resume(&here, long) }));
    // Those that are not listed: a file not named as a session's, one whose
    // line is another session's, one with more on its line than there is to
    // be, one with a ' that ends the folder early, one that says no folder,
    // one that is not JSON, one larger than the hook writes, and a folder.
    write("claude-not-a-session.json", serde_json::json!({ "title": "Bad name", "time": 1_800_000_000, "resume": resume(&here, newest) }));
    write("notes.json", serde_json::json!({ "title": "Not Claude's", "time": 1_800_000_000, "resume": resume(&here, newest) }));
    write(&entry(other), serde_json::json!({ "title": "Another's line", "time": 1_800_000_000, "resume": resume(&here, newest) }));
    write(&entry("55555555-aaaa-bbbb-cccc-000000000005"), serde_json::json!({ "title": "More on its line", "time": 1_800_000_000,
        "resume": format!("{}; calc.exe", resume(&here, "55555555-aaaa-bbbb-cccc-000000000005")) }));
    write(&entry("77777777-aaaa-bbbb-cccc-000000000007"), serde_json::json!({ "title": "Ends early", "time": 1_800_000_000,
        "resume": "Set-Location -LiteralPath 'C:\\a'; calc.exe; echo 'b'; claude --resume 77777777-aaaa-bbbb-cccc-000000000007" }));
    write(&entry("88888888-aaaa-bbbb-cccc-000000000008"), serde_json::json!({ "title": "No folder", "time": 1_800_000_000 }));
    std::fs::write(mailbox.join(entry("99999999-aaaa-bbbb-cccc-000000000009")), "{ not json").unwrap();
    write(&entry(large), serde_json::json!({ "title": "Too large", "time": 1_800_000_000, "resume": resume(&here, large),
        "detail": "x".repeat(70_000) }));
    std::fs::create_dir_all(mailbox.join(entry("aaaaaaaa-aaaa-bbbb-cccc-00000000000a"))).unwrap();

    // What is run in place of Claude says what it was started with, and ends.
    let runs = os!("cmd.exe /d /q /c echo", "echo");
    let text = r#"local sessions = require("nterm.claude_sessions")
        return { pickers = {
          Sessions = sessions.picker { mailbox = [[MAILBOX]], command = "RUNS" },
          Nowhere = sessions.picker { mailbox = [[MAILBOX/none]] },
        } }"#
        .replace("MAILBOX", &mailbox.to_string_lossy())
        .replace("RUNS", runs);
    let _daemon = daemon_with_file(&session, &folder.0, &text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    // One runs while the process the hook noted for it does: here a shell
    // of the daemon's, which says when it started.
    let runs_as = ui.spawn(SHELL, size(80, 24));
    write(&entry(running), serde_json::json!({ "title": "Port the parser", "time": 1_700_000_000, "kind": "claude",
        "resume": resume(&there, running), "log": folder.0.join(format!("{newest}.jsonl")).to_string_lossy(), "attached": format!("{}:{}", runs_as.pid, runs_as.creation_time) }));
    // And not when that number is another process's, started at another time.
    write(&entry(unnamed), serde_json::json!({ "time": 1_600_000_000, "resume": resume(&here, unnamed),
        "attached": format!("{}:{}", runs_as.pid, runs_as.creation_time + 1) }));
    let open = |ui: &mut Ui, ask: u64, name: &str| -> (u32, Vec<nterm_session::protocol::PickerBinding>) {
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: Default::default() });
        let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
        let Control::PickerOpen { picker, keys, .. } = opened else { panic!("{name}: {opened:?}") };
        (picker, keys)
    };
    // What a row shows, a column at a time.
    let shown = |rows: &Rows| -> Vec<Vec<String>> {
        rows.rows
            .iter()
            .map(|(_, text)| text.split("  ").map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned).collect())
            .collect()
    };

    // The sessions that say where they were, the last heard of first: one
    // that was never named shows as the start of its name.
    let (picker, keys) = open(&mut ui, 1, "Sessions");
    // The other ways to open one have no keys: they are in the picker's list
    // of what can be done with a row.
    assert!(keys.iter().all(|key| key.key.is_empty() && key.mods.is_empty()), "{keys:?}");
    assert_eq!(
        keys.iter().map(|key| key.description.as_str()).collect::<Vec<_>>(),
        ["Resume in a pane beside", "Resume in a floating pane", "Fork here", "Fork in a pane beside", "Fork in a floating pane"]
    );
    let found = ui.query(picker, 0, "");
    let rows = shown(&found);
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!((rows[0][0].as_str(), rows[0][1].as_str()), ("Fix the picker", here.as_str()));
    assert_eq!((rows[1][0].as_str(), rows[1][1].as_str()), ("Port the parser", there.as_str()));
    assert_eq!((rows[2][0].as_str(), rows[2][1].as_str()), ("33333333", here.as_str()));
    assert_eq!(rows[3][0], format!("é x{}…", "é".repeat(56)));
    // When, to the minute, in this machine's time.
    for row in &rows {
        let when = row[2].as_bytes();
        assert!(when.len() == 16 && when[4] == b'-' && when[10] == b' ' && when[13] == b':', "{row:?}");
    }
    // What is typed is looked for in the name and the folder, which here
    // is in all three, and what is found stays in that order.
    let named = |rows: &Rows| shown(rows).iter().map(|row| row[0].clone()).collect::<Vec<_>>();
    assert_eq!(named(&ui.query(picker, 1, "p"))[..3], ["Fix the picker", "Port the parser", "33333333"][..]);
    assert_eq!(named(&ui.query(picker, 3, "fixpick")), ["Fix the picker"]);

    // What shows for a row is the end of the session's transcript, as
    // Markdown, shown from its last line.
    let found = ui.query(picker, 5, "fixpick");
    let Control::PickerPreviewed { text, line, syntax, extension, error, .. } = ui.preview(picker, 1, found.serial, found.rows[0].0) else {
        unreachable!()
    };
    assert_eq!(error, None);
    let expected = [
        "## You", "", "why does the picker flicker?", "",
        "## Claude", "", "Looking at it.", "", "> `Read` ×2 `Grep`", "",
        "It redraws **twice**.", "", "```rust", "fn draw() {}", "```", "",
        "## You", "", "fix it", "",
        "## Claude", "", "> `Edit`",
    ];
    assert_eq!(text.lines().collect::<Vec<_>>(), expected);
    assert_eq!((syntax.as_deref(), extension.as_deref(), line), (Some("Markdown"), Some("md"), Some(expected.len() as u64)));
    // A session whose file names no transcript, or one that is not its own
    // by its name, says so and reads nothing.
    let found = ui.query(picker, 6, "parser");
    let Control::PickerPreviewed { text, error, .. } = ui.preview(picker, 2, found.serial, found.rows[0].0) else { unreachable!() };
    assert_eq!((text.as_str(), error), ("This session's file names no transcript.", None));

    // What the daemon is asked to add to the workspace, once the picker
    // that asked is over.
    let ends = |c: &Control| matches!(c, Control::LayoutChanged { .. } | Control::Note { .. } | Control::PickerClosed { .. } | Control::PickerOpen { .. });
    // What is said of a picker. A pane added earlier goes when what it ran
    // has ended, which may be said at any time and is not looked for.
    let says = |c: &Control| matches!(c, Control::Note { .. } | Control::PickerClosed { .. } | Control::PickerOpen { .. });
    // The pane it added, as the workspace is first told of with it:
    // whether it is a float's, what it runs and where it was asked to
    // start, and the layout that has it. A pane is numbered after every
    // pane before it.
    let mut last = pane;
    let mut added = |ui: &mut Ui| -> (bool, String, Option<String>, nterm_session::layout::Workspace) {
        loop {
            match ui.control(ends) {
                Control::LayoutChanged { layout, panes, .. } => {
                    if let Some(info) = panes.into_iter().find(|info| info.pane > last) {
                        last = info.pane;
                        let float = layout.floats.iter().any(|float| float.arranged.panes.contains(&info.pane));
                        return (float, info.command, info.pwd, layout);
                    }
                }
                other => panic!("{other:?}"),
            }
        }
    };
    // One of what the picker lists as what can be done with a row, chosen
    // for the row `of` is found by: the daemon knows it by its place among
    // the picker's keys. The picker, which is over unless it was refused.
    let ways = ["Resume in a pane beside", "Resume in a floating pane", "Fork here", "Fork in a pane beside", "Fork in a floating pane"];
    let choose = |ui: &mut Ui, ask: u64, of: &str, way: &str, done: bool| -> u32 {
        let (picker, _) = open(ui, ask, "Sessions");
        let found = ui.query(picker, 0, of);
        let key = ways.iter().position(|it| *it == way).expect("the way") as u32;
        ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: found.rows[0].0, key } });
        if done {
            assert_eq!(ui.control(says), Control::PickerClosed { picker, message: None });
        }
        picker
    };
    let still_runs = |ui: &mut Ui| {
        let said = ui.control(says);
        let Control::Note { title, message, error: false, .. } = &said else { panic!("{said:?}") };
        assert_eq!(title.as_deref(), Some("Claude sessions"));
        assert!(message.contains("still running"), "{message}");
    };

    // Enter goes on with the session in the pane the picker is over: what
    // goes to its folder and starts Claude is typed at the shell.
    let found = ui.query(picker, 7, "fixpick");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(ui.control(says), Control::PickerClosed { picker, message: None });
    let typed = format!("{runs} --resume {newest}");
    let goes = os!("Set-Location -LiteralPath ", "cd -- ");
    ui.until_text("what was typed", |text| {
        let text: String = text.split(['\r', '\n']).collect();
        text.contains(goes) && text.contains(&typed) && !text.contains("--fork-session")
    });
    // One that still runs is not gone on with: two would write it.
    let (picker, _) = open(&mut ui, 2, "Sessions");
    let found = ui.query(picker, 0, "parser");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(ui.control(says), Control::PickerClosed { picker, message: None });
    still_runs(&mut ui);

    // The other ways are listed. A fork in a pane beside this
    // one: it is among the panes this one is among, after it, in the
    // session's folder, which has a ' in its name.
    choose(&mut ui, 3, "parser", "Fork in a pane beside", true);
    let (float, command, cwd, layout) = added(&mut ui);
    assert_eq!((float, command, cwd), (false, format!("{runs} --resume {running} --fork-session"), Some(there.clone())));
    // After the pane the picker was over, and with the focus.
    let tiled = &layout.tiled.arranged;
    assert_eq!(tiled.panes.len(), 2);
    assert_eq!((tiled.panes[0], tiled.focused), (pane, Some(tiled.panes[1])));
    // And in a floating pane.
    choose(&mut ui, 4, "parser", "Fork in a floating pane", true);
    let (float, command, cwd, _) = added(&mut ui);
    assert_eq!((float, command, cwd), (true, format!("{runs} --resume {running} --fork-session"), Some(there.clone())));
    // The session itself is not opened while it runs, wherever.
    let picker = choose(&mut ui, 5, "parser", "Resume in a floating pane", false);
    still_runs(&mut ui);
    // And the picker stays, for another way to be chosen.
    assert_eq!(ui.query(picker, 1, "parser").rows.len(), 1);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    // It has ended since, as its file says now.
    write(&entry(running), serde_json::json!({ "title": "Port the parser", "time": 1_700_000_000, "resume": resume(&there, running) }));
    choose(&mut ui, 6, "parser", "Resume in a floating pane", true);
    let (float, command, cwd, _) = added(&mut ui);
    assert_eq!((float, command, cwd), (true, format!("{runs} --resume {running}"), Some(there.clone())));
    choose(&mut ui, 7, "parser", "Resume in a pane beside", true);
    let (float, command, cwd, _) = added(&mut ui);
    assert_eq!((float, command, cwd), (false, format!("{runs} --resume {running}"), Some(there.clone())));
    // A fork here is typed, as going on with it here is.
    choose(&mut ui, 8, "fixpick", "Fork here", true);
    let typed = format!("{runs} --resume {newest} --fork-session");
    ui.until_text("what was typed", |text| text.split(['\r', '\n']).collect::<String>().contains(&typed));
    // A session whose noted process is another's by now does not run.
    choose(&mut ui, 10, "33333333", "Resume in a floating pane", true);
    let (float, command, cwd, _) = added(&mut ui);
    assert_eq!((float, command, cwd), (true, format!("{runs} --resume {unnamed}"), Some(here.clone())));

    // A machine with no mailbox has no sessions, and its picker is empty.
    let (picker, _) = open(&mut ui, 9, "Nowhere");
    assert_eq!(ui.query(picker, 0, "").matched, 0);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    ui.shutdown();
}

#[test]
fn a_window_is_told_why_the_prompts_of_the_machines_file_cannot_be_read() {
    let session = session("prompts");
    let folder = Tree::new("prompts");
    let file = folder.0.join("nterm-daemon.lua");
    let write = |text: &str| {
        // A file's time changes by no less than some of a second.
        let before = std::fs::metadata(&file).and_then(|file| file.modified()).ok();
        loop {
            std::fs::write(&file, text).unwrap();
            if std::fs::metadata(&file).and_then(|file| file.modified()).ok() != before {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let _daemon = daemon_with_file(&session, &folder.0, r#"return { prompt_patterns = { [[^\d+:\d+>\s*]] } }"#);
    // After the sessions, which a window waits for when it connects.
    let mut ui = Ui::connect(&session);
    let first = ui.control(|c| matches!(c, Control::Sessions { .. } | Control::Note { .. }));
    assert!(matches!(first, Control::Sessions { .. }), "{first:?}");

    // A list with one that is not a pattern: the file gives nothing.
    write(r#"return { prompt_patterns = { "ok", "[" }, pickers = { Fixed = { type = "Items", items = {} } } }"#);
    let failed = |ui: &mut Ui| {
        let Control::Note { pane, title, message, error, .. } = ui.control(|c| matches!(c, Control::Note { .. })) else {
            unreachable!()
        };
        assert_eq!((pane, title.as_deref(), error), (None, Some("nterm-daemon.lua"), true));
        assert!(message.contains("prompt_patterns[2]"), "{message}");
        assert!(message.contains(&*file.to_string_lossy()), "{message}");
    };
    failed(&mut ui);
    // A window that connects now hears the same at once.
    let mut other = Ui::connect(&session);
    failed(&mut other);
    drop(other);

    // A list that is not one fails the file too; none at all is no prompts.
    write(r#"return { prompt_patterns = "^> " }"#);
    let Control::Note { message, .. } = ui.control(|c| matches!(c, Control::Note { .. })) else { unreachable!() };
    assert!(message.contains("prompt_patterns is not a list of text"), "{message}");
    write(r#"return { prompt_patterns = { [[^line \d*7$]] } }"#);
    drop(ui);

    // They are those of the copies made once it is read.
    let mut one = Copied::new(&session);
    let deadline = Instant::now() + WAIT;
    for number in 1.. {
        one.open(number);
        one.does(Copying::Command { forward: false });
        let shown = one.seen("the copy", |shown| shown.number == number && shown.mode.is_some());
        if cursor(&shown).y == one.row("line 97") {
            break;
        }
        assert!(Instant::now() < deadline, "the prompts of the file were never those of a copy");
        one.does(Copying::Close);
        std::thread::sleep(Duration::from_millis(100));
    }
    one.ui.shutdown();
}

#[test]
fn a_picker_of_the_lines_a_search_finds_and_one_whose_search_fails() {
    let session = session("pick-ripgrep");
    let tree = Tree::new("ripgrep");
    // The file is not in the tree searched, so that it is not found in it.
    let config = Tree::new("ripgrep-file");
    let text = r#"local ripgrep = require("nterm.ripgrep")
        return { pickers = { Ripgrep = ripgrep.search { preview_visible = false } } }"#;
    let mut daemon = daemon_with_file(&session, &config.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();

    // A search that cannot be run, or that ends saying it failed with
    // nothing found, ends the picker, and both are told why.
    let asker = Asker::ask(&session, pane, "Ripgrep", serde_json::json!({"cwd": tree.path(), "pattern": "("}));
    let Control::PickerOpen { picker, label, preview, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
    else {
        unreachable!()
    };
    assert_eq!((label.as_str(), preview), ("Ripgrep", Some(false)));
    let closed = ui.control(|c| matches!(c, Control::PickerClosed { picker: of, .. } if *of == picker));
    let Control::PickerClosed { message, .. } = closed else { unreachable!() };
    assert!(message.is_some());
    // It may have ended before the program was told it had opened.
    let mut told = asker.told();
    if told["type"] == "opened" {
        told = asker.told();
    }
    assert_eq!((&told["type"], &told["status"], &told["code"]), (&"result".into(), &"error".into(), &"source_failed".into()));

    // The rest is of what `rg` finds, where there is one to run.
    if std::process::Command::new("rg").arg("--version").output().is_err() {
        eprintln!("rg is not installed: what a search finds was not tested");
        ui.shutdown();
        assert!(daemon.wait().unwrap().success());
        return;
    }
    // The tree's files hold their own names. Whatever the case of a letter.
    let params = serde_json::json!({"cwd": tree.path(), "pattern": "ALPHA|gamma"});
    let (asker, picker) = ui.picker(&session, pane, "Ripgrep", params);
    let all = ui.query(picker, 0, "");
    assert_eq!(all.texts(), [native("a/alpha.txt") + ":1:3:a/alpha.txt", native("b/gamma.rs") + ":1:3:b/gamma.rs"]);
    // What is typed narrows what was found: the search is not run again.
    let some = ui.query(picker, 1, "rs");
    assert_eq!(some.texts(), [native("b/gamma.rs") + ":1:3:b/gamma.rs"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: some.serial, row: some.rows[0].0 } });
    let (status, result) = asker.result();
    assert_eq!(status, "accepted");
    assert_eq!(result["selected"][0]["value"], native("b/gamma.rs") + ":1:3:b/gamma.rs");

    // A row shows its file, at the line it was found on. One more line is
    // put before what was found, so that it is not the first.
    std::fs::write(std::path::Path::new(&tree.path()).join("b").join("gamma.rs"), "// first\nb/gamma.rs\n").unwrap();
    let params = serde_json::json!({"cwd": tree.path(), "pattern": "gamma", "preview": "true"});
    let (asker, picker) = ui.picker(&session, pane, "Ripgrep", params);
    let found = ui.query(picker, 0, "");
    assert_eq!(found.texts(), [native("b/gamma.rs") + ":2:3:b/gamma.rs"]);
    let shown = ui.preview(picker, 1, found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, name, line, error, .. } = shown else { unreachable!() };
    assert_eq!((text.as_str(), name.as_deref(), line, error), ("// first\nb/gamma.rs\n", Some("gamma.rs"), Some(2), None));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // Nothing found is a picker of nothing, not one that failed.
    let params = serde_json::json!({"cwd": tree.path(), "pattern": "nowhere in any of them"});
    let (asker, picker) = ui.picker(&session, pane, "Ripgrep", params);
    assert_eq!(ui.query(picker, 0, "").matched, 0);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn a_ui_asks_for_a_picker_for_itself_and_is_told_what_the_row_it_chose_is() {
    let session = session("pick-asked");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("asked");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = |pairs: &[(&str, &str)]| -> std::collections::BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    let cwd = tree.path();

    // No program is in it: the UI asks, and is the one told.
    ui.send(Control::PickerAsk { ask: 41, pane, picker: "Files".into(), params: params(&[("cwd", &cwd), ("query", "gam")]) });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker, pane: Some(over), label, query, ask, .. } = opened else { unreachable!() };
    assert_eq!((over, label.as_str(), query.as_str(), ask), (pane, "Files", "gam", Some(41)));
    let found = ui.query(picker, 0, "gam");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let chosen = ui.control(|c| matches!(c, Control::PickerChosen { .. }));
    let Control::PickerChosen { picker: of, text, value, query } = chosen else { unreachable!() };
    let whole = tree.0.join("b").join("gamma.rs").to_string_lossy().into_owned();
    assert_eq!((of, text.as_str(), value, query.as_str()), (picker, native("b/gamma.rs").as_str(), whole, "gam"));

    // One it closes is over with nothing more said, and the next is another.
    ui.send(Control::PickerAsk { ask: 42, pane, picker: "Directories".into(), params: params(&[("cwd", &cwd)]) });
    let Control::PickerOpen { picker: second, ask, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    assert_eq!(ask, Some(42));
    assert_ne!(second, picker);
    ui.send(Control::Picker { picker: second, said: PickerSaid::Close { refused: None, row: None } });

    // Refused, by its own number: a picker there is not, one that is for a
    // program, one that cannot be shown, and one over a pane it does not show.
    for (ask, pane, name, given) in [
        (43, pane, "themes", params(&[("cwd", &cwd)])),
        (44, pane, "items", params(&[])),
        (45, pane, "Files", params(&[])),
        (46, pane + 100, "Files", params(&[("cwd", &cwd)])),
    ] {
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: given });
        let refused = ui.control(|c| matches!(c, Control::PickerRefused { .. }));
        let Control::PickerRefused { ask: of, message } = refused else { unreachable!() };
        assert_eq!(of, ask, "{message}");
        assert!(!message.is_empty());
    }
    ui.shutdown();
}

#[test]
fn the_pickers_of_the_machines_file_are_opened_by_name_as_the_daemons_own_are() {
    let session = session("pick-file");
    let tree = Tree::new("file");
    let cwd = tree.path();
    let file = tree.0.join("nterm-daemon.lua");
    let write = |text: &str| {
        // A file's time changes by no less than some of a second.
        let before = std::fs::metadata(&file).and_then(|file| file.modified()).ok();
        loop {
            std::fs::write(&file, text).unwrap();
            if std::fs::metadata(&file).and_then(|file| file.modified()).ok() != before {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    write(
        &lua_programs(r#"return { pickers = {
          Said = { type = "Command", args = { "cmd.exe", "/c", "echo", "{word}" }, sort = "SourceOrder" },
          Typed = { type = "File", path = "{history}", reverse = true, unique = true },
          Fixed = { type = "Items", position = "Cursor", initial_query = "t",
                    items = { { text = "One", value = "1" }, { text = "Two", value = "2" } } },
          Here = { type = "FileSystem", files_only = true, relative = true, preview_visible = false },
          Under = { type = "FileSystem", directories_only = true, preview_visible = false },
          Beside = { type = "FileSystem", directories_only = true, relative = true, preview_visible = false },
          items = { type = "Items" },
        } }"#),
    );
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = |pairs: &[(&str, &str)]| -> std::collections::BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    let mut asks = 0;
    let mut ask = |ui: &mut Ui, name: &str, given: std::collections::BTreeMap<String, String>| {
        asks += 1;
        ui.send(Control::PickerAsk { ask: asks, pane, picker: name.into(), params: given });
        let answered = |c: &Control| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. });
        ui.control(answered)
    };

    // A program the file names, run with what the picker is opened with as
    // one argument, whatever is in it.
    let opened = ask(&mut ui, "Said", params(&[("cwd", &cwd), ("word", "one & echo two")]));
    let Control::PickerOpen { picker, label, preview, at_cursor, .. } = opened else { panic!("{opened:?}") };
    assert_eq!((label.as_str(), preview, at_cursor), ("Said", None, false));
    let said = ui.query(picker, 0, "");
    assert_eq!(said.texts().len(), 1, "{:?}", said.texts());
    assert!(said.texts()[0].contains("one & echo two"), "{:?}", said.texts());
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: said.serial, row: said.rows[0].0 } });
    let Control::PickerChosen { value, .. } = ui.control(|c| matches!(c, Control::PickerChosen { .. })) else {
        unreachable!()
    };
    assert!(value.contains("one & echo two"));

    // The lines of a file, the last first.
    std::fs::write(tree.0.join("typed.txt"), "first\nsecond\nfirst\n").unwrap();
    let opened = ask(&mut ui, "Typed", params(&[("cwd", &cwd), ("history", "typed.txt")]));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    assert_eq!(ui.query(picker, 0, "").texts(), ["first", "second"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // Rows written in the file, shown where the file says and with what it
    // says is typed already. What the row chosen is, is its value.
    let opened = ask(&mut ui, "Fixed", params(&[]));
    let Control::PickerOpen { picker, query, at_cursor, .. } = opened else { panic!("{opened:?}") };
    assert_eq!((query.as_str(), at_cursor), ("t", true));
    let found = ui.query(picker, 0, "t");
    assert_eq!(found.texts(), ["Two"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let Control::PickerChosen { text, value, .. } = ui.control(|c| matches!(c, Control::PickerChosen { .. })) else {
        unreachable!()
    };
    assert_eq!((text.as_str(), value.as_str()), ("Two", "2"));

    // Files under where it is opened, with the previews files have.
    let opened = ask(&mut ui, "Here", params(&[("cwd", &cwd)]));
    let Control::PickerOpen { picker, preview, .. } = opened else { panic!("{opened:?}") };
    assert_eq!(preview, Some(false));
    // The folder it is opened in is not a file, and is not one of them.
    let all = ui.query(picker, 0, "");
    assert!(all.texts().iter().all(|file| *file != "." && !file.is_empty()), "{:?}", all.texts());
    let found = ui.query(picker, 1, "gam");
    assert_eq!(found.texts().len(), 1);
    let shown = ui.preview(picker, 1, found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, .. } = shown else { unreachable!() };
    assert_eq!(text, "b/gamma.rs");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // Folders: the one it is opened in, which is the first with nothing
    // typed, and those under it.
    let opened = ask(&mut ui, "Under", params(&[("cwd", &cwd)]));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    let found = ui.query(picker, 0, "");
    assert_eq!(std::path::Path::new(&found.rows[0].1), std::path::Path::new(&cwd), "{:?}", found.rows);
    let under = found.texts();
    assert!(under.iter().any(|folder| std::path::Path::new(folder).ends_with("b")), "{under:?}");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    // As they are from it, the one it is opened in is `.`.
    let opened = ask(&mut ui, "Beside", params(&[("cwd", &cwd)]));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    let found = ui.query(picker, 0, "");
    assert_eq!(found.rows[0].1, ".", "{:?}", found.rows);
    assert!(found.texts().contains(&"b"), "{:?}", found.texts());
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // A program in the shell opens them as it does the daemon's own.
    let (asker, picker) = ui.picker(&session, pane, "Fixed", serde_json::json!({}));
    let found = ui.query(picker, 0, "one");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["selected"][0]["value"]), ("accepted", &serde_json::json!("1")));

    // Refused, saying why: what it was not opened with, one there is not,
    // and the daemon's own are not the file's to say.
    for (name, given, why) in [
        ("Said", params(&[("cwd", &cwd)]), "not opened with word"),
        ("Typed", params(&[("history", "typed.txt")]), "not a whole path"),
        ("Here", params(&[]), "no cwd"),
        ("Other", params(&[]), "no picker named Other"),
    ] {
        let refused = ask(&mut ui, name, given);
        let Control::PickerRefused { message, .. } = refused else { panic!("{name}: {refused:?}") };
        assert!(message.contains(why), "{name}: {message}");
    }
    let asker = Asker::ask(&session, pane, "items", serde_json::json!({"label": "Own"}));
    let Control::PickerOpen { picker, label, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    assert_eq!(label, "Own", "the daemon's own items picker did not open");
    assert_eq!(asker.told()["type"], "opened");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    assert_eq!(asker.result().0, "cancelled");

    // The file is read again once it has changed: no restart.
    write(r#"return { pickers = { Fixed = { type = "Items", items = { { text = "Three", value = "3" } } } } }"#);
    let Control::PickerOpen { picker, .. } = ask(&mut ui, "Fixed", params(&[])) else { panic!("did not open") };
    assert_eq!(ui.query(picker, 0, "").texts(), ["Three"]);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    let Control::PickerRefused { message, .. } = ask(&mut ui, "Said", params(&[("word", "x")])) else {
        panic!("a picker the file no longer has opened")
    };
    assert!(message.contains("no picker named Said"), "{message}");
    // One that cannot be read says so, and the daemon goes on.
    write("return {");
    let Control::PickerRefused { message, .. } = ask(&mut ui, "Fixed", params(&[])) else { panic!("opened") };
    assert!(message.contains("could not be read"), "{message}");
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn a_function_of_the_machines_file_says_what_shows_for_a_row() {
    let session = session("pick-resolve");
    let tree = Tree::new("resolve");
    let cwd = tree.path();
    let file = tree.0.join("nterm-daemon.lua");
    std::fs::write(
        &file,
        lua_programs(r#"local shows = { type = "Dynamic", resolve = function(item, params)
          if item.value == "text" then
            local file = assert(io.open(params.cwd .. "/b/gamma.rs", "rb"))
            local text = file:read("a")
            file:close()
            return { type = "Text", text = text .. "\nsecond", name = "gamma.rs", extension = "rs", center_line = 2 }
          end
          if item.value == "plain" then return { type = "Text", text = item.text, syntax = "PlainText" } end
          if item.value == "ran" then
            local printed = preview.run { args = { "cmd.exe", "/c", "echo", params.word }, cwd = params.cwd }
            return { type = "Ansi", bytes = printed.stdout, center_line = 1 }
          end
          if item.value == "picture" then return { type = "Image", bytes = "\137PNG\0\255" } end
          if item.value == "slow" then
            preview.run { args = { "cmd.exe", "/c", "ping -n 30 127.0.0.1 > nul" }, timeout_ms = 60000 }
          end
          if item.value == "wrong" then error("no such thing", 0) end
          return nil
        end }
        local rows = {}
        for _, value in ipairs({ "text", "plain", "ran", "picture", "slow", "wrong", "none" }) do
          rows[#rows + 1] = { text = "row " .. value, value = value }
        end
        return { pickers = {
          Rows = { type = "Items", items = rows, preview = shows, sort = "SourceOrder" },
          Hidden = { type = "Items", items = rows, preview = shows, preview_visible = false },
          Here = { type = "FileSystem", files_only = true, relative = true,
                   preview = { type = "Dynamic", resolve = function(item) return { type = "Text", text = "is " .. item.path } end } },
        } }"#),
    )
    .unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let params = |pairs: &[(&str, &str)]| -> std::collections::BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    let mut open = |ui: &mut Ui, ask: u64, name: &str| -> (u32, Option<bool>) {
        let given = params(&[("cwd", &cwd), ("word", "said")]);
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: given });
        let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
        let Control::PickerOpen { picker, preview, .. } = opened else { panic!("{name}: {opened:?}") };
        (picker, preview)
    };

    // Every row of it has a preview, shown or hidden at first as it says.
    let (hidden, preview) = open(&mut ui, 1, "Hidden");
    assert_eq!(preview, Some(false));
    ui.send(Control::Picker { picker: hidden, said: PickerSaid::Close { refused: None, row: None } });
    let (picker, preview) = open(&mut ui, 2, "Rows");
    assert_eq!(preview, Some(true));
    let found = ui.query(picker, 0, "");
    let row = |value: &str| found.rows.iter().find(|(_, text)| text == &format!("row {value}")).unwrap().0;
    let mut request = 0;
    let mut ask = |ui: &mut Ui, value: &str| -> u64 {
        request += 1;
        ui.send(Control::Picker { picker, said: PickerSaid::Preview { request, serial: found.serial, row: row(value) } });
        request
    };
    let answered = |ui: &mut Ui, request: u64| {
        ui.frame(|frame| match frame {
            Frame::Previewed { request: of, .. } => *of == request,
            Frame::Control(Control::PickerPreviewed { request: of, .. }) => *of == request,
            _ => false,
        })
    };

    // Text of a file of this machine, at a line, and how to colour it.
    let asked = ask(&mut ui, "text");
    let Frame::Control(Control::PickerPreviewed { text, name, line, extension, syntax, error, .. }) = answered(&mut ui, asked)
    else {
        panic!("not text")
    };
    assert_eq!((text.as_str(), name.as_deref(), line), ("b/gamma.rs\nsecond", Some("gamma.rs"), Some(2)));
    assert_eq!((extension.as_deref(), syntax, error), (Some("rs"), None, None));
    let asked = ask(&mut ui, "plain");
    let Frame::Control(Control::PickerPreviewed { text, syntax, .. }) = answered(&mut ui, asked) else { panic!() };
    assert_eq!((text.as_str(), syntax.as_deref()), ("row plain", Some("PlainText")));
    // What a program printed, and a picture, as the bytes they are.
    let asked = ask(&mut ui, "ran");
    let Frame::Previewed { kind, line, bytes, .. } = answered(&mut ui, asked) else { panic!("not bytes") };
    assert_eq!((kind, line), (nterm_session::protocol::PreviewKind::Ansi, Some(1)));
    assert!(String::from_utf8_lossy(&bytes).contains("said"));
    let asked = ask(&mut ui, "picture");
    let Frame::Previewed { kind, bytes, .. } = answered(&mut ui, asked) else { panic!("not bytes") };
    assert_eq!((kind, bytes.as_slice()), (nterm_session::protocol::PreviewKind::Image, &b"\x89PNG\0\xff"[..]));
    // Nothing to show is no text, and what goes wrong is said.
    let asked = ask(&mut ui, "none");
    let Frame::Control(Control::PickerPreviewed { text, error, .. }) = answered(&mut ui, asked) else { panic!() };
    assert_eq!((text.as_str(), error), ("", None));
    let asked = ask(&mut ui, "wrong");
    let Frame::Control(Control::PickerPreviewed { error, .. }) = answered(&mut ui, asked) else { panic!() };
    assert!(error.is_some_and(|error| error.contains("no such thing")));
    // A row rested on while a program runs for another: the program is
    // stopped, and the row is answered long before it would have ended.
    let began = Instant::now();
    ask(&mut ui, "slow");
    std::thread::sleep(Duration::from_millis(300));
    let asked = ask(&mut ui, "plain");
    let Frame::Control(Control::PickerPreviewed { text, .. }) = answered(&mut ui, asked) else { panic!() };
    assert_eq!(text, "row plain");
    assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    // A picker that ends while a program runs for a row does not wait.
    ask(&mut ui, "slow");
    std::thread::sleep(Duration::from_millis(300));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // Rows that are files are given as `item.path`, and the file's
    // function is what says what shows: not the daemon's own.
    let (picker, preview) = open(&mut ui, 3, "Here");
    assert_eq!(preview, Some(true));
    let found = ui.query(picker, 0, "gam");
    let shown = ui.preview(picker, 1, found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, .. } = shown else { unreachable!() };
    assert!(text.starts_with("is ") && text.ends_with("gamma.rs"), "{text}");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
    assert!(began.elapsed() < Duration::from_secs(20), "the daemon waited for a stopped program");
}

#[test]
fn the_machines_file_says_what_is_done_with_the_row_a_ui_chose() {
    let session = session("pick-action");
    let tree = Tree::new("action");
    let cwd = tree.path();
    let file = tree.0.join("nterm-daemon.lua");
    let gone = os!("C:/no-such-folder-nterm", "/no-such-folder-nterm");
    std::fs::write(
        &file,
        r#"local rows = { { text = "Types", value = "types" }, { text = "Fails", value = "fails" },
          { text = "Next", value = "next" }, { text = "Lost", value = "lost" },
          { text = "Nowhere", value = "nowhere" }, { text = "Waits", value = "waits" } }
        return { pickers = {
          Acts = { type = "Items", items = rows, action = function(app, item, params)
            if item.value == "fails" then error("no such branch", 0) end
            if item.value == "nowhere" then app:create_floating_pane({ cwd = "GONE" }) return end
            if item.value == "waits" then
              local go repeat go = io.open(params.cwd .. "/go") until go
              go:close() app:create_floating_pane() return
            end
            if item.value == "next" then app:replace_picker("Shows") return end
            if item.value == "lost" then app:replace_picker("Nowhere") return end
            app:send_text("echo " .. item.value .. " " .. params.word)
            app:show_toast("Done", item.text)
          end },
          Shows = { type = "Items", items = rows },
        } }"#
        .replace("GONE", gone),
    )
    .unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let mut open = |ui: &mut Ui, ask: u64, name: &str| -> u32 {
        let given = [("cwd".to_owned(), cwd.clone()), ("word".to_owned(), "given".to_owned())].into_iter().collect();
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: given });
        let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
        let Control::PickerOpen { picker, .. } = opened else { panic!("{name}: {opened:?}") };
        picker
    };
    let ends = |c: &Control| {
        matches!(c, Control::Note { .. } | Control::PickerChosen { .. } | Control::PickerClosed { .. })
    };

    // The row a UI chose is acted on where the file is, and by the daemon:
    // the UI is told the picker is over, and then only a note to show.
    // What was typed it sees as what the shell prints. It is not told
    // what the row is, to act on itself.
    let picker = open(&mut ui, 1, "Acts");
    let found = ui.query(picker, 0, "types");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(ui.control(ends), Control::PickerClosed { picker, message: None });
    let note = Control::Note {
        pane: Some(pane),
        title: Some("Done".into()),
        message: "Types".into(),
        duration_ms: None,
        error: false,
    };
    assert_eq!(ui.control(ends), note);
    ui.until_text("what the action typed", |text| text.contains("echo types given"));

    // Another picker the action asks for is opened by the daemon where the
    // first was, once that is over: nobody asked for it, and the UI is
    // not told what its row is. The daemon pastes it at the shell.
    let picker = open(&mut ui, 5, "Acts");
    let found = ui.query(picker, 0, "next");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let opens = |c: &Control| matches!(c, Control::PickerOpen { .. } | Control::PickerClosed { .. } | Control::Note { .. });
    assert_eq!(ui.control(opens), Control::PickerClosed { picker, message: None });
    let opened = ui.control(opens);
    let Control::PickerOpen { picker: next, pane: over, ask: None, follows: true, .. } = opened else {
        panic!("{opened:?}")
    };
    assert_eq!(over, Some(pane));
    let found = ui.query(next, 0, "fails");
    ui.send(Control::Picker { picker: next, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    ui.until_text("the row pasted", |text| text.contains("echo types givenfails"));
    // One there is not is said in a note.
    let picker = open(&mut ui, 6, "Acts");
    let found = ui.query(picker, 0, "lost");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(ui.control(opens), Control::PickerClosed { picker, message: None });
    let said = ui.control(opens);
    let Control::Note { title, error: true, .. } = said else { panic!("{said:?}") };
    assert_eq!(title.as_deref(), Some("Could not open picker"));
    // Nor is a float it asks for in a folder that is not there, and the
    // note says that, as the daemon says it to a UI that asks.
    let picker = open(&mut ui, 7, "Acts");
    let found = ui.query(picker, 0, "nowhere");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    assert_eq!(ui.control(opens), Control::PickerClosed { picker, message: None });
    let said = ui.control(opens);
    let Control::Note { title, message, error: true, .. } = said else { panic!("{said:?}") };
    assert_eq!(title.as_deref(), Some("Could not open floating pane"));
    assert_eq!(message, format!("there is no folder \"{gone}\" here"));

    // An action that goes wrong ends the picker saying why, with nothing
    // done to the pane.
    let picker = open(&mut ui, 2, "Acts");
    let found = ui.query(picker, 0, "fails");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let told = ui.control(|c| matches!(c, Control::Note { .. } | Control::PickerClosed { .. }));
    let Control::PickerClosed { message, .. } = told else { panic!("{told:?}") };
    assert!(message.is_some_and(|message| message.contains("no such branch")));

    // With no action in the file the UI is told what the row is, as it is
    // of the daemon's own pickers.
    let picker = open(&mut ui, 3, "Shows");
    let found = ui.query(picker, 0, "types");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let told = ui.control(|c| matches!(c, Control::Note { .. } | Control::PickerChosen { .. }));
    assert!(matches!(told, Control::PickerChosen { value, .. } if value == "types"));

    // A program that asked is given the row: what is done with it is the
    // program's to say.
    let (asker, picker) = ui.picker(&session, pane, "Acts", serde_json::json!({"word": "w"}));
    let found = ui.query(picker, 0, "types");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["selected"][0]["value"]), ("accepted", &serde_json::json!("types")));

    // A float asked for when no window shows the pane's workspace any
    // more, which waits: the window closed while the action ran. The
    // note says that, and not that the pane is in no workspace.
    let picker = open(&mut ui, 8, "Acts");
    let found = ui.query(picker, 0, "waits");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    ui.send(Control::WindowClosed { window: 0 });
    // Answered once the daemon has heard the window close.
    ui.panes();
    std::fs::write(tree.0.join("go"), "").unwrap();
    let said = ui.control(|c| matches!(c, Control::Note { .. }));
    let Control::Note { title, message, error: true, .. } = said else { panic!("{said:?}") };
    assert_eq!(title.as_deref(), Some("Could not open floating pane"));
    assert_eq!(message, "no window shows the pane's workspace");
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn a_key_of_the_machines_file_acts_on_a_row_and_leaves_the_picker_open() {
    let session = session("pick-keys");
    let tree = Tree::new("keys");
    let cwd = tree.path();
    let file = tree.0.join("nterm-daemon.lua");
    std::fs::write(
        &file,
        r#"return { pickers = {
          Keyed = { type = "Items", items = { { text = "Alpha", value = "a" }, { text = "Beta", value = "b" } },
            keys = {
              { key = "d", mods = "CTRL", description = "Note it", action = function(app, item, params)
                  app:show_toast("Noted", item.value .. " in " .. params.word)
                end },
              { key = "y", mods = "CTRL", action = function(app, item)
                  app:paste(item.value .. "-pasted")
                  app:close_picker()
                end },
              { key = "x", mods = "CTRL|SHIFT", action = function() error("not this one", 0) end },
            } },
          Bad = { type = "Items", items = {}, keys = { { key = "d", action = "typed" } } },
        } }"#,
    )
    .unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    use nterm_session::protocol::PickerBinding;
    let given: std::collections::BTreeMap<String, String> =
        [("cwd".to_owned(), cwd.clone()), ("word".to_owned(), "given".to_owned())].into_iter().collect();

    // The UI is told the picker's keys when it opens, as the file has them.
    ui.send(Control::PickerAsk { ask: 1, pane, picker: "Keyed".into(), params: given.clone() });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerOpen { picker, keys, .. } = opened else { panic!("{opened:?}") };
    assert_eq!(
        keys,
        [
            PickerBinding { key: "d".into(), mods: "CTRL".into(), description: "Note it".into() },
            PickerBinding { key: "y".into(), mods: "CTRL".into(), description: String::new() },
            PickerBinding { key: "x".into(), mods: "CTRL|SHIFT".into(), description: String::new() },
        ]
    );
    // What a key's function asks for is the daemon's to do: the UI is sent
    // a note to show, and nothing of the picker while it goes on.
    let acted = |ui: &mut Ui| ui.control(|c| matches!(c, Control::Note { .. } | Control::PickerClosed { .. }));

    // A key runs its function for the row, and the picker goes on: the
    // same key again, on another row.
    let found = ui.query(picker, 0, "");
    let (alpha, beta) = (found.rows[0].0, found.rows[1].0);
    ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: alpha, key: 0 } });
    let noted = |value: &str| Control::Note {
        pane: Some(pane),
        title: Some("Noted".into()),
        message: format!("{value} in given"),
        duration_ms: None,
        error: false,
    };
    assert_eq!(acted(&mut ui), noted("a"));
    ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: beta, key: 0 } });
    assert_eq!(acted(&mut ui), noted("b"));
    // One that fails says so, and the picker goes on. A key there is not
    // is nothing.
    ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: alpha, key: 9 } });
    ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: alpha, key: 2 } });
    let failed = acted(&mut ui);
    assert!(matches!(&failed, Control::Note { message, .. } if message.contains("not this one")), "{failed:?}");
    assert_eq!(ui.query(picker, 1, "bet").texts(), ["Beta"]);
    // One that closes the picker: it is over, and what the function asked
    // for is done then.
    let found = ui.query(picker, 2, "bet");
    ui.send(Control::Picker { picker, said: PickerSaid::Key { serial: found.serial, row: found.rows[0].0, key: 1 } });
    assert_eq!(acted(&mut ui), Control::PickerClosed { picker, message: None });
    ui.until_text("what the key pasted", |text| text.contains("b-pasted"));

    // Keys that are not written as keys are: the picker is refused.
    ui.send(Control::PickerAsk { ask: 2, pane, picker: "Bad".into(), params: given });
    let refused = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerRefused { message, .. } = refused else { panic!("{refused:?}") };
    assert!(message.contains("keys[1].action is not a function"), "{message}");
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

/// A UI's own picker that is a function is told what is at the cursor by
/// the daemon, as the daemon's are: the same rows, read the same way.
#[test]
fn a_ui_is_told_what_is_at_a_panes_cursor_or_that_there_is_no_such_pane() {
    let session = session("at-cursor");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    ui.input(pane, "rem marker-asked");
    ui.until_text("what was typed", |text| text.contains("rem marker-asked"));
    ui.send(Control::AtCursorAsk { ask: 4, pane });
    let told = ui.control(|c| matches!(c, Control::AtCursor { .. } | Control::AtCursorRefused { .. }));
    let Control::AtCursor { ask, at } = told else { panic!("{told:?}") };
    assert_eq!(ask, 4);
    assert!(at.line.ends_with("rem marker-asked"), "{:?}", at.line);
    assert_eq!(at.before, at.line, "the cursor is after what was typed");
    assert_eq!(usize::from(at.column), at.before.chars().count());
    // The cursor's row, which is not blank, is the last of the recent ones.
    assert_eq!(at.recent.last(), Some(&at.line), "{:?}", at.recent);

    // Rows below the cursor are not read: a program prints two lines and
    // moves the cursor back up to the first.
    let tree = Tree::new("at-cursor");
    let printed = tree.0.join("printed.txt");
    std::fs::write(&printed, "marker-above\r\nmarker-below\r\n\x1b[2A").unwrap();
    let file = printed.display();
    let command = os!(
        format!("cmd.exe /d /q /c type \"{file}\" & ping -n 60 127.0.0.1 >nul"),
        format!("sh -c 'cat \"{file}\"; sleep 60'"),
    );
    let moved = ui.spawn(&command, size(80, 24)).pane;
    ui.show(moved);
    ui.until_text("both lines", |text| text.contains("marker-below"));
    ui.send(Control::AtCursorAsk { ask: 6, pane: moved });
    let told = ui.control(|c| matches!(c, Control::AtCursor { .. } | Control::AtCursorRefused { .. }));
    let Control::AtCursor { ask: 6, at } = told else { panic!("{told:?}") };
    assert_eq!(at.line, "marker-above", "{at:?}");
    assert_eq!(at.recent.last().map(String::as_str), Some("marker-above"), "{at:?}");
    assert!(!at.recent.iter().any(|line| line.contains("marker-below")), "{at:?}");

    ui.send(Control::AtCursorAsk { ask: 5, pane: pane + 100 });
    let told = ui.control(|c| matches!(c, Control::AtCursor { .. } | Control::AtCursorRefused { .. }));
    assert_eq!(told, Control::AtCursorRefused { ask: 5, message: format!("the session daemon has no pane {}", pane + 100) });
    ui.shutdown();
}

#[test]
fn a_picker_of_the_machines_file_that_is_a_function_is_told_what_is_at_the_cursor() {
    let session = session("pick-function");
    let tree = Tree::new("function");
    let cwd = tree.path();
    let file = tree.0.join("nterm-daemon.lua");
    std::fs::write(
        &file,
        r#"return { pickers = {
          Told = function(context)
            -- What the function keeps is what its action sees.
            local kept = context.line_before_cursor
            return { type = "Items",
              items = {
                { text = "line", value = context.line },
                { text = "before", value = context.line_before_cursor },
                { text = "column", value = tostring(context.cursor_column) },
                { text = "recent", value = context.recent_lines[#context.recent_lines] or "" },
                { text = "folder", value = context.cwd or "" },
                { text = "copied", value = context.copy_line .. "|" .. context.copy_line_before_cursor },
              },
              action = function(app, item) app:send_text(kept .. "+" .. item.text) end,
            }
          end,
          Wrong = function() return "not a table" end,
          Fails = function() error("no such thing", 0) end,
        } }"#,
    )
    .unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    // Something at the shell's prompt, with the cursor after it.
    ui.input(pane, "rem marker-typed");
    ui.until_text("what was typed", |text| text.contains("rem marker-typed"));
    let given: std::collections::BTreeMap<String, String> = [
        ("cwd".to_owned(), cwd.clone()),
        ("copy_line".to_owned(), "a copied line".to_owned()),
        ("copy_line_before_cursor".to_owned(), "a copied".to_owned()),
    ]
    .into_iter()
    .collect();
    ui.send(Control::PickerAsk { ask: 1, pane, picker: "Told".into(), params: given.clone() });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    // The rows say what the function was told: read through an action,
    // which sees what the function kept.
    let found = ui.query(picker, 0, "line");
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let told = ui.control(|c| matches!(c, Control::Note { .. } | Control::PickerClosed { .. }));
    assert_eq!(told, Control::PickerClosed { picker, message: None });
    ui.until_text("what the action typed", |text| text.contains("rem marker-typed+line"));

    // One that gives no table, and one that fails, are refused saying why.
    for (ask, name, why) in [(2, "Wrong", "does not return a picker's table"), (3, "Fails", "no such thing")] {
        ui.send(Control::PickerAsk { ask, pane, picker: name.into(), params: given.clone() });
        let refused = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
        let Control::PickerRefused { message, .. } = refused else { panic!("{refused:?}") };
        assert!(message.contains(why), "{message}");
    }
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn a_picker_of_the_machines_file_with_columns_shows_them_lined_up_under_their_names() {
    let session = session("pick-columns");
    let tree = Tree::new("columns");
    let cwd = tree.path();
    std::fs::write(tree.0.join("rows.txt"), "abc123\t2026-01-02\tFirst subject\r\nde\t2026-11-18\tSecond\twith a tab\r\n").unwrap();
    let file = tree.0.join("nterm-daemon.lua");
    std::fs::write(
        &file,
        lua_programs(r#"return { pickers = {
          Table = { type = "Command", sort = "Source", args = { "cmd.exe", "/c", "type", "rows.txt" },
                    columns = { "Hash", "Date", "Subject" } },
          Both = { type = "Command", args = { "cmd.exe", "/c", "ver" }, columns = { "A" }, unique = true },
        } }"#),
    )
    .unwrap();
    let mut command = std::process::Command::new(DAEMON);
    command.args(["--session", &session, "--lua-config"]).arg(&file).env_remove("NTERM_CONPTY_DLL");
    let mut daemon = command.spawn().unwrap();
    let deadline = Instant::now() + WAIT;
    while let Err(error) = pipe::connect(&session) {
        assert!(Instant::now() < deadline, "the daemon never served: {error}");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let given: std::collections::BTreeMap<String, String> = [("cwd".to_owned(), cwd.clone())].into_iter().collect();
    ui.send(Control::PickerAsk { ask: 1, pane, picker: "Table".into(), params: given.clone() });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    // The rows are padded to their columns, and the header to the same.
    let found = ui.query(picker, 0, "");
    assert_eq!(found.header.as_deref(), Some("Hash    Date        Subject"));
    assert_eq!(found.texts(), ["abc123  2026-01-02  First subject", "de      2026-11-18  Second\twith a tab"]);
    // What is typed is looked for in the rows.
    let found = ui.query(picker, 1, "second");
    assert_eq!(found.texts().len(), 1);
    // The row chosen is the line as it was printed.
    ui.send(Control::Picker { picker, said: PickerSaid::Accept { serial: found.serial, row: found.rows[0].0 } });
    let Control::PickerChosen { value, .. } = ui.control(|c| matches!(c, Control::PickerChosen { .. })) else {
        unreachable!()
    };
    assert_eq!(value, "de\t2026-11-18\tSecond\twith a tab");

    ui.send(Control::PickerAsk { ask: 2, pane, picker: "Both".into(), params: given });
    let refused = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerRefused { message, .. } = refused else { panic!("{refused:?}") };
    assert!(message.contains("columns do not go with"), "{message}");
    ui.shutdown();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn a_ui_is_given_a_search_of_folders_over_no_pane() {
    let session = session("folders");
    let tree = Tree::new("folders");
    for folder in ["one/inner/deepest", "two", "three-of-them"] {
        std::fs::create_dir_all(tree.0.join("roots").join(folder)).unwrap();
    }
    std::fs::write(tree.0.join("roots/one/a-file.txt"), "text").unwrap();
    let root = tree.0.join("roots").to_string_lossy().into_owned();
    let mut ui = Ui::connect(&session);
    // No pane at all: a window with no shell yet asks.
    let mut ask = |ui: &mut Ui, ask: u64, roots: Vec<String>, depth: i32| {
        ui.send(Control::FoldersAsk { ask, roots, depth, drives: None });
        ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }))
    };
    let opened = ask(&mut ui, 7, vec![root.clone()], 1);
    let Control::PickerOpen { picker, pane, ask: said, .. } = opened else { panic!("{opened:?}") };
    assert_eq!((pane, said), (None, Some(7)));
    // The folder that was given and the folders one level down, each as
    // its whole path, and no files.
    let found = ui.query(picker, 0, "");
    let mut folders = found.texts();
    folders.sort();
    let whole = |name: &str| std::path::Path::new(&root).join(name).to_string_lossy().into_owned();
    assert_eq!(folders, [root.as_str(), &whole("one"), &whole("three-of-them"), &whole("two")]);
    // With nothing typed the folder that was given is the first.
    assert_eq!(found.rows[0].1, root);
    // What is typed finds among them, and what a folder holds shows for it.
    let found = ui.query(picker, 1, "thr");
    assert_eq!(found.texts(), [whole("three-of-them")]);
    let found = ui.query(picker, 2, "one");
    let shown = ui.preview(picker, 1, found.serial, found.rows[0].0);
    let Control::PickerPreviewed { text, .. } = shown else { unreachable!() };
    assert!(text.contains("inner") && text.contains("a-file.txt"), "{text}");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // Two levels of them.
    let opened = ask(&mut ui, 8, vec![root.clone()], 2);
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    let found = ui.query(picker, 0, "inner");
    assert_eq!(found.texts(), [whole("one") + std::path::MAIN_SEPARATOR_STR + "inner"]);
    // A third level is not listed, whatever else of the path matches.
    assert!(ui.query(picker, 1, "deepest").texts().iter().all(|folder| !folder.ends_with("deepest")));
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });

    // With nowhere to look, or somewhere that is no folder, it is refused.
    for roots in [Vec::new(), vec![whole("none-such")]] {
        let refused = ask(&mut ui, 9, roots, 1);
        assert!(matches!(refused, Control::PickerRefused { ask: 9, .. }), "{refused:?}");
    }

    // The machine's drives alone, with nothing in them: each once.
    let drives = nfm_file_system::default_roots();
    ui.send(Control::FoldersAsk { ask: 10, roots: Vec::new(), depth: 0, drives: Some(0) });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    assert_eq!(ui.query(picker, 0, "").texts(), drives);
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    // After a folder that is asked for, which is first, and the folders
    // in it: one of them that a drive holds is listed once.
    let top = std::path::Path::new(&root).ancestors().find(|folder| {
        folder.parent().is_some_and(|drive| drive.parent().is_none())
    });
    let top = top.expect("a folder of a drive").to_string_lossy().into_owned();
    ui.send(Control::FoldersAsk { ask: 11, roots: vec![top.clone()], depth: 1, drives: Some(1) });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. } | Control::PickerRefused { .. }));
    let Control::PickerOpen { picker, .. } = opened else { panic!("{opened:?}") };
    let found = ui.query(picker, 0, "");
    // As they are found: `texts` sorts them.
    let found: Vec<&str> = found.rows.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(found[0], top);
    assert_eq!(found[1..=drives.len()], drives[..]);
    assert_eq!(found.iter().filter(|folder| folder.eq_ignore_ascii_case(&top)).count(), 1, "{found:?}");
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    ui.shutdown();
}

/// A program in a shell asks for a float beside its pane in place of a
/// picker: the daemon adds it, as it does for a picker's function, and
/// tells the program its pane and then how what it ran ended. What it runs
/// is ended when the program is done with it, or goes.
#[test]
fn a_program_is_given_a_float_and_told_how_what_it_ran_ended() {
    use nterm_session::layout::Change;
    let session = session("pick-float");
    let mut ui = Ui::connect(&session);
    let (pane, _) = ui.workspace("w", size(60, 20));
    // A float of the window's own, which does not show: it is not the one
    // to show when a float the program asked for has gone.
    let own = ui.added("w", Change::AddFloat { command: Some(SHELL.into()), cwd: None, beside: Some(pane) });
    let hidden = ui.asked("w", Change::ShowFloat { float: None });
    assert!(matches!(hidden, Control::LayoutChanged { .. }), "{hidden:?}");
    let ask = |pane: PaneId, command: &str| {
        let mut asker = Asker(nterm_session::shell::Program::pick(&session, pane).expect("connect"));
        let float = serde_json::json!({"type": "float", "request_id": "r1", "command": command});
        asker.0.send(float.to_string().as_bytes()).expect("send");
        asker
    };
    // The float as the UI that shows the workspace is told of it.
    let added = |ui: &mut Ui| {
        let told = ui.control(|c| matches!(c, Control::LayoutChanged { layout, .. } if layout.floats.len() == 2));
        let Control::LayoutChanged { request: None, panes, layout, .. } = told else { panic!("{told:?}") };
        let float = one(&panes).expect("the float's pane as it runs").pane;
        assert_eq!((layout.floats[1].arranged.panes.clone(), layout.visible), (vec![float], Some(layout.floats[1].id)));
        float
    };
    let gone = |ui: &mut Ui, float: PaneId| {
        let told = ui.control(|c| matches!(c, Control::LayoutChanged { layout, .. } if !layout.contains(float)));
        let Control::LayoutChanged { layout, .. } = told else { unreachable!() };
        // Back where the program is: the window's own float stays hidden.
        assert_eq!((layout.floats[0].arranged.panes.clone(), layout.floats.len(), layout.visible), (vec![own], 1, None));
    };
    let floated = |asker: &Asker, float: PaneId| {
        assert_eq!(asker.told(), serde_json::json!({"type": "floated", "request_id": "r1", "pane": float}));
    };

    // What it runs ends, and the program is told with what.
    let asker = ask(pane, os!("cmd.exe /d /q /c exit 7", "exit 7"));
    let float = added(&mut ui);
    floated(&asker, float);
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["code"]), ("exited", &serde_json::json!(7)));
    gone(&mut ui, float);

    // The program is done with it before then: it is ended, and nothing
    // more is said of it.
    let mut asker = ask(pane, SHELL);
    let float = added(&mut ui);
    floated(&asker, float);
    asker.0.send(b"{\"type\":\"cancel\"}").unwrap();
    gone(&mut ui, float);
    assert_ne!(asker.told()["type"], "result");

    // The program goes.
    let asker = ask(pane, SHELL);
    let float = added(&mut ui);
    floated(&asker, float);
    drop(asker);
    gone(&mut ui, float);

    // No window shows the pane's workspace: there is nowhere to show one.
    ui.leave(pane);
    let (status, result) = ask(pane, SHELL).result();
    assert_eq!((status.as_str(), &result["code"]), ("error", &serde_json::json!("refused")));
    ui.shutdown();
}

#[test]
fn a_ui_is_shown_again_the_picker_it_last_had_over_a_pane_as_it_was_left() {
    let session = session("pick-resume-ui");
    let _pickers = with_pickers(&session);
    let tree = Tree::new("resume-ui");
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let cwd = tree.path();
    let refused = |ui: &mut Ui| {
        let Control::PickerRefused { ask, message } = ui.control(|c| matches!(c, Control::PickerRefused { .. })) else {
            unreachable!()
        };
        (ask, message)
    };

    // None has been shown there yet.
    ui.send(Control::PickerResume { ask: 40, pane });
    let (ask, message) = refused(&mut ui);
    assert_eq!(ask, 40);
    assert!(message.contains("no picker to bring back"), "{message}");

    // One that had listed all its rows is kept as it is closed.
    let params = [("cwd".to_owned(), cwd.clone())].into_iter().collect();
    ui.send(Control::PickerAsk { ask: 41, pane, picker: "Files".into(), params });
    let Control::PickerOpen { picker, resumes, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. })) else {
        unreachable!()
    };
    assert_eq!(resumes, None);
    assert_eq!(ui.query(picker, 0, "").matched, 4);
    let found = ui.query(picker, 1, "gam");
    assert_eq!(found.texts(), [native("b/gamma.rs")]);
    let gamma = found.rows[0].0;
    ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: Some(gamma) } });

    // It comes back under another number, saying which it is, with what
    // was typed and the row it was left on; and a row of it is chosen as
    // one of the first was.
    ui.send(Control::PickerResume { ask: 42, pane });
    let opened = ui.control(|c| matches!(c, Control::PickerOpen { .. }));
    let Control::PickerOpen { picker: again, pane: Some(over), label, query, ask, resumes, preview, row, .. } = opened else {
        unreachable!()
    };
    assert_ne!(again, picker);
    assert_eq!((over, label.as_str(), query.as_str(), ask, resumes), (pane, "Files", "gam", Some(42), Some(picker)));
    assert_eq!(row, Some(gamma));
    assert!(preview.is_some());
    let found = ui.query(again, 0, "gam");
    assert_eq!(found.texts(), [native("b/gamma.rs")]);
    assert_eq!(ui.query(again, 1, "").matched, 4);
    let found = ui.query(again, 2, "alp");
    let alpha = found.rows[0].0;
    ui.send(Control::Picker { picker: again, said: PickerSaid::Accept { serial: found.serial, row: alpha } });
    let Control::PickerChosen { picker: of, value, .. } = ui.control(|c| matches!(c, Control::PickerChosen { .. })) else {
        unreachable!()
    };
    let whole = tree.0.join("a").join("alpha.txt").to_string_lossy().into_owned();
    assert_eq!((of, value), (again, whole));

    // And again, as it was left that time, on the row that was chosen,
    // known by its first number still.
    ui.send(Control::PickerResume { ask: 43, pane });
    let Control::PickerOpen { picker: third, query, resumes, row, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
    else {
        unreachable!()
    };
    assert_eq!((query.as_str(), resumes, row), ("alp", Some(picker), Some(alpha)));
    // One the UI will not show is kept as it was.
    ui.send(Control::Picker { picker: third, said: PickerSaid::Close { refused: Some("another is open".into()), row: None } });
    ui.send(Control::PickerResume { ask: 44, pane });
    let Control::PickerOpen { picker: fourth, query, resumes, row, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
    else {
        unreachable!()
    };
    assert_eq!((query.as_str(), resumes, row), ("alp", Some(picker), Some(alpha)));
    ui.send(Control::Picker { picker: fourth, said: PickerSaid::Close { refused: None, row: None } });
    ui.panes();
    ui.shutdown();
}

#[test]
fn a_program_is_shown_again_the_picker_it_had_and_is_asked_what_shows_for_its_rows() {
    let session = session("pick-resume-program");
    let folder = Tree(std::env::temp_dir().join(format!("nterm-pickers-{session}")));
    let _ = std::fs::remove_dir_all(&folder.0);
    std::fs::create_dir_all(&folder.0).unwrap();
    let text = r#"local places = require("nterm.places")
        return { pickers = { Places = places.picker() } }"#;
    let _daemon = daemon_with_file(&session, &folder.0, text);
    let mut ui = Ui::connect(&session);
    let pane = ui.shell();
    let opened = |ui: &mut Ui| {
        let Control::PickerOpen { picker, query, resumes, .. } = ui.control(|c| matches!(c, Control::PickerOpen { .. }))
        else {
            unreachable!()
        };
        (picker, query, resumes)
    };
    let close = |ui: &mut Ui, picker| ui.send(Control::Picker { picker, said: PickerSaid::Close { refused: None, row: None } });
    // A program that asks for the one kept as `id` to be shown again.
    let resume = |id: u32| {
        let mut program = nterm_session::shell::Program::pick(&session, pane).expect("connect");
        let open = serde_json::json!({"type": "open", "request_id": "r1", "picker": "Places", "resume": id});
        let _ = program.send(open.to_string().as_bytes());
        Asker(program)
    };

    // It gives its rows and says there are no more: closed, it is kept, and
    // the program is told what as.
    let mut asker = Asker::ask(&session, pane, "Places", serde_json::json!({"label": "Find Usages"}));
    let (picker, _, resumes) = opened(&mut ui);
    assert_eq!(resumes, None);
    assert_eq!(asker.told()["type"], "opened");
    asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [
        {"id": "seven", "text": "Decompiled", "value": "0", "asks": true},
        {"id": "plain", "text": "Said", "value": "just text"},
    ]}));
    asker.say(serde_json::json!({"type": "end_items", "request_id": "r1"}));
    assert_eq!(ui.query(picker, 0, "decomp").matched, 1);
    close(&mut ui, picker);
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["kept"], &result["query"]), ("cancelled", &picker.into(), &"decomp".into()));

    // It is the program's to bring back: only it can be given a row of it.
    ui.send(Control::PickerResume { ask: 9, pane });
    let Control::PickerRefused { ask, message } = ui.control(|c| matches!(c, Control::PickerRefused { .. })) else {
        unreachable!()
    };
    assert_eq!(ask, 9);
    assert!(message.contains("a program's"), "{message}");

    // Another program asks for it by what it was kept as, and gives no
    // rows: it has those it had, and what was typed.
    let mut asker = resume(picker);
    let (again, query, resumes) = opened(&mut ui);
    assert_eq!((query.as_str(), resumes), ("decomp", Some(picker)));
    let told = asker.told();
    assert_eq!(
        (&told["type"], &told["rows"], &told["previews"], &told["resumed"]),
        (&"opened".into(), &false.into(), &true.into(), &picker.into()),
        "{told}"
    );
    let found = ui.query(again, 0, "decomp");
    assert_eq!(found.texts(), ["Decompiled"]);
    // It is the one asked what shows for a row that asks.
    let (serial, row) = (found.serial, found.rows[0].0);
    ui.send(Control::Picker { picker: again, said: PickerSaid::Preview { request: 1, serial, row } });
    assert_eq!(asker.told(), serde_json::json!({"type": "preview", "request_id": "r1", "preview": 1, "id": "seven"}));
    asker.0.send(serde_json::json!({"type": "previewed", "request_id": "r1", "preview": 1, "text": "class A {}"}).to_string().as_bytes()).expect("send");
    let Control::PickerPreviewed { text, .. } = ui.control(|c| matches!(c, Control::PickerPreviewed { .. })) else {
        unreachable!()
    };
    assert_eq!(text, "class A {}");
    // And the one given the row chosen, with what it is kept as still.
    ui.send(Control::Picker { picker: again, said: PickerSaid::Accept { serial, row } });
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["kept"]), ("accepted", &picker.into()));
    assert_eq!((&result["selected"][0]["id"], &result["selected"][0]["value"]), (&"seven".into(), &"0".into()));

    // One that had not been given all its rows is not kept, and leaves the
    // one before it kept.
    let mut asker = Asker::ask(&session, pane, "Places", serde_json::json!({}));
    let (unfinished, _, _) = opened(&mut ui);
    assert_eq!(asker.told()["type"], "opened");
    let taken = asker.say(serde_json::json!({"type": "items", "request_id": "r1", "sequence": 0, "items": [{"text": "One"}]}));
    assert_eq!(taken["type"], "ack");
    close(&mut ui, unfinished);
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["kept"]), ("cancelled", &serde_json::Value::Null));
    let asker = resume(unfinished);
    let (status, result) = asker.result();
    assert_eq!((status.as_str(), &result["code"]), ("error", &"not_kept".into()), "{result}");
    let asker = resume(picker);
    let (third, query, resumes) = opened(&mut ui);
    assert_eq!((query.as_str(), resumes), ("decomp", Some(picker)));
    assert_eq!(asker.told()["type"], "opened");
    close(&mut ui, third);
    assert_eq!(asker.result().0, "cancelled");
    ui.panes();
    ui.shutdown();
}

#[test]
fn a_workspace_is_made_with_all_its_panes_or_not_at_all() {
    use nterm_session::layout::{Change, Mode, Start};
    let session = session("made-whole");
    let mut ui = Ui::connect(&session);
    let space = space(size(120, 30));
    let pane = |command: &str, cwd: Option<&str>| Start { command: Some(command.into()), cwd: cwd.map(Into::into), beside: None };
    let make = |panes: Vec<Start>| Change::Make { panes, mode: Mode::Tile, name: None, appearance: None, space };
    // Every pane in one answer, in the order asked, the first with focus.
    let answer = ui.asked("three", make(vec![pane(SHELL, None), pane(SHELL, None), pane(SHELL, None)]));
    let Control::LayoutChanged { layout, panes, changes, .. } = answer else { panic!("{answer:?}") };
    let told: Vec<PaneId> = panes.iter().map(|info| info.pane).collect();
    let tiled = &layout.tiled.arranged;
    assert_eq!((told.len(), changes, layout.check()), (3, 0, Ok(())));
    assert_eq!((tiled.panes.clone(), tiled.focused), (told.clone(), Some(told[0])));
    // Each shell started at the size its pane has among the others: none
    // had the whole space first.
    for info in &panes {
        assert_eq!(Some((info.size.cols, info.size.rows)), layout.grid_of(info.pane, &space), "{info:?}");
        assert!(info.size.cols < 120, "{info:?}");
    }
    let refused_as = |answer: Control, why: &str| match answer {
        Control::Error { message, .. } => assert!(message.contains(why), "{message}"),
        other => panic!("it was not refused: {other:?}"),
    };
    // Each is starting then, and the UI is told of each as its shell
    // runs, in the order they were asked for.
    for info in &panes {
        assert!(info.starting, "{info:?}");
        assert_eq!(ui.ran(info.clone()).expect("its shell").size, info.size);
    }
    let running = |ui: &mut Ui| ui.panes().iter().map(|info| info.pane).collect::<Vec<_>>();
    assert_eq!(running(&mut ui), told);
    // A pane whose shell ends at once is one of it all the same, and goes
    // from it after: the answer comes first, with every pane.
    let ends = os!("cmd.exe /d /q /c echo gone", "echo gone");
    let answer = ui.asked("two", make(vec![pane(SHELL, None), pane(ends, None)]));
    let Control::LayoutChanged { panes, .. } = answer else { panic!("{answer:?}") };
    let (stays, ended) = (panes[0].pane, panes[1].pane);
    assert_eq!(panes.len(), 2);
    // Which may be before the other's shell runs.
    let gone = ui.control(|c| matches!(c, Control::LayoutChanged { session, layout, .. } if session == "two" && !layout.contains(ended)));
    ui.ran(panes[0].clone()).expect("its shell");
    let Control::LayoutChanged { layout, request, .. } = gone else { unreachable!() };
    assert_eq!(request, None);
    assert_eq!(layout.tiled.arranged.panes, [stays]);
    let told: Vec<PaneId> = told.into_iter().chain([stays]).collect();
    // With no pane there is none, nor with more than a daemon starts at
    // once.
    refused_as(ui.asked("none", make(Vec::new())), "a workspace needs a pane");
    refused_as(ui.asked("none", make(vec![pane(SHELL, None); 33])), "no more than 32 panes");
    // A pane whose folder is not there is one of it too, and says so:
    // the others run beside it, and it is closed as any pane is. Where a
    // shell does not run the command line, so with one that names no
    // program.
    let gone = os!(r"C:\no-such-folder-nterm", "/no-such-folder-nterm");
    let mut kept = vec![(pane(SHELL, Some(gone)), "there is no folder")];
    if cfg!(windows) {
        kept.push((pane("no-such-program-here", None), ""));
    }
    let mut told = told;
    let mut names = vec!["three".to_owned(), "two".to_owned()];
    for (at, (wrong, why)) in kept.into_iter().enumerate() {
        let name = format!("with {at}");
        let said = ui.fails(&name, make(vec![pane(SHELL, None), wrong]));
        assert!(said.contains(why), "{said}");
        // Its other pane runs, in a workspace that is there still.
        let listed = ui.sessions("the workspace of the pane that ran", |told| told.iter().any(|told| told.id == name && told.panes.len() == 1 && !told.panes[0].starting));
        let of = listed.iter().find(|told| told.id == name).expect("the workspace");
        assert_eq!((of.panes.len(), of.panes[0].failed.is_none(), of.panes[0].pid != 0), (1, true, true), "{of:?}");
        told.push(of.panes[0].pane);
        names.push(name);
    }
    assert_eq!(running(&mut ui), told);
    let listed = ui.sessions("the workspaces", |told| told.len() == names.len());
    let mut listed: Vec<String> = listed.iter().map(|session| session.id.clone()).collect();
    listed.sort();
    assert_eq!(listed, names);
    ui.shutdown();
}

#[test]
fn a_program_in_a_shell_has_a_pane_added_beside_its_own() {
    use nterm_session::split::{self, Split};
    let session = session("split");
    let mut ui = Ui::connect(&session);
    let (a, tiled) = ui.workspace("w", size(60, 20));
    let layout_changed = |ui: &mut Ui| ui.control(|c| matches!(c, Control::LayoutChanged { .. }));

    // A program in a pane's shell asks, as itself: no pane, no pane beside.
    let refused = split::ask(&session, a + 100, Split::default()).unwrap_err();
    assert!(refused.contains("no pane"), "{refused}");
    // Nor in a folder that is not there: the program is told, and the
    // pane that was there for it meanwhile has gone from the window.
    let nowhere = Split { cwd: Some(r"C:\no\such\folder\as\this".into()), ..Split::default() };
    assert!(split::ask(&session, a, nowhere).is_err());
    let mut added = false;
    let gone = ui.control(|c| match c {
        Control::LayoutChanged { layout, .. } => {
            let alone = layout.tiled.arranged.panes == [a];
            added |= !alone;
            added && alone
        }
        _ => false,
    });
    assert!(matches!(&gone, Control::LayoutChanged { layout, .. } if layout.tiled.arranged.panes == [a]), "{gone:?}");
    // A pane a program asked for is told of as one a window asked for
    // is: as it is added, and again once its shell runs.
    let layout_changed = |ui: &mut Ui| {
        let Control::LayoutChanged { layout, panes, request, .. } = layout_changed(ui) else { unreachable!() };
        let panes = vec![ui.ran(one_of(&panes)).expect("its shell")];
        Control::LayoutChanged { session: "w".into(), window: 0, changes: 0, layout, request, panes }
    };

    // After the program's pane among the panes that is among, running the
    // usual shell, and without the focus.
    let beside = split::ask(&session, a, Split::default()).expect("a pane");
    let Control::LayoutChanged { layout, panes, request: None, .. } = layout_changed(&mut ui) else { panic!() };
    let info = one_of(&panes);
    assert_eq!((info.pane, info.pid != 0), (beside, true));
    assert_eq!((layout.tiled.id, layout.tiled.arranged.panes.clone(), layout.tiled.arranged.focused), (tiled, vec![a, beside], Some(a)));

    // With the focus when that is asked for, running what was said.
    let runs = split::command_line(&os!(["cmd.exe", "/k", "rem a b"], ["sh", "-c", "sleep 60"]).map(str::to_owned));
    assert_eq!(runs.as_deref(), Some(os!(r#"cmd.exe /k "rem a b""#, r#"sh -c "sleep 60""#)));
    let focused = split::ask(&session, a, Split { focus: true, command: runs.clone(), ..Split::default() }).expect("a pane");
    let Control::LayoutChanged { layout, panes, .. } = layout_changed(&mut ui) else { panic!() };
    assert_eq!((one_of(&panes).pane, one_of(&panes).command), (focused, runs.clone().unwrap()));
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.tiled.arranged.focused), (vec![a, focused, beside], Some(focused)));

    // Or a float of its own, which shows.
    let float = split::ask(&session, a, Split { float: true, command: runs, ..Split::default() }).expect("a float");
    let Control::LayoutChanged { layout, panes, .. } = layout_changed(&mut ui) else { panic!() };
    assert_eq!(one_of(&panes).pane, float);
    assert_eq!((layout.floats[0].arranged.panes.clone(), layout.visible), (vec![float], Some(layout.floats[0].id)));

    // What the daemon runs is told to whoever asks as a window does, and
    // nothing changes for the window that shows it.
    let listing = nterm_daemon::list::ask(&session).expect("what the daemon runs");
    assert_eq!((listing.daemon.as_str(), listing.pid != 0, listing.workspaces.len()), (session.as_str(), true, 1));
    let workspace = &listing.workspaces[0];
    let mut panes: Vec<PaneId> = workspace.panes.iter().map(|info| info.pane).collect();
    panes.sort();
    assert_eq!((workspace.id.as_str(), workspace.shown, panes), ("w", true, vec![a, beside, focused, float]));
    let text = nterm_daemon::list::text(&listing);
    assert!(text.contains("workspace w  shown") && text.contains("(float, showing)"), "{text}");
    assert!(text.lines().any(|line| line.starts_with(&format!("*{focused:>4}  pid "))), "{text}");
    assert!(nterm_daemon::list::ask("no-such-daemon-as-this").unwrap_err().contains("no daemon serves"));
    ui.shutdown();
}

/// The one pane a change's answer tells of.
fn one_of(panes: &[PaneInfo]) -> PaneInfo {
    one(panes).unwrap_or_else(|| panic!("not one pane: {panes:?}"))
}

/// The next figure sent, and its number.
fn figure(ui: &mut Ui, pane: PaneId) -> (u64, nfm_figure::Figure) {
    use bincode::Options;
    let mut bytes = Vec::new();
    loop {
        while ui.pieces.is_empty() {
            ui.frame(|frame| matches!(frame, Frame::Picture { .. }));
        }
        let piece = ui.pieces.pop_front().unwrap();
        ui.send(Control::PieceTaken { pane });
        assert!(piece.figure);
        bytes.extend(&piece.bytes);
        if bytes.len() == piece.length as usize {
            return (piece.pixels, nterm_session::form().deserialize(&bytes).unwrap());
        }
    }
}

/// A program shows a page beside its pane: it is read with copy mode's keys, which nothing
/// leaves, by whichever window shows it, and miniatures show it as it is.
#[test]
fn a_program_in_a_shell_shows_a_page_beside_its_own_pane() {
    use nterm_daemon::page::{self, Ask, Source};
    let session = session("page");
    let mut ui = Ui::connect(&session);
    let (a, _) = ui.workspace("w", size(100, 40));
    let svg = |width: u32| format!("```svg\n<svg viewBox=\"0 0 {width} 40\"><rect width=\"9\" height=\"9\"/></svg>\n```\n\n");
    let lines: String = (1..=100).map(|line| format!("Line {line}.\n\n")).collect();
    let source = |head: &str, widths: &[u32]| Source {
        text: format!("# {head}\n\nSome `code` in it.\n\n{}{lines}", widths.iter().map(|width| svg(*width)).collect::<String>()),
        ..Source::default()
    };
    let show = |float, title: &str, source| Ask::Show { float, title: title.into(), source };
    let refused = page::ask(&session, a + 100, &show(false, "x", source("x", &[]))).unwrap_err();
    assert!(refused.contains("no pane"), "{refused}");
    let pane = page::ask(&session, a, &show(false, "How it\x1b works", source("How", &[80, 90]))).expect("a page");
    let told = |ui: &mut Ui, wanted: &dyn Fn(&PaneInfo) -> bool| {
        let told = ui.control(|c| matches!(c, Control::LayoutChanged { panes, .. } if panes.iter().any(wanted)));
        let Control::LayoutChanged { layout, panes, .. } = told else { unreachable!() };
        (layout, panes.into_iter().find(|info| wanted(info)).unwrap())
    };
    let (layout, info) = told(&mut ui, &|info| info.pane == pane && !info.starting);
    assert!((info.page, info.pid) == (true, 0), "{info:?}");
    assert_eq!((info.title.as_deref(), info.command.as_str()), (Some("How it works"), "markdown"));
    assert_eq!((layout.tiled.arranged.panes.clone(), layout.tiled.arranged.focused), (vec![a, pane], Some(a)));
    let listed = nterm_daemon::list::text(&nterm_daemon::list::ask(&session).unwrap());
    assert!(listed.contains("  page  ") && listed.contains("markdown  "), "{listed}");

    // It is there for one that only looks before a window reads it.
    ui.send(Control::Ready { pane });
    let mut small = Watched::new(&mut ui, pane, MINIATURE);
    small.until(&mut ui, "the page", |small| small.text().contains("Line 1.\n"));
    let of_figures = |page: &nterm_session::lines::Page| page.lines.iter().filter_map(|line| Some(line.form?.figure?.number)).collect::<Vec<_>>();
    let sent = [figure(&mut ui, pane), figure(&mut ui, pane)];
    assert_eq!(of_figures(&small.copy.page), sent.each_ref().map(|(number, _)| *number));
    assert_eq!(sent.each_ref().map(|(_, figure)| figure.size[0]), [80.0, 90.0]);
    // Whoever comes when it has been there for long has them too.
    let mut later = Ui::connect(&session);
    later.send(Control::Watch { pane, watch: MINIATURE, copy: false });
    assert_eq!([figure(&mut later, pane), figure(&mut later, pane)], sent);
    drop(later);

    let mut one = Copied { number: 0, shown: Watched::new(&mut ui, pane, 1), ui, pane };
    one.does(Copying::Open { number: 1, size: [80, 24] });
    one.start(false);
    one.seen("the window's copy", |shown| shown.number == 1 && shown.top == 0);
    one.types("/");
    one.does(Copying::Search(Search::Open { backward: false }));
    one.does(Copying::Search(Search::Query { text: "Line 50".into(), regex: false }));
    one.does(Copying::Search(Search::Accept));
    one.does(Copying::TakenUp);
    let row = |shown: &Shown| shown.mode.as_ref().unwrap().cursor.y;
    let at = one.seen("line 50", |shown| shown.mode.as_ref().is_some_and(|mode| mode.found.is_none() && mode.cursor.y > 90));
    one.types("vj");
    one.seen("a selection", |shown| shown.mode.as_ref().is_some_and(|mode| mode.selects.is_some()));
    // What would leave copy mode leaves the selection, and then nothing.
    one.types("\x1b\x1bq");
    let still = one.seen("no selection", |shown| shown.mode.as_ref().is_some_and(|mode| mode.selects.is_none()));
    assert_eq!(row(&still), row(&at) + 1);
    small.until(&mut one.ui, "what is read", |small| small.text().contains("Line 50.\n"));

    // Larger, and then another page: both where the reader was. What is there still is not
    // sent again, and what is not is gone.
    one.ui.resize(a, size(150, 50));
    one.shown.until(&mut one.ui, "another size", |shown| shown.copy.page.columns > small.copy.page.columns && shown.text().contains("Line 50.\n"));
    assert_eq!(page::ask(&session, a, &Ask::Replace { page: pane, title: "Another".into(), source: source("Why", &[90, 70]) }), Ok(pane));
    let (number, seventy) = figure(&mut one.ui, pane);
    assert_eq!(seventy.size[0], 70.0);
    assert!(sent.iter().all(|(sent, _)| *sent != number));
    one.shown.until(&mut one.ui, "the reader's place", |shown| shown.text().contains("Line 50.\n"));
    while one.ui.gone.is_empty() {
        one.ui.frame(|frame| matches!(frame, Frame::Control(Control::PicturesGone { .. })));
    }
    assert_eq!(one.ui.gone, [sent[0].0]);
    let title = |ui: &mut Ui| ui.panes().into_iter().find(|info| info.pane == pane).unwrap().title;
    assert_eq!(title(&mut one.ui).as_deref(), Some("Another"));
    // A window that comes to it later finds it there too.
    one.does(Copying::Close);
    one.does(Copying::Open { number: 2, size: [80, 24] });
    one.start(false);
    one.seen("the place in another copy", |shown| shown.number == 2 && row(shown) == row(&still));
    one.types("gg");
    one.shown.until(&mut one.ui, "the top", |shown| of_figures(&shown.copy.page) == [sent[1].0, number]);

    // Only a page is closed as one.
    assert!(page::ask(&session, a, &Ask::Close { page: a }).unwrap_err().contains("no page"));
    assert_eq!(page::ask(&session, a, &Ask::Close { page: pane }), Ok(pane));
    one.ui.until_gone(pane);
    // Or by its window, as any pane is.
    let float = page::ask(&session, a, &show(true, "x", source("x", &[]))).expect("a float");
    let (layout, _) = told(&mut one.ui, &|info| info.pane == float && !info.starting);
    assert_eq!(layout.floats[0].arranged.panes, [float]);
    one.ui.send(Control::LayoutChange { request: 901, session: "w".into(), change: nterm_session::layout::Change::Close { pane: float }, window: 0 });
    one.ui.control(|c| matches!(c, Control::Exited { pane, .. } if *pane == float));
    assert_eq!(one.ui.panes().iter().map(|info| info.pane).collect::<Vec<_>>(), [a]);
    one.ui.shutdown();
}

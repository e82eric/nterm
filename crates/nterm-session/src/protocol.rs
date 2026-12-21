//! Messages between the UI and the daemon. Nothing here is specific to one
//! platform.
//!
//! A frame is a little-endian `u32` length, one kind byte, and a body. The
//! length counts the kind byte and the body. Control frames carry JSON, so a
//! daemon that outlives several UI versions can ignore fields and messages it
//! does not know. Terminal bytes travel in their own frame kinds, unencoded.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Bumped when a frame kind or a required field changes meaning.
pub const PROTOCOL_VERSION: u32 = 52;

/// A snapshot with a very long history is the largest frame.
pub const MAX_FRAME: usize = 1 << 30;

pub type PaneId = u32;

/// Settings of the UI that change how a terminal parses or answers. The
/// daemon's terminals must match the UI's or the two screens drift apart.
/// A field left out keeps the library's default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub scrollback_bytes: Option<u64>,
    pub scrollback_lines: Option<u64>,
    pub foreground: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
    pub cursor: Option<[u8; 3]>,
    /// All 256 entries, or empty for the built-in palette.
    pub palette: Vec<[u8; 3]>,
    pub cursor_style: Option<CursorStyle>,
    pub cursor_blink: Option<bool>,
    /// Width of multi-codepoint characters: mode 2027 on by default.
    pub grapheme_cluster: Option<bool>,
    pub image_storage_limit: Option<u64>,
    /// Answer to the light or dark query. Unanswered when unknown.
    pub dark: Option<bool>,
    /// How the terminal names itself to a program that asks. Left out, the
    /// library answers as itself.
    pub identity: Option<Identity>,
}

/// What a terminal answers to "who are you".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    /// The XTVERSION text.
    pub xtversion: String,
    /// The answer to ENQ; empty for none.
    pub enquiry: String,
    /// Primary device attributes: conformance level, then feature codes.
    pub conformance: u16,
    pub features: Vec<u16>,
    /// Secondary device attributes: type, firmware version, cartridge.
    pub secondary: [u16; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    Bar,
    Block,
    Underline,
    BlockHollow,
}

/// Grid size and the pixel size of one cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub cell_width: u32,
    #[serde(default)]
    pub cell_height: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneInfo {
    pub pane: PaneId,
    pub pid: u32,
    /// When the shell started, as its machine counts it: a FILETIME on
    /// Windows, clock ticks since the machine started on Linux. With the pid
    /// it identifies the shell for as long as the machine is up. Only ever
    /// compared with another of the same machine's.
    pub creation_time: u64,
    pub command: String,
    pub size: Size,
    /// The exit code once the shell has ended.
    pub exited: Option<u32>,
    /// The title the shell last set, for a UI that was not there to hear it.
    #[serde(default)]
    pub title: Option<String>,
    /// The directory the shell last reported, as it reported it.
    #[serde(default)]
    pub pwd: Option<String>,
    /// With this the pane has no shell: it is a web pane, which shows the
    /// page a program gave the daemon. Of the rest only `pane` and `title`
    /// say anything of it: there is no process, no command and no grid.
    /// The window that shows its workspace takes it with `Ready` as it
    /// does a shell's pane, and is sent its files in `Frame::Web`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebInfo>,
    /// With this the pane has no shell yet: it is in its workspace's
    /// layout from when it was asked for, and its shell is being started.
    /// There is no process: `command` is what it is to run, `pwd` the
    /// folder that was named for it to start in, if one was, and `size`
    /// the size it is to have. Its window is told of its session again,
    /// in `LayoutChanged`, once the shell runs, or when it could not be
    /// started. It is not taken with `Ready`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starting: bool,
    /// With this the pane has no shell and will have none: its shell
    /// could not be started, and this is why. It stays in its workspace,
    /// where its window says why, until it is closed, as any pane is. The
    /// rest is as for one that is starting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// What is said of a web pane's page: see `PaneInfo::web`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebInfo {
    /// How many files the page is, and how many bytes they are together.
    pub files: u32,
    pub bytes: u64,
    /// Counts the pages the pane has shown, from one: it has another
    /// when a program gives it other files.
    #[serde(default)]
    pub version: u64,
}

/// What a program in a pane's shell asks of web panes: see `Control::Web`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "asks", rename_all = "snake_case")]
pub enum WebAsk {
    /// A new web pane in the workspace the program's pane is in, showing
    /// the files that follow in `Frame::Web`: a float of its own, which
    /// shows, or with `float` false a pane after the program's among the
    /// panes that one is among, which does not take focus. `title` is
    /// what the pane is called; without one, what the page calls itself.
    Show {
        #[serde(default)]
        float: bool,
        #[serde(default)]
        title: Option<String>,
    },
    /// Web pane `web` shows the files that follow in `Frame::Web` in
    /// place of those it has, where it is.
    Replace {
        web: PaneId,
        #[serde(default)]
        title: Option<String>,
    },
    /// Web pane `web` goes from its workspace.
    Close { web: PaneId },
    /// An ask from a newer version.
    #[serde(other)]
    Unknown,
}

/// A session and its shells that are running. One none of whose shells
/// runs is not listed. Every shell is in a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub panes: Vec<PaneInfo>,
    /// How it is laid out.
    pub layout: crate::layout::Workspace,
    /// Whether a UI shows it. One nothing shows waits, and can be taken
    /// with `Change::Show`.
    #[serde(default)]
    pub shown: bool,
}

/// A key a picker's own machine does something for: as it is written in a
/// Lua file (`key = "d", mods = "CTRL"`), and what it is for.
/// One with no `key` has no key: it is among what the picker lists as what
/// can be done with a row, by its `description`. A UI that knows nothing of
/// those reads no key in it, and leaves it out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PickerBinding {
    pub key: String,
    #[serde(default)]
    pub mods: String,
    #[serde(default)]
    pub description: String,
}

/// What a picker that asks for a line of text shows, in place of rows: see
/// `Control::PickerOpen`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PickerPrompt {
    /// Shown before the text. Without one the UI shows its own mark.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Shown muted while nothing is typed.
    #[serde(default)]
    pub placeholder: String,
}

/// What is at a pane's cursor, as the session daemon reads it from the
/// shell's terminal: what a picker that is a function is given, a UI's
/// and the daemon's alike.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AtCursor {
    /// The cursor's row, its spaces at the end left off.
    pub line: String,
    /// The cells before the cursor, their spaces kept, a character waiting
    /// at the last column to wrap among them.
    pub before: String,
    /// The cursor's cell column, from 0.
    pub column: u16,
    /// Up to ten lines that are not blank, oldest first, from the cursor's
    /// row and the 255 above it: the last is the cursor's row when that is
    /// not blank.
    pub recent: Vec<String>,
}

/// One row a picker shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickerRow {
    /// The row's number in the picker's source, which it is known by.
    pub index: u64,
    /// What the row shows, and what its matches are found in.
    pub text: String,
}

/// What a UI says of a picker it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "says", rename_all = "snake_case")]
pub enum PickerSaid {
    /// Find rows for `query`, and answer with no more than `rows` of them.
    /// `revision` counts the UI's queries for this picker from none, and
    /// what is found says which it is for.
    Query { revision: u64, query: String, rows: u32 },
    /// It has taken the `PickerRows` with this serial. More found for a
    /// query already answered is sent only after this.
    Seen { serial: u64 },
    /// Row `row` was chosen, of the rows sent with `serial`. The picker is
    /// over.
    Accept { serial: u64, row: u64 },
    /// The picker is over with nothing chosen. With a reason when the UI
    /// would not show it at all.
    Close {
        #[serde(default)]
        refused: Option<String>,
        /// The row the selection was on, where it was on one of the rows
        /// last sent: the row a picker that is kept starts on when it is
        /// brought back. See `PickerOpen`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<u64>,
    },
    /// `text` was typed and entered in a picker that asks for a line of
    /// text, one opened with `prompt`. The picker is over, and its program
    /// is given the text. Nothing is done with it for a picker of rows.
    Submit { text: String },
    /// What would show for row `row` of the rows sent with `serial`.
    /// Answered `PickerPreviewed` with the same `request`; a UI that has
    /// asked again wants only the last.
    Preview { request: u64, serial: u64, row: u64 },
    /// A key of the picker's was pressed on a row, of those sent with
    /// `serial`. `key` is its place in the keys the picker opened with.
    /// The daemon does what the picker's file says is done; the picker
    /// stays open unless `PickerClosed` follows.
    Key { serial: u64, row: u64, key: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    // UI to daemon.
    /// First message on a connection.
    /// `snapshot` is the version of ghostty's snapshot format the UI reads,
    /// and `ghostty` the revision it was built from, which is only logged.
    /// `command` is what the UI has a shell run when nothing names a
    /// command, and empty for the machine's own shell: a pane the daemon
    /// adds for this UI without being told what it runs, runs that.
    /// `directory` is where the UI has a shell start when nothing says
    /// and no pane beside it is known to be anywhere: see
    /// `layout::Change::AddFloat`. With none, the home folder.
    Hello {
        protocol: u32,
        ghostty: String,
        #[serde(default)]
        snapshot: u16,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        directory: Option<String>,
    },
    /// Applies to panes made afterwards and to every pane that exists.
    Settings { settings: TerminalSettings },
    /// The asker has a terminal for the pane: send the pane's screen, and
    /// its output from then on. Said by the UI that shows the pane's
    /// session, as soon as it has made the terminal, drawn or not. The
    /// screen is the answer, and one said again is answered with the
    /// screen again. The pane is the size its session is shown at, which
    /// this says nothing of. Nothing is answered, and nothing done, when
    /// there is no such pane or the asker does not show its session: a
    /// UI is told of both as news of the session.
    Ready { pane: PaneId },
    /// Send the pane's screen once, as it is, in `Frame::Looked` with
    /// this `look`: the asker's own number for what looks, which may be
    /// one of several that look at the pane, and is not what shows it.
    /// The pane is not resized, its output does not follow, and the asker
    /// does not count as showing it.
    Peek {
        pane: PaneId,
        #[serde(default)]
        look: u32,
    },

    /// Ask for the whole terminal, history included.
    Snapshot { request: u32, pane: PaneId },
    /// End every shell of session `session`, and so the session, if
    /// nothing shows it. It is the daemon that knows whether anything
    /// does: one a window has taken since the asker last heard is left as
    /// it is, and the asker's window `window` is told so with `Error`.
    /// One that is ended is no session from then on, whatever of its
    /// shells is still ending: nothing takes it.
    EndSession {
        request: u32,
        session: String,
        #[serde(default)]
        window: u64,
    },
    List { request: u32 },
    /// Ask the daemon to change the layout of session `session`: one
    /// workspace of a UI, which the daemon keeps so that it can be shown
    /// again when nothing shows it. It makes the change and answers with
    /// `LayoutChanged`, or with `Error`. A session is made by the change
    /// `Make`, and goes when its last pane does, or when it is ended with
    /// `EndSession`.
    ///
    /// A session is shown by one window at a time, and the daemon says
    /// which. A UI has windows, which share its connection: `window` is
    /// the asker's number for the one that asks, which is its own to
    /// choose and means nothing to another UI. The window that made a
    /// session shows it, until it leaves it with the change `Leave`, or
    /// its UI says it has closed with `WindowClosed`, or the connection
    /// ends; then none, and the session waits; then the first that asks
    /// for it with the change `Show`. Any other change is made only for
    /// the window that shows the session, and is refused from another,
    /// of the same UI too.
    ///
    /// Who is told follows from that. How a session is laid out is told
    /// to the UI of the window that shows it and to no other, with that
    /// window's number: the answer to what it asked, and what the daemon
    /// changed unasked, as when a shell ends. Which sessions there are,
    /// and whether each is shown, is told to every UI, in `Sessions`.
    LayoutChange {
        request: u32,
        session: String,
        change: crate::layout::Change,
        #[serde(default)]
        window: u64,
    },
    /// From a UI: its window `window` has closed. Every session that
    /// window shows is shown no more, and waits: one the daemon let it
    /// show a moment before, which the UI had yet to hear of, too.
    WindowClosed { window: u64 },
    /// The first message of a program running in pane `pane`'s shell, in
    /// place of `Hello`. What it sends from then on, in `Frame::Shell`, is
    /// passed to the UI that shows the pane, and what that UI answers is
    /// passed back. Refused with `Error` when there is no such pane or no UI
    /// shows it. Any program of the user may name any pane.
    Shell { pane: PaneId },
    /// To a UI: a program in `pane`'s shell has connected, and `channel`
    /// is its conversation.
    ShellOpen { channel: u32, pane: PaneId },
    /// The conversation is over. From a UI: it has finished with the
    /// program. To a UI: the program has gone. To the program, with
    /// channel 0: the UI has finished, or has gone.
    ShellClosed { channel: u32 },
    /// The first message of a program running in pane `pane`'s shell that
    /// wants the daemon to run a picker for it, in place of `Hello`. What
    /// it sends from then on, in `Frame::Shell`, is for the daemon: which
    /// picker, and with what. The daemon finds the rows, and the UI that
    /// shows the pane shows them; see `PickerOpen`. Refused with `Error` as
    /// `Shell` is.
    Pick { pane: PaneId },
    /// The first message of a program running in pane `pane`'s shell that
    /// asks something of web panes, in place of `Hello`: see `WebAsk`.
    /// An ask that comes with files is followed by them, in one
    /// `Frame::Web`. Answered `WebShown` with the web pane it was done to,
    /// or `Error`, and the connection is over. Refused as `Shell` is, and
    /// when the files are not a page: see `web::Bundle`. The page is shown
    /// by the window that shows the workspace, if that window shows web
    /// panes of this daemon's at all, which is its own to say.
    Web { pane: PaneId, ask: WebAsk },
    /// To a program that sent `Web`: it is done, to web pane `pane`.
    WebShown { pane: PaneId },
    /// The first message of a program running in pane `pane`'s shell that
    /// asks for a pane beside its own, in place of `Hello`: a float of
    /// its own, which shows, or a pane after the program's among the
    /// panes that one is among, which takes focus only with `focus`. It
    /// runs `command` as a window's new pane would, the usual shell
    /// without one, and starts in `cwd`, or without one where the
    /// program's pane is. Answered `SplitAdded` with the pane, or `Error`,
    /// and the connection is over. Refused as `Shell` is. Nothing ends
    /// what the pane runs when the program that asked has gone.
    Split {
        pane: PaneId,
        #[serde(default)]
        float: bool,
        #[serde(default)]
        focus: bool,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
    /// To a program that sent `Split`: `pane` was added.
    SplitAdded { pane: PaneId },
    /// From a UI showing picker `picker`: what it says of it. Nothing is
    /// done with it for a picker that has ended, or that another UI shows.
    Picker { picker: u32, said: PickerSaid },
    /// From a UI: run the picker named `picker` over `pane`, which the UI
    /// shows, for the UI itself and not for a program: as when its user
    /// asks for one with a key. `ask` is the UI's own number for this, said
    /// back in the `PickerOpen` that follows, or in `PickerRefused`. The UI
    /// is told what a row it accepts is with `PickerChosen`.
    PickerAsk {
        ask: u64,
        pane: PaneId,
        picker: String,
        #[serde(default)]
        params: std::collections::BTreeMap<String, String>,
    },
    /// From a UI: show again the picker last shown over `pane`, which the
    /// UI shows, with the rows it had and what was typed. The daemon keeps
    /// the last picker of rows that ended over a pane with all its rows
    /// listed, whoever asked for it. Answered as `PickerAsk` is: with
    /// `PickerOpen`, whose `resumes` says which picker it is, or with
    /// `PickerRefused` when none is kept, or when the one kept is a
    /// program's, which only the program can be given a row of.
    PickerResume { ask: u64, pane: PaneId },
    /// From a UI: a search of the folders under `roots`, to `depth` levels
    /// of them (nothing or less is all), over no pane: for what the UI
    /// shows of its own, as its list of where a workspace can be started.
    /// With `drives`, the machine's drives too (`/` where there are none),
    /// after the roots and to that many levels: 0 is the drives alone. A
    /// folder under two of them is listed once. A daemon from before
    /// `drives` leaves them out, and refuses a search with no roots.
    /// It is answered and goes on as a picker asked for with `PickerAsk`
    /// does, with no pane in its `PickerOpen`, and its rows are the
    /// folders' whole paths. The UI lists them; the daemon does nothing
    /// with the one chosen.
    FoldersAsk {
        ask: u64,
        roots: Vec<String>,
        #[serde(default)]
        depth: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drives: Option<u32>,
    },
    /// From a UI: what is at the cursor of `pane`, for a picker of the UI's
    /// own whose definition is a function of it. Answered `AtCursor`, or
    /// `AtCursorRefused`, with the same `ask`, the UI's own number for it.
    /// The daemon handles a UI's frames in order, so it reads the screen
    /// after it has passed on any input the UI sent before asking. What the
    /// shell has not yet echoed of that input is not on the screen.
    AtCursorAsk { ask: u64, pane: PaneId },
    /// End every shell and the daemon.
    Shutdown,

    // Daemon to UI.
    Welcome {
        protocol: u32,
        /// The ghostty revision the daemon was built from. Nothing is
        /// checked with it.
        ghostty: String,
        /// The version of ghostty's snapshot format the daemon writes. A UI
        /// uses only a daemon whose version is its own. A daemon from
        /// before it leaves this out: 0, which is no version.
        #[serde(default)]
        snapshot: u16,
        pid: u32,
        session: String,
        /// Whether the daemon keeps files a UI sends it: see `Frame::File`.
        /// A daemon from before it could leaves this out.
        #[serde(default)]
        files: bool,
        /// The machine the daemon runs on, and the user it runs as, for a
        /// window to say where its shells are. Nothing is checked with
        /// them. A daemon from before them leaves them out: empty.
        #[serde(default)]
        machine: String,
        #[serde(default)]
        user: String,
        /// The nterm commit the daemon was built from: its `REVISION`, for
        /// a window to show beside its own. Nothing is checked with it. A
        /// daemon from before it leaves this out: empty.
        #[serde(default)]
        nterm: String,
    },

    Exited { pane: PaneId, code: u32 },
    Panes { request: u32, panes: Vec<PaneInfo> },
    /// Every session, to every UI: once after `Welcome`, and again whenever
    /// one changes.
    Sessions { sessions: Vec<SessionInfo> },
    /// The patterns of the prompts of the daemon's machine, as its user lists
    /// them in its `nterm-daemon.lua`: to every UI, once after `Sessions`,
    /// and again whenever the file changes. None when it lists none, or
    /// cannot be read.
    Prompts { patterns: Vec<String> },
    /// The daemon changed session `session`: this is how it was laid out
    /// after `changes` changes of the daemon's, to how it is laid out,
    /// who shows it, or what a pane of it has of its shell.
    /// `request` when a UI's `LayoutChange` asked for it: the number it
    /// asked with. `window` is the window of the UI it is for: the one
    /// that asked, or the one that shows the session when nobody asked.
    ///
    /// Each is the whole of the session, and a window is sent them in
    /// the order the daemon made the changes: the last it has heard is
    /// how the session is. What the change was is not said: a window
    /// goes by how the session is, and by nothing of how it came to be.
    LayoutChanged {
        session: String,
        #[serde(default)]
        window: u64,
        changes: u64,
        layout: crate::layout::Workspace,
        #[serde(default)]
        request: Option<u32>,
        /// The note the window put on the `Make` or the `Show` this
        /// answers: how it knows a session it does not show yet for one
        /// it asked for.
        #[serde(default)]
        note: Option<String>,
        /// This answers a `Show`: the window took a session that was
        /// there, and did not make one.
        #[serde(default)]
        taken: bool,
        /// Every pane of `layout`, tiled and its floats', in the order
        /// of `members`, each as it is now: whatever changed, this and
        /// `layout` are the whole of the session, and a window need know
        /// nothing it was told of it before. One a `Make`, `AddPane` or
        /// `AddFloat` has just added is starting, and has no shell yet
        /// (see `PaneInfo::starting`). The session is told of again, with
        /// no `request`, when something of a pane
        /// changes and nothing of the layout: its shell runs now, started
        /// at the size the pane has where the UI shows the session (see
        /// `Space`), or could not be started (see `PaneInfo::failed`).
        /// One whose shell has ended is among them, and news that it has
        /// gone from the layout follows. A web pane that has gone since
        /// the change is not among them, though `layout` has it, and
        /// what says it has gone follows. The window takes each that has
        /// a shell or a page, and that it has not taken, with `Ready`.
        panes: Vec<PaneInfo>,
    },
    /// From the UI whose window `window` shows session `session`: where
    /// it shows it now, and how its terminals fit cells. A UI says where
    /// first as it asks to make the session or to show it, with
    /// `Change::Make` and `Change::Show`, and says this when that changes.
    /// What a window that does not show the session says changes nothing. It is the daemon
    /// that resizes a pane: when this changes, or the session's layout
    /// does, each pane of the session is given the size it has then, and
    /// the UI that shows it is told with `Frame::Resized`. The daemon
    /// starts the shell of a pane it adds at the size the pane has there.
    Space {
        session: String,
        space: crate::layout::Space,
        #[serde(default)]
        window: u64,
    },
    /// What was asked with `request` was not done. For a layout change,
    /// `session` is the workspace it was asked of, `window` the window
    /// that asked and `note` what it sent with the change: the UI knows
    /// by them whose it is to say, having kept nothing.
    Error {
        #[serde(default)]
        request: Option<u32>,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u64>,
    },
    /// The file sent with `Frame::File` and this `request` was kept, at
    /// `path` on the daemon's machine. Refused with `Error` instead.
    FileKept { request: u32, path: String },

    /// To the UI that shows `pane`: show a picker over it, whose rows the
    /// daemon finds. The UI asks for them with `PickerSaid::Query`, first
    /// for `query`, and ends the picker with `PickerSaid::Accept` or
    /// `PickerSaid::Close`.
    PickerOpen {
        picker: u32,
        /// The pane it is over. None for a search of folders the UI asked
        /// for with `FoldersAsk`, which is over none.
        #[serde(default)]
        pane: Option<PaneId>,
        /// What the picker is of, to show with it.
        label: String,
        /// The query it starts with.
        query: String,
        /// Whether its rows have previews, to be asked for with
        /// `PickerSaid::Preview`, and if so whether it opens showing them.
        #[serde(default)]
        preview: Option<bool>,
        /// Whether it is shown at the pane's cursor, as a picker of what to
        /// put there is, and not in the middle of the pane.
        #[serde(default)]
        at_cursor: bool,
        /// The layout its machine names for it: one of the `picker_layouts`
        /// of the UI's own file, which lays it out if it has one of that
        /// name, and as any other picker if not.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<String>,
        /// The keys the picker's own machine does something for, each
        /// known by its place here: see `PickerSaid::Key`.
        #[serde(default)]
        keys: Vec<PickerBinding>,
        /// The UI's number for it, when the UI asked with `PickerAsk`.
        #[serde(default)]
        ask: Option<u64>,
        /// It is the daemon's own: a function of its file asked for it,
        /// of a picker the UI showed over the pane, which is over. No
        /// program asked, and it is shown as one the UI's user asked for.
        /// The daemon does what is done with the row chosen.
        #[serde(default)]
        follows: bool,
        /// With this the picker has no rows: it asks for a line of text,
        /// which opens as `query`, and the UI ends it with
        /// `PickerSaid::Submit` or `PickerSaid::Close`.
        #[serde(default)]
        prompt: Option<PickerPrompt>,
        /// It is one that was shown before and kept, brought back with the
        /// rows it had and what was typed, which is its `query`: the
        /// number it was first open with, which it is known by however
        /// often it is brought back. See `PickerResume`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resumes: Option<u32>,
        /// The row the selection starts on, of one brought back: the row
        /// it was left on, which was the one chosen if one was. On the
        /// first row where the rows found for `query` do not have it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<u64>,
    },
    /// To a UI: the picker it asked for with `ask` is not run, and why.
    PickerRefused { ask: u64, message: String },
    /// To a UI that sent `AtCursorAsk`: what is at the pane's cursor.
    AtCursor { ask: u64, at: AtCursor },
    /// To a UI that sent `AtCursorAsk` for a pane the daemon does not have.
    AtCursorRefused { ask: u64, message: String },
    /// To a UI that asked for the picker and accepted a row of it: what the
    /// row shows, what it is, and the query it was found with. The picker
    /// is over.
    PickerChosen { picker: u32, text: String, value: String, query: String },
    /// To a UI: a note to show for a while, over `pane` when it is of one.
    /// It is what a function of the daemon's file asked to be said, or,
    /// with `error`, something the daemon could not do for one.
    Note {
        #[serde(default)]
        pane: Option<PaneId>,
        #[serde(default)]
        title: Option<String>,
        message: String,
        #[serde(default)]
        duration_ms: Option<u64>,
        #[serde(default)]
        error: bool,
    },
    /// What was found for the query with this revision. There can be
    /// several for one revision while the picker's source is still being
    /// added to, each in place of the one before.
    PickerRows {
        picker: u32,
        /// Counts what this picker has been sent, from one.
        serial: u64,
        revision: u64,
        query: String,
        /// What of the query the rows' text was matched against.
        matched_against: String,
        /// A line to show over the rows.
        #[serde(default)]
        header: Option<String>,
        /// The rows to show, the best first.
        rows: Vec<PickerRow>,
        matched: u64,
        total: u64,
        /// Source records left out, such as overlong lines.
        skipped: u64,
        /// Whether the source has all it will have.
        done: bool,
        /// The source's version: rows sent with the same one are the same
        /// rows under the same numbers.
        version: u64,
        /// Whether a row keeps its number and what it says while the source
        /// is added to, whatever the version.
        #[serde(default)]
        append_only: bool,
    },
    /// To a UI: the picker is over, and not by the UI's doing. With what
    /// went wrong, if something did.
    PickerClosed {
        picker: u32,
        #[serde(default)]
        message: Option<String>,
    },
    /// To a UI: what shows for the row it asked of with `request`. The UI
    /// lays it out; it is content, and nothing for the UI to open or run.
    PickerPreviewed {
        picker: u32,
        request: u64,
        /// What to show, as text.
        text: String,
        /// The name of the file the text is of, to colour it by. Without
        /// one the text is shown plain: a listing, or a note.
        #[serde(default)]
        name: Option<String>,
        /// Whether there is more of it than was sent.
        #[serde(default)]
        truncated: bool,
        /// The line of `text`, from one, that the row is about: shown in
        /// the middle, and marked.
        #[serde(default)]
        line: Option<u64>,
        /// How `text` is coloured, in place of by `name`: `PlainText` for
        /// not at all, or the name of a language.
        #[serde(default)]
        syntax: Option<String>,
        /// How the name of a file of what `text` is ends, to colour it by
        /// where it has no `name`.
        #[serde(default)]
        extension: Option<String>,
        /// Why there is nothing to show, in place of `text`.
        #[serde(default)]
        error: Option<String>,
    },

    /// A message from a newer version.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Control(Control),
    /// Bytes the shell wrote.
    Output { pane: PaneId, bytes: Vec<u8> },
    /// Bytes for the shell: encoded keys, mouse, paste and focus. Taken
    /// only from the UI that shows the pane's workspace, whether or not it
    /// has asked for the pane's screen; from another it goes nowhere.
    Input { pane: PaneId, bytes: Vec<u8> },
    /// The visible screen and modes, as a ghostty snapshot that ends at its
    /// READY record. The output that follows continues from it.
    Screen { pane: PaneId, bytes: Vec<u8> },
    /// One message between a program in a shell and the UI showing it,
    /// which the daemon passes on unread. A program's frames carry channel
    /// 0; the daemon knows a program by its connection.
    Shell { channel: u32, bytes: Vec<u8> },
    /// The pane's terminal was resized here, between the output before and
    /// the output after. A UI resizes its copy at the same point, which
    /// keeps the two the same.
    Resized { pane: PaneId, cols: u16, rows: u16 },
    /// A whole ghostty snapshot, answering `Control::Snapshot`.
    Snapshot { request: u32, bytes: Vec<u8> },
    /// A pane's screen as `Screen` has it, answering `Control::Peek` with
    /// its `look`. It is for what looks, and nothing of the pane's own:
    /// no output follows it.
    Looked { look: u32, bytes: Vec<u8> },
    /// To a UI: what shows for the row it asked of with `request`, where
    /// that is not text: see `Control::PickerPreviewed`. It is content,
    /// and nothing for the UI to open or run.
    /// `line` is the line of what a program printed, from one, to show in
    /// the middle.
    Previewed { picker: u32, request: u64, kind: PreviewKind, line: Option<u32>, bytes: Vec<u8> },
    /// The files of a web pane's page, as `web::Bundle` encodes them. To
    /// the UI that shows web pane `pane`: answering its `Control::Ready`,
    /// and again whenever a program gives the pane other files. It is
    /// content for the page, which the UI shows reaching nothing else, and
    /// nothing for the UI to open or run. From a program that sent
    /// `Control::Web`, with pane 0: the files its ask comes with.
    Web { pane: PaneId, bytes: Vec<u8> },
    /// From a UI: keep these bytes as a file on the daemon's machine, whose
    /// name ends `.extension`. The daemon chooses the folder and the name,
    /// and answers `Control::FileKept` with the same `request`, or `Error`.
    /// It only writes the file: nothing is run or opened.
    File { request: u32, extension: String, bytes: Vec<u8> },
}

/// What the bytes of a preview are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    /// What a program printed, with the escape sequences that colour it.
    Ansi,
    /// A picture, as the file of one: a PNG, a JPEG.
    Image,
}
impl PreviewKind {
    fn byte(self) -> u8 {
        match self {
            Self::Ansi => 1,
            Self::Image => 2,
        }
    }
    fn of(byte: u8) -> Option<Self> {
        [Self::Ansi, Self::Image].into_iter().find(|kind| kind.byte() == byte)
    }
}

const KIND_CONTROL: u8 = 0;
const KIND_OUTPUT: u8 = 1;
const KIND_INPUT: u8 = 2;
const KIND_SCREEN: u8 = 3;
const KIND_SNAPSHOT: u8 = 4;
const KIND_RESIZED: u8 = 6;
const KIND_SHELL: u8 = 5;
const KIND_PREVIEWED: u8 = 7;
const KIND_FILE: u8 = 8;
const KIND_LOOKED: u8 = 9;
const KIND_WEB: u8 = 10;

impl Frame {
    /// The frame as it travels, length first.
    pub fn encode(&self) -> Vec<u8> {
        let (kind, id, bytes): (u8, Option<u32>, std::borrow::Cow<'_, [u8]>) = match self {
            Self::Control(control) => (
                KIND_CONTROL,
                None,
                serde_json::to_vec(control).expect("control messages serialize").into(),
            ),
            Self::Output { pane, bytes } => (KIND_OUTPUT, Some(*pane), bytes.as_slice().into()),
            Self::Input { pane, bytes } => (KIND_INPUT, Some(*pane), bytes.as_slice().into()),
            Self::Screen { pane, bytes } => (KIND_SCREEN, Some(*pane), bytes.as_slice().into()),
            Self::Resized { pane, cols, rows } => (
                KIND_RESIZED,
                Some(*pane),
                [cols.to_le_bytes(), rows.to_le_bytes()].concat().into(),
            ),
            Self::Shell { channel, bytes } => (KIND_SHELL, Some(*channel), bytes.as_slice().into()),
            Self::Previewed { picker, request, kind, line, bytes } => {
                let mut body = Vec::with_capacity(13 + bytes.len());
                body.extend_from_slice(&request.to_le_bytes());
                body.push(kind.byte());
                // No line is line nothing: they are counted from one.
                body.extend_from_slice(&line.unwrap_or(0).to_le_bytes());
                body.extend_from_slice(bytes);
                (KIND_PREVIEWED, Some(*picker), body.into())
            }
            Self::Snapshot { request, bytes } => {
                (KIND_SNAPSHOT, Some(*request), bytes.as_slice().into())
            }
            Self::Looked { look, bytes } => (KIND_LOOKED, Some(*look), bytes.as_slice().into()),
            Self::Web { pane, bytes } => (KIND_WEB, Some(*pane), bytes.as_slice().into()),
            Self::File { request, extension, bytes } => {
                // The extension's length, the extension, the bytes. One
                // longer than a byte can say is cut: the daemon refuses it.
                let extension = &extension.as_bytes()[..extension.len().min(255)];
                let mut body = Vec::with_capacity(1 + extension.len() + bytes.len());
                body.push(extension.len() as u8);
                body.extend_from_slice(extension);
                body.extend_from_slice(bytes);
                (KIND_FILE, Some(*request), body.into())
            }
        };
        let len = 1 + id.map_or(0, |_| 4) + bytes.len();
        let mut out = Vec::with_capacity(4 + len);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.push(kind);
        if let Some(id) = id {
            out.extend_from_slice(&id.to_le_bytes());
        }
        out.extend_from_slice(&bytes);
        out
    }

    /// An output frame without building a `Frame` first, for the hot path.
    pub fn encode_output(pane: PaneId, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + bytes.len());
        out.extend_from_slice(&((5 + bytes.len()) as u32).to_le_bytes());
        out.push(KIND_OUTPUT);
        out.extend_from_slice(&pane.to_le_bytes());
        out.extend_from_slice(bytes);
        out
    }

    /// A web frame without building a `Frame` first: a page's files are
    /// large, and are kept as they travel.
    pub fn encode_web(pane: PaneId, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + bytes.len());
        out.extend_from_slice(&((5 + bytes.len()) as u32).to_le_bytes());
        out.push(KIND_WEB);
        out.extend_from_slice(&pane.to_le_bytes());
        out.extend_from_slice(bytes);
        out
    }

    /// Decode the part of a frame after its length.
    pub fn decode(body: &[u8]) -> io::Result<Self> {
        let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
        let (&kind, rest) = body.split_first().ok_or_else(|| invalid("empty frame"))?;
        if kind == KIND_CONTROL {
            return serde_json::from_slice(rest)
                .map(Self::Control)
                .map_err(|e| invalid(&format!("control message: {e}")));
        }
        let (id, bytes) = rest
            .split_first_chunk::<4>()
            .ok_or_else(|| invalid("short frame"))?;
        let (id, bytes) = (u32::from_le_bytes(*id), bytes.to_vec());
        match kind {
            KIND_OUTPUT => Ok(Self::Output { pane: id, bytes }),
            KIND_INPUT => Ok(Self::Input { pane: id, bytes }),
            KIND_SCREEN => Ok(Self::Screen { pane: id, bytes }),
            KIND_SNAPSHOT => Ok(Self::Snapshot { request: id, bytes }),
            KIND_LOOKED => Ok(Self::Looked { look: id, bytes }),
            KIND_WEB => Ok(Self::Web { pane: id, bytes }),
            KIND_RESIZED => match bytes.as_slice() {
                [c0, c1, r0, r1] => Ok(Self::Resized {
                    pane: id,
                    cols: u16::from_le_bytes([*c0, *c1]),
                    rows: u16::from_le_bytes([*r0, *r1]),
                }),
                _ => Err(invalid("resized frame")),
            },
            KIND_SHELL => Ok(Self::Shell { channel: id, bytes }),
            KIND_PREVIEWED => {
                let (request, rest) = bytes.split_first_chunk::<8>().ok_or_else(|| invalid("previewed frame"))?;
                let (kind, bytes) = rest.split_first().ok_or_else(|| invalid("previewed frame"))?;
                let (line, bytes) = bytes.split_first_chunk::<4>().ok_or_else(|| invalid("previewed frame"))?;
                let line = Some(u32::from_le_bytes(*line)).filter(|line| *line > 0);
                // A kind from a newer version.
                let Some(kind) = PreviewKind::of(*kind) else { return Ok(Self::Control(Control::Unknown)) };
                Ok(Self::Previewed { picker: id, request: u64::from_le_bytes(*request), kind, line, bytes: bytes.to_vec() })
            }
            KIND_FILE => {
                let (&len, rest) = bytes.split_first().ok_or_else(|| invalid("file frame"))?;
                if rest.len() < len as usize {
                    return Err(invalid("file frame"));
                }
                let (extension, bytes) = rest.split_at(len as usize);
                // Not checked here: a bad one is the daemon's to refuse, and
                // a frame that does not decode ends the connection.
                let extension = String::from_utf8_lossy(extension).into_owned();
                Ok(Self::File { request: id, extension, bytes: bytes.to_vec() })
            }
            // A frame kind from a newer version.
            _ => Ok(Self::Control(Control::Unknown)),
        }
    }

    pub fn write(&self, writer: &mut impl Write) -> io::Result<()> {
        writer.write_all(&self.encode())
    }

    /// Read one frame. An end of stream before the first byte is
    /// `UnexpectedEof`.
    pub fn read(reader: &mut impl Read) -> io::Result<Self> {
        let mut len = [0u8; 4];
        reader.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame length"));
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body)?;
        Self::decode(&body)
    }
}

impl From<Control> for Frame {
    fn from(control: Control) -> Self {
        Self::Control(control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(frame: Frame) {
        let bytes = frame.encode();
        assert_eq!(Frame::read(&mut bytes.as_slice()).unwrap(), frame);
    }

    #[test]
    fn frames_round_trip() {
        round_trip(Frame::Output { pane: 7, bytes: b"\x1b[31mred".to_vec() });
        round_trip(Frame::Input { pane: 7, bytes: vec![] });
        round_trip(Frame::Screen { pane: 1, bytes: vec![0, 1, 2] });
        round_trip(Frame::Looked { look: 7, bytes: vec![0, 1, 2] });
        round_trip(Frame::Web { pane: 7, bytes: vec![0, 1, 2] });
        assert_eq!(Frame::encode_web(7, &[0, 1, 2]), Frame::Web { pane: 7, bytes: vec![0, 1, 2] }.encode());
        round_trip(Control::Web { pane: 2, ask: WebAsk::Show { float: true, title: Some("A design".into()) } }.into());
        round_trip(Control::Web { pane: 2, ask: WebAsk::Replace { web: 5, title: None } }.into());
        round_trip(Control::Web { pane: 2, ask: WebAsk::Close { web: 5 } }.into());
        round_trip(Control::WebShown { pane: 5 }.into());
        let runs = Some("claude --resume a".to_owned());
        round_trip(Control::Split { pane: 2, float: false, focus: true, command: runs, cwd: Some(r"C:\a".into()) }.into());
        round_trip(Control::SplitAdded { pane: 6 }.into());
        round_trip(Frame::Snapshot { request: 9, bytes: vec![255; 300] });
        round_trip(Frame::Previewed { picker: 4, request: u64::MAX - 1, kind: PreviewKind::Image, line: None, bytes: vec![0, 137, 80] });
        round_trip(Frame::Previewed { picker: 4, request: 2, kind: PreviewKind::Ansi, line: Some(70_000), bytes: vec![] });
        round_trip(Frame::File { request: 3, extension: "png".into(), bytes: vec![137, 80, 0, 255] });
        round_trip(Frame::File { request: 4, extension: String::new(), bytes: vec![] });
        round_trip(Control::FileKept { request: 3, path: r"C:\a\b.png".into() }.into());
        round_trip(Control::Picker { picker: 4, said: PickerSaid::Submit { text: "fn \"main\"".into() } }.into());
        round_trip(Control::Picker { picker: 4, said: PickerSaid::Close { refused: None, row: None } }.into());
        round_trip(Control::AtCursorAsk { ask: 7, pane: 2 }.into());
        let recent = vec!["$ ls".into(), "a  b".into(), "$ git st".into()];
        let at = AtCursor { line: "$ git st".into(), before: "$ git".into(), column: 5, recent };
        round_trip(Control::AtCursor { ask: 7, at }.into());
        round_trip(Control::AtCursorRefused { ask: 7, message: "no pane 2".into() }.into());
        round_trip(Control::Prompts { patterns: vec![r"^PS [^>]*>\s*".into()] }.into());
        round_trip(Control::Prompts { patterns: vec![] }.into());
        round_trip(
            Control::Hello {
                protocol: PROTOCOL_VERSION,
                ghostty: "abc".into(),
                snapshot: 1,
                command: Some("pwsh".into()),
                directory: Some("~/work".into()),
            }
            .into(),
        );

        let layout = crate::layout::Workspace::new(crate::layout::GroupId(1), 1, Default::default());
        let change = crate::layout::Change::AddFloat { command: None, cwd: None, beside: Some(1) };
        round_trip(Control::LayoutChange { request: 3, session: "a".into(), change: change.clone(), window: 2 }.into());
        round_trip(Control::WindowClosed { window: 2 }.into());
        round_trip(Control::EndSession { request: 5, session: "a".into(), window: 2 }.into());
        round_trip(Control::Peek { pane: 1, look: 9 }.into());
        let changed = Control::LayoutChanged {
            session: "a".into(),
            window: 2,
            changes: 3,
            layout,
            request: Some(3),
            note: Some("1:0".into()),
            taken: true,
            panes: vec![PaneInfo {
                pane: 4,
                pid: 10,
                creation_time: 20,
                command: "sh".into(),
                size: Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
                exited: None,
                title: Some("t".into()),
                pwd: None,
                web: Some(WebInfo { files: 3, bytes: 1 << 20, version: 2 }),
                starting: false,
                failed: None,
            }],
        };
        round_trip(changed.into());
    }

    #[test]
    fn the_hot_path_encoding_matches() {
        let frame = Frame::Output { pane: 3, bytes: b"abc".to_vec() };
        assert_eq!(Frame::encode_output(3, b"abc"), frame.encode());
    }

    #[test]
    fn messages_from_a_newer_version_are_tolerated() {
        let unknown = br#"{"type":"something_new","value":1}"#;
        let mut body = vec![KIND_CONTROL];
        body.extend_from_slice(unknown);
        assert_eq!(Frame::decode(&body).unwrap(), Frame::Control(Control::Unknown));

        // An unknown field on a known message, and an unknown frame kind.
        let extra = br#"{"type":"ready","pane":4,"reason":"new"}"#;
        let mut body = vec![KIND_CONTROL];
        body.extend_from_slice(extra);
        assert_eq!(Frame::decode(&body).unwrap(), Control::Ready { pane: 4 }.into());
        assert_eq!(
            Frame::decode(&[200, 0, 0, 0, 0, 1]).unwrap(),
            Frame::Control(Control::Unknown)
        );
    }

    #[test]
    fn a_daemon_from_before_files_keeps_none() {
        let welcome = br#"{"type":"welcome","protocol":16,"ghostty":"g","pid":1,"session":"s"}"#;
        let mut body = vec![KIND_CONTROL];
        body.extend_from_slice(welcome);
        let Frame::Control(Control::Welcome { files, machine, user, snapshot, nterm, .. }) =
            Frame::decode(&body).unwrap()
        else {
            panic!("not a welcome");
        };
        // Nor does it say where it is, or what commit it was built from.
        assert!(!files && machine.is_empty() && user.is_empty() && nterm.is_empty());
        // Nor what snapshots it writes, and no library's version is 0.
        assert_eq!(snapshot, 0);
    }

    #[test]
    fn a_file_frame_says_how_long_its_extension_is() {
        // Cut short: a bad frame.
        assert!(Frame::decode(&[KIND_FILE, 1, 0, 0, 0, 5, b'p']).is_err());
        // Longer than a byte can say: cut, for the daemon to refuse.
        let long = Frame::File { request: 1, extension: "x".repeat(300), bytes: vec![1] }.encode();
        let Frame::File { extension, bytes, .. } = Frame::read(&mut long.as_slice()).unwrap() else {
            panic!("not a file frame")
        };
        assert_eq!((extension.len(), bytes), (255, vec![1]));
    }

    #[test]
    fn settings_default_to_nothing_set() {
        let settings: TerminalSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, TerminalSettings::default());
    }

    #[test]
    fn a_bad_length_is_refused() {
        assert!(Frame::read(&mut [0u8, 0, 0, 0].as_slice()).is_err());
        assert!(Frame::read(&mut [255u8, 255, 255, 255].as_slice()).is_err());
    }
}

//! Sessions: a workspace's shells and its layout, kept in the session daemon.
//!
//! Shells that run in the daemon outlive the window that showed them. Each
//! workspace is one session: it describes itself in terms of the daemon's
//! panes, and the description is kept in the daemon whenever it changes.
//! Closing a window, or detaching a workspace, leaves its session waiting;
//! any window can take a waiting session back as a workspace. A window is
//! only a view and nothing about it is kept.
//!
//! Everything here runs on the UI thread.

use super::{
    PaneController, TerminalView,
    workspace,
};
use crate::{actions::AppAction, graphics as glow};
use nterm_session::layout::Workspace as Saved;
use nterm_session::protocol::SessionInfo;
use nterm_session::protocol::PaneId;

/// A new session's name in the daemon. It only has to differ from the
/// others there.
pub(super) fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{time:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// How a session that can be taken is laid out, as its daemon says: one
/// its daemon says nothing shows. A session is taken whole, as it is.
pub(super) fn waits(session: &SessionInfo) -> Option<&Saved> {
    if session.shown { None } else { Some(&session.layout) }
}

/// How many panes a row says there are: the tiled ones, then those in each
/// float, as `3 + 1 + 2`.
pub(super) fn counted(tiled: usize, floats: impl IntoIterator<Item = usize>) -> String {
    let counts = std::iter::once(tiled).chain(floats);
    counts.map(|count| count.to_string()).collect::<Vec<_>>().join(" + ")
}

/// What a row calls a workspace or a session, and what it says runs there.
/// It is called by the folders its shells are in, each once, in the order
/// of its panes, and what the shells call themselves is said beside. One
/// none of whose shells has said where it is is called by what they call
/// themselves. The name the user gave it is not said: the folders are what
/// one is known by.
pub(super) fn called(titles: &[String], places: &[String]) -> (String, String) {
    let short = |title: &String| {
        // A path says less than the program it ends in.
        let short = title.rsplit(['\\', '/']).next().filter(|short| !short.is_empty());
        let short = short.unwrap_or(title);
        short.chars().filter(|c| !c.is_control()).collect::<String>()
    };
    // A shell that has not said what it is called says nothing here.
    let titles: Vec<&String> = titles.iter().filter(|title| !title.trim().is_empty()).collect();
    let mut names: Vec<String> = titles.iter().take(3).map(|title| short(title)).collect();
    if titles.len() > names.len() {
        names.push(format!("+{}", titles.len() - names.len()));
    }
    let names = names.join(", ");
    let mut folders: Vec<String> = Vec::new();
    for folder in places.iter().map(|pwd| place(pwd)) {
        if !folder.is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    if folders.is_empty() { (names, String::new()) } else { (folders.join(", "), names) }
}

/// What a row calls a workspace or a session whose shells are on `place`:
/// its name, then `@` and the machine's when that is another, where the
/// name is read and found.
pub(super) fn at_place(name: &str, place: &crate::session::Place) -> String {
    match place.name() {
        Some(place) => format!("{name}@{place}"),
        None => name.to_owned(),
    }
}

/// A picker's rows for the sessions the daemon holds that nothing is
/// showing. Their cells are those of a workspace's row after its number,
/// which a session has none of: the folders its shells are in and the
/// machine it is on, that it is detached, its layout, how many panes, and
/// what runs.
pub(super) fn session_rows(listing: &crate::session::Listing) -> Vec<crate::actions::Entry> {
    let row = |session: &SessionInfo| {
        let saved = waits(session)?;
        let panes = &session.panes;
        let titles: Vec<String> = panes
            .iter()
            .map(|pane| {
                let title = pane.title.as_deref().filter(|title| !title.trim().is_empty());
                title.unwrap_or(&pane.command).to_owned()
            })
            .collect();
        let places: Vec<String> = panes.iter().filter_map(|pane| pane.pwd.clone()).collect();
        let (name, running) = called(&titles, &places);

        let held = crate::session::Held { place: listing.place.clone(), id: session.id.clone() };
        Some(crate::actions::Entry {
            id: match listing.place.name() {
                Some(place) => format!("session@{place}.{}", session.id),
                None => format!("session.{}", session.id),
            },
            label: String::new(),
            shortcut: None,
            cells: vec![
                // A session of another machine says which.
                at_place(&name, &listing.place),
                "detached".into(),
                saved.tiled.arranged.layout.tag().to_owned(),
                counted(saved.tiled.arranged.panes.len(), saved.made_first().into_iter().map(|float| float.arranged.panes.len())),
                running,
            ],
            action: AppAction::AttachSession(held),
        })
    };
    listing.sessions.iter().filter_map(row).collect()
}

/// The directory in what a shell reported, which is a URL such as
/// `kitty-shell-cwd://host/C:/src`: the path alone, and a drive without the
/// slash before it.
fn place(pwd: &str) -> String {
    let path = match pwd.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |at| &rest[at..]),
        None => pwd,
    };
    let drive = path.strip_prefix('/').filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    drive.unwrap_or(path).to_owned()
}

/// What this window asked a daemon to make a workspace for: sent with
/// `Change::Make` as its note, and read from the answer, which its
/// daemon says is this window's. The window keeps nothing of what it
/// asked.
/// It is to be a new workspace of the window, after those it has when
/// the daemon answers. Gone to when `select`. Its daemon makes it around
/// one pane: `more` are the panes it is to have after that one, which
/// are asked for when the daemon says the workspace is there.
#[derive(Debug, PartialEq)]
pub(super) struct Asked {
    pub(super) select: bool,
    pub(super) more: Vec<More>,
}

/// A pane a workspace asked for is to have besides its first: what its
/// shell is started with, as `spawn::SpawnOptions` says it.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct More {
    pub(super) command: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) beside: Option<PaneId>,
}

impl Asked {
    /// The note that says it: whether it is gone to, and then the panes
    /// it is to have besides its first, when there are any.
    pub(super) fn note(&self) -> String {
        let mut note = u8::from(self.select).to_string();
        if !self.more.is_empty() {
            note.push_str(&serde_json::to_string(&self.more).expect("panes are said as JSON"));
        }
        note
    }

    /// What a note says was asked.
    fn of(note: &str) -> Option<Self> {
        let select = match note.as_bytes().first()? {
            b'1' => true,
            b'0' => false,
            _ => return None,
        };
        let more = match &note[1..] {
            "" => Vec::new(),
            more => serde_json::from_str(more).ok()?,
        };
        Some(Self { select, more })
    }
}

impl TerminalView {
    /// Ask the daemon of a waiting session to let this window show it, as
    /// a new workspace that is gone to. Its daemon says who shows a
    /// session: the workspace is here when it says this window does, and
    /// not if it says another has it. See `apply_layout_changes`.
    pub(super) fn attach_session(&mut self, held: &crate::session::Held) -> Result<(), String> {
        const UNREACHED: &str = "the session daemon cannot be reached";
        // Nothing looks at the session once it is shown.
        self.drop_peek();
        // Where this window shows a workspace drawn as the session is.
        let listing = crate::session::sessions(&held.place);
        let looks = listing.as_ref().and_then(|listing| {
            workspace::appearance(&listing.sessions.iter().find(|session| session.id == held.id)?.layout)
        });
        let space = self.space_of(looks.as_ref()).ok_or("the window has not been drawn yet")?;
        let asked = Asked { select: true, more: Vec::new() };
        // With where it is shown, so that its panes have their sizes here
        // if the daemon lets this window show it.
        let change = nterm_session::layout::Change::Show { note: Some(asked.note()), space };
        let ticket = crate::session::change_layout(&held.place, self.asks_as, held.id.clone(), change).ok_or(UNREACHED)?;
        // A window with nothing to show waits for this, and says so.
        self.asked.push(ticket);
        Ok(())
    }

    /// Take up what the daemons have changed in the layouts of the
    /// workspaces shown here, and the workspaces they have made for this
    /// window. A pane a daemon added has a pane made for it here: this
    /// window keeps nothing of a pane or a workspace it asked for, and
    /// has one when its daemon says there is one. Called every frame.
    pub(super) fn apply_layout_changes(&mut self, gl: &glow::Context) {
        // What was asked over a connection that has been lost is never
        // answered: its panes go with their workspaces, see `close_lost`.
        self.closing.retain(|asked| asked.awaited());
        // Nor is a workspace asked for over one made.
        let before = self.asked.len();
        self.asked.retain(|asked| asked.awaited());
        if self.asked.len() != before {
            self.show_error(
                "The workspace is not shown",
                "The connection to its session daemon was lost before it answered. If the workspace was made, it is among the sessions that wait there.".into(),
            );
        }
        // A workspace asked for where this window shows none yet is
        // heard of from its place all the same.
        let mut places = crate::session::places();
        for workspace in &self.workspaces {
            if !places.contains(&workspace.place) {
                places.push(workspace.place.clone());
            }
        }
        for place in places {
            // A note for no pane, shown as a pane shows one for it.
            for note in crate::session::notes(&place) {
                self.toasts.daemon_note(note);
            }
            // What its daemon would not do, of what this window asked:
            // the daemon says which window asked.
            for refused in crate::session::refusals(&place, self.asks_as) {
                // A pane its daemon would not close is one it has no
                // more: its shell had ended, or its workspace is not
                // this window's. The daemon says what became of the
                // workspace, and that is what is taken up here: nothing
                // is closed here for the refusal, and nothing is said but
                // in the log.
                if self.closing.remove(&refused.ticket) {
                    crate::session::window_log(format_args!(
                        "window {}: the daemon of {} would not close a pane: {}",
                        self.asks_as,
                        crate::session::place_logged(&place),
                        refused.message
                    ));
                    continue;
                }
                self.asked.retain(|asked| *asked != refused.ticket);
                self.show_error("The session daemon would not do that", refused.message);
            }
            // And what it has changed for this window: what this window
            // asked for, and what became of a workspace it shows.
            let mut emptied = false;
            for news in crate::session::layout_changes(&place, self.asks_as) {
                let shown = |workspaces: &[workspace::Workspace]| {
                    workspaces.iter().position(|w| w.place == place && w.session == news.session)
                };
                // The daemon has answered what a window with no terminal
                // waited on: the wait is over, whatever is shown of it.
                self.asked.retain(|asked| Some(*asked) != news.request);
                // And a close it was asked for: answered, whether or not
                // the workspace is shown here still.
                if let Some(request) = news.request {
                    self.closing.remove(&request);
                }
                // A workspace its daemon has made because this window asked.
                let mut select = None;
                let mut more = None;
                if shown(&self.workspaces).is_none() {
                    match news.note.as_deref().and_then(Asked::of) {
                        Some(asked) => {
                            // A new one, after those the window has now.
                            let workspace = self.workspaces.insert(place.clone(), news.session.clone(), news.layout.clone());
                            select = asked.select.then_some(workspace.id);
                            more = Some((workspace.id, asked.more));
                        }
                        None => {}
                    }
                }
                // A session that is not shown here is not taken up here.
                let Some(at) = shown(&self.workspaces) else { continue };
                // A session taken is kept only if every pane of it has a
                // terminal here. One not all of whose shells could be
                // shown is left to wait, whole: its daemon lays out every
                // pane of it, so one shown without a pane would have its
                // other panes the wrong size, and a shell running that
                // nothing here shows or can close.
                if let Err(why) = self.follow(at, &news.layout, news.panes, news.taken, gl) {
                    // With its floats and every pane made for it.
                    let id = self.workspaces[at].id;
                    self.leave(id, true);
                    self.show_error("Session could not be shown", format!("A terminal for one of its shells could not be made: {why}. It is left as it was."));
                    self.context.request_repaint();
                    continue;
                }
                emptied |= self.workspaces[at].tiled().panes.is_empty();
                if let Some(id) = select.filter(|_| !self.workspaces[at].tiled().panes.is_empty()) {
                    let _ = self.select_workspace(id);
                }
                // The panes it was asked to have besides its first, after
                // it in their order, with focus left on the first. One
                // whose shell does not start is refused by the daemon,
                // which is said, and the workspace has the others.
                for (id, pane) in more.into_iter().flat_map(|(id, more)| more.into_iter().map(move |pane| (id, pane))) {
                    let spawn = super::spawn::SpawnOptions {
                        command: pane.command,
                        cwd: pane.cwd,
                        beside: pane.beside,
                        place: Some(place.clone()),
                        there: None,
                    };
                    if let Err(error) = self.place_pane(spawn, id, None, false) {
                        self.show_error("A pane of the new workspace was not started", error);
                        break;
                    }
                }
                self.context.request_repaint();
            }
            // A workspace its daemon has left no pane in goes.
            if emptied {
                self.prune_workspaces();
            }
        }
    }

    /// Make the workspace at `at` what its daemon says it is: `layout`,
    /// of which `described` are the panes its daemon tells this window of
    /// first: one whose shell it has just started, or every pane of a
    /// session `taken`. Each of them the layout has and this window does
    /// not is made here, and a pane of the workspace that the layout does
    /// not have is closed here: a group is what its daemon says it is.
    ///
    /// A pane just added that cannot be shown is closed, by its daemon.
    /// For a session taken, why a pane of it has no terminal here, if one
    /// has none: the session is then not to be kept.
    fn follow(
        &mut self,
        at: usize,
        layout: &Saved,
        described: Vec<crate::session::Adopt>,
        taken: bool,
        gl: &glow::Context,
    ) -> Result<(), String> {
        let place = self.workspaces[at].place.clone();
        debug_assert_eq!(layout.check(), Ok(()));
        let members = layout.members();
        // A terminal for each pane its daemon describes, which is one of
        // the layout it came with: its pane here is known by the number
        // its daemon knows it by.
        for adopt in described {
            let number = adopt.info.pane;
            debug_assert!(members.contains(&number) && !self.workspaces[at].terminals.contains_key(&number));
            match self.create_terminal(gl, &crate::session::Start::Adopt(Box::new(adopt)), &place) {
                Ok(terminal) => {
                    // The number it is kept by is the one its link has.
                    debug_assert!(terminal.session_pane().is_none_or(|linked| linked == number));
                    let before = self.workspaces[at].terminals.insert(number, PaneController::new(terminal));
                    // None was there. One that was is destroyed, as a
                    // terminal dropped is not.
                    self.closed_panes.extend(before.map(PaneController::close));
                }
                // A session taken is shown whole or not at all.
                Err(error) if taken => return Err(error),
                Err(error) => {
                    // Its shell runs with nothing here to show it: its
                    // daemon is asked to close it, as any pane of the
                    // workspace is closed.
                    let session = self.workspaces[at].session.clone();
                    let close = nterm_session::layout::Change::Close { pane: number };
                    let _ = crate::session::change_layout(&place, self.asks_as, session, close);
                    self.window_error(format!("A new pane could not be shown: {error}"));
                }
            }
        }
        let shown: Vec<PaneId> = self.workspaces[at].terminals.keys().copied().collect();
        if taken && let Some(pane) = members.iter().find(|pane| !shown.contains(pane)) {
            return Err(format!("its daemon told nothing of pane {pane}"));
        }
        // Its tiled panes and its floats, which of them shows, what it is
        // called and how it is drawn: what its daemon says, whole.
        self.workspaces[at].layout = layout.clone();

        // The terminals of the workspace that are a pane of it no more
        // are destroyed: its panes are those its groups have.
        let terminals = &mut self.workspaces[at].terminals;
        for gone in shown.iter().filter(|pane| !members.contains(pane)) {
            self.closed_panes.extend(terminals.remove(gone).map(PaneController::close));
        }
        Ok(())
    }

    /// Take a workspace out of this window and leave its session
    /// waiting in the daemon. A window whose last workspace this was
    /// stays, as one whose last pane was closed does, and asks what to
    /// show next: see `empty`.
    pub(super) fn detach_workspace(&mut self, id: u64) -> Result<(), String> {
        if !self.workspaces.iter().any(|w| w.id == id) {
            return Err("workspace does not exist".into());
        }
        // Gone from here and left in the daemon, which is told: nothing
        // shows it then, and it can be taken.
        self.leave(id, true);
        self.context.request_repaint();
        Ok(())
    }

    /// End every shell in a workspace, and its session with them: its
    /// daemon is asked to close each of its panes, tiled or a float's. A
    /// window this leaves without a terminal asks what to show next. Says
    /// so when its daemon could not be asked.
    pub(super) fn end_workspace(&mut self, id: u64) -> Result<(), String> {
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else { return Ok(()) };
        let mut asked = true;
        for pane in workspace.layout.members() {
            asked &= self.ask_to_close(workspace::PaneAt { workspace: id, pane });
        }
        if asked { Ok(()) } else { Err(super::workspace_ui::NOT_ASKED.into()) }
    }

    /// End every shell of a session nothing shows. Whether anything does
    /// is its daemon's to say, which is asked: one a window has taken
    /// since this one heard of it is left alone, and the daemon says so:
    /// see `apply_layout_changes`. The daemon forgets a session it ends,
    /// and says so, which takes its row out of the picker.
    pub(super) fn end_session(&self, held: &crate::session::Held) {
        crate::session::end_session(&held.place, self.asks_as, held.id.clone());
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use nterm_session::layout::{Group, Mode};
    use nterm_session::protocol::{PaneInfo, SessionInfo, Size};

    pub(in crate::terminal) fn pane(number: u32, title: Option<&str>) -> PaneInfo {
        PaneInfo {
            pane: number,
            pid: 1,
            creation_time: 1,
            command: r"C:\Windows\system32\cmd.exe".into(),
            size: Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
            exited: None,
            title: title.map(str::to_owned),
            pwd: None,
        }
    }

    /// Group `id` as a daemon has it: `panes`, the one with focus
    /// `focused`, arranged by `layout`.
    pub(in crate::terminal) fn group(id: u32, panes: &[u32], focused: u32, layout: Mode) -> Group {
        let arranged = nterm_session::arrange::Group { panes: panes.to_vec(), focused: Some(focused), layout };
        Group { id: nterm_session::layout::GroupId(id), arranged }
    }

    /// A layout of tiled `panes`, and a float of each of `floats`, none
    /// of which shows.
    fn layout(panes: &[u32], floats: &[u32]) -> Saved {
        let floats = floats.iter().zip(2..).map(|(pane, id)| group(id, &[*pane], *pane, Mode::Tile)).collect();
        let saved = Saved { tiled: group(1, panes, panes[0], Mode::Tile), floats, visible: None, name: None, appearance: None };
        assert_eq!(saved.check(), Ok(()));
        saved
    }

    pub(in crate::terminal) fn session(id: &str, layout: Saved, panes: &[PaneInfo]) -> SessionInfo {
        SessionInfo { id: id.into(), panes: panes.to_vec(), layout, shown: false }
    }

    fn labels(sessions: Vec<SessionInfo>) -> Vec<String> {
        let rows = session_rows(&crate::session::Listing::of(sessions));
        rows.into_iter().map(|row| row.cells[0].clone()).collect()
    }

    #[test]
    fn what_a_workspace_was_asked_for_is_read_back_from_its_note() {
        // Only whether it is gone to, as one digit.
        for select in [false, true] {
            let asked = Asked { select, more: Vec::new() };
            assert_eq!(asked.note(), if select { "1" } else { "0" });
            assert_eq!(Asked::of(&asked.note()), Some(asked));
        }
        // And the panes it is to have besides its first, as they were said.
        let more = vec![
            More { command: Some("pwsh.exe -NoLogo".into()), cwd: Some(r"C:\src".into()), beside: None },
            More { command: None, cwd: None, beside: Some(7) },
        ];
        let asked = Asked { select: true, more };
        assert_eq!(Asked::of(&asked.note()), Some(asked));
        // A note that is none of this window's says nothing.
        for note in ["", "2", "1x", "yes"] {
            assert_eq!(Asked::of(note), None, "{note}");
        }
    }
    #[test]
    fn a_reported_directory_is_shown_as_a_path() {
        assert_eq!(place("kitty-shell-cwd://localhost/C:/src/nterm"), "C:/src/nterm");
        // A new pane is started in the path, as the shell would spell it.
        let path = crate::session::url_path;
        assert_eq!(path("file://host/C:/my%20src/caf%C3%A9"), "/C:/my src/café");
        assert_eq!(path("C:\\src\\100%"), "C:\\src\\100%");
        assert_eq!(place("file://host/home/me"), "/home/me");
        assert_eq!(place("C:/src"), "C:/src");
        assert_eq!(place("file://host"), "");
    }

    #[test]
    fn waiting_sessions_are_offered_and_shown_ones_are_not() {
        let sessions = vec![
            session("a", layout(&[1, 2], &[]), &[pane(1, Some("build")), pane(2, None)]),
            // Its daemon says it is shown.
            SessionInfo { shown: true, ..session("b", layout(&[3], &[]), &[pane(3, None)]) },
        ];
        let rows = session_rows(&crate::session::Listing::of(sessions));
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["session.a"]);
        assert_eq!(rows[0].cells[..2], ["build, cmd.exe", "detached"]);
        assert_eq!(rows[0].cells[3..], ["2", ""]);
    }

    #[test]
    fn a_session_is_called_by_its_folders_and_not_its_name_and_says_what_runs_beside_them() {
        let named = Saved { name: Some("build".into()), ..layout(&[1, 2], &[]) };
        let mut panes = [pane(1, None), pane(2, Some("vim"))];
        panes[0].pwd = Some("file://host/C:/src/nterm".into());
        panes[1].pwd = Some("file://host/C:/src/swm".into());
        let listing = crate::session::Listing::of(vec![session("a", named, &panes)]);
        let rows = session_rows(&listing);
        // Its folders, that nothing shows it, its layout, two tiled panes,
        // and what runs there. Its name is not said.
        let folders = "C:/src/nterm, C:/src/swm";
        assert_eq!(rows[0].cells, [folders, "detached", "T", "2", "cmd.exe, vim"]);
        // One of another machine says which after its folders.
        let mut remote = crate::session::Listing::of(listing.sessions.clone());
        remote.place = crate::session::Place::Remote("vm".into());
        assert_eq!(session_rows(&remote)[0].cells[0], format!("{folders}@vm"));
        // What is typed is trimmed and kept to a line; nothing is no name.
        assert_eq!(workspace::named("  api\tserver\n "), Some("apiserver".into()));
        assert_eq!(workspace::named("   "), None);
    }

    #[test]
    fn a_row_says_what_runs_where_and_how_many_panes() {
        let titles = [r"C:\tools\cargo.exe".to_owned(), String::new(), "vim".to_owned()];
        let places = ["file://host/C:/src", "file://host/C:/work", "file://host/C:/src", "file://host"];
        let places = places.map(String::from);
        // It is called by its folders, each once and in the panes' order,
        // and one that says no path is passed over. What runs is beside
        // them, and one with no title is passed over.
        assert_eq!(called(&titles, &places), ("C:/src, C:/work".into(), "cargo.exe, vim".into()));
        // Where no shell has said where it is, it is called by what runs.
        assert_eq!(called(&titles, &[]), ("cargo.exe, vim".into(), String::new()));
        // Nothing running that has said what it is leaves the folders alone.
        assert_eq!(called(&[String::new()], &places[..1]), ("C:/src".into(), String::new()));
        assert_eq!(called(&[], &[]), (String::new(), String::new()));
        // Three tiled and two floating.
        assert_eq!((counted(3, [1, 2]), counted(1, [])), ("3 + 1 + 2".into(), "1".into()));
    }

    #[test]
    fn a_sessions_row_says_what_its_shells_say_now() {
        let rows = |sessions| session_rows(&crate::session::Listing::of(sessions));
        let was = rows(vec![session("a", layout(&[1], &[]), &[pane(1, Some("idle"))])]);
        // A shell's new title is in the row, which is the same row.
        let titled = rows(vec![session("a", layout(&[1], &[]), &[pane(1, Some("compiling"))])]);
        assert_eq!((titled.len(), &titled[0].id), (1, &was[0].id));
        assert_ne!(titled[0].cells, was[0].cells);
        assert!(titled[0].cells.iter().any(|cell| cell.contains("compiling")));
        // And so is the directory it has gone to.
        let mut moved = pane(1, Some("compiling"));
        moved.pwd = Some("file://host/C:/src".into());
        let moved = rows(vec![session("a", layout(&[1], &[]), &[moved])]);
        assert_ne!(moved[0].cells, titled[0].cells);
    }
}

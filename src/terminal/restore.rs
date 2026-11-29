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
    TerminalView,
    workspace::{self, Appearance, Layout},
};
use crate::{actions::AppAction, graphics as glow};
use nterm_session::layout::{Float, Workspace as Saved};
use nterm_session::protocol::SessionInfo;
use std::collections::HashMap;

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
fn waits(session: &SessionInfo) -> Option<&Saved> {
    if session.shown { None } else { session.layout.as_ref() }
}

/// What the rows `session_rows` gives are of: which sessions there are to
/// take, and which shells each has. Rows are given to an open picker again
/// when this changes. It leaves out what a shell is called and where it
/// is, which change on their own: those are shown as they were when the
/// rows were last given, so that a picker's selection is not taken back to
/// its first row for a new title.
pub(super) fn session_rows_key(listing: &crate::session::Listing) -> String {
    let key = |session: &SessionInfo| {
        waits(session)?;
        let panes: Vec<u32> = session.panes.iter().map(|pane| pane.pane).collect();
        Some(format!("{:?}{panes:?}", session.id))
    };
    listing.sessions.iter().filter_map(key).collect()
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
                saved.layout.tag().to_owned(),
                counted(saved.panes.len(), saved.floats.iter().map(|float| float.all().len())),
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

/// A waiting session, for drawing it small.
pub(super) struct Waiting {
    /// Its tiled panes as it lays them out. Their ids are the daemon's pane
    /// numbers.
    pub(super) workspace: workspace::Workspace,
    /// The shells to look at: the tiled ones, and those of the float that
    /// was showing.
    pub(super) shells: Vec<crate::session::Adopt>,
    /// The float that was showing: how its panes are laid out, their ids
    /// the daemon's pane numbers too.
    pub(super) float: Option<workspace::Group>,
}

/// How a saved workspace's frames and gaps are drawn, if it says and what
/// it says can be drawn.
fn appearance(saved: &Saved) -> Option<Appearance> {
    let read = serde_json::from_value::<Appearance>(saved.appearance.clone()?).ok();
    read.filter(|appearance| appearance.validate().is_ok())
}

/// A session waiting in the daemon, as the daemon last described it. `None`
/// when it is not waiting.
pub(super) fn waiting_workspace(held: &crate::session::Held) -> Option<Waiting> {
    let listing = crate::session::sessions(&held.place)?;
    let saved = listing.sessions.iter().find(|session| session.id == held.id).and_then(waits)?;
    // A group as saved, its pane ids the daemon's pane numbers.
    let group = |layout: Layout, inside: &[u32], focused: Option<u32>| {
        let mut group = workspace::Group { layout, ..Default::default() };
        group.panes = inside.iter().map(|pane| u64::from(*pane)).collect();
        let focused = focused.filter(|pane| inside.contains(pane)).or(inside.first().copied());
        if let Some(pane) = focused {
            group.focus(u64::from(pane));
        }
        group
    };
    let mut shown = workspace::Workspace::new(0, 0);
    shown.group = group(saved.layout, &saved.panes, saved.focused);
    shown.appearance = appearance(saved);
    let float = saved
        .visible_float
        .and_then(|pane| saved.floats.iter().find(|float| float.pane == pane));
    let inside = float.map(Float::all).unwrap_or_default();
    let float = float.map(|float| group(float.layout.unwrap_or_default(), &inside, Some(float.pane)));
    let shells = saved.panes.iter().chain(&inside).filter_map(|pane| listing.adopt(*pane)).collect();
    Some(Waiting { workspace: shown, shells, float })
}

/// What this window asked a daemon to make a workspace for: sent with
/// `Change::Make` as its note, and read from the answer, which its
/// daemon says is this window's. The window keeps nothing of what it
/// asked.
/// It is to be a workspace of the window: the one at `index` that waits
/// with nothing in it, or a new one there. Gone to when `select`.
pub(super) struct Asked {
    pub(super) index: usize,
    pub(super) select: bool,
}

impl Asked {
    /// The note that says it.
    pub(super) fn note(&self) -> String {
        format!("{}:{}", self.index, u8::from(self.select))
    }

    /// What a note says was asked.
    fn of(note: &str) -> Option<Self> {
        let mut parts = note.split(':');
        let index = parts.next()?.parse().ok()?;
        Some(Self { index, select: parts.next()? == "1" })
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
            listing.sessions.iter().find(|session| session.id == held.id)?.layout.as_ref().and_then(appearance)
        });
        let space = self.space_of(looks.as_ref()).ok_or("the window has not been drawn yet")?;
        let asked = Asked { index: self.free_index(), select: true };
        // With where it is shown, so that its panes have their sizes here
        // if the daemon lets this window show it.
        let change = nterm_session::layout::Change::Show { note: Some(asked.note()), space };
        let ticket = crate::session::change_layout(&held.place, self.asks_as, held.id.clone(), change).ok_or(UNREACHED)?;
        // A window with nothing to show waits for this, and says so.
        self.asked.push(ticket);
        Ok(())
    }

    /// A pane here for each shell of a session its daemon has let this
    /// window show, in no group yet: `follow` puts them where the layout
    /// has them. Gives the panes made.
    fn adopt_all(
        &mut self,
        place: &crate::session::Place,
        layout: &Saved,
        gl: &glow::Context,
    ) -> (Vec<u64>, Option<String>) {
        // What the daemon last listed of each shell, for its title and
        // folder. The grant says which shells there are: one the list
        // does not have, being behind, is taken all the same, and one
        // that has ended since goes with the news of that.
        let listing = crate::session::sessions(place);
        let mut made = Vec::new();
        // Why a pane of the layout has none here, if one has not.
        let mut failed = None;
        for number in layout.members() {
            let here = self.tiled.iter().any(|(_, pane)| pane.session_pane() == Some(number) && pane.place() == *place);
            if here {
                continue;
            }
            let listed = listing.as_ref().and_then(|listing| listing.adopt(number));
            let pane = match listed.or_else(|| crate::session::granted(place, number)) {
                Some(adopt) => self.create_pane(gl, &crate::session::Start::Adopt(Box::new(adopt)), place),
                None => Err("the session daemon cannot be reached".to_string()),
            };
            match pane {
                Ok(pane) => made.push(self.add_terminal(pane)),
                Err(error) => failed = Some(error),
            }
        }
        (made, failed)
    }

    /// Take up what the daemons have changed in the layouts of the
    /// workspaces shown here, and the workspaces they have made for this
    /// window. A pane a daemon added has a pane made for it here: this
    /// window keeps nothing of a pane or a workspace it asked for, and
    /// has one when its daemon says there is one. Called every frame.
    pub(super) fn apply_layout_changes(&mut self, gl: &glow::Context) {
        // What was asked over a connection that has been lost is never
        // answered: it is as if its daemon had refused it.
        let lost = |asked: &crate::session::Ticket| !asked.awaited();
        let unanswered: Vec<_> = self.closing.keys().copied().filter(lost).collect();
        for asked in unanswered {
            if let Some(pane) = self.closing.remove(&asked) {
                self.close_refused(pane);
            }
        }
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
            // What its daemon would not do, of what this window asked:
            // the daemon says which window asked.
            for refused in crate::session::refusals(&place, self.asks_as) {
                // A pane its daemon would not close is one it has no
                // more: its shell had ended, or its workspace is not
                // this window's. The daemon says what became of the
                // workspace, and that is what is taken up here: nothing
                // is closed here for the refusal, and nothing is said but
                // in the log.
                if let Some(pane) = self.closing.remove(&refused.ticket) {
                    crate::session::window_log(format_args!(
                        "window {}: the daemon of {} would not close pane {pane}: {}",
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
                    workspaces.iter().position(|w| {
                        w.place == place && w.session.as_ref() == Some(&news.session)
                    })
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
                if shown(&self.workspaces).is_none() {
                    match news.note.as_deref().and_then(Asked::of) {
                        Some(Asked { index, select: go }) => {
                            let kept = news.session.clone();
                            // The one this window keeps with nothing in
                            // it, which the pane was asked for in; or a
                            // new one, where it was to be if that is free.
                            let waits = |w: &workspace::Workspace| w.index == index && w.session.is_none() && w.panes.is_empty();
                            let id = match self.workspaces.iter().position(waits) {
                                Some(at) => {
                                    let workspace = &mut self.workspaces[at];
                                    workspace.set_layout(news.layout.layout);
                                    workspace.place = place.clone();
                                    workspace.session = Some(kept);
                                    // Its daemon goes by where this
                                    // window said it would show it as it
                                    // asked, whatever was said of the
                                    // session when it was last here.
                                    workspace.told = None;
                                    workspace.id
                                }
                                None => {
                                    let taken = self.workspaces.iter().any(|w| w.index == index);
                                    let index = if taken { self.free_index() } else { index };
                                    let workspace = self.push_workspace(index, Some(news.layout.layout));
                                    workspace.place = place.clone();
                                    workspace.session = Some(kept);
                                    workspace.id
                                }
                            };
                            select = go.then_some(id);
                            // And the one kept with nothing in it, if it was not
                            // that one, goes: see below.
                            emptied = true;
                        }
                        None => {}
                    }
                }
                // A session that is not shown here is not taken up here.
                let Some(at) = shown(&self.workspaces) else { continue };
                // A session taken has its shells running: a pane for each.
                let (adopted, failed) =
                    if news.taken { self.adopt_all(&place, &news.layout, gl) } else { (Vec::new(), None) };
                self.follow(at, &news.layout, news.added, gl);
                // One not all of whose shells could be shown is left to
                // wait, whole: its daemon lays out every pane of it, so
                // one shown without a pane would have its other panes
                // the wrong size, and a shell running that nothing here
                // shows or can close.
                if news.taken && (failed.is_some() || self.workspaces[at].panes.is_empty()) {
                    // Its floats go with their panes: none is left for the
                    // workspace to be made of. And the panes made for it
                    // that the layout put nowhere.
                    self.give_back(at);
                    for pane in adopted {
                        if let Some(pane) = self.take_terminal(pane) {
                            self.closed_panes.push(pane);
                        }
                    }
                    let why = failed.unwrap_or_else(|| "it has no pane".into());
                    self.show_error("Session could not be shown", format!("A terminal for one of its shells could not be made: {why}. It is left as it was."));
                }
                emptied |= self.workspaces[at].panes.is_empty();
                if let Some(id) = select.filter(|_| !self.workspaces[at].panes.is_empty()) {
                    let _ = self.select_workspace(id);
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
    /// in which `added` is a pane whose shell it has just started. A pane the
    /// layout has and this window does not is made here if it is that one,
    /// and a pane of the workspace that the layout does not have is closed
    /// here: a group is what its daemon says it is.
    fn follow(
        &mut self,
        at: usize,
        layout: &Saved,
        added: Option<nterm_session::protocol::PaneInfo>,
        gl: &glow::Context,
    ) {
        let place = self.workspaces[at].place.clone();
        let mut shown: HashMap<u32, u64> = HashMap::new();
        for (id, pane) in &self.tiled {
            if let Some(number) = pane.session_pane().filter(|_| pane.place() == place) {
                shown.insert(number, *id);
            }
        }
        // The pane a change added, when nothing here was made for it.
        let new = |added: &nterm_session::protocol::PaneInfo| {
            !shown.contains_key(&added.pane) && layout.members().contains(&added.pane)
        };
        if let Some(info) = added.filter(new) {
            let added = info.pane;
            let made = match crate::session::added(&place, info) {
                Some(adopt) => self.create_pane(gl, &crate::session::Start::Added(Box::new(adopt)), &place),
                None => Err("the session daemon cannot be reached".to_string()),
            };
            match made {
                Ok(pane) => {
                    shown.insert(added, self.add_terminal(pane));
                }
                Err(error) => {
                    // Its shell runs with nothing here to show it: its
                    // daemon is asked to close it, as any pane of the
                    // workspace is closed.
                    if let Some(session) = self.workspaces[at].session.clone() {
                        let close = nterm_session::layout::Change::Close { pane: added };
                        let _ = crate::session::change_layout(&place, self.asks_as, session, close);
                    }
                    self.window_error(format!("A new pane could not be shown: {error}"));
                }
            }
        }
        // The panes here of those the daemon says: a group is as it says.
        let here = |numbers: &[u32]| -> Vec<u64> { numbers.iter().filter_map(|number| shown.get(number).copied()).collect() };
        let before: Vec<u64> = {
            let workspace = &self.workspaces[at];
            let floats = workspace.floats.ids().iter().filter_map(|float| self.floating.get(*float));
            workspace.panes.iter().copied().chain(floats.flat_map(|float| float.panes.clone())).collect()
        };

        // The floats: each is the one here that has a pane of it, or new.
        let mut kept: Vec<(u32, u64)> = Vec::new();
        for float in &layout.floats {
            let panes = here(&float.all());
            let Some(first) = panes.first().copied() else { continue };
            let mine = self.workspaces[at].floats.ids().to_vec();
            let holds = |id: &u64| {
                !kept.iter().any(|(_, kept)| kept == id)
                    && self.floating.get(*id).is_some_and(|entry| entry.panes.iter().any(|pane| panes.contains(pane)))
            };
            let id = match mine.into_iter().find(holds) {
                Some(id) => id,
                None => {
                    let id = self.float_around(first);
                    self.workspaces[at].floats.add(id);
                    id
                }
            };
            let group = &mut self.floating.get_mut(id).expect("the float just found").value;
            group.panes = panes;
            // One its daemon has given no mode is arranged as its daemon
            // sizes it: see `Workspace::grid_of`.
            group.layout = float.layout.unwrap_or_default();
            group.focused = shown.get(&float.pane).copied().or(Some(first));
            kept.push((float.pane, id));
        }
        // A float here that the layout has none of goes.
        for id in self.workspaces[at].floats.ids().to_vec() {
            if kept.iter().any(|(_, kept)| *kept == id) {
                continue;
            }
            self.workspaces[at].floats.remove(id);
            self.floating.remove(id);
        }

        // The tiled panes.
        let group = &mut self.workspaces[at].group;
        group.panes = here(&layout.panes);
        group.layout = layout.layout;
        let focused = layout.focused.and_then(|pane| shown.get(&pane)).copied();
        group.focused = focused.filter(|id| group.panes.contains(id)).or(group.panes.first().copied());

        // Which float shows.
        let floats = &mut self.workspaces[at].floats;
        let visible = layout.visible_float.and_then(|pane| kept.iter().find(|(known, _)| *known == pane));
        match visible {
            Some((_, id)) if floats.visible() != Some(*id) => floats.show(*id),
            Some(_) => {}
            None => floats.hide(),
        }

        // What it is called, and how it is drawn.
        let workspace = &mut self.workspaces[at];
        workspace.name = layout.name.as_deref().and_then(workspace::named);
        workspace.appearance = appearance(layout);

        // The panes the workspace had and has no more are closed. A pane
        // stays in the workspace it was made in, so none of them should
        // be in another: one that is, is left to the group that has it
        // rather than closed under it.
        let workspace = &self.workspaces[at];
        let floats = workspace.floats.ids().iter().filter_map(|float| self.floating.get(*float));
        let after: Vec<u64> =
            workspace.panes.iter().copied().chain(floats.flat_map(|float| float.panes.clone())).collect();
        for id in before.into_iter().filter(|id| !after.contains(id)) {
            let elsewhere = self.workspaces.iter().any(|w| w.panes.contains(&id))
                || self.floating.entries.iter().any(|float| float.panes.contains(&id));
            if !elsewhere {
                if let Some(pane) = self.take_terminal(id) {
                    self.closed_panes.push(pane);
                }
            }
        }
    }

    /// The workspace at `at` is shown here no more: its daemon is told,
    /// which keeps its shells running with nothing showing them, and its
    /// panes and floats go from this window. It is left with nothing in
    /// it, and is no session's.
    fn give_back(&mut self, at: usize) {
        let workspace = &mut self.workspaces[at];
        if let Some(session) = workspace.session.take() {
            crate::session::change_layout(&workspace.place, self.asks_as, session, nterm_session::layout::Change::Leave);
        }
        let mut panes = std::mem::take(&mut workspace.group.panes);
        workspace.group.focused = None;
        for float in workspace.floats.ids().to_vec() {
            workspace.floats.remove(float);
            panes.extend(self.floating.remove(float).map(|group| group.panes).unwrap_or_default());
        }
        for pane in panes {
            if let Some(pane) = self.take_terminal(pane) {
                self.closed_panes.push(pane);
            }
        }
    }

    /// Take a workspace out of this window and leave its session
    /// waiting in the daemon. A window whose last workspace this was
    /// stays, as one whose last pane was closed does, and asks what to
    /// show next: see `stay_when_empty`.
    pub(super) fn detach_workspace(&mut self, id: u64) -> Result<(), String> {
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else {
            return Err("workspace does not exist".into());
        };
        let kept = |pane: Option<&super::TerminalPane>| {
            pane.is_some_and(|pane| pane.session_pane().is_some())
        };
        let all_kept = workspace.panes.iter().all(|pane| kept(self.tiled_ref(*pane)))
            && workspace
                .floats
                .ids()
                .iter()
                .all(|float| {
                    self.floating.get(*float).is_some_and(|entry| {
                        entry.panes.iter().all(|pane| kept(self.tiled_ref(*pane)))
                    })
                });
        // One no daemon keeps could not be shown again.
        let told = workspace.session.is_some();
        if !(told && all_kept) {
            return Err("This workspace's shells are not in the session daemon, \
                        so they cannot be left running."
                .into());
        }
        // Gone from here and left in the daemon, which is told: nothing
        // shows it then, and it can be taken.
        let at = self.workspaces.iter().position(|w| w.id == id).expect("the workspace");
        self.give_back(at);
        self.context.request_repaint();
        if self.workspaces.len() == 1 {
            // The window keeps it to stand on, with nothing in it.
            return Ok(());
        }
        self.workspaces.remove(at);
        workspace::renumber(&mut self.workspaces);
        let exists = |id: u64| self.workspaces.iter().any(|w| w.id == id);
        if self.current == id {
            self.current =
                if exists(self.previous) { self.previous } else { self.workspaces[0].id };
        }
        if !exists(self.previous) {
            self.previous = self.current;
        }
        self.context.request_repaint();
        Ok(())
    }

    /// End every shell in a workspace, and its session with them. A window
    /// this leaves without a terminal asks what to show next.
    pub(super) fn end_workspace(&mut self, id: u64) {
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else { return };
        let floats = workspace.floats.ids().to_vec();
        let panes = workspace.panes.clone();
        self.close_floats(floats);
        for pane in panes {
            let _ = self.close_tiled(pane);
        }
    }

    /// End every shell of a session nothing shows. Whether anything does
    /// is its daemon's to say, which is asked: one a window has taken
    /// since this one heard of it is left alone, and the daemon says so:
    /// see `apply_layout_changes`. The daemon forgets a session it ends,
    /// and says so, which takes its row out of the picker.
    pub(super) fn end_session(&self, held: &crate::session::Held) {
        crate::session::end_session(&held.place, self.asks_as, held.id.clone());
    }

    /// A window whose last terminal has just gone stays: it is then as a
    /// window just opened, which asks what to show next, or waits for a
    /// workspace it has asked for. It closes when it is asked to.
    pub(super) fn stay_when_empty(&mut self) {
        if self.empty.is_some() || self.close_requested || self.has_panes() {
            return;
        }
        // The workspace kept for the window to stand on is no session's
        // any more. It is as a window's first: nothing of what it was
        // called, how it was drawn or where its shells ran is the next
        // one's. Floats left in one with no tiled pane are not for this
        // window to decide about: its daemon makes one of them the tiled
        // panes. One that a session is behind still is given back to
        // its daemon, whole and with its shells running: closing them
        // would end shells nobody asked to end, and only forgetting
        // them here would leave the daemon holding the workspace as
        // shown by a window that shows nothing of it. With no session
        // behind them they only go.
        for at in 0..self.workspaces.len() {
            let floats = self.workspaces[at].floats.ids().to_vec();
            if floats.is_empty() {
                continue;
            }
            if self.workspaces[at].session.is_some() {
                self.give_back(at);
            } else {
                self.drop_floats(floats);
            }
        }
        for workspace in &mut self.workspaces {
            workspace.session = None;
            workspace.name = None;
            workspace.appearance = None;
            workspace.place = crate::session::home();
            workspace.group.layout = self.picker_bindings.default_layout;
        }
        self.close_window_picker();
        self.key_table = None;
        self.empty = Some(super::empty::Empty::Connecting);
        self.context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nterm_session::layout::VERSION;
    use nterm_session::protocol::{PaneInfo, SessionInfo, Size};

    fn pane(number: u32, title: Option<&str>) -> PaneInfo {
        PaneInfo {
            pane: number,
            pid: 1,
            creation_time: 1,
            command: r"C:\Windows\system32\cmd.exe".into(),
            size: Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
            exited: None,
            attached: false,
            title: title.map(str::to_owned),
            pwd: None,
        }
    }

    fn layout(panes: &[u32], floats: &[u32]) -> String {
        let saved = Saved {
            version: VERSION,
            panes: panes.to_vec(),
            floats: floats.iter().map(|pane| Float { pane: *pane, ..Float::default() }).collect(),
            ..Saved::default()
        };
        serde_json::to_string(&saved).unwrap()
    }

    fn session(id: &str, layout: String, panes: &[PaneInfo]) -> SessionInfo {
        SessionInfo { id: id.into(), panes: panes.to_vec(), layout: serde_json::from_str(&layout).ok(), shown: false }
    }

    fn labels(sessions: Vec<SessionInfo>) -> Vec<String> {
        let rows = session_rows(&crate::session::Listing::of(sessions));
        rows.into_iter().map(|row| row.cells[0].clone()).collect()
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
        let named = format!(r#"{{"version":{VERSION},"panes":[1,2],"name":"build"}}"#);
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
    fn rows_are_of_the_sessions_and_their_shells_not_of_what_the_shells_say() {
        let key = |sessions| session_rows_key(&crate::session::Listing::of(sessions));
        let named = |name: &str| format!(r#"{{"version":{VERSION},"panes":[1],"name":"{name}"}}"#);
        let was = key(vec![session("a", named("build"), &[pane(1, Some("idle"))])]);
        // A shell's new title, or directory, is not a reason for new rows.
        let mut moved = pane(1, Some("compiling"));
        moved.pwd = Some("file://host/C:/src".into());
        assert_eq!(key(vec![session("a", named("build"), &[moved])]), was);
        // Neither is another name, which no row says.
        assert_eq!(key(vec![session("a", named("test"), &[pane(1, None)])]), was);
        // Another shell, or another session, is.
        let two = [pane(1, None), pane(2, None)];
        assert_ne!(key(vec![session("a", named("build"), &two)]), was);
        let other = session("b", layout(&[3], &[]), &[pane(3, None)]);
        let both = vec![session("a", named("build"), &[pane(1, None)]), other];
        assert_ne!(key(both), was);
        // One that is shown is no row, and neither is its key.
        let taken = SessionInfo { shown: true, ..session("a", named("build"), &[pane(1, None)]) };
        assert_eq!(key(vec![taken]), "");
    }
}

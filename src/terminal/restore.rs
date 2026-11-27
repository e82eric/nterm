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
use nterm_session::layout::{Float, VERSION, Workspace as Saved};
use nterm_session::protocol::{PaneInfo, SessionInfo};
use std::collections::{BTreeMap, HashMap};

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

/// The shells of a session that can be taken: all of them, when nothing
/// shows any. A session is taken whole, so one a window shows part of is
/// not offered. The shells in no session, which the daemon gives under no
/// name, are not one thing, and those of them that wait are offered.
fn takeable(session: &SessionInfo) -> Vec<&PaneInfo> {
    let waiting: Vec<&PaneInfo> =
        session.panes.iter().filter(|pane| crate::session::waiting(pane)).collect();
    if session.id.is_empty() || waiting.len() == session.panes.len() {
        waiting
    } else {
        Vec::new()
    }
}

/// What the rows `session_rows` gives are of: which sessions there are to
/// take, and which shells each has. Rows are given to an open picker again
/// when this changes. It leaves out what a shell is called and where it
/// is, which change on their own: those are shown as they were when the
/// rows were last given, so that a picker's selection is not taken back to
/// its first row for a new title.
pub(super) fn session_rows_key(listing: &crate::session::Listing) -> String {
    let key = |session: &SessionInfo| {
        let panes: Vec<u32> = takeable(session).iter().map(|pane| pane.pane).collect();
        (!panes.is_empty()).then(|| format!("{:?}{panes:?}", session.id))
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
        let panes = takeable(session);
        let saved = arrangement(session)?;
        let titles: Vec<String> = panes
            .iter()
            .map(|pane| {
                let title = pane.title.as_deref().filter(|title| !title.trim().is_empty());
                title.unwrap_or(&pane.command).to_owned()
            })
            .collect();
        let places: Vec<String> = panes.iter().filter_map(|pane| pane.pwd.clone()).collect();
        let (name, running) = called(&titles, &places);
        let kind = if session.id.is_empty() { "Shells in no session: " } else { "" };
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
                at_place(&format!("{kind}{name}"), &listing.place),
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

/// How a session being taken is laid out: as its window left it, cut down
/// to the shells that are there to take. Shells its layout does not place,
/// which is all of them when it cannot be read, are tiled after the rest.
/// `None` when the session cannot be taken.
fn arrangement(session: &SessionInfo) -> Option<Saved> {
    let panes: Vec<u32> = takeable(session).iter().map(|pane| pane.pane).collect();
    if panes.is_empty() {
        return None;
    }
    let read = session.layout.clone();
    let mut saved = read.filter(|saved| saved.version == VERSION).unwrap_or_default();
    saved.version = VERSION;
    saved.keep_only(|pane| panes.contains(&pane));
    let placed = saved.members();
    saved.panes.extend(panes.iter().filter(|pane| !placed.contains(pane)));
    Some(saved)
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
    /// Where its floats are shown, if they were moved or resized.
    pub(super) float_size: Option<crate::config::FloatingPadding>,
}

/// How a saved workspace's frames and gaps are drawn, if it says and what
/// it says can be drawn.
fn appearance(saved: &Saved) -> Option<Appearance> {
    let read = serde_json::from_value::<Appearance>(saved.appearance.clone()?).ok();
    read.filter(|appearance| appearance.validate().is_ok())
}

/// Where a saved workspace shows its floats, if that is a size at all.
fn float_size(saved: &Saved) -> Option<crate::config::FloatingPadding> {
    let [top, bottom, left, right] = saved.float_size?;
    let size = crate::config::FloatingPadding { top, bottom, left, right };
    [top, bottom, left, right].iter().all(|side| side.is_finite()).then_some(size)
}

/// A session waiting in the daemon, as the daemon last described it. `None`
/// when it is not waiting.
pub(super) fn waiting_workspace(held: &crate::session::Held) -> Option<Waiting> {
    let listing = crate::session::sessions(&held.place)?;
    let saved = listing.sessions.iter().find(|session| session.id == held.id).and_then(arrangement)?;
    // A group as saved, its pane ids the daemon's pane numbers.
    let group = |layout: Layout,
                 ratio: Option<f32>,
                 inside: &[u32],
                 focused: Option<u32>,
                 weights: &BTreeMap<Layout, BTreeMap<u32, f32>>| {
        let mut group = workspace::Group { layout, ..Default::default() };
        if let Some(ratio) = ratio.filter(|ratio| ratio.is_finite()) {
            group.main_ratio = ratio.clamp(0.1, 0.9);
        }
        group.panes = inside.iter().map(|pane| u64::from(*pane)).collect();
        group.pane_weights = weights
            .iter()
            .map(|(layout, weights)| {
                let weights = weights.iter().map(|(pane, weight)| (u64::from(*pane), *weight));
                (*layout, weights.collect())
            })
            .collect();
        let focused = focused.filter(|pane| inside.contains(pane)).or(inside.first().copied());
        if let Some(pane) = focused {
            group.focus(u64::from(pane));
        }
        group
    };
    let mut shown = workspace::Workspace::new(0, 0);
    shown.group = group(saved.layout, saved.main_ratio, &saved.panes, saved.focused, &saved.weights);
    shown.appearance = appearance(&saved);
    let float = saved
        .visible_float
        .and_then(|pane| saved.floats.iter().find(|float| float.pane == pane));
    let inside = float.map(Float::all).unwrap_or_default();
    let float = float.map(|float| {
        let layout = float.layout.unwrap_or_default();
        group(layout, float.main_ratio, &inside, Some(float.pane), &float.weights)
    });
    let shells = saved.panes.iter().chain(&inside).filter_map(|pane| listing.adopt(*pane)).collect();
    Some(Waiting { workspace: shown, shells, float, float_size: float_size(&saved) })
}

impl TerminalView {
    /// Show a waiting session as a new workspace of this window, and go to
    /// it. In a window that had no terminal it is the only workspace.
    pub(super) fn attach_session(
        &mut self,
        held: &crate::session::Held,
        gl: &glow::Context,
    ) -> Result<(), String> {
        let id = held.id.as_str();
        // Nothing looks at the session once it is shown.
        self.drop_peek();
        // The sessions as they are now, which the rows chosen from followed.
        let listing =
            crate::session::sessions(&held.place).ok_or("That session is no longer waiting.")?;
        let session = listing.sessions.iter().find(|session| session.id == id);
        let saved = session.and_then(arrangement).ok_or("That session is no longer waiting.")?;
        let index = self.free_index();
        let workspace = self.push_workspace(index, Some(saved.layout));
        workspace.place = held.place.clone();
        let workspace_id = workspace.id;
        // Daemon pane to this window's tiled and floating panes.
        let mut tiled: HashMap<u32, u64> = HashMap::new();
        let mut floating: HashMap<u32, u64> = HashMap::new();
        for number in &saved.panes {
            let Some(pane) = self.adopt(*number, &listing, gl) else { continue };
            let id = self.next_pane;
            self.next_pane += 1;
            self.tiled.push((id, pane));
            tiled.insert(*number, id);
            self.workspace_by_id(workspace_id).panes.push(id);
        }
        if tiled.is_empty() {
            self.workspaces.retain(|workspace| workspace.id != workspace_id);
            return Err("None of the session's shells could be shown.".into());
        }
        for float in &saved.floats {
            // Daemon pane to this window's pane, for this float.
            let mut inside: HashMap<u32, u64> = HashMap::new();
            let mut order = Vec::new();
            for number in float.all() {
                let Some(pane) = self.adopt(number, &listing, gl) else { continue };
                let pane = self.add_terminal(pane);
                inside.insert(number, pane);
                order.push(pane);
            }
            let Some(first) = order.first().copied() else { continue };
            let id = self.float_around(first);
            let group = &mut self.floating.get_mut(id).expect("the float just made").value;
            group.panes = order;
            if let Some(layout) = float.layout {
                group.layout = layout;
            }
            if let Some(ratio) = float.main_ratio.filter(|ratio| ratio.is_finite()) {
                group.main_ratio = ratio.clamp(0.1, 0.9);
            }
            group.pane_weights = float
                .weights
                .iter()
                .map(|(layout, weights)| {
                    let weights = weights
                        .iter()
                        .filter_map(|(pane, weight)| Some((*inside.get(pane)?, *weight)))
                        .collect();
                    (*layout, weights)
                })
                .collect();
            group.focus(inside.get(&float.pane).copied().unwrap_or(first));
            floating.insert(float.pane, id);
            self.workspace_by_id(workspace_id).floats.add(id);
        }
        let visible = saved.visible_float.and_then(|pane| floating.get(&pane)).copied();
        let focused = saved.focused.and_then(|pane| tiled.get(&pane)).copied();
        let weights = saved
            .weights
            .iter()
            .map(|(layout, weights)| {
                let weights = weights
                    .iter()
                    .filter_map(|(pane, weight)| Some((*tiled.get(pane)?, *weight)))
                    .collect();
                (*layout, weights)
            })
            .collect();
        let workspace = self.workspace_by_id(workspace_id);
        workspace.layout = saved.layout;
        if let Some(ratio) = saved.main_ratio.filter(|ratio| ratio.is_finite()) {
            workspace.main_ratio = ratio.clamp(0.1, 0.9);
        }
        workspace.pane_weights = weights;
        workspace.appearance = appearance(&saved);
        if let Some(size) = float_size(&saved) {
            workspace.floats.set_size(Some(size));
        }
        workspace.name = saved.name.as_deref().and_then(workspace::named);
        match visible {
            Some(id) => workspace.floats.show(id),
            None => workspace.floats.hide(),
        }
        if let Some(id) = focused.or(workspace.panes.first().copied()) {
            workspace.focus(id);
        }
        if !id.is_empty() {
            let mut session = workspace::Session::kept(id.to_owned(), saved.members());
            session.name = saved.name.clone();
            session.appearance = saved.appearance.as_ref().map(ToString::to_string).unwrap_or_default();
            workspace.session = Some(session);
        }
        self.select_workspace(workspace_id)?;
        // A window that had no terminal had a workspace with nothing in it.
        self.prune_workspaces();
        workspace::renumber(&mut self.workspaces);
        self.context.request_repaint();
        Ok(())
    }

    /// A pane on a shell the daemon is running. `None`, with the error
    /// shown, when the terminal could not be made.
    fn adopt(
        &mut self,
        number: u32,
        listing: &crate::session::Listing,
        gl: &glow::Context,
    ) -> Option<super::TerminalPane> {
        let Some(adopt) = listing.adopt(number) else {
            self.window_error(format!("Shell {number} is no longer waiting."));
            return None;
        };
        let options = super::pane::SpawnOptions {
            start: crate::session::Start::Adopt(Box::new(adopt)),
            place: Some(listing.place.clone()),
            ..Default::default()
        };
        let pane = self.create_pane(gl, &options);
        match pane {
            Ok(pane) => Some(pane),
            Err(error) => {
                self.window_error(format!("A running shell could not be shown: {error}"));
                None
            }
        }
    }

    fn workspace_by_id(&mut self, id: u64) -> &mut workspace::Workspace {
        self.workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
            .expect("the workspace was just made or found")
    }

    /// A workspace by the daemon's pane numbers. Panes with their own
    /// shells, and ones the daemon has not numbered yet, are left out.
    /// `None` when that leaves nothing.
    fn describe(&self, workspace: &workspace::Workspace) -> Option<Saved> {
        let number = |id: &u64| self.tiled_ref(*id).and_then(|pane| pane.session_pane());
        let panes: Vec<u32> = workspace.panes.iter().filter_map(number).collect();
        if panes.is_empty() {
            return None;
        }
        let float = |id: &u64| {
            let entry = self.floating.get(*id)?;
            let panes: Vec<u32> = entry.panes.iter().filter_map(number).collect();
            let focused = entry.focused.as_ref().and_then(number);
            Some(Float {
                pane: focused.or(panes.first().copied())?,
                layout: Some(entry.layout),
                main_ratio: Some(entry.main_ratio),
                weights: entry
                    .pane_weights
                    .iter()
                    .map(|(layout, weights)| {
                        let weights = weights
                            .iter()
                            .filter_map(|(id, weight)| Some((number(id)?, *weight)))
                            .collect();
                        (*layout, weights)
                    })
                    .collect(),
                panes,
            })
        };
        let weights = workspace
            .pane_weights
            .iter()
            .map(|(layout, weights)| {
                let weights = weights
                    .iter()
                    .filter_map(|(id, weight)| Some((number(id)?, *weight)))
                    .collect();
                (*layout, weights)
            })
            .collect();
        Some(Saved {
            version: VERSION,
            layout: workspace.layout,
            main_ratio: Some(workspace.main_ratio),
            focused: workspace.focused.as_ref().and_then(number),
            weights,
            appearance: workspace.appearance.as_ref().and_then(|appearance| serde_json::to_value(appearance).ok()),
            floats: workspace.floats.ids().iter().filter_map(float).collect(),
            visible_float: workspace.floats.visible().and_then(|id| float(&id)).map(|float| float.pane),
            float_size: workspace.floats.size().map(|size| [size.top, size.bottom, size.left, size.right]),
            name: workspace.name.clone(),
            panes,
        })
    }

    /// Take up what the daemons have changed in the layouts of the
    /// workspaces shown here. A float the daemon added has a pane made for
    /// it here, whose shell starts once that pane has a size. Called every
    /// frame, before the daemon is told how the workspaces are laid out.
    pub(super) fn apply_layout_changes(&mut self, gl: &glow::Context) {
        let mut places: Vec<crate::session::Place> = Vec::new();
        for workspace in &self.workspaces {
            if !places.contains(&workspace.place) {
                places.push(workspace.place.clone());
            }
        }
        for place in places {
            // A pane made here for a change its daemon refused goes.
            let placing: Vec<u32> = self.placing.keys().copied().collect();
            for refused in crate::session::refusals(&place, |request| placing.contains(&request)) {
                if let Some(pane) = self.placing.remove(&refused).and_then(|id| self.take_terminal(id)) {
                    self.closed_panes.push(pane);
                }
                // A workspace that was to be made around it goes too.
                if let Some(id) = self.starts.remove(&refused) {
                    if let Some(workspace) = self.workspaces.iter_mut().find(|w| w.id == id) {
                        workspace.session = None;
                    }
                    self.prune_workspaces();
                    self.window_error("A workspace could not be made.".to_owned());
                }
            }
            // A pane its daemon would not close is closed here.
            let closing: Vec<u32> = self.closing.keys().copied().collect();
            for refused in crate::session::refusals(&place, |request| closing.contains(&request)) {
                if let Some(pane) = self.closing.remove(&refused) {
                    self.close_refused(pane);
                }
            }
            // What is shown here, or was asked to be made to show here.
            let mut mine: Vec<String> = self.making.iter().map(|(session, _)| session.clone()).collect();
            let here = self.workspaces.iter().filter(|w| w.place == place);
            mine.extend(here.filter_map(|w| Some(w.session.as_ref()?.id.clone())));
            let mut emptied = false;
            for news in crate::session::layout_changes(&place, |session| mine.iter().any(|id| id == session)) {
                let shown = |w: &workspace::Workspace| {
                    w.place == place && w.session.as_ref().is_some_and(|session| session.id == news.session)
                };
                // A workspace made for a pane moved out of another.
                if let Some(made) = self.making.iter().position(|(session, _)| *session == news.session) {
                    let (id, index) = self.making.remove(made);
                    let workspace = self.push_workspace(index, None);
                    workspace.place = place.clone();
                    workspace.session = Some(workspace::Session::kept(id, Vec::new()));
                }
                // A session that has gone from here is another window's now.
                let Some(at) = self.workspaces.iter().position(shown) else { continue };

                // The pane made here for the one the change added shows it.
                if let Some(request) = news.request {
                    self.closing.remove(&request);
                    self.starts.remove(&request);
                }
                let mine = news.request.and_then(|request| self.placing.remove(&request));
                if let (Some(id), Some(added)) = (mine, news.added) {
                    if let Some(pane) = self.tiled_ref(id) {
                        pane.placed(added);
                    }
                }
                self.follow(at, &news.layout, news.added, gl);
                if let Some(session) = &mut self.workspaces[at].session {
                    session.starting = None;
                    session.members = news.layout.members();
                    let members = &session.members;
                    session.asked.retain(|pane| !members.contains(pane));
                }
                emptied |= self.workspaces[at].panes.is_empty();
                self.context.request_repaint();
            }
            // A workspace its daemon has left no pane in goes.
            if emptied {
                self.prune_workspaces();
            }
        }
    }

    /// Make the workspace at `at` what its daemon says it is: `layout`,
    /// in which `added` is a pane that waits to be started. A pane the
    /// layout has and this window does not is made here if it is that one,
    /// and a pane of the workspace that the layout does not have is closed
    /// here. A pane here that its daemon has not heard is in the workspace
    /// is left where it is: one it has given no number yet, or one it has
    /// not said was in the workspace before.
    fn follow(&mut self, at: usize, layout: &Saved, added: Option<u32>, gl: &glow::Context) {
        let place = self.workspaces[at].place.clone();
        let mut shown: HashMap<u32, u64> = HashMap::new();
        for (id, pane) in &self.tiled {
            if let Some(number) = pane.session_pane().filter(|_| pane.place() == place) {
                shown.insert(number, *id);
            }
        }
        // The pane a change added, when nothing here was made for it.
        if let Some(added) = added.filter(|added| !shown.contains_key(added) && layout.members().contains(added)) {
            let options = super::pane::SpawnOptions {
                start: crate::session::Start::Added(added),
                place: Some(place.clone()),
                ..Default::default()
            };
            match self.create_pane(gl, &options) {
                Ok(pane) => {
                    shown.insert(added, self.add_terminal(pane));
                }
                Err(error) => {
                    crate::session::close_pane(&place, added);
                    self.window_error(format!("A new pane could not be shown: {error}"));
                }
            }
        }
        // The panes the daemon has said are the workspace's, then or now.
        let mut heard = layout.members();
        heard.extend(self.workspaces[at].session.iter().flat_map(|session| session.members.iter().copied()));
        let numbered: Vec<u64> = heard.iter().filter_map(|number| shown.get(number).copied()).collect();
        let here = |numbers: &[u32]| -> Vec<u64> { numbers.iter().filter_map(|number| shown.get(number).copied()).collect() };
        let sizes = |weights: &nterm_session::layout::Weights| -> BTreeMap<Layout, BTreeMap<u64, f32>> {
            let of = |panes: &BTreeMap<u32, f32>| {
                panes.iter().filter_map(|(pane, weight)| Some((*shown.get(pane)?, *weight))).collect()
            };
            weights.iter().map(|(mode, panes)| (*mode, of(panes))).collect()
        };
        // What a group keeps that the daemon has not heard of.
        let unheard = |group: &workspace::Group| -> Vec<u64> {
            group.panes.iter().copied().filter(|id| !numbered.contains(id)).collect()
        };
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
            let rest = unheard(group);
            group.panes = panes;
            group.panes.extend(rest);
            if let Some(mode) = float.layout {
                group.layout = mode;
            }
            if let Some(ratio) = float.main_ratio.filter(|ratio| ratio.is_finite()) {
                group.main_ratio = ratio.clamp(0.1, 0.9);
            }
            group.pane_weights = sizes(&float.weights);
            group.focused = shown.get(&float.pane).copied().or(Some(first));
            kept.push((float.pane, id));
        }
        // A float here that the layout has none of goes, unless the daemon
        // has not heard of a pane of it.
        for id in self.workspaces[at].floats.ids().to_vec() {
            let unheard_of = self.floating.get(id).is_some_and(|entry| !unheard(&entry.value).is_empty());
            if kept.iter().any(|(_, kept)| *kept == id) || unheard_of {
                continue;
            }
            self.workspaces[at].floats.remove(id);
            self.floating.remove(id);
        }

        // The tiled panes.
        let group = &mut self.workspaces[at].group;
        let rest = unheard(group);
        group.panes = here(&layout.panes);
        group.panes.extend(rest);
        group.layout = layout.layout;
        if let Some(ratio) = layout.main_ratio.filter(|ratio| ratio.is_finite()) {
            group.main_ratio = ratio.clamp(0.1, 0.9);
        }
        group.pane_weights = sizes(&layout.weights);
        let focused = layout.focused.and_then(|pane| shown.get(&pane)).copied();
        group.focused = focused.filter(|id| group.panes.contains(id)).or(group.panes.first().copied());

        // Which float shows, and where floats are shown.
        let floats = &mut self.workspaces[at].floats;
        let visible = layout.visible_float.and_then(|pane| kept.iter().find(|(known, _)| *known == pane));
        match visible {
            Some((_, id)) if floats.visible() != Some(*id) => floats.show(*id),
            Some(_) => {}
            None => floats.hide(),
        }
        floats.set_size(float_size(layout));

        // The panes the workspace had and has no more are closed, unless
        // they are another workspace's now.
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

    /// Keep the daemon's copy of each workspace up to date. Called every
    /// frame; the daemon hears only of changes. A workspace that goes is
    /// not taken from the daemon: when its shells end, or another
    /// workspace takes them, the daemon forgets it, and one that was
    /// detached is meant to stay.
    pub(super) fn save_sessions(&mut self) {
        use nterm_session::layout::Change;
        for at in 0..self.workspaces.len() {
            // One that waits for its first pane: its daemon is asked, once,
            // to make it around the shell that pane is to start.
            let waits = self.workspaces[at].session.as_ref().filter(|session| !session.made);
            if let Some(pane) = waits.and_then(|session| session.starting) {
                let asks = self.tiled_ref(pane).map(|pane| pane.asks());
                let workspace = &mut self.workspaces[at];
                let Some(Some((command, cwd, beside))) = asks else {
                    // The pane has gone, or has started by itself: the
                    // workspace is as the window has it.
                    workspace.session = None;
                    if asks.is_some() {
                        workspace.panes.push(pane);
                        workspace.focus(pane);
                    }
                    continue;
                };
                let appearance = workspace.appearance.as_ref().and_then(|appearance| serde_json::to_value(appearance).ok());
                let change = Change::Make {
                    command,
                    cwd,
                    beside,
                    mode: workspace.layout,
                    name: workspace.name.clone(),
                    appearance: appearance.clone(),
                };
                let session = workspace.session.as_mut().expect("the session that waits");
                // Not connected yet: asked again when it is.
                if let Some(request) = crate::session::change_layout(&workspace.place, session.id.clone(), change) {
                    session.made = true;
                    session.name = workspace.name.clone();
                    session.appearance = appearance.as_ref().map(ToString::to_string).unwrap_or_default();
                    self.placing.insert(request, pane);
                    self.starts.insert(request, workspace.id);
                }
                continue;
            }
            // `None` while the daemon has numbered none of its panes.
            let Some(saved) = self.describe(&self.workspaces[at]) else { continue };
            let place = self.workspaces[at].place.clone();
            let appearance = saved.appearance.as_ref().map(ToString::to_string).unwrap_or_default();
            let session = self.workspaces[at]
                .session
                .get_or_insert_with(|| workspace::Session { id: new_id(), ..Default::default() });
            let id = session.id.clone();
            // The daemon is told once how the workspace is made. From then
            // on it is asked for each change, and says how it is laid out.
            if !session.made {
                session.made = true;
                session.name = saved.name.clone();
                session.appearance = appearance;
                session.asked = saved.members();
                crate::session::change_layout(&place, id, Change::New { layout: saved });
                continue;
            }
            // A pane here that the daemon has not said is the workspace's:
            // one that started outside it.
            for pane in saved.members() {
                if !session.members.contains(&pane) && !session.asked.contains(&pane) {
                    session.asked.push(pane);
                    crate::session::change_layout(&place, id.clone(), Change::Take { pane });
                }
            }
            if session.name != saved.name {
                session.name = saved.name.clone();
                crate::session::change_layout(&place, id.clone(), Change::SetName { name: saved.name.clone() });
            }
            if session.appearance != appearance {
                session.appearance = appearance;
                let appearance = saved.appearance.clone();
                crate::session::change_layout(&place, id, Change::SetAppearance { appearance });
            }
        }
    }

    /// Take a workspace out of this window and leave its session
    /// waiting in the daemon. The last workspace takes the window with it.
    pub(super) fn detach_workspace(&mut self, id: u64) -> Result<(), String> {
        self.save_sessions();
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
        // One the daemon has not been told of could not be shown again.
        let told = workspace.session.as_ref().is_some_and(|session| session.made);
        if !(told && all_kept) {
            return Err("This workspace's shells are not in the session daemon, \
                        so they cannot be left running."
                .into());
        }
        if self.workspaces.len() == 1 {
            // Closing a window detaches what it shows.
            self.close_requested = true;
            return Ok(());
        }
        // Gone from here and left in the daemon.
        let at = self.workspaces.iter().position(|w| w.id == id).expect("the workspace");
        let workspace = self.workspaces.remove(at);
        let mut panes = workspace.panes.clone();
        for float in workspace.floats.ids() {
            panes.extend(self.floating.remove(*float).map(|group| group.panes).unwrap_or_default());
        }
        for pane in panes {
            if let Some(mut pane) = self.take_terminal(pane) {
                pane.keep_shell();
                self.closed_panes.push(pane);
            }
        }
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
        self.stay_open = true;
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else { return };
        let floats = workspace.floats.ids().to_vec();
        let panes = workspace.panes.clone();
        self.close_floats(floats);
        for pane in panes {
            let _ = self.close_tiled(pane);
        }
    }

    /// End every shell of a session nothing shows. The daemon forgets a
    /// session once none of its shells runs, and says so, which takes its
    /// row out of the picker.
    pub(super) fn end_session(&self, held: &crate::session::Held) {
        let Some(listing) = crate::session::sessions(&held.place) else { return };
        let Some(session) = listing.sessions.iter().find(|session| session.id == held.id) else {
            return;
        };
        for pane in takeable(session) {
            crate::session::close_pane(&held.place, pane.pane);
        }
    }

    /// A window whose last terminal has just gone stays when sessions wait
    /// in the daemon, or when a workspace was closed by its command: it
    /// asks what to show next, as a window just opened does. Otherwise it
    /// closes, as `should_close` then says.
    pub(super) fn stay_for_sessions(&mut self) {
        let stay = std::mem::take(&mut self.stay_open);
        if self.empty.is_some() || self.close_requested || self.has_panes() {
            return;
        }
        if crate::session::status(&crate::session::home()) != crate::session::Status::Connected {
            return;
        }
        let waiting = crate::session::sessions(&crate::session::home())
            .is_some_and(|listing| !session_rows(&listing).is_empty());
        if !(stay || waiting) {
            return;
        }
        // The workspace kept for the window to stand on is no session's
        // any more, and its floats go as those of any emptied workspace.
        let floats: Vec<u64> =
            self.workspaces.iter().flat_map(|w| w.floats.ids().to_vec()).collect();
        self.close_floats(floats);
        for workspace in &mut self.workspaces {
            workspace.session = None;
            workspace.name = None;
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
    use nterm_session::protocol::{SessionInfo, Size};

    fn pane(number: u32, attached: bool, title: Option<&str>) -> PaneInfo {
        PaneInfo {
            pane: number,
            pid: 1,
            creation_time: 1,
            command: r"C:\Windows\system32\cmd.exe".into(),
            size: Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
            exited: None,
            attached,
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
        SessionInfo { id: id.into(), panes: panes.to_vec(), layout: serde_json::from_str(&layout).ok() }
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
            session("a", layout(&[1, 2], &[]), &[pane(1, false, Some("build")), pane(2, false, None)]),
            // Another window is showing it.
            session("b", layout(&[3], &[]), &[pane(3, true, None)]),
            // A window shows one of its shells: it is taken whole or not.
            session("c", layout(&[6, 7], &[]), &[pane(6, true, None), pane(7, false, None)]),
            // In no session: the one that waits is offered.
            session("", String::new(), &[pane(5, false, Some("stray")), pane(8, true, None)]),
        ];
        let rows = session_rows(&crate::session::Listing::of(sessions));
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["session.a", "session."]);
        assert_eq!(rows[0].cells[..2], ["build, cmd.exe", "detached"]);
        assert_eq!(rows[0].cells[3..], ["2", ""]);
        assert_eq!(rows[1].cells[0], "Shells in no session: stray");
    }

    #[test]
    fn a_session_is_listed_whatever_its_layout_says() {
        // Listing reads no layout: one this build cannot read is a session
        // all the same.
        let other = format!(r#"{{"version":{},"panes":[4]}}"#, VERSION + 1);
        assert_eq!(labels(vec![session("a", other, &[pane(4, false, None)])]), ["cmd.exe"]);
        assert_eq!(labels(vec![session("a", "nonsense".into(), &[pane(4, false, None)])]).len(), 1);
    }

    #[test]
    fn a_session_is_called_by_its_folders_and_not_its_name_and_says_what_runs_beside_them() {
        let named = format!(r#"{{"version":{VERSION},"panes":[1,2],"name":"build"}}"#);
        let mut panes = [pane(1, false, None), pane(2, false, Some("vim"))];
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
        let was = key(vec![session("a", named("build"), &[pane(1, false, Some("idle"))])]);
        // A shell's new title, or directory, is not a reason for new rows.
        let mut moved = pane(1, false, Some("compiling"));
        moved.pwd = Some("file://host/C:/src".into());
        assert_eq!(key(vec![session("a", named("build"), &[moved])]), was);
        // Neither is another name, which no row says.
        assert_eq!(key(vec![session("a", named("test"), &[pane(1, false, None)])]), was);
        // Another shell, or another session, is.
        let two = [pane(1, false, None), pane(2, false, None)];
        assert_ne!(key(vec![session("a", named("build"), &two)]), was);
        let other = session("b", String::new(), &[pane(3, false, None)]);
        let both = vec![session("a", named("build"), &[pane(1, false, None)]), other];
        assert_ne!(key(both), was);
        // One a window has taken is no row, and neither is its key.
        assert_eq!(key(vec![session("a", named("build"), &[pane(1, true, None)])]), "");
    }

    #[test]
    fn a_session_is_taken_as_it_was_laid_out_with_every_shell_it_has() {
        let panes = [pane(1, false, None), pane(2, false, None), pane(3, false, None)];
        // Its float is still a float; a shell the layout leaves out is tiled.
        let saved = arrangement(&session("a", layout(&[2], &[1]), &panes)).unwrap();
        assert_eq!(saved.panes, [2, 3]);
        assert_eq!(saved.floats.len(), 1);
        // Shells that have ended are gone from it; a float left alone is tiled.
        let saved = arrangement(&session("a", layout(&[9], &[1]), &panes[..1])).unwrap();
        assert_eq!(saved.panes, [1]);
        assert!(saved.floats.is_empty());
        // A newer description is read; another version is not, and its
        // shells are tiled in the daemon's order.
        let newer = format!(r#"{{"version":{VERSION},"later":true,"panes":[2,1]}}"#);
        assert_eq!(arrangement(&session("a", newer, &panes[..2])).unwrap().panes, [2, 1]);
        let other = format!(r#"{{"version":{},"panes":[2,1]}}"#, VERSION + 1);
        assert_eq!(arrangement(&session("a", other, &panes[..2])).unwrap().panes, [1, 2]);
        // One a window is showing cannot be taken.
        assert!(arrangement(&session("a", layout(&[1], &[]), &[pane(1, true, None)])).is_none());
    }

    /// A session's layout as its panes are there to take, by `arrangement`.
    fn taken(saved: &Saved, panes: &[u32]) -> Saved {
        let panes: Vec<PaneInfo> = panes.iter().map(|number| pane(*number, false, None)).collect();
        arrangement(&session("a", serde_json::to_string(saved).unwrap(), &panes)).unwrap()
    }

    #[test]
    fn a_float_kept_as_one_pane_is_a_float_of_that_pane() {
        let old = format!(r#"{{"version":{VERSION},"panes":[1],"floats":[{{"pane":2,"name":"x"}}]}}"#);
        let panes = [pane(1, false, None), pane(2, false, None)];
        let saved = arrangement(&session("a", old, &panes)).unwrap();
        assert_eq!(saved.floats.len(), 1);
        assert_eq!(saved.floats[0].all(), [2]);
    }

    #[test]
    fn a_float_keeps_the_panes_still_waiting_and_goes_with_its_last() {
        let float = Float { pane: 3, panes: vec![2, 3, 4], ..Float::default() };
        let saved = Saved {
            version: VERSION,
            panes: vec![1],
            floats: vec![float, Float { pane: 5, ..Float::default() }],
            visible_float: Some(3),
            ..Saved::default()
        };
        // The float's focused pane and the other float's only pane have gone.
        let saved = taken(&saved, &[1, 2, 4]);
        assert_eq!(saved.floats.len(), 1);
        assert_eq!(saved.floats[0].all(), [2, 4]);
        // Known by a pane it still has, as is the float that was showing.
        assert_eq!(saved.floats[0].pane, 2);
        assert_eq!(saved.visible_float, Some(2));
        assert_eq!(saved.members(), [1, 2, 4]);
    }

    #[test]
    fn floats_left_without_a_tiled_pane_are_tiled_with_all_their_panes() {
        let float = Float { pane: 2, panes: vec![2, 3], ..Float::default() };
        let saved = Saved { version: VERSION, panes: vec![1], floats: vec![float], ..Saved::default() };
        let saved = taken(&saved, &[2, 3]);
        assert_eq!(saved.panes, [2, 3]);
        assert!(saved.floats.is_empty());
    }

    #[test]
    fn where_floats_are_shown_is_kept_unless_it_is_no_size() {
        let kept = Saved { float_size: Some([0.1, 0.2, 0.3, 0.4]), ..Saved::default() };
        let size = float_size(&kept).unwrap();
        assert_eq!([size.top, size.bottom, size.left, size.right], [0.1, 0.2, 0.3, 0.4]);
        let bad = Saved { float_size: Some([0.1, f32::NAN, 0.3, 0.4]), ..Saved::default() };
        assert!(float_size(&bad).is_none());
        assert!(float_size(&Saved::default()).is_none());
    }
}

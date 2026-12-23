//! What a window shows, and what it says to the daemons that keep it.
//!
//! A window's workspaces are its daemons': each is a session a daemon
//! keeps, laid out as that daemon last said. Whatever is to be done to one
//! is asked of its daemon here, and is so in the window once the daemon
//! says it is: see `take_up`. What has been asked and not answered is kept
//! here too, and nowhere else.
//!
//! Nothing here draws, and nothing here knows of the window's pages,
//! toasts or keys: what the window is to say of what its daemons answered
//! is given back to it, as `Heard`.

use super::surface::Terminal;
use super::workspace::{self, FloatAt, PaneAt, Workspace, Workspaces};
use super::workspace_ui::NOT_ASKED;
use super::{GhosttyApp, PaneController};
use crate::session::{Place, Ticket};
use nterm_session::arrange::Act;
use nterm_session::layout::{Change, GroupId, Workspace as Saved};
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

/// What the window does with a workspace it asks a daemon for, which is
/// a workspace of the window from when it is asked for: gone to when
/// `select`, and given the number `slot` if it names one that is free:
/// see `Workspaces::insert`. Nothing of what the workspace is: that is
/// its daemon's, which is asked for all of it at once.
pub(super) struct Asked {
    pub(super) select: bool,
    pub(super) slot: Option<usize>,
}

/// Makes the terminal of a pane a daemon tells this window of, for a shell
/// the daemon of the place runs. The window makes it: a terminal is drawn
/// in the window, and by its application.
pub(super) type Make<'a> = &'a dyn Fn(&crate::session::Start, &Place) -> Result<Terminal, String>;

/// What a window is to do about what its daemons said: see `take_up`.
pub(super) enum Heard {
    /// A note of a daemon's for no pane, shown as a pane shows one for it.
    Note(crate::session::Note),
    /// What could not be done, to say over the window.
    Error { title: &'static str, message: String },

    /// What the window shows has changed, and is to be drawn again.
    Changed,
}

pub(super) struct ShownWorkspaces {
    workspaces: Workspaces,
    /// What this window is to a daemon it asks to make a workspace: sent
    /// with what it asks, and sent back with the answer.
    asks_as: u64,
    /// What `change_layout` gave for each close a daemon has been asked
    /// for and has not answered: one it refuses is logged and not said.
    closing: std::collections::HashSet<Ticket>,

    /// Where the window last drew a workspace. Where any workspace would
    /// be shown is worked out from it: see `space_of`.
    drawn: Option<workspace::Drawn>,
    /// How the window drew a workspace then, if its daemon says nothing of
    /// how it is drawn: as the configuration said.
    drawn_as: workspace::Appearance,
    /// The size of a cell a pane has and the one its daemon was told a
    /// cell is, where they are not the same, as last written to the log:
    /// see `check_cells`.
    cells_differ: Option<[u32; 4]>,
    /// Terminals that are panes no more, to be destroyed after this
    /// frame's paint: a terminal is not destroyed by being dropped.
    closed: Vec<Terminal>,
    /// The ghostty application, which says what size a cell is.
    app: std::rc::Rc<GhosttyApp>,
}

/// As its workspaces, for what only reads them or changes which is shown.
impl std::ops::Deref for ShownWorkspaces {
    type Target = Workspaces;
    fn deref(&self) -> &Workspaces {
        &self.workspaces
    }
}
impl std::ops::DerefMut for ShownWorkspaces {
    fn deref_mut(&mut self) -> &mut Workspaces {
        &mut self.workspaces
    }
}

impl ShownWorkspaces {
    /// What a window just opened shows: nothing, until a daemon says.
    pub(super) fn new(app: std::rc::Rc<GhosttyApp>) -> Self {
        Self {
            workspaces: Workspaces::default(),
            asks_as: crate::session::window_opened(),
            closing: Default::default(),

            drawn: None,
            drawn_as: Default::default(),
            cells_differ: None,
            closed: Vec::new(),
            app,
        }
    }


    /// Terminals that are shown no more, to be destroyed with the panes
    /// that have closed: after this frame's paint.
    pub(super) fn destroy_later(&mut self, terminals: impl IntoIterator<Item = Terminal>) {
        self.closed.extend(terminals);
    }

    /// Pane lifecycle work before building a frame: releases terminals closed
    /// during the previous frame, whose paint callbacks have run or been
    /// dropped by now, then closes what a lost connection held. Those are
    /// released before the next frame, like any other close. A pane whose
    /// shell has ended is taken out by its daemon, which says so. True
    /// when a workspace lost its panes so.
    pub(super) fn before_frame(&mut self) -> bool {
        for mut terminal in self.closed.drain(..) {
            terminal.destroy();
        }
        self.close_lost()
    }

    /// The window is closing. Panes that were closed lose their shells as
    /// usual; the ones still open keep theirs when the session daemon runs
    /// them.
    pub(super) fn destroy(&mut self) {
        // Its workspaces are shown no more, and their daemons are told
        // the window has closed: other windows of this program keep the
        // connection up. One it asked for and has not heard of waits too.
        crate::session::window_closed(self.asks_as);
        for mut terminal in self.closed.drain(..) {
            terminal.destroy();
        }
        for workspace in self.workspaces.iter_mut() {
            for (_, pane) in std::mem::take(&mut workspace.terminals) {
                if let Some(mut terminal) = pane.close() {
                    terminal.destroy();
                }
            }
            workspace.webs.clear();
        }
    }

    /// Where this window shows a workspace drawn as `appearance` says, or
    /// as workspaces are when it says nothing: where it last drew one,
    /// with that workspace's own padding and gaps. A workspace that is
    /// asked for is said to be shown there, whichever is drawn now. None
    /// until the window has been drawn.
    fn space_of(&self, appearance: Option<&workspace::Appearance>) -> Option<nterm_session::layout::Space> {
        use nterm_session::arrange::Rect;
        let workspace::Drawn { content, float, scale } = self.drawn?;
        let style = appearance.unwrap_or(&self.drawn_as);
        let cells = self.app.cells(scale, style.padding)?;
        let rect = |of: egui::Rect| Rect { left: of.left(), top: of.top(), right: of.right(), bottom: of.bottom() };
        Some(nterm_session::layout::Space {
            cells,
            bounds: rect(content),
            outer_gap: style.outer_gap,
            inner_gap: style.inner_gap,
            float: rect(float),
        })
    }

    /// The window draws a workspace's tiled panes in `content` and a float
    /// in `float`, at `scale` pixels to a point, one whose daemon says
    /// nothing of how it is drawn as `configured`; and its daemons are
    /// told: see `tell_spaces`.
    pub(super) fn say_space(&mut self, content: egui::Rect, float: egui::Rect, scale: f32, configured: &workspace::Appearance) {
        self.drawn = Some(workspace::Drawn { content, float, scale });
        self.drawn_as.clone_from(configured);
        self.tell_spaces();
        self.check_cells();
    }

    /// A daemon sizes a pane by what this window says a cell is, and the
    /// pane's terminal draws cells of the size its own font has. The two
    /// are the same but for a moment as a font changes. While they are
    /// not, a pane is drawn in a space a cell too small or too large,
    /// and nothing else would say why: it is written to the window's log,
    /// once for each way they differ.
    fn check_cells(&mut self) {
        let mut differs = None;
        for workspace in &self.workspaces {
            let Some(space) = self.space_of(workspace.appearance().as_ref()) else { continue };
            let told = (space.cells.cell_width, space.cells.cell_height);
            let panes = workspace.tiled().panes.iter().filter_map(|id| workspace.terminal(*id));
            let own = panes.map(|pane| pane.terminal().cells()).find(|own| own.0 != 0 && *own != told);
            if let Some(own) = own {
                differs = Some([own.0, own.1, told.0, told.1]);
                break;
            }
        }
        if differs != self.cells_differ {
            match differs {
                Some([width, height, told_width, told_height]) => crate::session::window_log(format_args!(
                    "window {}: a pane's cells are {width}x{height}, and its daemon was told {told_width}x{told_height}",
                    self.asks_as
                )),
                None => crate::session::window_log(format_args!(
                    "window {}: its panes' cells are what its daemons were told again",
                    self.asks_as
                )),
            }
            self.cells_differ = differs;
        }
    }

    /// Tell the daemon that keeps each workspace where this window shows
    /// it: the one drawn now and those behind it, which are shown there
    /// when they are gone to. The daemon then starts a pane it adds at the
    /// size the pane has here, with nothing more asked of it. Said when
    /// it changes, and to a daemon that has not been told of the session.
    ///
    /// TODO: as the window's edge is dragged this is said for every
    /// workspace at every frame, and its daemon resizes every shell of
    /// each. Measured on this machine that was nothing to notice (six
    /// shells, five steps, a quarter of a second). Over ssh, or with many
    /// workspaces, it may be: then say only the last of a run of frames.
    fn tell_spaces(&mut self) {
        for at in 0..self.workspaces.len() {
            let workspace = &self.workspaces[at];
            // One its daemon has not said the layout of was said where
            // it is shown as it was asked for, and how it is drawn is
            // not known here until its daemon says.
            if workspace.unshown.is_some() {
                continue;
            }
            let session = workspace.session.clone();
            let Some(space) = self.space_of(workspace.appearance().as_ref()) else { continue };
            let Some(daemon) = crate::session::daemon_number(&workspace.place) else { continue };
            let now = workspace::Told { daemon, session, space };
            if workspace.told.as_ref() == Some(&now) {
                continue;
            }
            // Over the connection of the daemon it is: one that takes
            // its place meanwhile is told when this is next gone through.
            if crate::session::show_space(&workspace.place, self.asks_as, now.session.clone(), space) == Some(daemon) {
                self.workspaces[at].told = Some(now);
            }
        }
    }

    /// Do `act` to a group of panes: the tiled panes of workspace
    /// `workspace`, or those of its float `float`. The daemon that keeps
    /// the workspace is asked to, and the group is so here once it says:
    /// see `take_up`. Says whether it would change anything, and nothing
    /// when there is no such group.
    pub(super) fn change_group_of(&mut self, workspace: u64, float: Option<GroupId>, act: Act) -> Option<bool> {
        let owner = self.workspaces.by_id(workspace)?;
        let mut after = match float {
            Some(float) => owner.float(float)?.arranged.clone(),
            None => owner.tiled().clone(),
        };
        // What changes nothing is not asked for: tried on the group as
        // its daemon last said it is, laid out where its daemon has been
        // told it is shown.
        let within = match self.space_of(owner.appearance().as_ref()) {
            Some(space) => space.within(float.is_some(), after.panes.len()),
            // Not drawn yet: nothing is beside anything.
            None => nterm_session::arrange::Within { left: 0.0, top: 0.0, width: 0.0, height: 0.0, outer_gap: 0.0, inner_gap: 0.0 },
        };
        let changed = after.act(&act, &within);
        if changed {
            self.ask_for_act(workspace, float, &act);
        }
        Some(changed)
    }

    /// The same, of the group the keys act in.
    pub(super) fn change_group(&mut self, act: Act) -> bool {
        let Some(shown) = self.workspaces.current() else { return false };
        self.change_group_of(shown.id, shown.layout.visible, act).unwrap_or(false)
    }

    /// Give pane `id` focus in the group the keys act in.
    pub(super) fn give_focus(&mut self, id: PaneId) {
        if self.workspaces.active_group().and_then(|group| group.focused) != Some(id) {
            self.change_group(Act::Focus { pane: id });
        }
    }

    /// Ask the daemon that keeps workspace `workspace` to do `act` to a
    /// group of it: its float `float`, or its tiled panes. False when it
    /// is not asked: the connection to the daemon that keeps the
    /// workspace is lost.
    fn ask_for_act(&mut self, workspace: u64, float: Option<GroupId>, act: &Act) -> bool {
        let Some(owner) = self.workspaces.to_ask(workspace) else { return false };
        let session = &owner.session;
        // A float that has gone from here is not asked about.
        let group = match float {
            Some(float) if owner.float(float).is_none() => return false,
            Some(float) => float,
            None => owner.layout.tiled.id,
        };
        let change = Change::Act { group, act: act.clone() };
        crate::session::change_layout(&owner.place, self.asks_as, session.clone(), change).is_some()
    }

    /// Have a pane made with `spawn` in a group of workspace `workspace`:
    /// its float `float`, or its tiled panes, after the others,
    /// with focus if `focus` or nothing in the group has it. The daemon
    /// that keeps the workspace is asked for it, and starts its shell.
    /// Nothing is kept of what was asked: the pane is here, in its group,
    /// when the daemon says so, and what it refuses it says. See
    /// `take_up`. A workspace is made with its panes: see
    /// `ask_for_workspace`.
    pub(super) fn place_pane(
        &mut self,
        spawn: super::spawn::SpawnOptions,
        workspace: u64,
        float: Option<GroupId>,
        focus: bool,
    ) -> Result<(), String> {
        if self.ask_for_pane(&spawn, workspace, float, focus) {
            return Ok(());
        }
        if self.workspaces.by_id(workspace).is_none() {
            return Err("workspace does not exist".into());
        }
        Err(NOT_ASKED.into())
    }

    /// Ask the daemon of `place` to make a workspace of new panes, one
    /// made with each of `spawns`, in their order: arranged by `mode`,
    /// and called and drawn as said. Its daemon makes it whole, or not at
    /// all. The workspace is here from now, with no pane until its daemon
    /// answers, and `asked` is what the window does with it: see
    /// `waits_for`. Its number here is given back.
    pub(super) fn ask_for_workspace(
        &mut self,
        place: &Place,
        spawns: &[super::spawn::SpawnOptions],
        mode: workspace::Layout,
        name: Option<String>,
        asked: Asked,
    ) -> Result<u64, String> {
        const UNREACHED: &str = "the session daemon cannot be reached";
        // The daemon starts the panes as it makes the workspace, each at
        // the size it has where this window shows a workspace drawn as
        // the configuration says: a new one is drawn so.
        let space = self.space_of(None).ok_or("the window has not been drawn yet")?;
        let mut panes = Vec::with_capacity(spawns.len());
        for spawn in spawns {
            let asks = crate::session::spawn_request(place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
            let spec = asks.ok_or(UNREACHED)?;
            panes.push(nterm_session::layout::Start { command: Some(spec.command), cwd: spec.cwd, beside: spawn.beside });
        }
        let change = Change::Make {
            panes,
            mode,
            name,
            appearance: None,
            // Where it is shown, so that its pane has its size here.
            space,
        };
        let session = new_id();
        let ticket = crate::session::change_layout(place, self.asks_as, session.clone(), change).ok_or(UNREACHED)?;
        Ok(self.waits_for(place.clone(), session, ticket, &asked))
    }

    /// Ask the daemon of a waiting session to let this window show it, as
    /// a new workspace that is gone to, on the number `slot` if it names
    /// one. The workspace is here from now, with no pane until its
    /// daemon answers: see `waits_for`. Its daemon says who shows a
    /// session, and the workspace says so if it says another has it.
    /// Its number here is given back. One this window has already is
    /// gone to, and nothing is asked: but one its daemon would not
    /// answer for goes, and the session is asked for again.
    pub(super) fn attach_session(&mut self, held: &crate::session::Held, slot: Option<usize>) -> Result<u64, String> {
        const UNREACHED: &str = "the session daemon cannot be reached";
        let here = self.workspaces.iter().find(|w| w.place == held.place && w.session == held.id);
        match here.map(|w| (w.id, w.failed())) {
            Some((id, true)) => {
                self.leave(id, false);
            }
            Some((id, false)) => {
                self.workspaces.select(id);
                return Ok(id);
            }
            None => {}
        }
        // Where this window shows a workspace drawn as the session is.
        let listing = crate::session::sessions(&held.place);
        let looks = listing.as_ref().and_then(|listing| {
            workspace::appearance(&listing.sessions.iter().find(|session| session.id == held.id)?.layout)
        });
        let space = self.space_of(looks.as_ref()).ok_or("the window has not been drawn yet")?;
        // With where it is shown, so that its panes have their sizes here
        // if the daemon lets this window show it.
        let change = Change::Show { space };
        let ticket = crate::session::change_layout(&held.place, self.asks_as, held.id.clone(), change).ok_or(UNREACHED)?;
        Ok(self.waits_for(held.place.clone(), held.id.clone(), ticket, &Asked { select: true, slot }))
    }

    /// A workspace its daemon was just asked for, with `ticket`, is one
    /// of the window's from now: `session` of the daemon at `place`,
    /// with no pane, on the number `asked` says and gone to if it says
    /// so. It says that it waits where its panes will be. Its daemon's
    /// answer is how it is laid out. If the daemon refuses, or the
    /// connection to it is lost before it answers, the workspace stays
    /// and says why, until it is closed: see `take_up` and
    /// `workspace::Unshown`. Its number here is given back.
    fn waits_for(&mut self, place: Place, session: String, ticket: Ticket, asked: &Asked) -> u64 {
        let workspace = self.workspaces.insert(place, session, Workspace::no_layout(), asked.slot);
        workspace.unshown = Some(workspace::Unshown::Asked(ticket, std::time::Instant::now()));
        let id = workspace.id;
        if asked.select {
            self.workspaces.select(id);
        }
        id
    }

    /// Ask the daemon that keeps the current workspace for a float of one
    /// new pane, made with `spawn`. The float is here once the daemon
    /// says. False when there is no workspace, or its daemon is not
    /// reached.
    pub(super) fn ask_for_new_float(&mut self, spawn: &super::spawn::SpawnOptions) -> bool {
        let Some(owner) = self.workspaces.current() else { return false };
        let session = owner.session.clone();
        let place = owner.place.clone();
        let asks = crate::session::spawn_request(&place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
        let Some(spec) = asks else { return false };
        let change = Change::AddFloat {
            command: Some(spec.command),
            cwd: spec.cwd,
            beside: spawn.beside,
        };
        crate::session::change_layout(&place, self.asks_as, session, change).is_some()
    }

    fn ask_for_pane(
        &mut self,
        spawn: &super::spawn::SpawnOptions,
        workspace: u64,
        float: Option<GroupId>,
        focus: bool,
    ) -> bool {
        let Some(owner) = self.workspaces.to_ask(workspace) else { return false };
        let session = &owner.session;
        let asks = crate::session::spawn_request(&owner.place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
        let Some(spec) = asks else { return false };
        // A float that has gone from here is not asked about.
        let group = match float {
            Some(float) if owner.float(float).is_none() => return false,
            Some(float) => float,
            None => owner.layout.tiled.id,
        };
        let change = Change::AddPane {
            command: spec.command,
            cwd: spec.cwd,
            beside: spawn.beside,
            group,
            after: None,
            focus,
        };
        crate::session::change_layout(&owner.place, self.asks_as, session.clone(), change).is_some()
    }

    /// Ask the daemon that keeps the workspace of pane `id` to close that
    /// pane: it goes from the workspace there and its shell is ended, and
    /// it goes from here when the daemon says. False when it is not
    /// asked: the connection to its daemon is lost.
    pub(super) fn ask_to_close(&mut self, id: PaneAt) -> bool {
        match self.ask_about(id, |pane| Change::Close { pane }) {
            Some((request, _)) => {
                self.closing.insert(request);
                true
            }
            None => false,
        }
    }

    /// A connection to a daemon that has been lost takes the panes of its
    /// workspaces here with it, whole: every pane on it is lost at once,
    /// has nothing more to show, and is known to no connection its place
    /// has next. The workspace stays with none of them, and says so where
    /// they were until it is closed, as one its daemon would not answer
    /// for does: see `workspace::Unshown`. No daemon is told. True when
    /// that became of a workspace.
    fn close_lost(&mut self) -> bool {
        const LOST: &str = "the connection to its session daemon was lost. A session of it whose shells still run waits there, and can be shown again.";
        let mut lost = false;
        for at in 0..self.workspaces.len() {
            if !self.workspaces[at].lost() {
                continue;
            }
            let workspace = &mut self.workspaces[at];
            let terminals = std::mem::take(&mut workspace.terminals);
            let webs = std::mem::take(&mut workspace.webs);
            let place = workspace.place.clone();
            workspace.layout = Workspace::no_layout();
            workspace.told = None;
            workspace.unshown = Some(workspace::Unshown::Failed(LOST.into()));
            // Their terminals are destroyed after this frame's paint.
            self.closed.extend(terminals.into_values().filter_map(workspace::ShellPane::close));
            for (pane, web) in webs {
                web.close(&place, pane);
            }
            lost = true;
        }
        lost
    }

    /// Ask the daemon that keeps the workspace of pane `id` for the change
    /// `change` gives for the pane's number there. The request and the
    /// daemon's place, or `None` when it is not asked: the pane is no
    /// pane of the daemon's, or the connection to it is lost.
    fn ask_about(&mut self, at: PaneAt, change: impl FnOnce(PaneId) -> Change) -> Option<(Ticket, Place)> {
        let owner = self.workspaces.to_ask(at.workspace)?;
        // A pane of the workspace as its daemon says it is, whether or
        // not it has a terminal here.
        let pane = Some(at.pane).filter(|pane| owner.layout.contains(*pane))?;
        let request = crate::session::change_layout(&owner.place, self.asks_as, owner.session.clone(), change(pane))?;
        Some((request, owner.place.clone()))
    }

    /// Ask for float `float` of workspace `workspace` to show, or with
    /// None for none of its floats to. Its daemon is asked, and it is so
    /// here once it says. Nothing is asked for what is so already, or of
    /// a float the workspace has not.
    pub(super) fn show_float(&mut self, workspace: u64, float: Option<GroupId>) {
        let Some(owner) = self.workspaces.to_ask(workspace) else { return };
        if owner.layout.visible == float || float.is_some_and(|float| owner.float(float).is_none()) {
            return;
        }
        let show = Change::ShowFloat { float };
        crate::session::change_layout(&owner.place, self.asks_as, owner.session.clone(), show);
    }

    /// Asks for a float to be closed: the daemon that keeps its workspace
    /// is asked to close each of its panes, says which float shows when
    /// this one has gone, and they go from here when it says. False when
    /// a pane was not asked about: see `ask_to_close`.
    pub(super) fn close_float(&mut self, at: FloatAt) -> bool {
        let panes = self.workspaces.float(at).map(|float| float.arranged.panes.clone()).unwrap_or_default();
        panes.into_iter().fold(true, |asked, pane| self.ask_to_close(PaneAt { workspace: at.workspace, pane }) && asked)
    }

    /// Workspace `id` leaves this window: see `release`. False when the
    /// window has none such.
    fn leave(&mut self, id: u64, tell: bool) -> bool {
        match self.workspaces.remove(id) {
            Some(workspace) => {
                self.release(workspace, tell);
                true
            }
            None => false,
        }
    }

    /// A workspace taken out of this window's list is in the window no
    /// more: the terminal of each of its panes, tiled or a float's, is
    /// destroyed after this frame's paint. With `tell`
    /// its daemon is told this window shows it no more, and keeps its
    /// shells running with nothing showing them; without, no daemon is
    /// told anything.
    fn release(&mut self, workspace: Workspace, tell: bool) {
        if tell {
            crate::session::change_layout(&workspace.place, self.asks_as, workspace.session.clone(), Change::Leave);
        }
        self.closed.extend(workspace.terminals.into_values().filter_map(workspace::ShellPane::close));
        for (pane, web) in workspace.webs {
            web.close(&workspace.place, pane);
        }
    }

    /// Workspaces whose daemon says they have no tiled pane go: one with
    /// no tiled pane has no float either, as its daemon makes a float's
    /// panes the tiled ones when the last tiled pane goes. The last one
    /// goes as any does: the window has no workspace then.
    fn prune(&mut self) {
        for workspace in self.workspaces.prune() {
            self.release(workspace, false);
        }
    }

    /// Asks for a tiled pane to be a float of its workspace, which shows.
    /// The float is there when its daemon says.
    pub(super) fn float_tiled(&mut self, at: PaneAt) -> Result<(), String> {
        // Refused here as its daemon would refuse it.
        let workspace = self.workspaces.by_id(at.workspace).ok_or("pane does not exist")?;
        workspace.layout.may_float(at.pane)?;
        if self.ask_about(at, |pane| Change::Float { pane }).is_some() {
            return Ok(());
        }
        Err(NOT_ASKED.into())
    }

    /// Moves the pane a float has focus on into its workspace's tiled panes,
    /// after the focused pane, and focuses it. Returns the pane's ID.
    pub(super) fn tile_float(&mut self, at: FloatAt) -> Result<PaneId, String> {
        let focused = self.workspaces.float(at).and_then(|float| float.arranged.focused);
        let pane = focused.ok_or("floating pane does not exist")?;
        match self.ask_about(PaneAt { workspace: at.workspace, pane }, |pane| Change::Tile { pane }) {
            Some(_) => Ok(pane),
            None => Err(NOT_ASKED.into()),
        }
    }

    /// Asks for a tiled pane to be closed.
    pub(super) fn close_tiled(&mut self, at: PaneAt) -> Result<(), String> {
        if !self.workspaces.iter().any(|w| w.id == at.workspace && w.tiled().panes.contains(&at.pane)) {
            return Err("pane does not exist".into());
        }
        if self.ask_to_close(at) { Ok(()) } else { Err(NOT_ASKED.into()) }
    }

    /// Call workspace `id` `name`, or nothing. Its daemon is asked to, and
    /// it is called so here when the daemon says: see `follow`.
    pub(super) fn rename_workspace(&mut self, id: u64, name: &str) {
        let name = workspace::named(name);
        let Some(workspace) = self.workspaces.by_id(id) else { return };
        crate::session::change_layout(&workspace.place, self.asks_as, workspace.session.clone(), Change::SetName { name });
    }

    /// Draw workspace `id` as `appearance` says. As a name: see
    /// `rename_workspace`.
    pub(super) fn set_appearance(&mut self, id: u64, appearance: &workspace::Appearance) -> Result<(), String> {
        let workspace = self.workspaces.by_id(id).ok_or("workspace does not exist")?;
        let change = Change::SetAppearance { appearance: serde_json::to_value(appearance).ok() };
        crate::session::change_layout(&workspace.place, self.asks_as, workspace.session.clone(), change).ok_or(NOT_ASKED)?;
        Ok(())
    }

    /// Take a workspace out of this window and leave its session
    /// waiting in the daemon. A window whose last workspace this was
    /// stays, as one whose last pane was closed does, and asks what to
    /// show next: see `empty`.
    pub(super) fn detach_workspace(&mut self, id: u64) -> Result<(), String> {
        // One its daemon has yet to answer for is not this window's to
        // leave: its daemon may not have said that this window shows it.
        // One it will not answer for is no session's: it goes from
        // here, and no daemon is told.
        match self.workspaces.by_id(id).map(|w| (w.asked().is_some(), w.failed())) {
            Some((true, _)) => return Err("its session daemon has not answered for the workspace yet".into()),
            Some((_, true)) => {
                self.leave(id, false);
                return Ok(());
            }
            _ => {}
        }
        // Gone from here and left in the daemon, which is told: nothing
        // shows it then, and it can be taken.
        if self.leave(id, true) { Ok(()) } else { Err("workspace does not exist".into()) }
    }

    /// End every shell in a workspace, and its session with them: its
    /// daemon is asked to close each of its panes, tiled or a float's. A
    /// window this leaves without a terminal asks what to show next. Says
    /// so when its daemon could not be asked.
    pub(super) fn end_workspace(&mut self, id: u64) -> Result<(), String> {
        let Some(workspace) = self.workspaces.by_id(id) else { return Ok(()) };
        // One its daemon will not answer for has no shell to end here:
        // it goes from the window, and no daemon is asked.
        if workspace.failed() {
            self.leave(id, false);
            return Ok(());
        }
        let mut asked = true;
        for pane in workspace.layout.members() {
            asked &= self.ask_to_close(PaneAt { workspace: id, pane });
        }
        if asked { Ok(()) } else { Err(NOT_ASKED.into()) }
    }

    /// End every shell of a session nothing shows. Whether anything does
    /// is its daemon's to say, which is asked: one a window has taken
    /// since this one heard of it is left alone, and the daemon says so:
    /// see `take_up`. The daemon forgets a session it ends, and says so,
    /// which takes its row out of the picker.
    pub(super) fn end_session(&self, held: &crate::session::Held) {
        crate::session::end_session(&held.place, self.asks_as, held.id.clone());
    }

    /// Take up what the daemons have changed in the layouts of the
    /// workspaces shown here, and what they answer for the workspaces
    /// this window asked them for. A pane a daemon added has a terminal
    /// made for it here, by `make`: this window keeps nothing of a pane
    /// it asked for, and has one when its daemon says there is one.
    /// Called every frame. What the window is to say and do of it is
    /// given back, in the order it was heard.
    pub(super) fn take_up(&mut self, make: Make) -> Vec<Heard> {
        let mut heard = Vec::new();
        // What was asked over a connection that has been lost is never
        // answered: its panes go with their workspaces, see `close_lost`.
        self.closing.retain(|asked| asked.awaited());
        // Nor is a workspace asked for over one made: it says so where
        // its panes would be, and stays until it is closed.
        for workspace in self.workspaces.iter_mut() {
            if workspace.asked().is_some_and(|asked| !asked.awaited()) {
                const LOST: &str = "the connection to its session daemon was lost before it answered. If the workspace was made, it is among the sessions that wait there.";
                workspace.unshown = Some(workspace::Unshown::Failed(LOST.into()));
                heard.push(Heard::Changed);
            }
        }
        let mut places = crate::session::places();
        for workspace in &self.workspaces {
            if !places.contains(&workspace.place) {
                places.push(workspace.place.clone());
            }
        }
        for place in places {
            // A note for no pane, shown as a pane shows one for it.
            heard.extend(crate::session::notes(&place).into_iter().map(Heard::Note));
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
                // A workspace it would not make, or would not let this
                // window show, says so where its panes would be, and
                // stays until it is closed.
                if let Some(asked) = self.workspaces.iter_mut().find(|w| w.asked() == Some(refused.ticket)) {
                    asked.unshown = Some(workspace::Unshown::Failed(refused.message));
                    heard.push(Heard::Changed);
                    continue;
                }
                heard.push(Heard::Error { title: "The session daemon would not do that", message: refused.message });
            }
            // And what it has changed for this window: what this window
            // asked for, and what became of a workspace it shows.
            let mut emptied = false;
            for news in crate::session::layout_changes(&place, self.asks_as) {
                let shown = |workspaces: &[Workspace]| {
                    workspaces.iter().position(|w| w.place == place && w.session == news.session)
                };
                // A close it was asked for is answered, whether or not
                // the workspace is shown here still.
                if let Some(request) = news.request {
                    self.closing.remove(&request);
                }
                // A session that is not shown here is not taken up here.
                // What its daemon says of it is the whole of it each
                // time, and comes in the order its daemon changed it:
                // the workspace is as this says.
                let Some(at) = shown(&self.workspaces) else { continue };
                // One this window asked for is its daemon's to say from
                // the answer to that on: what was said of the session
                // before, for this window when it showed it last, is
                // not how it is now. And nothing is said of one its
                // daemon will not answer for.
                // A pane of one just answered for has waited since the
                // workspace was asked for.
                let since = match self.workspaces[at].unshown {
                    Some(workspace::Unshown::Asked(asked, _)) if news.request != Some(asked) => continue,
                    Some(workspace::Unshown::Failed(_)) => continue,
                    Some(workspace::Unshown::Asked(_, since)) => Some(since),
                    None => None,
                };
                self.workspaces[at].unshown = None;
                // Every pane of it is here, whether or not a terminal
                // could be made for it: one that could not is where it
                // would be shown and says why (see `Waiting::not_shown`),
                // so the others are the sizes their daemon gave them and
                // its shell is its user's to close or to leave running.
                // A workspace is the same here whether it was just made
                // or had waited, and nothing of it is ended or left for
                // what went wrong in this window.
                self.follow(at, &news.layout, news.panes, since, make, &mut heard);
                emptied |= self.workspaces[at].tiled().panes.is_empty();
                heard.push(Heard::Changed);
            }
            // A workspace its daemon has left no pane in goes.
            if emptied {
                self.prune();
            }
        }
        heard
    }

    /// Make the workspace at `at` what its daemon says it is: `layout`,
    /// of which `described` is every pane, as it is now: what its daemon
    /// says of it is the whole of it each time. Each of them that this
    /// window has not, or has only as one whose shell was starting, is
    /// made here as it is now, and a pane of the workspace that the
    /// layout does not have is closed here: a group is what its daemon
    /// says it is.
    ///
    /// A pane whose shell runs and for which no terminal can be made is
    /// kept, saying why where the terminal would be, and that is said
    /// once: see `Waiting::not_shown`.
    fn follow(
        &mut self,
        at: usize,
        layout: &Saved,
        described: Vec<crate::session::Adopt>,
        since: Option<std::time::Instant>,
        make: Make,
        heard: &mut Vec<Heard>,
    ) {
        let place = self.workspaces[at].place.clone();
        debug_assert_eq!(layout.check(), Ok(()));
        let members = layout.members();
        // A terminal for each pane its daemon describes, which is one of
        // the layout it came with: its pane here is known by the number
        // its daemon knows it by.
        for adopt in described {
            let number = adopt.info.pane;
            debug_assert!(members.contains(&number));
            // One this window has a terminal or a page for is taken
            // already: every pane is described each time, and nothing of
            // what is said of one that runs is news to its terminal.
            // Nor is one that could not be shown tried again.
            let workspace = &self.workspaces[at];
            let not_shown = matches!(workspace.terminals.get(&number), Some(workspace::ShellPane::Waiting(waiting)) if waiting.is_not_shown());
            if workspace.terminal(number).is_some() || workspace.webs.contains_key(&number) || not_shown {
                continue;
            }
            // One whose shell is being started, or could not be, has no
            // terminal: it says so where one would be. Its daemon
            // describes it again once its shell runs, and its terminal
            // then takes its place.
            // It has waited since it was first said to be starting, or
            // since `since`, when its workspace was asked for.
            let began = match workspace.terminals.get(&number) {
                Some(workspace::ShellPane::Waiting(waiting)) => Some(waiting.since()),
                _ => since,
            };
            if let Some(waiting) = workspace::Waiting::of(&adopt, began.unwrap_or_else(std::time::Instant::now)) {
                self.workspaces[at].terminals.insert(number, workspace::ShellPane::Waiting(waiting));
                continue;
            }
            // One with no shell has no terminal: it is a web pane, and
            // its page is asked for.
            if adopt.info.web.is_some() {
                self.workspaces[at].webs.insert(number, super::web::Web::adopt(&adopt, &place));
                continue;
            }
            let not_shown = |why: String| workspace::Waiting::not_shown(&adopt, why);
            let made = make(&crate::session::Start::Adopt(Box::new(adopt.clone())), &place);
            match made {
                Ok(terminal) => {
                    // The number it is kept by is the one its link has.
                    debug_assert!(terminal.session_pane().is_none_or(|linked| linked == number));
                    let live = workspace::ShellPane::Live(PaneController::new(terminal));
                    let before = self.workspaces[at].terminals.insert(number, live);
                    // No terminal was there. One that was is destroyed, as
                    // a terminal dropped is not.
                    self.closed.extend(before.and_then(workspace::ShellPane::close));
                }
                Err(error) => {
                    // Its shell runs with no terminal here: the pane
                    // says so in the place of what it said while its
                    // shell was starting, and stays.
                    heard.push(Heard::Error {
                        title: "Could not open terminal window",
                        message: format!("A pane could not be shown: {error}. Its shell runs, and the pane says so until it is closed."),
                    });
                    self.workspaces[at].terminals.insert(number, workspace::ShellPane::Waiting(not_shown(error)));
                }
            }
        }
        let workspace = &self.workspaces[at];
        let shown: Vec<PaneId> = workspace.terminals.keys().chain(workspace.webs.keys()).copied().collect();
        // A pane of the layout its daemon described nothing of is a web
        // pane that went as this was said: it has nothing here, and what
        // says it has gone follows and takes it from the layout.
        // Its tiled panes and its floats, which of them shows, what it is
        // called and how it is drawn: what its daemon says, whole.
        self.workspaces[at].layout = layout.clone();

        // The terminals of the workspace that are a pane of it no more
        // are destroyed: its panes are those its groups have.
        // And so with its web panes, which have none.
        for gone in shown.iter().filter(|pane| !members.contains(pane)) {
            let pane = self.workspaces[at].terminals.remove(gone);
            self.closed.extend(pane.and_then(workspace::ShellPane::close));
            if let Some(web) = self.workspaces[at].webs.remove(gone) {
                web.close(&place, *gone);
            }
        }
    }
}


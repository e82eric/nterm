//! Window-local workspaces. Layout geometry and behavior live in `layout`.
#[cfg(test)]
use super::layout::{Laid as _, Motion};
use nterm_session::{layout::GroupId, protocol::PaneId};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// How long a pane whose shell is starting, or a workspace its daemon has
/// yet to answer for, says nothing of it: most are there well within
/// this, and what is said of one that is would only be seen to flash.
pub(super) const QUIET: Duration = Duration::from_millis(300);

/// How a group of panes is arranged: the session daemon keeps it with the
/// workspace, so it is the daemon's and a window's alike.
pub(crate) use nterm_session::layout::Mode as Layout;
/// The config's `workspaces` table: window appearance defaults plus the layout
/// new workspaces start in.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub default_layout: Layout,
    /// The directories whose folders the picker of workspaces lists, for a
    /// new workspace's first shell to start in. Without them, the home
    /// folder: `~`, which the daemon that lists them reads as its own.
    pub new_roots: Vec<std::path::PathBuf>,
    /// How many levels of folders inside each of `new_roots` are offered:
    /// 1 is the folders directly inside a root, 2 those and the folders
    /// inside each of them.
    pub new_depth: i32,
    /// The pickers the picker of workspaces has a row for, by the names
    /// they have in `pickers`: choosing one shows it as a page on top.
    pub actions: Vec<String>,
    pub appearance: Appearance,
}
// Not `#[serde(flatten)]`: it disables `deny_unknown_fields`, and typos in
// appearance fields must stay errors.
impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut fields = serde_json::Map::deserialize(deserializer)?;
        let default_layout = match fields.remove("default_layout") {
            Some(layout) => serde_json::from_value(layout).map_err(D::Error::custom)?,
            None => Layout::default(),
        };
        let new_roots: Vec<String> = match fields.remove("new_roots") {
            Some(roots) => serde_json::from_value(roots).map_err(D::Error::custom)?,
            None => vec![crate::session::HOME_ROOT.into()],
        };
        if new_roots
            .iter()
            .any(|root| root.trim().is_empty() || root.contains('\0'))
        {
            return Err(D::Error::custom(
                "workspaces.new_roots must contain nonempty paths",
            ));
        }
        let new_depth: i32 = match fields.remove("new_depth") {
            Some(depth) => serde_json::from_value(depth).map_err(D::Error::custom)?,
            None => 1,
        };
        if new_depth < 1 {
            return Err(D::Error::custom("workspaces.new_depth must be at least 1"));
        }
        let actions: Vec<String> = match fields.remove("actions") {
            Some(actions) => serde_json::from_value(actions).map_err(D::Error::custom)?,
            None => Vec::new(),
        };
        let appearance = serde_json::from_value(fields.into()).map_err(D::Error::custom)?;
        Ok(Self {
            default_layout,
            new_roots: new_roots.into_iter().map(Into::into).collect(),
            new_depth,
            actions,
            appearance,
        })
    }
}
/// A config with no `workspaces` table.
impl Default for Config {
    fn default() -> Self {
        Self {
            default_layout: Layout::default(),
            new_roots: vec![crate::session::HOME_ROOT.into()],
            new_depth: 1,
            actions: Vec::new(),
            appearance: Appearance::default(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Appearance {
    pub inner_gap: f32,
    pub outer_gap: f32,
    pub padding: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow_size: f32,
    pub shadow_opacity: f32,
    pub shadow_offset: [f32; 2],
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            inner_gap: 8.0,
            outer_gap: 8.0,
            padding: 4.0,
            corner_radius: 8.0,
            // Thin curved lines look jagged at 1 px.
            border_width: 1.5,
            shadow_size: 8.0,
            shadow_opacity: 0.3,
            shadow_offset: [0.0, 2.0],
        }
    }
}
impl Appearance {
    /// As a workspace's tiled panes are painted when it has `panes` of
    /// them: one has no corners or shadow. Where they go, and so whether
    /// there are gaps around them, is `layout::within`'s to say. Its
    /// floats are painted as `self`.
    pub fn tiled(&self, panes: usize) -> Self {
        let mut style = self.clone();
        if panes == 1 {
            style.corner_radius = 0.0;
            style.shadow_size = 0.0;
        }
        style
    }
    pub fn content_rect(&self, rect: egui::Rect) -> egui::Rect {
        rect.shrink(
            self.padding
                .min((rect.width().min(rect.height()) - 1.0).max(0.0) / 2.0),
        )
    }
    pub fn paint_frame(&self, painter: &egui::Painter, rect: egui::Rect, active: bool) {
        let palette = crate::colors::palette();
        if self.shadow_size > 0.0 {
            let shadow = egui::epaint::Shadow {
                offset: [
                    self.shadow_offset[0].clamp(-128.0, 127.0) as i8,
                    self.shadow_offset[1].clamp(-128.0, 127.0) as i8,
                ],
                blur: self.shadow_size.min(255.0) as u8,
                spread: 0,
                color: egui::Color32::from_black_alpha((self.shadow_opacity * 255.0) as u8),
            };
            painter.add(shadow.as_shape(
                rect,
                egui::CornerRadius::same(self.corner_radius.min(255.0) as u8),
            ));
        }
        painter.rect_stroke(
            rect,
            self.corner_radius,
            egui::Stroke::new(
                self.border_width,
                if active {
                    palette.accent
                } else {
                    palette.border
                },
            ),
            egui::StrokeKind::Outside,
        );
    }
    pub fn validate(&self) -> Result<(), String> {
        for v in [
            self.inner_gap,
            self.outer_gap,
            self.padding,
            self.corner_radius,
            self.border_width,
            self.shadow_size,
            self.shadow_opacity,
            self.shadow_offset[0],
            self.shadow_offset[1],
        ] {
            if !v.is_finite() {
                return Err("workspace appearance values must be finite".into());
            }
        }
        if [
            self.inner_gap,
            self.outer_gap,
            self.padding,
            self.corner_radius,
            self.border_width,
            self.shadow_size,
        ]
        .iter()
        .any(|v| *v < 0.0 || *v > 256.0)
            || !(0.0..=1.0).contains(&self.shadow_opacity)
        {
            return Err("workspace dimensions must be 0..256 and shadow opacity 0..1".into());
        }
        Ok(())
    }
}
/// Panes arranged by a layout: which they are and in what order, the one
/// with focus, and the layout. A workspace has one
/// for its tiled panes, and each of its floats is one. A window has them
/// as its daemon last said they are, asks its daemon for what is to be
/// done to one, and draws them with what the daemon lays them out
/// with: see `nterm_session::arrange`.
pub(crate) type Group = nterm_session::arrange::Group;
/// A pane of this window: the workspace here that has it, and the number
/// its daemon knows it by. The number alone does not say which pane: each
/// daemon numbers its own, and two workspaces kept by two daemons can
/// each have a pane 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneAt {
    pub workspace: u64,
    pub pane: PaneId,
}
/// A float of this window: the workspace here that has it, and what its
/// daemon knows the float's group by. As with a pane, the group alone
/// does not say which float: each daemon numbers its own groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FloatAt {
    pub workspace: u64,
    pub float: GroupId,
}
/// How many workspaces of a window have a number: 1 to this.
pub(crate) const SLOTS: usize = 10;
pub(crate) struct Workspace {
    pub id: u64,
    /// Its number, 1 to 9 or 0, which no other of the window has. None
    /// for one made while every number was taken, or whose number another
    /// was given.
    pub index: Option<usize>,
    /// Each of its panes that is a shell's, the tiled ones and its floats',
    /// by the number its daemon knows the pane by: its terminal, once its
    /// shell runs. See `ShellPane`. They are the workspace's: they
    /// leave the window with it, through `ShownWorkspaces::release`, which
    /// destroys their terminals; a terminal is not destroyed by being dropped.
    pub(super) terminals: std::collections::BTreeMap<PaneId, ShellPane>,
    /// Its web panes, which have no terminal: each pane of it is in one
    /// of the two. They leave the window with it too.
    pub(super) webs: std::collections::BTreeMap<PaneId, super::web::Web>,
    /// How its daemon last said the workspace is laid out: its tiled
    /// panes, its floats and which of them shows, what it is called and
    /// how it is drawn are read from this, and nothing of them is kept
    /// beside it. It changes only by its
    /// daemon's word: see `ShownWorkspaces::follow`.
    pub layout: nterm_session::layout::Workspace,
    /// The name its session daemon keeps the workspace by, with its shells
    /// and how they are laid out. A workspace is here because a daemon
    /// keeps it.
    pub session: String,
    /// Where its shells run: every pane of it, tiled or floating, is made
    /// there, and that place's daemon keeps its session.
    pub place: crate::session::Place,
    /// What a daemon was last told of where it is shown: see `Told`.
    pub told: Option<Told>,
    /// What it is while its daemon has not said how it is laid out, and
    /// nothing once it has: see `Unshown`.
    pub(super) unshown: Option<Unshown>,
}
/// A workspace of the window that shows nothing of a session: it has no
/// pane, and says which of these it is where its panes would be. One
/// this window asks its daemon for, to make it or to let this window
/// show it, is the window's from when it is asked for, and is one of
/// these until its daemon says how it is laid out: see
/// `ShownWorkspaces::take_up`. And one whose daemon's connection is lost
/// is the second from then: see `ShownWorkspaces::close_lost`.
#[derive(Debug, PartialEq)]
pub(super) enum Unshown {
    /// Its daemon has yet to answer what it was asked with this, then.
    Asked(crate::session::Ticket, Instant),
    /// Its daemon says nothing of it, and this is why: it refused what
    /// was asked, or the connection to it was lost, before it answered
    /// or after. The workspace stays, saying so, until its user closes
    /// it: nothing shows in it.
    Failed(String),
}
/// Where a daemon was last told this window shows a session: which
/// daemon, by its number here, of which session, and where. A workspace
/// that is another session's since, or whose place has another daemon,
/// has been told nothing by it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Told {
    pub daemon: u64,
    pub session: String,
    pub space: nterm_session::layout::Space,
}
/// Where the window last drew a workspace: the space for its tiled panes
/// and that for a float, in points, and the pixels to a point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Drawn {
    pub content: egui::Rect,
    pub float: egui::Rect,
    pub scale: f32,
}
/// The longest name a workspace keeps.
const NAME_LENGTH: usize = 64;
/// A workspace's name from what was typed: trimmed, on one line and no
/// longer than `NAME_LENGTH`. `None` for nothing, which takes a name away.
pub(crate) fn named(text: &str) -> Option<String> {
    let name: String = text
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(NAME_LENGTH)
        .collect();
    (!name.is_empty()).then_some(name)
}
/// What to call a workspace started in the directory `cwd`: the directory's
/// own name, and from the second workspace so called a number after it, the
/// lowest that none of `others` has. `None` for a path that names nothing.
pub(crate) fn named_after(cwd: &str, others: &[Workspace]) -> Option<String> {
    let base = named(cwd.rsplit(['\\', '/']).find(|part| !part.trim().is_empty())?)?;
    let taken = |name: &str| others.iter().any(|w| w.name().as_deref() == Some(name));
    if !taken(&base) {
        return Some(base);
    }
    // Room for the number in a name as long as one may be.
    let base: String = base.chars().take(NAME_LENGTH - 4).collect();
    (2..).map(|count| format!("{base} {count}")).find(|name| !taken(name))
}
/// As a script is told of it: its number and place in the list, its
/// tiled panes with their focus and layout, its look and name, and its
/// floats in the order they were made, each by what its daemon knows
/// its group by.
impl Serialize for Workspace {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Described<'a> {
            id: u64,
            index: Option<usize>,
            #[serde(flatten)]
            tiled: &'a Group,
            appearance: Option<Appearance>,
            name: Option<String>,
            floats: Vec<u32>,
            visible_float: Option<u32>,
        }
        let Self { id, index, .. } = self;
        let floats = self.layout.made_first().iter().map(|float| float.id.0).collect();
        let visible_float = self.layout.visible.map(|float| float.0);
        let (appearance, name) = (self.appearance(), self.name());
        Described { id: *id, index: *index, tiled: self.tiled(), appearance, name, floats, visible_float }.serialize(serializer)
    }
}
/// A pane of a shell, from when it is asked for until it is closed: it is
/// kept by one number all the while, and is one of these at a time. Only
/// one whose shell runs has a terminal, and with it all that is shown
/// over one: nothing can be asked of a terminal that is not there.
pub(super) enum ShellPane {
    /// Its shell is being started, or could not be.
    Waiting(Waiting),
    /// Its shell runs, and this is its terminal.
    Live(super::PaneController),
}

impl ShellPane {
    /// Its terminal, if its shell runs.
    pub(super) fn live(&self) -> Option<&super::PaneController> {
        match self {
            Self::Live(pane) => Some(pane),
            Self::Waiting(_) => None,
        }
    }

    pub(super) fn live_mut(&mut self) -> Option<&mut super::PaneController> {
        match self {
            Self::Live(pane) => Some(pane),
            Self::Waiting(_) => None,
        }
    }

    /// What it says where its terminal would be, if it has none.
    pub(super) fn waiting(&self) -> Option<&Waiting> {
        match self {
            Self::Waiting(waiting) => Some(waiting),
            Self::Live(_) => None,
        }
    }

    /// The pane is one no more. Its terminal, if it has one, to be
    /// destroyed after the frame whose paint may still draw it: see
    /// `PaneController::close`.
    pub(super) fn close(self) -> Option<super::surface::Terminal> {
        match self {
            Self::Live(pane) => Some(pane.close()),
            Self::Waiting(_) => None,
        }
    }

    /// Whether the connection to its daemon that it was taken over is lost.
    fn lost(&self, place: &crate::session::Place) -> bool {
        match self {
            Self::Live(pane) => pane.terminal().lost(),
            Self::Waiting(waiting) => crate::session::connection_lost(place, waiting.daemon),
        }
    }
}

/// A pane with no terminal here: one its daemon described as starting,
/// which it tells of again once its shell runs, one whose shell could
/// not be started, or one whose shell runs and for which this window
/// could make no terminal. It is a pane of its workspace as
/// any other is, laid out, focused and closed as they are, and where a
/// terminal would be drawn it says which of the two it is: what was
/// asked for is there from when it was asked for, and what went wrong
/// with it is said where it was to be.
pub(super) struct Waiting {
    /// When it began to wait for its shell: it says nothing of that for
    /// the first `QUIET` of it.
    since: Instant,
    /// The connection it was described over.
    daemon: u64,
    /// The folder that was named for its shell to start in.
    folder: Option<String>,
    /// Why its shell could not be started: none while it is starting.
    failed: Option<String>,
    /// Why this window could make no terminal for its shell, which runs:
    /// see `not_shown`.
    unshown: Option<String>,
}

impl Waiting {
    /// None for a pane that has a shell or a page. `since` is when the
    /// pane began to wait for its shell.
    pub(super) fn of(adopt: &crate::session::Adopt, since: Instant) -> Option<Self> {
        let info = &adopt.info;
        (info.starting || info.failed.is_some()).then(|| Self {
            since,
            daemon: adopt.daemon(),
            folder: info.pwd.clone(),
            failed: info.failed.clone(),
            unshown: None,
        })
    }

    /// For a pane whose shell runs, and for which this window could make
    /// no terminal: `why`. Its shell is its daemon's, and is not ended
    /// for what went wrong here: the pane is where it would be shown,
    /// the size it has there, and says so until it is closed, as a pane
    /// whose shell its daemon could not start does. It is not tried
    /// again when its daemon next says how the workspace is: what failed
    /// once is not asked for with every change.
    pub(super) fn not_shown(adopt: &crate::session::Adopt, why: String) -> Self {
        Self { since: Instant::now(), daemon: adopt.daemon(), folder: adopt.info.pwd.clone(), failed: None, unshown: Some(why) }
    }

    /// When it began to wait for its shell.
    pub(super) fn since(&self) -> Instant {
        self.since
    }

    /// How much longer it says nothing, while its shell is starting: see
    /// `QUIET`. None once that is over, and for one that says why it has
    /// no shell or is not shown, which is said at once.
    pub(super) fn quiet(&self) -> Option<Duration> {
        let starting = self.failed.is_none() && self.unshown.is_none();
        QUIET.checked_sub(self.since.elapsed()).filter(|left| starting && !left.is_zero())
    }

    /// Whether it is one this window could make no terminal for.
    pub(super) fn is_not_shown(&self) -> bool {
        self.unshown.is_some()
    }

    /// What is said where its terminal would be: nothing yet of a shell
    /// that has only just begun to start, see `QUIET`.
    pub(super) fn says(&self) -> Option<String> {
        if self.quiet().is_some() {
            return None;
        }
        if let Some(why) = &self.unshown {
            return Some(format!("Its shell runs, and it could not be shown here: {why}\n\nClosing this pane ends its shell."));
        }
        Some(match (&self.failed, &self.folder) {
            (Some(why), _) => format!("The shell was not started: {why}\n\nClose this pane as any other."),
            (None, Some(folder)) => format!("Starting a shell in {folder}"),
            (None, None) => "Starting the shell".to_owned(),
        })
    }

    /// What the status bar shows of it while it has the keys, as it shows
    /// a terminal's `PaneController::status`.
    pub(super) fn status(&self) -> super::pane::PaneStatus<'static> {
        let palette = crate::colors::palette();
        let (label, accent) = match (&self.failed, &self.unshown) {
            (_, Some(_)) => ("NOT SHOWN", palette.warning),
            (Some(_), None) => ("FAILED", palette.warning),
            // Nothing yet of one that has only just begun to start.
            (None, None) if self.quiet().is_some() => ("", palette.muted_text),
            (None, None) => ("STARTING", palette.muted_text),
        };
        super::pane::PaneStatus { label, accent, separator: palette.panel_background, detail: None }
    }
}

impl Workspace {
    /// A workspace its daemon says is laid out as `layout`.
    pub fn new(id: u64, index: Option<usize>, session: impl Into<String>, layout: nterm_session::layout::Workspace) -> Self {
        Self {
            id,
            index,
            terminals: Default::default(),
            webs: Default::default(),

            layout,
            session: session.into(),
            place: Default::default(),
            told: None,
            unshown: None,
        }
    }
    /// How a workspace is laid out here until its daemon says how it is:
    /// with no pane, and nothing said of what it is called or how it is
    /// drawn. Nothing is read from it but that it has no pane, and its
    /// group is no group of its daemon's: nothing is asked about one
    /// until its daemon has answered, see `Workspaces::to_ask`.
    pub(super) fn no_layout() -> nterm_session::layout::Workspace {
        use nterm_session::layout;
        let arranged = Group { panes: Vec::new(), focused: None, layout: Layout::default() };
        layout::Workspace { tiled: layout::Group { id: GroupId(0), arranged }, floats: Vec::new(), visible: None, name: None, appearance: None }
    }
    /// What its daemon was asked with, while that is not answered.
    pub(super) fn asked(&self) -> Option<crate::session::Ticket> {
        match self.unshown {
            Some(Unshown::Asked(ticket, _)) => Some(ticket),
            _ => None,
        }
    }
    /// How much longer it says nothing, while its daemon has yet to
    /// answer for it: see `QUIET`. None once that is over, and for one
    /// that does not wait for its daemon.
    pub(super) fn quiet(&self) -> Option<Duration> {
        match self.unshown {
            Some(Unshown::Asked(_, since)) => QUIET.checked_sub(since.elapsed()).filter(|left| !left.is_zero()),
            _ => None,
        }
    }
    /// Whether its daemon says nothing of it: see `Unshown::Failed`.
    pub(super) fn failed(&self) -> bool {
        matches!(self.unshown, Some(Unshown::Failed(_)))
    }
    /// What it says where its panes would be, while it has none because
    /// its daemon has not said how it is laid out: that it waits, or why
    /// it is not shown and how it goes. Nothing yet of one that has only
    /// just been asked for: see `QUIET`.
    pub(super) fn says(&self) -> Option<String> {
        match self.unshown.as_ref()? {
            Unshown::Asked(..) if self.quiet().is_some() => None,
            Unshown::Asked(..) => Some("Starting the shell".to_owned()),
            Unshown::Failed(why) => Some(format!("The workspace is not shown: {why}\n\nClosing this workspace takes it from the window.")),
        }
    }
    /// A workspace of the tiled panes `panes`, as a test has one.
    #[cfg(test)]
    pub(crate) fn of(id: u64, index: usize, panes: &[PaneId]) -> Self {
        use nterm_session::layout;
        let arranged = Group { panes: panes.to_vec(), focused: panes.first().copied(), layout: Layout::Tile };
        let tiled = layout::Group { id: layout::GroupId(1), arranged };
        Self::new(id, Some(index), "s", layout::Workspace { tiled, floats: Vec::new(), visible: None, name: None, appearance: None })
    }
    /// Its tiled panes, as its daemon last said they are arranged. One
    /// of them may have no terminal here: a pane just added that could
    /// not be shown, until its daemon has closed it as it was asked to.
    pub fn tiled(&self) -> &Group {
        &self.layout.tiled.arranged
    }
    /// Its float `id`, if it has one.
    pub fn float(&self, id: GroupId) -> Option<&nterm_session::layout::Group> {
        self.layout.floats.iter().find(|float| float.id == id)
    }
    /// The float that shows, when the workspace is the one shown.
    pub fn visible_float(&self) -> Option<&nterm_session::layout::Group> {
        self.float(self.layout.visible?)
    }
    /// The float after the one that shows, or that showed last, in the
    /// order they were made, or with `next` false the one before it:
    /// round and round. None with no float.
    pub fn float_beside(&self, next: bool) -> Option<GroupId> {
        let made = self.layout.made_first();
        let from = self.layout.shown_last();
        let at = made.iter().position(|float| Some(float.id) == from)?;
        let step = if next { 1 } else { made.len() - 1 };
        Some(made[(at + step) % made.len()].id)
    }
    /// What it is called where its number says which it is: `workspace 3`.
    pub fn numbered(&self) -> String {
        match self.index {
            Some(index) => format!("workspace {index}"),
            None => "the workspace with no number".into(),
        }
    }
    /// What the user called it.
    pub fn name(&self) -> Option<String> {
        self.layout.name.as_deref().and_then(named)
    }
    /// How its frames and gaps are drawn, if it says and what it says
    /// can be drawn.
    pub fn appearance(&self) -> Option<Appearance> {
        appearance(&self.layout)
    }
}
/// How a workspace laid out as `layout` has its frames and gaps drawn, if
/// it says and what it says can be drawn.
pub(crate) fn appearance(layout: &nterm_session::layout::Workspace) -> Option<Appearance> {
    let read = Appearance::deserialize(layout.appearance.as_ref()?).ok();
    read.filter(|appearance| appearance.validate().is_ok())
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CreateOptions {
    pub index: Option<usize>,
    /// `None` uses the configured `workspaces.default_layout`.
    pub layout: Option<Layout>,
    /// Its panes, in their order, each with what its shell is started
    /// with. `None` is one pane, started as the terminal's are. The first
    /// has focus.
    pub panes: Option<Vec<PaneOptions>>,
    /// Whether the window goes to it: when its daemon says it is there, or
    /// at once to one `ensure_workspace` found.
    pub select: bool,
    /// The place its shells run in. `None` is the current workspace's.
    #[serde(skip)]
    pub place: Option<crate::session::Place>,
    /// On a remote, the folder there its first shell starts in: one that
    /// remote's daemon listed. A shell there starts in no folder the window
    /// names itself, which might be one of this machine's.
    #[serde(skip)]
    pub there: Option<String>,
}
impl CreateOptions {
    /// One whose first shell starts in `folder`, a folder of `place` the
    /// user chose from those the window lists: the workspace is of that
    /// place, whatever place the current one is in. A folder of this
    /// machine is no folder of a remote, nor the other way round.
    pub(crate) fn in_folder(place: crate::session::Place, folder: String) -> Self {
        let (panes, there) = match place {
            crate::session::Place::Here => (Some(vec![PaneOptions { cwd: Some(folder), command: None }]), None),
            crate::session::Place::Remote(_) => (None, Some(folder)),
        };
        Self { panes, there, place: Some(place), ..Default::default() }
    }
    /// What each of its panes is started with, the first of them in
    /// `there` when that is said. A workspace has a pane.
    pub(crate) fn spawns(&self, place: &crate::session::Place) -> Result<Vec<super::spawn::SpawnOptions>, String> {
        let one = [PaneOptions::default()];
        let panes = self.panes.as_deref().unwrap_or(&one);
        if panes.is_empty() {
            return Err("a workspace has at least one pane".into());
        }
        let mut spawns = Vec::with_capacity(panes.len());
        for pane in panes {
            let spawn = super::spawn::SpawnOptions {
                command: pane.command.clone(),
                cwd: pane.cwd.clone(),
                place: Some(place.clone()),
                ..Default::default()
            };
            spawn.validate()?;
            spawns.push(spawn);
        }
        spawns[0].there = self.there.clone();
        Ok(spawns)
    }
}
/// A pane of `app:create_workspace`'s `panes`: how to start its shell.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PaneOptions {
    pub command: Option<String>,
    pub cwd: Option<String>,
}
/// `app:create_pane` options: the destination workspace (current by default)
/// and how to start the shell. Tiled panes have no names.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CreatePaneOptions {
    pub workspace: Option<u64>,
    pub command: Option<String>,
    pub cwd: Option<String>,
}
impl CreatePaneOptions {
    pub fn spawn(&self) -> super::spawn::SpawnOptions {
        super::spawn::SpawnOptions {
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            ..Default::default()
        }
    }
}

/// Where the number `index` is among the numbers: 1 is first and 0 last,
/// as their keys are.
fn after(index: usize) -> usize {
    (index + SLOTS - 1) % SLOTS
}
/// Where a workspace is in the list: those with a number in the order of
/// their numbers, 0 after 9, then those with none in the order they were made.
fn place(workspace: &Workspace) -> (usize, u64) {
    (workspace.index.map_or(usize::MAX, after), workspace.id)
}

impl Workspace {
    /// Whether the connection to its daemon that a pane of it was taken
    /// over is lost: see `ShownWorkspaces::close_lost`.
    pub(super) fn lost(&self) -> bool {
        self.terminals.values().any(|pane| pane.lost(&self.place)) || self.webs.values().any(|web| web.lost(&self.place))
    }

    /// The terminal of a pane of it, if the pane has one.
    pub(super) fn terminal(&self, pane: PaneId) -> Option<&super::PaneController> {
        self.terminals.get(&pane)?.live()
    }

    /// Each of its panes that has a terminal, with it.
    pub(super) fn live_mut(&mut self) -> impl Iterator<Item = (PaneId, &mut super::PaneController)> {
        self.terminals.iter_mut().filter_map(|(id, pane)| Some((*id, pane.live_mut()?)))
    }

    /// Whether its daemon says it has no tiled pane. One its daemon has
    /// yet to answer for has none either, and is not gone.
    pub(super) fn gone(&self) -> bool {
        self.unshown.is_none() && self.tiled().panes.is_empty()
    }
}

/// A window's workspaces; which of them it shows, the current one; and
/// which it showed before that. All that a window keeps of which workspace
/// is which is here.
///
/// There is a current workspace exactly while there is a workspace. The
/// previous one is another of the list, or none. A workspace keeps the
/// number it has, 1 to 9 or 0, until it is given another: one that goes
/// leaves its number free, and the rest are not numbered again. Those with
/// a number are first in the list, in the order of their numbers, 0 after
/// 9 as the keys are, and
/// those with none are after them, in the order they were made.
#[derive(Default)]
pub(crate) struct Workspaces {
    list: Vec<Workspace>,
    current: Option<u64>,
    previous: Option<u64>,
    /// How many were made: the last id given.
    made: u64,
}

impl std::ops::Deref for Workspaces {
    type Target = [Workspace];
    fn deref(&self) -> &[Workspace] {
        &self.list
    }
}
impl std::ops::DerefMut for Workspaces {
    fn deref_mut(&mut self) -> &mut [Workspace] {
        &mut self.list
    }
}
impl<'a> IntoIterator for &'a Workspaces {
    type Item = &'a Workspace;
    type IntoIter = std::slice::Iter<'a, Workspace>;
    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}
impl<'a> IntoIterator for &'a mut Workspaces {
    type Item = &'a mut Workspace;
    type IntoIter = std::slice::IterMut<'a, Workspace>;
    fn into_iter(self) -> Self::IntoIter {
        self.list.iter_mut()
    }
}
/// As the list of them.
impl Serialize for Workspaces {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.list.serialize(serializer)
    }
}

impl Workspaces {
    /// The workspace the window shows, if it has one.
    pub(crate) fn current(&self) -> Option<&Workspace> {
        let id = self.current?;
        self.list.iter().find(|w| w.id == id)
    }
    pub(crate) fn current_id(&self) -> Option<u64> {
        self.current
    }
    /// Workspace `id`, if it is one of these.
    pub(super) fn by_id(&self, id: u64) -> Option<&Workspace> {
        self.list.iter().find(|w| w.id == id)
    }
    /// Where the current workspace's shells run, which is where a new pane
    /// of it is made.
    pub(super) fn current_place(&self) -> crate::session::Place {
        self.current().map_or(crate::session::Place::Here, |w| w.place.clone())
    }
    /// Where a workspace's shells run.
    pub(super) fn place_of(&self, id: u64) -> crate::session::Place {
        self.by_id(id).map_or(crate::session::Place::Here, |w| w.place.clone())
    }
    /// Workspace `id`, to ask its daemon about a pane or a group of it.
    /// None when the window has none such, and when the connection its
    /// panes were made on is lost: the place's next connection knows
    /// nothing of them, and the workspace has none of them from before
    /// the next frame: see `ShownWorkspaces::before_frame`. None, too,
    /// for one that shows nothing of a session: its daemon has yet to
    /// say what its panes and its groups are, or will not.
    pub(super) fn to_ask(&self, id: u64) -> Option<&Workspace> {
        self.by_id(id).filter(|w| w.unshown.is_none() && !w.lost())
    }
    /// How long until something of the workspace the window shows that
    /// waits says so: the workspace, for its daemon's answer, or a pane
    /// of it, for its shell. The window is drawn again then, with
    /// nothing else to draw it for. None when nothing of it is quiet.
    pub(super) fn quiet_for(&self) -> Option<Duration> {
        let shown = self.current()?;
        let panes = shown.terminals.values().filter_map(|pane| pane.waiting()?.quiet());
        shown.quiet().into_iter().chain(panes).min()
    }
    /// A pane of this window that has no shell to show, which says so
    /// where its terminal would be: see `Waiting`.
    pub(super) fn waiting(&self, at: PaneAt) -> Option<&Waiting> {
        self.by_id(at.workspace)?.terminals.get(&at.pane)?.waiting()
    }
    /// The terminal of a pane of this window: none for one whose shell
    /// does not run.
    pub(super) fn terminal(&self, at: PaneAt) -> Option<&super::PaneController> {
        self.by_id(at.workspace)?.terminal(at.pane)
    }
    pub(super) fn terminal_mut(&mut self, at: PaneAt) -> Option<&mut super::PaneController> {
        self.list.iter_mut().find(|w| w.id == at.workspace)?.terminals.get_mut(&at.pane)?.live_mut()
    }
    /// The terminal of every pane of this window that has one, of every
    /// workspace.
    pub(super) fn terminals_mut(&mut self) -> impl Iterator<Item = &mut super::PaneController> {
        self.list.iter_mut().flat_map(|w| w.terminals.values_mut().filter_map(ShellPane::live_mut))
    }
    /// A float of this window.
    pub(super) fn float(&self, at: FloatAt) -> Option<&nterm_session::layout::Group> {
        self.by_id(at.workspace)?.float(at.float)
    }
    /// The float that shows in the workspace the window shows.
    pub(super) fn visible_float(&self) -> Option<&nterm_session::layout::Group> {
        self.current()?.visible_float()
    }
    /// The group the pane keys act on: the shown float's, or else the
    /// workspace's tiled panes. None with no workspace.
    pub(super) fn active_group(&self) -> Option<&Group> {
        match self.visible_float() {
            Some(float) => Some(&float.arranged),
            None => self.current().map(|w| w.tiled()),
        }
    }
    /// The tiled pane with focus in the workspace the window shows, also
    /// behind a float.
    pub(super) fn focused_id(&self) -> Option<PaneId> {
        self.current()?.tiled().focused
    }
    /// The pane that gets input: the one with focus in the group the
    /// keys act in.
    pub(super) fn active_pane(&self) -> Option<PaneAt> {
        Some(PaneAt { workspace: self.current?, pane: self.active_group()?.focused? })
    }
    /// The one shown before the current one, while it is there still.
    pub(super) fn previous_id(&self) -> Option<u64> {
        self.previous
    }
    /// Make `id` the current one. False when it is that already, or is
    /// not one of these.
    pub(super) fn select(&mut self, id: u64) -> bool {
        if self.current == Some(id) || !self.list.iter().any(|w| w.id == id) {
            return false;
        }
        self.previous = self.current;
        self.current = Some(id);
        self.check();
        true
    }
    /// The workspace that has the number `index`.
    pub(super) fn numbered(&self, index: usize) -> Option<&Workspace> {
        self.list.iter().find(|w| w.index == Some(index))
    }
    /// The first number no workspace has, if one is free: 0 is the last.
    pub(super) fn free(&self) -> Option<usize> {
        (1..SLOTS).chain([0]).find(|index| self.numbered(*index).is_none())
    }
    /// Give workspace `id` the number `index`. The one that has it takes
    /// the number `id` had, or none if it had none; a number nothing has
    /// is just taken. The others keep theirs. Which is current and which
    /// was shown before stay as they are. False when it has that number
    /// already, the number is not 0 to 9, or it is not one of these.
    pub(super) fn swap(&mut self, id: u64, index: usize) -> bool {
        let Some(had) = self.by_id(id).map(|w| w.index) else { return false };
        if had == Some(index) || index >= SLOTS {
            return false;
        }
        for w in &mut self.list {
            if w.id == id {
                w.index = Some(index);
            } else if w.index == Some(index) {
                w.index = had;
            }
        }
        self.list.sort_by_key(place);
        self.check();
        true
    }
    /// Add a workspace, whose shells run at `place` and are kept there as
    /// `session`, laid out as its daemon says: `layout`. Its number is
    /// `wanted` if that is one: a workspace that has it takes the number
    /// this would have had. That is the first that is free, or none when
    /// every number is taken, as it is with nothing wanted. It is the
    /// current one if there was none.
    pub(super) fn insert(
        &mut self,
        place: crate::session::Place,
        session: String,
        layout: nterm_session::layout::Workspace,
        wanted: Option<usize>,
    ) -> &mut Workspace {
        self.made += 1;
        let id = self.made;
        let wanted = wanted.filter(|index| *index < SLOTS);
        let free = wanted.filter(|index| self.numbered(*index).is_none());
        let mut w = Workspace::new(id, free.or_else(|| self.free()), session, layout);
        w.place = place;
        self.list.push(w);
        self.list.sort_by_key(self::place);
        if self.current.is_none() {
            self.current = Some(id);
        }
        self.check();
        // No more than is checked if it has the number already.
        if let Some(wanted) = wanted {
            self.swap(id, wanted);
        }
        self.list.iter_mut().find(|w| w.id == id).unwrap()
    }
    /// The tiled pane that is meant by its number alone, which is how a
    /// script says it: that of the current workspace if it has one so
    /// numbered, or else of the first workspace in the list that has.
    /// Only for what a script asks: the window itself knows which
    /// workspace a pane it means is in, and says so.
    pub(super) fn whose(&self, pane: PaneId) -> Option<PaneAt> {
        let has = |w: &&Workspace| w.tiled().panes.contains(&pane);
        let found = self.current().filter(has).or_else(|| self.list.iter().find(has))?;
        Some(PaneAt { workspace: found.id, pane })
    }
    /// The float that is meant by its number alone, as `whose` is for a
    /// pane, and only for what a script asks too.
    pub(super) fn whose_float(&self, id: u64) -> Option<FloatAt> {
        let float = GroupId(u32::try_from(id).ok()?);
        let has = |w: &&Workspace| w.float(float).is_some();
        let found = self.current().filter(has).or_else(|| self.list.iter().find(has))?;
        Some(FloatAt { workspace: found.id, float })
    }
    /// Take workspace `id` out. The rest keep their numbers, and its own is
    /// free. If it was the current one, the one before it in the list is,
    /// or else the one that is first then.
    pub(super) fn remove(&mut self, id: u64) -> Option<Workspace> {
        let at = self.list.iter().position(|w| w.id == id)?;
        let removed = self.list.remove(at);
        if self.previous == Some(id) {
            self.previous = None;
        }
        if self.current == Some(id) {
            self.current = self.list.get(at.saturating_sub(1)).map(|w| w.id);
            if self.previous == self.current {
                self.previous = None;
            }
        }
        self.check();
        Some(removed)
    }
    /// Take out the workspaces without tiled panes, in their order. The
    /// removed ones are returned: their
    /// terminals are the caller's to destroy.
    #[must_use = "the terminals of removed workspaces are not destroyed by being dropped"]
    pub(super) fn prune(&mut self) -> Vec<Workspace> {
        let gone: Vec<u64> = self.list.iter().filter(|w| w.gone()).map(|w| w.id).collect();
        gone.into_iter().filter_map(|id| self.remove(id)).collect()
    }
    fn check(&self) {
        let listed = |id: u64| self.list.iter().any(|w| w.id == id);
        debug_assert_eq!(self.current.is_some(), !self.list.is_empty());
        debug_assert!(self.current.is_none_or(listed));
        debug_assert!(self.previous.is_none_or(|id| listed(id) && self.current != Some(id)));
        debug_assert!(self.list.iter().all(|w| w.index.is_none_or(|index| index < SLOTS)));
        debug_assert!(self.list.windows(2).all(|pair| place(&pair[0]) < place(&pair[1])));
        debug_assert!(self.list.windows(2).all(|pair| pair[0].index.is_none() || pair[0].index != pair[1].index));
    }
    /// These workspaces, as a test has them.
    #[cfg(test)]
    fn of(list: Vec<Workspace>, current: u64, previous: Option<u64>) -> Self {
        let made = list.iter().map(|w| w.id).max().unwrap_or(0);
        let workspaces = Self { list, current: Some(current), previous, made };
        workspaces.check();
        workspaces
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Left,
    Right,
    Up,
    Down,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "args")]
pub(crate) enum Request {
    Create(CreateOptions),
    Ensure(CreateOptions),
    List,
    Get(Option<u64>),
    Select(u64),
    SetLayout(u64, Layout),
    CreatePane(CreatePaneOptions),
    ClosePane(u64),
    FocusPane(u64),
    /// Runs `FocusLeft`/`Right`/`Up`/`Down`, as the key bindings do.
    FocusDirection(Direction),
    /// Runs `MoveLeft`/`Right`/`Up`/`Down`, as the key bindings do.
    MovePaneDirection(Direction),
    ListPanes,
    Appearance(Appearance),
    SetAppearance(u64, Appearance),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::layout::Deck;

    #[test]
    fn a_pane_with_no_shell_says_that_it_is_starting_or_why_it_did_not() {
        let told = |change: &dyn Fn(&mut nterm_session::protocol::PaneInfo)| {
            let mut info = super::super::workspace_picker::tests::pane(4, None);
            change(&mut info);
            Waiting::of(&crate::session::Adopt::of(info, 1), Instant::now().checked_sub(QUIET).unwrap())
        };
        // One with a shell or a page is not one of these.
        assert!(told(&|_| ()).is_none());
        // One that is starting says so, and where if a folder was named.
        let starting = told(&|info| info.starting = true).expect("one that is starting");
        assert_eq!((starting.says().as_deref(), starting.status().label), (Some("Starting the shell"), "STARTING"));
        let slow = told(&|info| (info.starting, info.pwd) = (true, Some(r"D:\".into()))).expect("one that is starting");
        assert_eq!(slow.says().as_deref(), Some(r"Starting a shell in D:\"));
        assert_eq!(slow.quiet(), None);
        // But not at first: one that has only just begun to start says
        // nothing, here or in the status bar, and says when it will.
        let mut info = super::super::workspace_picker::tests::pane(4, None);
        info.starting = true;
        let just = Waiting::of(&crate::session::Adopt::of(info, 1), Instant::now()).expect("one that is starting");
        assert_eq!((just.says(), just.status().label), (None, ""));
        assert!(just.quiet().is_some_and(|left| left <= QUIET));
        // One whose shell did not start says why, whatever was named,
        // and at once.
        let mut info = super::super::workspace_picker::tests::pane(4, None);
        info.failed = Some("at once".into());
        let at_once = Waiting::of(&crate::session::Adopt::of(info, 1), Instant::now()).expect("one that failed");
        assert_eq!((at_once.quiet(), at_once.status().label), (None, "FAILED"));
        let says = |waiting: &Waiting| waiting.says().expect("it says something");
        let failed = told(&|info| (info.failed, info.pwd) = (Some("there is no folder".into()), Some(r"D:\x".into()))).expect("one that failed");
        assert!(says(&failed).starts_with("The shell was not started: there is no folder"), "{}", says(&failed));
        // And the status bar says which of the two it is.
        assert_eq!(failed.status().label, "FAILED");
        assert!(!starting.is_not_shown() && !failed.is_not_shown());
        // One whose shell runs, and that this window could make no
        // terminal for, says that and why, and what closing it does.
        let runs = crate::session::Adopt::of(super::super::workspace_picker::tests::pane(4, None), 1);
        let unshown = Waiting::not_shown(&runs, "no surface".into());
        assert!(unshown.is_not_shown());
        assert!(says(&unshown).starts_with("Its shell runs, and it could not be shown here: no surface"), "{}", says(&unshown));
        assert!(says(&unshown).contains("ends its shell"));
        assert_eq!(unshown.status().label, "NOT SHOWN");
    }
    #[test]
    fn a_workspace_of_one_tiled_pane_is_painted_without_corners_or_shadow() {
        let own = Appearance { inner_gap: 8.0, outer_gap: 6.0, corner_radius: 4.0, shadow_size: 3.0, padding: 5.0, border_width: 2.0, ..Appearance::default() };
        // One pane fills the space: no corners or shadow. The rest is as
        // it was: the gaps too, which the layout leaves out for one pane.
        let one = own.tiled(1);
        assert_eq!((one.inner_gap, one.outer_gap, one.corner_radius, one.shadow_size), (8.0, 6.0, 0.0, 0.0));
        assert_eq!((one.padding, one.border_width), (5.0, 2.0));
        // More than one, and none, are drawn as it says.
        for panes in [0, 2, 3] {
            let several = own.tiled(panes);
            assert_eq!((several.inner_gap, several.outer_gap, several.corner_radius, several.shadow_size), (8.0, 6.0, 4.0, 3.0));
        }
    }
    #[test]
    fn a_workspace_started_in_a_chosen_folder_is_of_its_place() {
        use crate::session::Place;
        // Of the place whose folder it is, whatever place the current
        // workspace is in.
        let chosen = CreateOptions::in_folder(Place::Here, "C:/src/project".into());
        let first = chosen.spawns(&Place::Here).unwrap().remove(0);
        assert_eq!((first.cwd.as_deref(), first.there), (Some("C:/src/project"), None));
        assert_eq!(chosen.place, Some(Place::Here));
        // A remote's folder is said apart, as the remote's, and not as a
        // directory of this machine.
        let vm = Place::Remote("vm".into());
        let chosen = CreateOptions::in_folder(vm.clone(), "C:/src/project".into());
        let first = chosen.spawns(&vm).unwrap().remove(0);
        assert_eq!((first.cwd, first.there.as_deref()), (None, Some("C:/src/project")));
        assert_eq!(chosen.place, Some(vm));
    }
    #[test]
    fn a_workspace_a_script_asks_for_is_gone_to_only_when_it_says() {
        let said = |options: serde_json::Value| serde_json::from_value::<CreateOptions>(options).unwrap().select;
        assert!(!said(serde_json::json!({ "layout": "tile" })));
        assert!(said(serde_json::json!({ "select": true })));
    }
    #[test]
    fn a_workspace_a_script_asks_for_has_the_panes_it_says() {
        use crate::session::Place;
        let asked = |options: serde_json::Value| {
            let options = serde_json::from_value::<CreateOptions>(options).map_err(|error| error.to_string())?;
            let spawns = options.spawns(&Place::Here)?;
            Ok::<_, String>(spawns.into_iter().map(|spawn| (spawn.command, spawn.cwd)).collect::<Vec<_>>())
        };
        // With none said, one, started as the terminal's are.
        assert_eq!(asked(serde_json::json!({})), Ok(vec![(None, None)]));
        // Each as it is said, in the order said.
        let two = serde_json::json!({ "panes": [{ "cwd": "C:/src", "command": "pwsh.exe" }, {}] });
        assert_eq!(asked(two), Ok(vec![(Some("pwsh.exe".into()), Some("C:/src".into())), (None, None)]));
        // None at all is no workspace, and a pane's are said in `panes`.
        assert_eq!(asked(serde_json::json!({ "panes": [] })), Err("a workspace has at least one pane".into()));
        assert!(asked(serde_json::json!({ "panes": [{ "cwd": "" }] })).is_err());
        assert!(asked(serde_json::json!({ "cwd": "C:/src" })).is_err());
    }
    #[test]
    fn a_workspace_is_called_after_its_directory_and_counted_from_the_second() {
        let mut others = Vec::new();
        for (id, expected) in [(1, "nterm"), (2, "nterm 2"), (3, "nterm 3")] {
            let name = named_after(r"C:\src\nterm", &others);
            assert_eq!(name.as_deref(), Some(expected));
            let mut w = Workspace::of(id, id as usize, &[]);
            w.layout.name = name;
            others.push(w);
        }
        // A number given up is used again.
        others.remove(1);
        assert_eq!(named_after("C:/src/nterm/", &others).as_deref(), Some("nterm 2"));
        assert_eq!(named_after("/home/me/notes", &others).as_deref(), Some("notes"));
        assert_eq!(named_after(r"C:\", &others).as_deref(), Some("C:"));
        assert_eq!(named_after("/", &others), None);
    }
    /// Two daemons number their own panes and floats: a number alone is
    /// the current workspace's if it has one, else the first's that has.
    #[test]
    fn a_number_alone_means_the_current_workspaces_or_else_the_first_that_has_one() {
        let float = |id, pane| nterm_session::layout::Group { id: GroupId(id), arranged: Group { panes: vec![pane], focused: Some(pane), layout: Layout::Tile } };
        let with = |id, panes: &[PaneId], floats: Vec<nterm_session::layout::Group>| {
            let mut w = Workspace::of(id, id as usize, panes);
            w.layout.floats = floats;
            w
        };
        // Both have pane 1 and float 2; only the second has pane 5 and
        // float 9, and pane 6 is a float's, which is not a tiled pane.
        let list = || vec![with(1, &[1, 3], vec![float(2, 4)]), with(2, &[1, 5], vec![float(2, 6), float(9, 7)])];
        let pane = |workspace, pane| Some(PaneAt { workspace, pane });
        let floats = |workspace, id| Some(FloatAt { workspace, float: GroupId(id) });
        for current in [1, 2] {
            let workspaces = Workspaces::of(list(), current, None);
            assert_eq!((workspaces.whose(1), workspaces.whose_float(2)), (pane(current, 1), floats(current, 2)));
            assert_eq!((workspaces.whose(3), workspaces.whose(5)), (pane(1, 3), pane(2, 5)));
            assert_eq!(workspaces.whose_float(9), floats(2, 9));
            assert_eq!((workspaces.whose(6), workspaces.whose(8), workspaces.whose_float(1)), (None, None, None));
            assert_eq!(workspaces.whose_float(u64::from(u32::MAX) + 3), None);
        }
        assert_eq!((Workspaces::default().whose(1), Workspaces::default().whose_float(2)), (None, None));
    }
    #[test]
    fn the_float_beside_one_is_the_next_made_round_and_round() {
        let mut w = Workspace::of(1, 1, &[1]);
        assert_eq!((w.float_beside(true), w.float_beside(false)), (None, None));
        let float = |id, pane| nterm_session::layout::Group { id: GroupId(id), arranged: Group { panes: vec![pane], focused: Some(pane), layout: Layout::Tile } };
        // Made 3, 5, 8; 5 showed last, and none shows now.
        w.layout.floats = vec![float(8, 4), float(3, 2), float(5, 3)];
        assert_eq!((w.float_beside(true), w.float_beside(false)), (Some(GroupId(8)), Some(GroupId(3))));
        // From the one that shows, and round from the last to the first.
        w.layout.floats = vec![float(3, 2), float(5, 3), float(8, 4)];
        w.layout.visible = Some(GroupId(8));
        assert_eq!((w.float_beside(true), w.float_beside(false)), (Some(GroupId(3)), Some(GroupId(5))));
        // One float is beside itself.
        w.layout.floats.truncate(1);
        w.layout.visible = None;
        assert_eq!(w.float_beside(true), Some(GroupId(3)));
    }
    /// What a script is told of a workspace: these keys, the tiled panes
    /// and the name being what its daemon said.
    #[test]
    fn a_workspace_is_described_to_a_script_by_these_keys() {
        let mut w = Workspace::of(7, 2, &[4, 9]);
        w.layout.name = Some(" notes ".into());
        w.layout.tiled.arranged.layout = Layout::Deck;
        // Floats in the order they last showed: a script is told of them
        // in the order they were made.
        let float = |id, pane| nterm_session::layout::Group { id: GroupId(id), arranged: Group { panes: vec![pane], focused: Some(pane), layout: Layout::Tile } };
        w.layout.floats = vec![float(30, 5), float(12, 6)];
        w.layout.visible = Some(GroupId(12));
        let described = serde_json::to_value(&w).unwrap();
        let mut keys: Vec<&str> = described.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["appearance", "floats", "focused", "id", "index", "layout", "name", "panes", "visible_float"]);
        let expected = serde_json::json!({
            "id": 7, "index": 2, "panes": [4, 9], "focused": 4, "layout": "deck", "appearance": null,
            "name": "notes", "floats": [12, 30], "visible_float": 12,
        });
        assert_eq!(described, expected);
    }
    fn panes(layout: Layout, focused: PaneId) -> Group {
        let mut w = Group::default();
        w.layout = layout;
        w.panes = vec![1, 2, 3, 4];
        w.focus(focused);
        w
    }
    fn screen() -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))
    }
    #[test]
    fn moving_far_goes_as_far_as_the_layout_allows() {
        let style = Appearance::default();
        // Tile: down the stack to its bottom, keeping focus on the pane.
        let mut w = panes(Layout::Tile, 2);
        assert!(w.move_far(Motion::Down, screen(), &style));
        assert_eq!(w.panes, [1, 3, 4, 2]);
        assert_eq!(w.focused, Some(2));
        assert!(!w.move_far(Motion::Down, screen(), &style));
        // Into the main pane's place, and nothing lies further left.
        assert!(w.move_far(Motion::Left, screen(), &style));
        assert_eq!(w.panes[0], 2);
        assert!(!w.move_far(Motion::Left, screen(), &style));
        // Monocle: to the start or the end of the stack, without wrapping.
        let mut w = panes(Layout::Monocle, 3);
        assert!(w.move_far(Motion::Right, screen(), &style));
        assert_eq!(w.panes, [1, 2, 4, 3]);
        assert!(!w.move_far(Motion::Down, screen(), &style));
        assert!(w.move_far(Motion::Up, screen(), &style));
        assert_eq!(w.panes, [3, 1, 2, 4]);
    }
    #[test]
    fn move_sides_are_the_ways_a_move_would_change_something() {
        let style = Appearance::default();
        let sides = |w: &Group| w.move_sides(screen(), false, &style);
        // The main pane in Tile only has the stack to its right.
        assert_eq!(sides(&panes(Layout::Tile, 1)), [false, true, false, false]);
        // A middle stack pane can go left, up and down.
        assert_eq!(sides(&panes(Layout::Tile, 3)), [true, false, true, true]);
        // Checking does not move anything.
        let w = panes(Layout::Tile, 3);
        sides(&w);
        assert_eq!(w.panes, [1, 2, 3, 4]);
    }
    #[test]
    fn horizontal_grid_displays_every_pane_in_two_rows() {
        let mut w = Group::default();
        w.layout = Layout::HorizontalGrid;
        w.panes = vec![1, 2, 3, 4, 5];
        w.focus(5);
        let bounds = egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(800.0, 600.0));
        let rects = w.rectangles(bounds, false, &Appearance::default());
        assert_eq!(rects.len(), 5);
        assert_eq!(rects[0].1.top(), rects[1].1.top());
        assert_eq!(rects[2].1.top(), rects[4].1.top());
        assert!(rects[0].1.bottom() < rects[2].1.top());
        assert!(rects[0].1.right() < rects[1].1.left());
        assert!(rects[2].1.right() < rects[3].1.left());
        assert!(rects[3].1.right() < rects[4].1.left());
        assert!(rects[0].1.width() > rects[2].1.width());
    }
    #[test]
    fn deck_cycles_stack_in_both_directions_without_visiting_main() {
        let mut w = Group::default();
        w.layout = Layout::Deck;
        w.panes = vec![1, 2, 3, 4];
        w.focus(2);
        for expected in [3, 4, 2, 3, 4, 2] {
            Deck::cycle(&mut w, true);
            assert_eq!(w.focused, Some(expected));
            assert_eq!(w.panes[0], 1);
        }
        for expected in [4, 3, 2, 4, 3, 2] {
            Deck::cycle(&mut w, false);
            assert_eq!(w.focused, Some(expected));
            assert_eq!(w.panes[0], 1);
        }
        w.focus(4);
        Deck::cycle(&mut w, true);
        assert_eq!(w.focused, Some(2));
    }
    #[test]
    fn deck_rotation_from_main_matches_swm() {
        for (forward, expected) in [(true, vec![3, 2, 4, 1]), (false, vec![4, 2, 3, 1])] {
            let mut w = Group::default();
            w.layout = Layout::Deck;
            w.panes = vec![1, 2, 3, 4];
            w.focus(1);
            Deck::cycle(&mut w, forward);
            assert_eq!(w.panes, expected);
            assert_eq!(w.focused, Some(expected[0]));
        }
        let mut w = Group::default();
        w.panes = vec![1, 2];
        w.focus(2);
        Deck::cycle(&mut w, true);
        Deck::cycle(&mut w, false);
        assert_eq!(w.panes, vec![1, 2]);
        assert_eq!(w.focused, Some(2));
    }
    #[test]
    fn closing_last_pane_removes_workspace_and_goes_to_the_one_before() {
        let (first, second, third) = (Workspace::of(1, 1, &[10]), Workspace::of(2, 2, &[20, 21]), Workspace::of(3, 3, &[30]));
        // The second, come to from the third.
        let mut workspaces = Workspaces::of(vec![first, second, third], 2, Some(3));
        workspaces[1].layout.tiled.arranged.panes.retain(|pane| *pane != 20);
        assert!(workspaces.prune().is_empty());
        assert_eq!(workspaces.len(), 3);
        assert_eq!(workspaces.current_id(), Some(2));
        // The one before it, not the one it was come to from.
        workspaces[1].layout.tiled.arranged.panes.retain(|pane| *pane != 21);
        assert_eq!(workspaces.prune().len(), 1);
        assert_eq!(workspaces.len(), 2);
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(1), Some(3)));
        // The first has none before it: the one that is first then.
        workspaces[0].layout.tiled.arranged.panes.retain(|pane| *pane != 10);
        assert_eq!(workspaces.prune().len(), 1);
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(3), None));
        // It keeps its number.
        assert_eq!((workspaces.len(), workspaces[0].index), (1, Some(3)));
        // The last goes too, and the window has no workspace.
        workspaces[0].layout.tiled.arranged.panes.retain(|pane| *pane != 30);
        assert_eq!(workspaces.prune().len(), 1);
        assert!(workspaces.is_empty());
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (None, None));
    }
    /// A new workspace has the lowest number that is free, and is the
    /// current one only when there was none.
    #[test]
    fn a_new_workspace_has_the_lowest_free_number_and_is_current_when_it_is_the_only_one() {
        let mut workspaces = Workspaces::default();
        let tiled = nterm_session::layout::GroupId;
        let layout = |group: u32| nterm_session::layout::Workspace::new(tiled(group), 1, Layout::Tile);
        let first = workspaces.insert(Default::default(), "s".into(), layout(1), None).id;
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(first), None));
        let second = workspaces.insert(Default::default(), "s".into(), layout(4), None).id;
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(first), None));
        let listed: Vec<_> = workspaces.iter().map(|w| (w.id, w.index, w.layout.tiled.id)).collect();
        assert_eq!(listed, vec![(first, Some(1), tiled(1)), (second, Some(2), tiled(4))]);
        // One made after another went has the number that one left, and
        // the one that stayed keeps its own.
        workspaces.remove(first);
        let third = workspaces.insert(Default::default(), "s".into(), layout(1), None).id;
        assert!(third != first && third != second);
        let numbered = |w: &Workspaces| w.iter().map(|w| (w.id, w.index)).collect::<Vec<_>>();
        assert_eq!(numbered(&workspaces), vec![(third, Some(1)), (second, Some(2))]);
        // One made for a number has it, with a gap before it or not.
        let seventh = workspaces.insert(Default::default(), "s".into(), layout(1), Some(7)).id;
        assert_eq!(numbered(&workspaces), vec![(third, Some(1)), (second, Some(2)), (seventh, Some(7))]);
        // One made for a number that is taken has it, and the one that
        // had it has the first that was free. A number that is none of
        // them is the first free.
        let taken = workspaces.insert(Default::default(), "s".into(), layout(1), Some(2)).id;
        let beyond = workspaces.insert(Default::default(), "s".into(), layout(1), Some(SLOTS)).id;
        assert_eq!(
            numbered(&workspaces),
            vec![(third, Some(1)), (taken, Some(2)), (second, Some(3)), (beyond, Some(4)), (seventh, Some(7))]
        );
        // The tenth is 0, and is after the others as its key is.
        let zero = workspaces.insert(Default::default(), "s".into(), layout(1), Some(0)).id;
        assert_eq!(workspaces.last().map(|w| (w.id, w.index)), Some((zero, Some(0))));
        assert_eq!(workspaces.free(), Some(5));
    }
    /// With every number taken a new workspace has none, and is after
    /// those that have one. It takes a number that is given to it.
    #[test]
    fn a_workspace_made_when_every_number_is_taken_has_none() {
        let list = (1..=SLOTS).map(|index| Workspace::of(index as u64, index % SLOTS, &[])).collect();
        let mut workspaces = Workspaces::of(list, 1, None);
        assert_eq!(workspaces.free(), None);
        let layout = || nterm_session::layout::Workspace::new(nterm_session::layout::GroupId(1), 1, Layout::Tile);
        let eleventh = workspaces.insert(Default::default(), "s".into(), layout(), None).id;
        let twelfth = workspaces.insert(Default::default(), "s".into(), layout(), None).id;
        let last: Vec<_> = workspaces.iter().skip(SLOTS).map(|w| (w.id, w.index)).collect();
        assert_eq!(last, vec![(eleventh, None), (twelfth, None)]);
        assert!(workspaces.select(eleventh));
        // A number one of the others leaves is the next one's.
        workspaces.remove(4);
        assert_eq!(workspaces.free(), Some(4));
        // Given a number that is taken, it has it and the other has none.
        assert!(workspaces.swap(eleventh, 2));
        assert_eq!(workspaces.numbered(2).map(|w| w.id), Some(eleventh));
        assert_eq!(workspaces.by_id(2).map(|w| w.index), Some(None));
        let last: Vec<_> = workspaces.iter().skip(SLOTS - 1).map(|w| w.id).collect();
        assert_eq!(last, vec![2, twelfth]);
        assert_eq!(workspaces.current_id(), Some(eleventh));
        // And so has one made for a number, with none left to change for.
        workspaces.swap(twelfth, 4);
        assert_eq!(workspaces.free(), None);
        let made = workspaces.insert(Default::default(), "s".into(), layout(), Some(3)).id;
        assert_eq!(workspaces.numbered(3).map(|w| w.id), Some(made));
        assert_eq!(workspaces.by_id(3).map(|w| w.index), Some(None));
    }
    #[test]
    fn a_workspace_its_daemon_has_not_answered_for_stays_with_no_pane_and_says_why() {
        // Asked for, and on the number asked: it is the window's, and
        // current when the window had none.
        let mut workspaces = Workspaces::default();
        let ticket = crate::session::Ticket::of(1, 7);
        let asked = workspaces.insert(Default::default(), "s".into(), Workspace::no_layout(), Some(3));
        asked.unshown = Some(Unshown::Asked(ticket, Instant::now()));
        let id = asked.id;
        assert_eq!((workspaces.current_id(), workspaces.numbered(3).map(|w| w.id)), (Some(id), Some(id)));
        // It says nothing at first, and the window is drawn again when
        // it will.
        let waits = workspaces.by_id(id).unwrap();
        assert_eq!((waits.asked(), waits.failed(), waits.says()), (Some(ticket), false, None));
        assert!(workspaces.quiet_for().is_some_and(|left| left <= QUIET));
        workspaces.list[0].unshown = Some(Unshown::Asked(ticket, Instant::now().checked_sub(QUIET).unwrap()));
        let waits = workspaces.by_id(id).unwrap();
        assert_eq!((waits.asked(), waits.says().as_deref()), (Some(ticket), Some("Starting the shell")));
        assert_eq!(workspaces.quiet_for(), None);
        // It has no pane and is not gone, nothing has the keys, and its
        // daemon is asked nothing about it.
        assert!(workspaces.prune().is_empty());
        assert_eq!(workspaces.active_pane(), None);
        assert!(workspaces.to_ask(id).is_none());
        // One its daemon will not answer for stays as that did, and says
        // why and how it goes.
        workspaces.list[0].unshown = Some(Unshown::Failed("it is shown already".into()));
        let failed = workspaces.by_id(id).unwrap();
        assert_eq!((failed.asked(), failed.failed()), (None, true));
        assert_eq!(
            failed.says().as_deref(),
            Some("The workspace is not shown: it is shown already\n\nClosing this workspace takes it from the window.")
        );
        assert!(workspaces.prune().is_empty());
        assert!(workspaces.to_ask(id).is_none());
        // Once its daemon has answered it is as any other: asked about,
        // and gone if it was left no pane.
        workspaces.list[0].unshown = None;
        assert_eq!(workspaces.by_id(id).unwrap().says(), None);
        assert!(workspaces.to_ask(id).is_some());
        assert_eq!(workspaces.prune().len(), 1);
        assert!(workspaces.is_empty());
    }

    #[test]
    fn workspaces_with_no_pane_all_go_and_the_current_one_with_them() {
        let workspaces = vec![Workspace::of(1, 1, &[]), Workspace::of(2, 2, &[])];
        let mut workspaces = Workspaces::of(workspaces, 2, Some(1));
        let gone: Vec<u64> = workspaces.prune().iter().map(|w| w.id).collect();
        assert_eq!(gone, vec![1, 2]);
        assert!(workspaces.is_empty());
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (None, None));
    }
    #[test]
    fn pruned_workspaces_are_returned_and_the_last_one_too() {
        let (first, second) = (Workspace::of(1, 1, &[10]), Workspace::of(2, 2, &[]));
        let mut workspaces = Workspaces::of(vec![first, second], 1, Some(2));
        assert_eq!(workspaces.prune().iter().map(|w| w.id).collect::<Vec<_>>(), [2]);
        // The last one is returned as any is.
        workspaces[0].layout.tiled.arranged.panes.retain(|pane| *pane != 10);
        assert_eq!(workspaces.prune().iter().map(|w| w.id).collect::<Vec<_>>(), [1]);
        assert!(workspaces.is_empty());
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (None, None));
    }
    #[test]
    fn removing_a_workspace_leaves_the_rest_their_numbers_and_ids() {
        let list: Vec<_> = (1..=3)
            .map(|i| Workspace::of(i * 10, i as usize, &[i as PaneId]))
            .collect();
        let mut workspaces = Workspaces::of(list, 30, Some(20));
        workspaces[0].layout.tiled.arranged.panes.retain(|pane| *pane != 1);
        assert_eq!(workspaces.prune().len(), 1);
        let numbered: Vec<_> = workspaces.iter().map(|w| (w.id, w.index)).collect();
        assert_eq!(numbered, vec![(20, Some(2)), (30, Some(3))]);
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(30), Some(20)));
        assert_eq!(workspaces.free(), Some(1));
    }
    #[test]
    fn removing_background_workspace_keeps_focus_and_indexes() {
        let (first, second) = (Workspace::of(1, 1, &[10]), Workspace::of(2, 2, &[]));
        let mut workspaces = Workspaces::of(vec![first, second], 1, Some(2));
        assert_eq!(workspaces.prune().len(), 1);
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].index, Some(1));
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(1), None));
    }
    /// A removed current workspace is followed by the one before it in
    /// the list, or else by the one that is first then.
    #[test]
    fn a_removed_current_workspace_is_followed_by_the_one_before_it_or_the_first() {
        let list = |ids: &[u64]| ids.iter().zip(1..).map(|(id, index)| Workspace::of(*id, index, &[])).collect::<Vec<_>>();
        let state = |w: &Workspaces| (w.current_id(), w.previous_id(), w.iter().map(|w| (w.id, w.index)).collect::<Vec<_>>());
        let mut workspaces = Workspaces::of(list(&[10, 20, 30]), 20, Some(30));
        assert_eq!(workspaces.remove(20).map(|w| w.id), Some(20));
        assert_eq!(state(&workspaces), (Some(10), Some(30), vec![(10, Some(1)), (30, Some(3))]));
        // The first has none before it: the one that is first then, which
        // was the previous one and so is that no more.
        workspaces.remove(10);
        assert_eq!(state(&workspaces), (Some(30), None, vec![(30, Some(3))]));
        // One that is not the current one leaves it, and is not the
        // previous one any more.
        let mut workspaces = Workspaces::of(list(&[10, 20]), 20, Some(10));
        workspaces.remove(10);
        assert_eq!(state(&workspaces), (Some(20), None, vec![(20, Some(2))]));
        assert!(workspaces.remove(99).is_none());
        // Going to one makes the one left the previous one.
        let mut workspaces = Workspaces::of(list(&[10, 20]), 20, None);
        assert!(workspaces.select(10) && !workspaces.select(10) && !workspaces.select(99));
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(10), Some(20)));
    }
    /// A workspace given another's number changes numbers with it, one
    /// given a free number just takes it, and nothing else moves.
    #[test]
    fn a_workspace_given_a_number_changes_numbers_with_the_one_that_has_it() {
        let list = |ids: &[u64]| ids.iter().zip(1..).map(|(id, index)| Workspace::of(*id, index, &[])).collect::<Vec<_>>();
        let numbered = |w: &Workspaces| w.iter().map(|w| (w.id, w.index.unwrap())).collect::<Vec<_>>();
        let mut workspaces = Workspaces::of(list(&[10, 20, 30, 40]), 40, Some(20));
        assert!(workspaces.swap(40, 2));
        assert_eq!(numbered(&workspaces), vec![(10, 1), (40, 2), (30, 3), (20, 4)]);
        // Which is shown, and which was before it, are as they were.
        assert_eq!((workspaces.current_id(), workspaces.previous_id()), (Some(40), Some(20)));
        // One that is not the current one, to an earlier or a later number.
        assert!(workspaces.swap(10, 3));
        assert_eq!(numbered(&workspaces), vec![(30, 1), (40, 2), (10, 3), (20, 4)]);
        // A number nothing has is taken, and the one it had is free.
        assert!(workspaces.swap(30, 9));
        assert_eq!(numbered(&workspaces), vec![(40, 2), (10, 3), (20, 4), (30, 9)]);
        assert_eq!(workspaces.free(), Some(1));
        // Its own number, one that is none of them, and one not here.
        assert!(!workspaces.swap(40, 2) && !workspaces.swap(30, SLOTS) && !workspaces.swap(99, 1));
        assert_eq!(numbered(&workspaces), vec![(40, 2), (10, 3), (20, 4), (30, 9)]);
    }
    #[test]
    fn layouts_keep_rectangles_inside_tiny_and_large_windows() {
        for layout in [
            Layout::Tile,
            Layout::TileReversed,
            Layout::Deck,
            Layout::HorizontalGrid,
            Layout::Monocle,
            Layout::Grid,
        ] {
            for count in 0..20 {
                for size in [1.0, 80.0, 1200.0] {
                    let mut w = Group::default();
                    w.layout = layout;
                    w.panes = (0..count).collect();
                    w.focused = w.panes.last().copied();
                    let b = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size, size));
                    for (_, r) in w.rectangles(b, false, &Appearance::default()) {
                        assert!(r.is_finite() && r.width() >= 0.0 && r.height() >= 0.0);
                        assert!(b.contains_rect(r));
                    }
                }
            }
        }
    }
    #[test]
    fn deck_exposes_focused_stack_and_monocle_only_focus() {
        let mut w = Group::default();
        w.panes = vec![1, 2, 3];
        w.focus(3);
        w.set_layout(Layout::Deck);
        assert_eq!(w.panes, vec![1, 3, 2]);
        let b = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        assert_eq!(
            w.rectangles(b, false, &Appearance::default())
                .iter()
                .map(|v| v.0)
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
        w.layout = Layout::Monocle;
        assert_eq!(w.rectangles(b, false, &Appearance::default())[0].0, 3);
    }
}

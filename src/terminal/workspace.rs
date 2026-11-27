//! Window-local workspaces. Layout geometry and behavior live in `layout`.
use super::layout::{Area, Arranged as _, Axis, DividerAt, DividerId, Motion, Splits};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How far a resize key moves a divider, as a fraction of the space it
/// splits, and how far it moves when nudged.
pub(super) const RESIZE_STEP: f32 = 0.05;
pub(super) const NUDGE_RESIZE_STEP: f32 = 0.01;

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
        let appearance = serde_json::from_value(fields.into()).map_err(D::Error::custom)?;
        Ok(Self {
            default_layout,
            new_roots: new_roots.into_iter().map(Into::into).collect(),
            new_depth,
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
/// A workspace as the session daemon knows it: its shells are kept there
/// under this name, with how they are laid out, to be shown again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Session {
    pub id: String,
    /// Whether the daemon has it: it was asked to make it, or it was found
    /// there. Until then the workspace is this window's alone.
    pub made: bool,
    /// The panes the daemon last said are in it.
    pub members: Vec<u32>,
    /// The panes the daemon was asked to take into it, and has not said
    /// are in it.
    pub asked: Vec<u32>,
    /// The name and the appearance the daemon was last told.
    pub name: Option<String>,
    pub appearance: String,
}
impl Session {
    /// One the daemon has, which holds `members`.
    pub fn kept(id: String, members: Vec<u32>) -> Self {
        Self { id, made: true, members, ..Self::default() }
    }
}
/// Panes arranged by a layout: which they are and in what order, the one
/// with focus, the layout and the sizes it gives them. A workspace has one
/// for its tiled panes, and each of its floats is one.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Group {
    pub panes: Vec<u64>,
    pub focused: Option<u64>,
    pub layout: Layout,
    pub main_ratio: f32,
    /// Each layout's pane sizes within its groups, by pane ID; a missing pane
    /// weighs 1.0. Kept per layout because layouts group panes differently.
    pub pane_weights: BTreeMap<Layout, BTreeMap<u64, f32>>,
}
impl Default for Group {
    fn default() -> Self {
        Self {
            panes: Vec::new(),
            focused: None,
            layout: Layout::Tile,
            main_ratio: 0.5,
            pane_weights: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Workspace {
    pub id: u64,
    pub index: usize,
    /// Its tiled panes. A workspace is used as its group wherever only the
    /// panes and their layout matter.
    #[serde(flatten)]
    pub group: Group,
    pub appearance: Option<Appearance>,
    /// What the user called it. It names the session its shells are too.
    pub name: Option<String>,
    #[serde(flatten)]
    pub floats: super::floating::Floats,
    /// What the workspace is in the session daemon, once it has told the
    /// daemon of itself.
    #[serde(skip)]
    pub session: Option<Session>,
    /// Where its shells run: every pane of it, tiled or floating, is made
    /// there, and that place's daemon keeps its session.
    #[serde(skip)]
    pub place: crate::session::Place,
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
    let taken = |name: &str| others.iter().any(|w| w.name.as_deref() == Some(name));
    if !taken(&base) {
        return Some(base);
    }
    // Room for the number in a name as long as one may be.
    let base: String = base.chars().take(NAME_LENGTH - 4).collect();
    (2..).map(|count| format!("{base} {count}")).find(|name| !taken(name))
}
impl Workspace {
    pub fn new(id: u64, index: usize) -> Self {
        Self {
            id,
            index,
            group: Group::default(),
            appearance: None,
            name: None,
            floats: Default::default(),
            session: None,
            place: Default::default(),
        }
    }
}
impl std::ops::Deref for Workspace {
    type Target = Group;
    fn deref(&self) -> &Group {
        &self.group
    }
}
impl std::ops::DerefMut for Workspace {
    fn deref_mut(&mut self) -> &mut Group {
        &mut self.group
    }
}
impl Group {
    pub fn focus(&mut self, id: u64) {
        self.focused = Some(id);
        self.reveal();
    }
    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.reveal();
    }
    /// Lets the layout reorder panes so the focused one is on screen, after
    /// focus, layout, or pane order changes.
    fn reveal(&mut self) {
        if self.panes.len() >= 2 {
            self.layout.arrange().reveal(self);
        }
    }
    pub fn remove(&mut self, id: u64) {
        let position = self.panes.iter().position(|p| *p == id).unwrap_or(0);
        self.panes.retain(|p| *p != id);
        for weights in self.pane_weights.values_mut() {
            weights.remove(&id);
        }
        if self.focused == Some(id) {
            self.focused = self
                .panes
                .get(position.min(self.panes.len().saturating_sub(1)))
                .copied();
        }
        self.reveal();
    }
    /// The current layout's pane weights.
    pub(super) fn weights(&self) -> &BTreeMap<u64, f32> {
        static EMPTY: BTreeMap<u64, f32> = BTreeMap::new();
        self.pane_weights.get(&self.layout).unwrap_or(&EMPTY)
    }
    pub(super) fn weights_mut(&mut self) -> &mut BTreeMap<u64, f32> {
        self.pane_weights.entry(self.layout).or_default()
    }
    fn focused_index(&self) -> Option<usize> {
        self.panes.iter().position(|id| Some(*id) == self.focused)
    }
    /// Where each visible pane goes, as decided by the layout. A single pane
    /// fills the area in every layout.
    pub fn rectangles(&self, bounds: egui::Rect, style: &Appearance) -> Vec<(u64, egui::Rect)> {
        if self.panes.is_empty() {
            return Vec::new();
        }
        let area = Area::new(bounds, style, self.panes.len());
        if let [only] = self.panes[..] {
            return vec![(only, area.rect)];
        }
        self.layout.arrange().rectangles(self, &area)
    }
    /// The dividers the mouse can move, in screen order.
    pub(super) fn dividers(&self, bounds: egui::Rect, style: &Appearance) -> Vec<DividerAt> {
        let Some(splits) = self.splits() else {
            return Vec::new();
        };
        let area = Area::new(bounds, style, self.panes.len());
        splits.dividers(self, &area, &self.rectangles(bounds, style))
    }
    /// Moves a divider so its center is at `to` along its axis, as far as
    /// minimum sizes allow. Does nothing if the divider no longer exists.
    pub(super) fn move_divider(
        &mut self,
        bounds: egui::Rect,
        style: &Appearance,
        id: DividerId,
        to: f32,
    ) {
        let Some(splits) = self.splits() else {
            return;
        };
        let area = Area::new(bounds, style, self.panes.len());
        let rects = self.rectangles(bounds, style);
        splits.move_divider(self, &area, &rects, id, to);
    }
    fn splits(&self) -> Option<Splits> {
        if self.panes.len() < 2 {
            return None;
        }
        self.layout.arrange().splits(self)
    }
    /// Moves a divider on the focused pane's edge one step, `forward` meaning
    /// right or down: its left or top one, or with `far` its right or bottom
    /// one. A pane with a divider on only one side moves that one either way.
    /// The step is `RESIZE_STEP`, or with `nudge` the much smaller
    /// `NUDGE_RESIZE_STEP`.
    pub fn resize_by(&mut self, horizontal: bool, far: bool, forward: bool, nudge: bool) {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return;
        };
        let axis = if horizontal { Axis::X } else { Axis::Y };
        let step = if nudge {
            NUDGE_RESIZE_STEP
        } else {
            RESIZE_STEP
        };
        let step = if forward { step } else { -step };
        self.layout.arrange().resize(self, index, axis, far, step);
    }
    /// Moves focus, or with `moving` moves the focused pane. `rects` are this
    /// workspace's current rectangles. Returns whether anything changed.
    pub(super) fn navigate(
        &mut self,
        motion: Motion,
        moving: bool,
        rects: &[(u64, egui::Rect)],
    ) -> bool {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return false;
        };
        let arrange = self.layout.arrange();
        if !moving {
            return arrange.focus(self, index, motion, rects);
        }
        let moved = arrange.move_pane(self, index, motion, rects);
        self.reveal();
        moved
    }
    /// Which ways the move keys can move the focused pane, given this
    /// workspace's current `rects`: left, right, up and down.
    pub(super) fn move_sides(&self, rects: &[(u64, egui::Rect)]) -> [bool; 4] {
        [Motion::Left, Motion::Right, Motion::Up, Motion::Down]
            .map(|motion| self.clone().navigate(motion, true, rects))
    }
    /// Moves the focused pane as far as it goes toward `motion`, laid out in
    /// `bounds` with `style`: in Monocle to the start or end of the stack, in
    /// Deck one step as `navigate` does, and otherwise swap after swap until
    /// nothing lies further that way. Returns whether anything changed.
    pub(super) fn move_far(
        &mut self,
        motion: Motion,
        bounds: egui::Rect,
        style: &Appearance,
    ) -> bool {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return false;
        };
        match self.layout {
            Layout::Monocle => {
                let id = self.panes.remove(index);
                let to = if motion.backwards() {
                    0
                } else {
                    self.panes.len()
                };
                self.panes.insert(to, id);
                return to != index;
            }
            Layout::Deck => {
                let rects = self.rectangles(bounds, style);
                return self.navigate(motion, true, &rects);
            }
            _ => {}
        }
        let mut moved = false;
        // Each swap goes strictly further, so there are at most n - 1.
        for _ in 1..self.panes.len() {
            let rects = self.rectangles(bounds, style);
            if !self.navigate(motion, true, &rects) {
                break;
            }
            moved = true;
        }
        moved
    }
    /// The focused pane's number for the status bar, or 0 without focus.
    pub fn pane_number(&self) -> usize {
        self.focused_index()
            .map_or(0, |index| self.layout.arrange().pane_number(self, index))
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CreateOptions {
    pub index: Option<usize>,
    /// `None` uses the configured `workspaces.default_layout`.
    pub layout: Option<Layout>,
    /// Where the first shell starts. `None` is where the active pane is.
    pub cwd: Option<String>,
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
        let (cwd, there) = match place {
            crate::session::Place::Here => (Some(folder), None),
            crate::session::Place::Remote(_) => (None, Some(folder)),
        };
        Self { cwd, there, place: Some(place), ..Default::default() }
    }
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
    pub fn spawn(&self) -> super::pane::SpawnOptions {
        super::pane::SpawnOptions {
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            ..Default::default()
        }
    }
}

/// Numbers workspaces 1…n in their current order, closing gaps left by
/// removed ones, like tmux's `renumber-windows`. IDs do not change.
pub(super) fn renumber(workspaces: &mut [Workspace]) {
    workspaces.sort_by_key(|w| w.index);
    for (index, w) in (1..).zip(workspaces.iter_mut()) {
        w.index = index;
    }
}

/// Removes workspaces without tiled panes, renumbers the rest, and returns
/// the floats they owned, which close with them. Keep the final empty
/// workspace as a teardown sentinel until the host closes the native window;
/// callbacks in the current frame may still inspect it.
#[must_use = "floats of removed workspaces must be closed"]
pub(super) fn prune_empty(
    workspaces: &mut Vec<Workspace>,
    current: &mut u64,
    previous: &mut u64,
) -> Vec<u64> {
    let sentinel = workspaces.iter().all(|w| w.panes.is_empty());
    let orphaned = workspaces
        .iter()
        .filter(|w| w.panes.is_empty() && !(sentinel && w.id == *current))
        .flat_map(|w| w.floats.ids().to_vec())
        .collect();
    if sentinel {
        workspaces.retain(|w| w.id == *current);
        renumber(workspaces);
        *previous = *current;
        return orphaned;
    }
    let old_index = workspaces
        .iter()
        .find(|w| w.id == *current)
        .map_or(1, |w| w.index);
    workspaces.retain(|w| !w.panes.is_empty());
    if !workspaces.iter().any(|w| w.id == *current) {
        *current = workspaces
            .iter()
            .find(|w| w.id == *previous)
            .or_else(|| workspaces.iter().find(|w| w.index >= old_index))
            .unwrap_or_else(|| workspaces.last().unwrap())
            .id;
    }
    if !workspaces.iter().any(|w| w.id == *previous) {
        *previous = *current;
    }
    renumber(workspaces);
    orphaned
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
    Remove(u64),
    SetLayout(u64, Layout),
    CreatePane(CreatePaneOptions),
    MovePane(u64, u64),
    /// Moves a float to another workspace and makes it that workspace's
    /// visible float.
    MoveFloat(u64, u64),
    /// Moves a tiled pane into a new window.
    MovePaneToNewWindow(u64),
    /// Moves a float into a new window as its tiled pane.
    MoveFloatToNewWindow(u64),
    ClosePane(u64),
    FocusPane(u64),
    /// Runs `FocusLeft`/`Right`/`Up`/`Down`, as the key bindings do.
    FocusDirection(Direction),
    /// Runs `MoveLeft`/`Right`/`Up`/`Down`, as the key bindings do.
    MovePaneDirection(Direction),
    ListPanes,
    Appearance(Appearance),
    SetAppearance(u64, Appearance),
    MainRatio(u64, f32),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::layout::Deck;
    #[test]
    fn a_workspace_started_in_a_chosen_folder_is_of_its_place() {
        use crate::session::Place;
        // Of the place whose folder it is, whatever place the current
        // workspace is in.
        let chosen = CreateOptions::in_folder(Place::Here, "C:/src/project".into());
        assert_eq!((chosen.cwd.as_deref(), chosen.there), (Some("C:/src/project"), None));
        assert_eq!(chosen.place, Some(Place::Here));
        // A remote's folder is said apart, as the remote's, and not as a
        // directory of this machine.
        let vm = Place::Remote("vm".into());
        let chosen = CreateOptions::in_folder(vm.clone(), "C:/src/project".into());
        assert_eq!((chosen.cwd, chosen.there.as_deref()), (None, Some("C:/src/project")));
        assert_eq!(chosen.place, Some(vm));
    }
    #[test]
    fn a_workspace_is_called_after_its_directory_and_counted_from_the_second() {
        let mut others = Vec::new();
        for (id, expected) in [(1, "nterm"), (2, "nterm 2"), (3, "nterm 3")] {
            let name = named_after(r"C:\src\nterm", &others);
            assert_eq!(name.as_deref(), Some(expected));
            let mut w = Workspace::new(id, id as usize);
            w.name = name;
            others.push(w);
        }
        // A number given up is used again.
        others.remove(1);
        assert_eq!(named_after("C:/src/nterm/", &others).as_deref(), Some("nterm 2"));
        assert_eq!(named_after("/home/me/notes", &others).as_deref(), Some("notes"));
        assert_eq!(named_after(r"C:\", &others).as_deref(), Some("C:"));
        assert_eq!(named_after("/", &others), None);
    }
    fn panes(layout: Layout, focused: u64) -> Workspace {
        let mut w = Workspace::new(1, 1);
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
        let sides = |w: &Workspace| w.move_sides(&w.rectangles(screen(), &style));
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
    fn resizing_moves_the_main_divider_in_each_layout() {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        for layout in [
            Layout::Tile,
            Layout::TileReversed,
            Layout::Deck,
            Layout::Grid,
            Layout::HorizontalGrid,
        ] {
            let mut w = Workspace::new(1, 1);
            w.layout = layout;
            w.panes = vec![1, 2, 3, 4];
            w.focus(2);
            let style = Appearance::default();
            let before = w.rectangles(bounds, &style);
            let horizontal = layout != Layout::HorizontalGrid;
            let edge = |rows: &Vec<(u64, egui::Rect)>| {
                if horizontal {
                    rows.iter()
                        .map(|(_, r)| r.right())
                        .filter(|x| *x < bounds.right() - style.outer_gap - 1.0)
                        .fold(f32::INFINITY, f32::min)
                } else {
                    rows[0].1.bottom()
                }
            };
            w.resize_by(horizontal, false, true, false);
            assert!(
                edge(&w.rectangles(bounds, &style)) > edge(&before),
                "{layout:?}"
            );
            w.resize_by(horizontal, false, false, false);
            assert!((edge(&w.rectangles(bounds, &style)) - edge(&before)).abs() < 0.01);
            assert_eq!(w.focused, Some(2));
        }
    }

    #[test]
    fn individual_resize_is_local_and_keeps_gaps_and_minimum_sizes() {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let style = Appearance::default();
        for layout in [
            Layout::Tile,
            Layout::TileReversed,
            Layout::Grid,
            Layout::HorizontalGrid,
        ] {
            let mut w = Workspace::new(1, 1);
            w.layout = layout;
            w.panes = vec![1, 2, 3, 4, 5, 6];
            w.focus(5);
            let before = w.rectangles(bounds, &style);
            let horizontal = layout == Layout::HorizontalGrid;
            w.resize_by(horizontal, false, true, false);
            let after = w.rectangles(bounds, &style);
            let pane =
                |rects: &[(u64, egui::Rect)], id| rects.iter().find(|(i, _)| *i == id).unwrap().1;
            assert_eq!(
                pane(&before, 1),
                pane(&after, 1),
                "unrelated pane changed: {layout:?}"
            );
            assert_ne!(
                pane(&before, 5),
                pane(&after, 5),
                "focused pane unchanged: {layout:?}"
            );
            let saved = w.pane_weights.clone();
            w.focus(1);
            w.focus(5);
            assert_eq!(saved, w.pane_weights);
            for _ in 0..100 {
                w.resize_by(horizontal, false, true, false);
            }
            for _ in 0..100 {
                w.resize_by(!horizontal, false, false, false);
            }
            let rects = w.rectangles(bounds, &style);
            for (i, (_, r)) in rects.iter().enumerate() {
                assert!(
                    r.width() >= 47.99 && r.height() >= 47.99,
                    "{layout:?}: {r:?}"
                );
                assert!(bounds.contains_rect(*r));
                for (_, other) in &rects[i + 1..] {
                    assert!(!r.intersects(*other));
                }
            }
            w.remove(5);
            assert!(!w.weights().contains_key(&5));
        }
    }

    #[test]
    fn plain_keys_move_the_top_divider_and_far_keys_the_bottom_one() {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let style = Appearance::default();
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1, 2, 3, 4];
        w.focus(3);
        let middle = |w: &Workspace| w.rectangles(bounds, &style)[2].1;
        let before = middle(&w);
        // Plain keys move the top edge either way; the bottom one stays.
        w.resize_by(false, false, false, false);
        let up = middle(&w);
        assert!(up.top() < before.top());
        assert!((up.bottom() - before.bottom()).abs() < 0.01);
        w.resize_by(false, false, true, false);
        w.resize_by(false, false, true, false);
        let down = middle(&w);
        assert!(down.top() > before.top());
        assert!((down.bottom() - before.bottom()).abs() < 0.01);
        // Far keys move the bottom edge; the top one stays.
        w.resize_by(false, true, true, false);
        let far = middle(&w);
        assert!(far.bottom() > before.bottom());
        assert!((far.top() - down.top()).abs() < 0.01);
        w.resize_by(false, true, false, false);
        w.resize_by(false, true, false, false);
        assert!(middle(&w).bottom() < before.bottom());
        // The last pane has only a divider above, which both move.
        w.focus(4);
        let last = |w: &Workspace| w.rectangles(bounds, &style)[3].1.top();
        let top = last(&w);
        w.resize_by(false, true, false, false);
        assert!(last(&w) < top);
    }

    #[test]
    fn pane_sizes_are_kept_per_layout() {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let style = Appearance::default();
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1, 2, 3, 4];
        w.focus(2);
        w.resize_by(false, false, true, false);
        let tile = w.rectangles(bounds, &style);
        // Grid starts at equal sizes, and its own resizing leaves tile alone.
        w.set_layout(Layout::Grid);
        assert!(w.weights().is_empty());
        w.resize_by(false, false, false, false);
        w.set_layout(Layout::Monocle);
        w.set_layout(Layout::Tile);
        assert_eq!(w.rectangles(bounds, &style), tile);
        let json = serde_json::to_value(&w).unwrap();
        assert!(json["pane_weights"]["tile"].is_object());
        w.remove(2);
        assert!(w.pane_weights.values().all(|m| !m.contains_key(&2)));
    }
    #[test]
    fn singleton_and_monocle_resize_are_noops() {
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1];
        w.focus(1);
        w.resize_by(true, false, true, false);
        w.resize_by(false, false, true, false);
        w.layout = Layout::Monocle;
        w.panes.push(2);
        w.resize_by(true, false, true, false);
        w.resize_by(false, false, true, false);
        assert_eq!(w.main_ratio, 0.5);
        assert!(w.pane_weights.is_empty());
    }
    #[test]
    fn horizontal_grid_displays_every_pane_in_two_rows() {
        let mut w = Workspace::new(1, 1);
        w.layout = Layout::HorizontalGrid;
        w.panes = vec![1, 2, 3, 4, 5];
        w.focus(5);
        let bounds = egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(800.0, 600.0));
        let rects = w.rectangles(bounds, &Appearance::default());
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
        let mut w = Workspace::new(1, 1);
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
            let mut w = Workspace::new(1, 1);
            w.layout = Layout::Deck;
            w.panes = vec![1, 2, 3, 4];
            w.focus(1);
            Deck::cycle(&mut w, forward);
            assert_eq!(w.panes, expected);
            assert_eq!(w.focused, Some(expected[0]));
        }
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1, 2];
        w.focus(2);
        Deck::cycle(&mut w, true);
        Deck::cycle(&mut w, false);
        assert_eq!(w.panes, vec![1, 2]);
        assert_eq!(w.focused, Some(2));
    }
    #[test]
    fn closing_last_pane_removes_workspace_and_restores_last_used() {
        let mut first = Workspace::new(1, 1);
        first.panes = vec![10];
        first.focus(10);
        let mut second = Workspace::new(2, 2);
        second.panes = vec![20, 21];
        second.focus(20);
        let mut workspaces = vec![first, second];
        let mut current = 2;
        let mut previous = 1;
        workspaces[1].remove(20);
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        assert_eq!(workspaces.len(), 2);
        assert_eq!(current, 2);
        workspaces[1].remove(21);
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        assert_eq!(workspaces.len(), 1);
        assert_eq!(current, 1);
        assert_eq!(previous, 1);
        workspaces[0].remove(10);
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        assert!(workspaces.iter().all(|w| w.panes.is_empty()));
        assert_eq!(workspaces[0].id, current);
    }
    #[test]
    fn pruned_workspaces_return_their_floats_except_the_sentinel() {
        let mut first = Workspace::new(1, 1);
        first.panes = vec![10];
        first.floats.add(100);
        let mut second = Workspace::new(2, 2);
        second.floats.add(200);
        second.floats.add(201);
        let mut workspaces = vec![first, second];
        let (mut current, mut previous) = (1, 2);
        assert_eq!(
            prune_empty(&mut workspaces, &mut current, &mut previous),
            vec![200, 201]
        );
        workspaces[0].remove(10);
        // The window is closing; its last workspace keeps its floats for teardown.
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        assert_eq!(workspaces[0].floats.ids(), &[100]);
    }
    #[test]
    fn moving_visible_float_shows_next_and_shows_it_in_destination() {
        let mut source = Workspace::new(1, 1);
        source.floats.add(100);
        source.floats.add(101);
        let mut shown = Workspace::new(2, 2);
        shown.floats.add(200);
        let mut hidden = Workspace::new(3, 3);
        hidden.floats.add(300);
        hidden.floats.hide();
        // The same steps as `Request::MoveFloat`.
        source.floats.remove(101);
        shown.floats.add(101);
        assert_eq!(source.floats.visible(), Some(100));
        assert_eq!(shown.floats.visible(), Some(101));
        source.floats.remove(100);
        hidden.floats.add(100);
        assert_eq!(source.floats.visible(), None);
        assert_eq!(hidden.floats.visible(), Some(100));
    }
    #[test]
    fn removing_a_workspace_renumbers_the_rest_and_keeps_ids() {
        let mut workspaces: Vec<_> = (1..=3)
            .map(|i| {
                let mut w = Workspace::new(i * 10, i as usize);
                w.panes = vec![i];
                w
            })
            .collect();
        let (mut current, mut previous) = (30, 20);
        workspaces[0].remove(1);
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        let numbered: Vec<_> = workspaces.iter().map(|w| (w.id, w.index)).collect();
        assert_eq!(numbered, vec![(20, 1), (30, 2)]);
        assert_eq!((current, previous), (30, 20));
    }
    #[test]
    fn removing_background_workspace_keeps_focus_and_indexes() {
        let mut first = Workspace::new(1, 1);
        first.panes = vec![10];
        let second = Workspace::new(2, 7);
        let mut workspaces = vec![first, second];
        let mut current = 1;
        let mut previous = 2;
        assert!(prune_empty(&mut workspaces, &mut current, &mut previous).is_empty());
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].index, 1);
        assert_eq!((current, previous), (1, 1));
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
                    let mut w = Workspace::new(1, 1);
                    w.layout = layout;
                    w.panes = (0..count).collect();
                    w.focused = w.panes.last().copied();
                    let b = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size, size));
                    for (_, r) in w.rectangles(b, &Appearance::default()) {
                        assert!(r.is_finite() && r.width() >= 0.0 && r.height() >= 0.0);
                        assert!(b.contains_rect(r));
                    }
                }
            }
        }
    }
    #[test]
    fn removing_focus_selects_a_neighbor_without_reordering() {
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1, 2, 3];
        w.focused = Some(2);
        w.remove(2);
        assert_eq!(w.panes, vec![1, 3]);
        assert_eq!(w.focused, Some(3));
    }
    #[test]
    fn deck_exposes_focused_stack_and_monocle_only_focus() {
        let mut w = Workspace::new(1, 1);
        w.panes = vec![1, 2, 3];
        w.focus(3);
        w.set_layout(Layout::Deck);
        assert_eq!(w.panes, vec![1, 3, 2]);
        let b = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        assert_eq!(
            w.rectangles(b, &Appearance::default())
                .iter()
                .map(|v| v.0)
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
        w.layout = Layout::Monocle;
        assert_eq!(w.rectangles(b, &Appearance::default())[0].0, 3);
    }
}

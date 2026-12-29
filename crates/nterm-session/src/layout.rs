//! How a workspace lays out its panes: what the session daemon keeps of a
//! workspace, and what a UI draws it from. Panes are known here by the
//! daemon's numbers for them.

use crate::protocol::PaneId;
use serde::{Deserialize, Serialize};

/// How a group of panes is arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Tile,
    Monocle,
    Deck,
    Grid,
    TileReversed,
    #[serde(alias = "horizontal_deck")]
    HorizontalGrid,
}

impl Mode {
    /// The few letters a status bar calls it by.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Tile => "T",
            Self::TileReversed => "RT",
            Self::Monocle => "M",
            Self::Deck => "D",
            Self::HorizontalGrid => "HQ",
            Self::Grid => "Q",
        }
    }
}

/// Where a UI shows a workspace, and how its terminals fit cells into a
/// pane: with it the daemon that keeps the workspace knows the size of each
/// pane's shell, and starts one it adds at the size it will be drawn at.
/// Rectangles and gaps are in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub cells: crate::arrange::Cells,
    /// The space the tiled panes are laid out in, and the gaps around them
    /// and between them when there are several.
    pub bounds: crate::arrange::Rect,
    pub outer_gap: f32,
    pub inner_gap: f32,
    /// The space a float is shown in.
    pub float: crate::arrange::Rect,
}
/// Where a group of `panes` panes is laid out in `rect`: a float's, or the
/// tiled panes, of a workspace whose gaps are `outer_gap` around its tiled
/// panes and `inner_gap` between panes. One pane has the whole space,
/// tiled or a float's; a float's several panes keep a gap from its frame,
/// which is around them all. The daemon sizes shells by this and a window
/// draws by it.
pub fn within(rect: crate::arrange::Rect, float: bool, panes: usize, outer_gap: f32, inner_gap: f32) -> crate::arrange::Within {
    let outer_gap = match (float, panes) {
        (_, 1) => 0.0,
        (true, _) => inner_gap,
        (false, _) => outer_gap,
    };
    let inner_gap = if !float && panes == 1 { 0.0 } else { inner_gap };
    crate::arrange::Within {
        left: rect.left,
        top: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
        outer_gap,
        inner_gap,
    }
}
impl Space {
    /// Where a group of `panes` panes is laid out in it: see `within`.
    pub fn within(&self, float: bool, panes: usize) -> crate::arrange::Within {
        within(if float { self.float } else { self.bounds }, float, panes, self.outer_gap, self.inner_gap)
    }

    /// Whether a shell can be started by it: see `Cells::sound`.
    pub fn sound(&self) -> bool {
        let fits = |rect: crate::arrange::Rect| {
            [rect.left, rect.top, rect.right, rect.bottom].iter().all(|side| side.is_finite() && side.abs() <= 65536.0)
        };
        self.cells.sound() && fits(self.bounds) && fits(self.float) && (0.0..=1024.0).contains(&self.outer_gap) && (0.0..=1024.0).contains(&self.inner_gap)
    }
}

/// What a group of a workspace is known by: its tiled panes, or one of its
/// floats. The daemon that keeps the workspace gives each a number, as it
/// does a pane, and none of its groups ever has another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(pub u32);

impl std::fmt::Display for GroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A group of a workspace: its panes as they are arranged, and what it is
/// known by for as long as it is there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub arranged: crate::arrange::Group,
}

/// One workspace: its tiled panes, and its floats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    /// The tiled panes. It has none only in a workspace with no pane at
    /// all.
    pub tiled: Group,
    /// The floats, each with a pane, in the order they last showed: the
    /// one that shows, or that did last, is the last. The order they were
    /// made in is that of their `id`s.
    pub floats: Vec<Group>,
    /// The float that shows.
    pub visible: Option<GroupId>,
    /// What the user called the workspace.
    pub name: Option<String>,
    /// How a UI draws the workspace's frames and gaps, which only UIs read.
    pub appearance: Option<serde_json::Value>,
}

/// What a pane of a workspace being made is started with: see
/// `Change::Make`, and `Change::AddFloat` for what each of them means.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Start {
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub beside: Option<PaneId>,
}

/// A change to a workspace's layout that the daemon makes when asked: see
/// `Control::LayoutChange`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    /// A float of one new pane, which shows.
    ///
    /// What a new pane runs is the same for every change that adds one,
    /// this, `AddPane` and `Make`: the line `command`; or with none or an
    /// empty one, what the UI that asks said its shells run, in
    /// `Control::Hello`; or with that empty too, the machine's own shell.
    ///
    /// And so is where its shell starts: in `cwd`, when one is named; or
    /// else in the folder the shell of pane `beside` is in, when a pane
    /// is named and its folder is known; or else where the UI that asks
    /// said its shells start, in `Control::Hello`; or else in the home
    /// folder. A `cwd` is a whole path, or one from `~`, the home folder
    /// there: one that is not, or is no folder there, is refused, and no
    /// pane is added. A folder come to in one of the other ways that is
    /// not there is passed over for the next of them.
    AddFloat {
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
    },
    /// A new pane in group `group`: the tiled panes, or a float. What it
    /// runs and where are as `AddFloat` says. It goes after `after`, or
    /// last when `after` is not in the group, and has focus in its group
    /// if `focus` or nothing there has. One that has focus in a deck is
    /// the first there instead. Refused when the workspace has no such
    /// group any more.
    AddPane {
        command: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
        group: GroupId,
        #[serde(default)]
        after: Option<PaneId>,
        #[serde(default)]
        focus: bool,
    },
    /// A pane goes from the workspace, and its shell is ended. Focus in
    /// its group goes to the pane that takes its place. A float goes with
    /// its last pane; in a workspace left with floats and no tiled pane,
    /// one of the floats is the tiled panes from then on, known by what
    /// it was known by: see `Workspace::remove`.
    Close { pane: PaneId },
    /// The workspace is made, with a new tiled pane for each of `panes`,
    /// in their order: there was none of its name. The first has focus.
    /// What each runs and where are as `AddFloat` says. The workspace is
    /// arranged by `mode`, and called and drawn as said. The asker shows
    /// it, in `space`: each pane starts at the size it has there, among
    /// the others. With no pane named, or more than a daemon starts at
    /// once, which it says, there is no workspace. It is there with
    /// every pane from when it is asked for, each of them starting: see
    /// `PaneInfo::starting`. Their shells are started after, and a pane
    /// whose folder is not there or whose shell does not start stays,
    /// and says why, until it is closed: see `PaneInfo::failed`. So with
    /// the pane `AddPane` or `AddFloat` adds.
    Make {
        panes: Vec<Start>,
        #[serde(default)]
        mode: Mode,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        appearance: Option<serde_json::Value>,
        space: Space,
    },
    /// What the user calls the workspace.
    SetName {
        #[serde(default)]
        name: Option<String>,
    },
    /// How a UI draws the workspace, which only UIs read.
    SetAppearance {
        #[serde(default)]
        appearance: Option<serde_json::Value>,
    },
    /// Tiled `pane` is a float of its own, which shows. Refused for the
    /// only tiled pane: a workspace needs one.
    Float { pane: PaneId },
    /// `pane` goes from its float to the tiled panes, after the one with
    /// focus, or in a deck to the first place, and has focus. No float
    /// shows.
    Tile { pane: PaneId },
    /// Focus in its group goes to `pane`, which is in the workspace. The
    /// float of one in a float shows.
    Focus { pane: PaneId },
    /// One thing a user does to a group of panes, which the daemon does to
    /// it: see `arrange::Act`. `group` is the group: the tiled panes, or a
    /// float. Refused when the workspace has no such group any more.
    Act {
        group: GroupId,
        act: crate::arrange::Act,
    },
    /// The float that shows: `float`, or none. Refused for a group that
    /// is not a float of the workspace: one that is gone, or its tiled
    /// panes.
    ShowFloat {
        #[serde(default)]
        float: Option<GroupId>,
    },
    /// The asker shows the workspace, which nothing showed: see
    /// `Control::LayoutChange`. Its layout is not changed. Refused when a
    /// UI shows it already, the asker too. It is shown in `space`, where
    /// its panes have their sizes from then on: one that is refused
    /// changes no size.
    Show { space: Space },
    /// The asker shows the workspace no more: nothing does, and it waits
    /// with its shells running. Its layout is not changed.
    Leave,
    /// A change from a newer version.
    #[serde(other)]
    Unknown,
}

impl Workspace {
    /// A workspace of one tiled pane, `pane`, whose tiled panes are group
    /// `tiled` and arranged by `mode`.
    pub fn new(tiled: GroupId, pane: PaneId, mode: Mode) -> Self {
        let arranged = crate::arrange::Group { panes: vec![pane], focused: Some(pane), layout: mode };
        Self { tiled: Group { id: tiled, arranged }, floats: Vec::new(), visible: None, name: None, appearance: None }
    }

    /// Every group, the tiled panes first.
    fn groups(&self) -> impl Iterator<Item = &Group> {
        std::iter::once(&self.tiled).chain(&self.floats)
    }

    /// The floats in the order they were made, which is that of what they
    /// are known by: they are kept in the order they last showed.
    pub fn made_first(&self) -> Vec<&Group> {
        let mut made: Vec<_> = self.floats.iter().collect();
        made.sort_by_key(|float| float.id);
        made
    }

    /// The float that shows, when the workspace is the one shown.
    pub fn visible_float(&self) -> Option<&Group> {
        self.floats.iter().find(|float| Some(float.id) == self.visible)
    }

    /// The float that shows, or with none showing the one that did last:
    /// the one a toggle shows, and what is done to no float in particular
    /// is done to.
    pub fn shown_last(&self) -> Option<GroupId> {
        self.floats.last().map(|float| float.id)
    }

    /// Every pane the workspace holds, tiled and floating.
    pub fn members(&self) -> Vec<PaneId> {
        self.groups().flat_map(|group| group.arranged.panes.iter().copied()).collect()
    }

    /// Whether `pane` is one of the workspace's, tiled or a float's.
    pub fn contains(&self, pane: PaneId) -> bool {
        self.groups().any(|group| group.arranged.panes.contains(&pane))
    }

    /// Whether the workspace has no pane at all, tiled or a float's.
    pub fn is_empty(&self) -> bool {
        self.tiled.arranged.panes.is_empty() && self.floats.is_empty()
    }

    /// Whether it is as a workspace is, and what is wrong with it if not.
    /// Every change the daemon makes leaves it so.
    pub fn check(&self) -> Result<(), String> {
        let mut ids = std::collections::BTreeSet::new();
        let mut panes = std::collections::BTreeSet::new();
        for group in self.groups() {
            let (id, arranged) = (group.id, &group.arranged);
            if !ids.insert(id) {
                return Err(format!("two groups are {id}"));
            }
            if let Some(pane) = arranged.panes.iter().find(|pane| !panes.insert(**pane)) {
                return Err(format!("pane {pane} is in two groups, or twice in one"));
            }
            match arranged.focused {
                Some(pane) if !arranged.panes.contains(&pane) => {
                    return Err(format!("group {id} has focus on pane {pane}, which is not in it"));
                }
                None if !arranged.panes.is_empty() => return Err(format!("group {id} has panes and no focus")),
                _ => {}
            }
        }
        if let Some(float) = self.floats.iter().find(|float| float.arranged.panes.is_empty()) {
            return Err(format!("float {} has no pane", float.id));
        }
        if self.tiled.arranged.panes.is_empty() && !self.floats.is_empty() {
            return Err("there are floats and no tiled pane".into());
        }
        match self.visible {
            Some(id) if !self.floats.iter().any(|float| float.id == id) => Err(format!("group {id} shows and is no float")),
            // The one that shows is the one that showed last.
            Some(id) if self.floats.last().map(|float| float.id) != Some(id) => {
                Err(format!("float {id} shows and is not the last of the floats"))
            }
            _ => Ok(()),
        }
    }

    /// A float of `pane` alone, which shows. It is group `id`, which no
    /// group of the daemon's was before.
    pub fn add_float(&mut self, pane: PaneId, id: GroupId) {
        let arranged = crate::arrange::Group { panes: vec![pane], focused: Some(pane), layout: Mode::default() };
        self.floats.push(Group { id, arranged });
        self.visible = Some(id);
    }

    /// Put new pane `pane` in group `group`: see `Change::AddPane`.
    pub fn add_pane(&mut self, pane: PaneId, group: GroupId, after: Option<PaneId>, focus: bool) -> Result<(), String> {
        self.group_mut(group)?.arranged.add(pane, after, focus);
        Ok(())
    }

    /// Take `pane` out of the workspace. Focus in its group goes to the
    /// pane that takes its place, or the last. A float goes with its last
    /// pane, and if it was the one that showed, the float that showed
    /// last before it shows. When that leaves floats and no tiled pane,
    /// the float that shows, or else the first made, is the tiled panes:
    /// see `settle`. False when the workspace has no such pane.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        let found = self.take(pane);
        self.settle();
        found
    }

    /// Take `pane` out of its group, and its float with it when it is the
    /// last there: the float that showed last of those left shows then, if
    /// the one that went did. False when the workspace has no such pane.
    fn take(&mut self, pane: PaneId) -> bool {
        let take = |arranged: &mut crate::arrange::Group| {
            let Some(at) = arranged.panes.iter().position(|inside| *inside == pane) else { return false };
            arranged.panes.remove(at);
            if arranged.focused == Some(pane) {
                arranged.focused = arranged.panes.get(at.min(arranged.panes.len().saturating_sub(1))).copied();
            }
            true
        };
        if take(&mut self.tiled.arranged) {
            return true;
        }
        let Some(index) = self.floats.iter_mut().position(|float| take(&mut float.arranged)) else { return false };
        if self.floats[index].arranged.panes.is_empty() {
            let gone = self.floats.remove(index);
            if self.visible == Some(gone.id) {
                self.visible = self.shown_last();
            }
        }
        true
    }

    /// In a workspace with floats and no tiled pane, the float that shows,
    /// or else the first made, is the tiled panes from then on: the group
    /// it was, with its panes, its focus and its arrangement. No float
    /// shows.
    fn settle(&mut self) {
        if !self.tiled.arranged.panes.is_empty() {
            return;
        }
        let chosen = self.visible.or_else(|| self.made_first().first().map(|float| float.id));
        if let Some(at) = self.floats.iter().position(|float| Some(float.id) == chosen) {
            self.tiled = self.floats.remove(at);
            self.visible = None;
        }
    }

    /// Float `id` shows, and is the one that showed last. False when the
    /// workspace has no such float.
    fn show(&mut self, id: GroupId) -> bool {
        let Some(at) = self.floats.iter().position(|float| float.id == id) else { return false };
        let float = self.floats.remove(at);
        self.floats.push(float);
        self.visible = Some(id);
        true
    }

    /// Whether tiled `pane` may be made a float: it is a tiled pane of
    /// the workspace, and not its last one. Says why not.
    pub fn may_float(&self, pane: PaneId) -> Result<(), String> {
        if !self.tiled.arranged.panes.contains(&pane) {
            return Err(format!("the workspace has no tiled pane {pane}"));
        }
        if self.tiled.arranged.panes.len() == 1 {
            return Err("a workspace needs at least one tiled pane".into());
        }
        Ok(())
    }

    /// Make tiled `pane` a float: see `Change::Float`. `new_group` gives
    /// what the float is known by, and is not asked when it is refused.
    pub fn float(&mut self, pane: PaneId, new_group: impl FnOnce() -> GroupId) -> Result<(), String> {
        self.may_float(pane)?;
        self.take(pane);
        self.add_float(pane, new_group());
        Ok(())
    }

    /// Make `pane` of a float a tiled pane: see `Change::Tile`.
    pub fn tile(&mut self, pane: PaneId) -> Result<(), String> {
        if !self.floats.iter().any(|float| float.arranged.panes.contains(&pane)) {
            return Err(format!("the workspace has no floating pane {pane}"));
        }
        self.take(pane);
        self.visible = None;
        let tiled = &mut self.tiled.arranged;
        tiled.add(pane, tiled.focused, true);
        Ok(())
    }

    /// Give `pane` focus in its group, which shows it, and show its group
    /// if that is a float. False when the workspace has no such pane.
    pub fn focus(&mut self, pane: PaneId) -> bool {
        if self.tiled.arranged.panes.contains(&pane) {
            self.tiled.arranged.focus(pane);
            return true;
        }
        let Some(float) = self.floats.iter_mut().find(|float| float.arranged.panes.contains(&pane)) else {
            return false;
        };
        float.arranged.focus(pane);
        let id = float.id;
        self.show(id)
    }

    /// Make a change that needs nothing but the layout. Says why not
    /// otherwise, and the layout is as it was. `new_group` gives what a
    /// group the change makes is known by, and is asked only for one.
    pub fn apply(&mut self, change: &Change, space: &Space, new_group: impl FnOnce() -> GroupId) -> Result<(), String> {
        match change {
            Change::Focus { pane } => {
                if !self.focus(*pane) {
                    return Err(format!("the workspace has no pane {pane}"));
                }
            }
            Change::Act { group, act } => {
                // In the group as it is laid out where the workspace is
                // shown, which is what the one who asks sees.
                let float = *group != self.tiled.id;
                let arranged = &mut self.group_mut(*group)?.arranged;
                arranged.act(act, &space.within(float, arranged.panes.len()));
            }
            Change::ShowFloat { float: None } => self.visible = None,
            Change::ShowFloat { float: Some(id) } => {
                if *id == self.tiled.id {
                    return Err(format!("group {id} is not a float"));
                }
                self.group_mut(*id)?;
                self.show(*id);
            }
            Change::Close { pane } => {
                if !self.remove(*pane) {
                    return Err(format!("the workspace has no pane {pane}"));
                }
            }
            Change::Float { pane } => self.float(*pane, new_group)?,
            Change::Tile { pane } => self.tile(*pane)?,
            Change::SetName { name } => self.name = name.clone(),
            Change::SetAppearance { appearance } => self.appearance = appearance.clone(),
            Change::Make { .. } => {
                return Err("a workspace is made by the daemon that keeps it".into());
            }
            Change::AddFloat { .. } | Change::AddPane { .. } => return Err("a pane is added with its shell".into()),
            Change::Show { .. } | Change::Leave => {
                return Err("who shows a workspace is for the daemon that keeps it to say".into());
            }
            Change::Unknown => return Err("this daemon does not know that change".into()),
        }
        Ok(())
    }

    /// The columns and rows of the shell of pane `pane`, as the UI that
    /// shows the workspace in `space` would draw it; for a pane its
    /// arrangement keeps behind another, as it is drawn once it has focus.
    /// None for a pane the workspace has not.
    pub fn grid_of(&self, pane: PaneId, space: &Space) -> Option<(u16, u16)> {
        let group = self.groups().find(|group| group.arranged.panes.contains(&pane))?;
        let within = space.within(group.id != self.tiled.id, group.arranged.panes.len());
        Some(space.cells.fit(group.arranged.rect_of(pane, &within)?))
    }

    /// Group `id` of the workspace: its tiled panes, or a float.
    fn group_mut(&mut self, id: GroupId) -> Result<&mut Group, String> {
        let groups = std::iter::once(&mut self.tiled).chain(&mut self.floats);
        groups.into_iter().find(|group| group.id == id).ok_or_else(|| format!("the workspace has no group {id}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrange::{Act, Motion};

    /// Where a workspace is shown: cells of 10 by 20 pixels and nothing
    /// kept clear, 100 by 30 of them for the tiled panes and 40 by 15 for
    /// a float.
    fn space() -> Space {
        use crate::arrange::{Cells, Rect};
        Space {
            cells: Cells { scale: 1.0, cell_width: 10, cell_height: 20, edge_x: 0, edge_y: 0, padding: 0.0 },
            bounds: Rect { left: 0.0, top: 0.0, right: 1000.0, bottom: 600.0 },
            outer_gap: 0.0,
            inner_gap: 0.0,
            float: Rect { left: 0.0, top: 0.0, right: 400.0, bottom: 300.0 },
        }
    }

    /// Group `id` of `panes`, the one with focus `focused`, arranged by
    /// `layout`.
    fn group(id: u32, panes: &[PaneId], focused: PaneId, layout: Mode) -> Group {
        Group { id: GroupId(id), arranged: crate::arrange::Group { panes: panes.to_vec(), focused: Some(focused), layout } }
    }

    /// A workspace of `tiled` and `floats`, of which `visible` shows.
    fn workspace(tiled: Group, floats: Vec<Group>, visible: Option<u32>) -> Workspace {
        let workspace = Workspace { tiled, floats, visible: visible.map(GroupId), name: None, appearance: None };
        assert_eq!(workspace.check(), Ok(()));
        workspace
    }

    /// The floats' ids in the order they are kept: that they last showed in.
    fn order(workspace: &Workspace) -> Vec<u32> {
        workspace.floats.iter().map(|float| float.id.0).collect()
    }

    /// The float of a workspace that is group `id`.
    fn float(workspace: &Workspace, id: u32) -> &Group {
        workspace.floats.iter().find(|float| float.id == GroupId(id)).expect("the float")
    }

    /// The panes and the pane with focus of a group.
    fn of(group: &Group) -> (Vec<PaneId>, Option<PaneId>) {
        (group.arranged.panes.clone(), group.arranged.focused)
    }

    /// Make `change`, which makes no group, and see that the workspace is
    /// sound after it, and as it was when the change is refused.
    fn apply(workspace: &mut Workspace, change: &Change) -> Result<(), String> {
        apply_with(workspace, change, || panic!("{change:?} makes no group"))
    }

    /// As `apply`, for a change that may make a group, which `new_group`
    /// gives the number of.
    fn apply_with(workspace: &mut Workspace, change: &Change, new_group: impl FnOnce() -> GroupId) -> Result<(), String> {
        let before = workspace.clone();
        let done = workspace.apply(change, &space(), new_group);
        assert_eq!(workspace.check(), Ok(()), "after {change:?}");
        if done.is_err() {
            assert_eq!(*workspace, before, "after {change:?} was refused");
        }
        done
    }

    #[test]
    fn a_pane_has_the_size_it_is_drawn_at_and_one_kept_behind_the_size_it_will_be() {
        let space = space();
        let float = group(8, &[4], 4, Mode::Tile);
        let mut workspace = workspace(group(7, &[1, 2, 3], 1, Mode::Monocle), vec![float], None);
        // One pane fills the space, and each of the others will.
        for pane in [1, 2, 3] {
            assert_eq!(workspace.grid_of(pane, &space), Some((100, 30)));
        }
        // A deck shows two side by side: the third takes the second's place.
        workspace.tiled.arranged.layout = Mode::Deck;
        assert_eq!(workspace.grid_of(1, &space), Some((50, 30)));
        assert_eq!(workspace.grid_of(2, &space), workspace.grid_of(3, &space));
        assert_eq!(workspace.grid_of(3, &space), Some((50, 30)));
        // A float has the space of a float, shown or not.
        assert_eq!((workspace.visible, workspace.grid_of(4, &space)), (None, Some((40, 15))));
        assert_eq!(workspace.grid_of(9, &space), None);
    }

    #[test]
    fn a_float_of_one_pane_is_the_whole_float_and_one_of_two_keeps_its_gaps() {
        use crate::arrange::{Cells, Rect};
        // Cells of one point each way, so that every point of a gap is a
        // column or a row and none is lost to rounding.
        let space = Space {
            cells: Cells { scale: 1.0, cell_width: 1, cell_height: 1, edge_x: 0, edge_y: 0, padding: 2.0 },
            bounds: Rect { left: 0.0, top: 0.0, right: 1000.0, bottom: 600.0 },
            outer_gap: 6.0,
            inner_gap: 4.0,
            float: Rect { left: 0.0, top: 0.0, right: 400.0, bottom: 300.0 },
        };
        // One pane has the float's whole space, whatever its layout.
        for layout in [Mode::Tile, Mode::TileReversed, Mode::Monocle, Mode::Deck, Mode::HorizontalGrid, Mode::Grid] {
            let workspace = workspace(group(1, &[1], 1, Mode::Tile), vec![group(2, &[4], 4, layout)], None);
            assert_eq!(workspace.grid_of(4, &space), Some(space.cells.fit(space.float)), "{layout:?}");
        }
        // Two keep a gap from the float's frame and from each other. The
        // numbers are what the code gave before a float of one pane was
        // given its whole space here (the commit before 4275596), run
        // with this space: they are to stay as they were.
        let workspace = workspace(group(1, &[1], 1, Mode::Tile), vec![group(2, &[4, 5], 4, Mode::Tile)], None);
        assert_eq!(space.cells.fit(space.float), (396, 296));
        assert_eq!((workspace.grid_of(4, &space), workspace.grid_of(5, &space)), (Some((190, 288)), Some((190, 288))));
    }

    #[test]
    fn a_layout_is_read_as_it_was_written() {
        let mut workspace =
            workspace(group(1, &[1, 4], 4, Mode::HorizontalGrid), vec![group(2, &[2, 3], 3, Mode::Deck)], Some(2));
        workspace.name = Some("work".into());
        let text = serde_json::to_string(&workspace).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&text).unwrap(), workspace);
        assert_eq!(workspace.members(), [1, 4, 2, 3]);
        // A group is known by a number, written as one.
        assert!(text.starts_with(r#"{"tiled":{"id":1,"arranged":{"panes":[1,4],"focused":4,"layout":"horizontal_grid"}}"#), "{text}");
        // A name a mode had before is still read.
        assert_eq!(serde_json::from_str::<Mode>(r#""horizontal_deck""#).unwrap(), Mode::HorizontalGrid);
        // A new workspace is one tiled pane, with focus.
        let new = Workspace::new(GroupId(5), 9, Mode::Grid);
        assert_eq!((new.check(), new.tiled.clone(), new.floats.len(), new.visible), (Ok(()), group(5, &[9], 9, Mode::Grid), 0, None));
    }

    #[test]
    fn a_float_added_shows_and_a_change_from_a_newer_version_is_read_as_unknown() {
        let mut workspace = Workspace::new(GroupId(1), 1, Mode::Tile);
        workspace.add_float(5, GroupId(2));
        assert_eq!((workspace.floats[0].clone(), workspace.visible), (group(2, &[5], 5, Mode::Tile), Some(GroupId(2))));
        assert_eq!((workspace.check(), workspace.members()), (Ok(()), vec![1, 5]));
        let change = Change::AddFloat { command: Some("yazi".into()), cwd: None, beside: Some(1) };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        assert_eq!(serde_json::from_str::<Change>(r#"{"change":"swap","a":1}"#).unwrap(), Change::Unknown);
        // A workspace is made by the daemon, around the panes it starts.
        let change = Change::Make {
            panes: vec![Start { command: Some("sh".into()), ..Start::default() }, Start::default()],
            mode: Mode::Grid,
            name: Some("n".into()),
            appearance: None,
            space: space(),
        };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        assert_eq!(apply(&mut workspace, &Change::SetName { name: Some("called".into()) }), Ok(()));
        assert_eq!(workspace.name.as_deref(), Some("called"));
        assert!(apply(&mut workspace, &change).is_err());
    }

    #[test]
    fn focus_goes_to_a_pane_of_the_workspace_and_its_float_shows_and_is_the_group_it_was() {
        let mut workspace =
            workspace(group(1, &[1, 4], 1, Mode::Tile), vec![group(2, &[2, 3], 3, Mode::Tile), group(3, &[5, 6], 5, Mode::Tile)], None);
        assert!(workspace.focus(4));
        assert_eq!((workspace.tiled.arranged.focused, workspace.visible), (Some(4), None));
        // In a float: the float shows, and is known by what it was.
        assert!(workspace.focus(2));
        assert_eq!((workspace.tiled.arranged.focused, float(&workspace, 2).clone()), (Some(4), group(2, &[2, 3], 2, Mode::Tile)));
        assert_eq!(workspace.visible, Some(GroupId(2)));
        // And the other float is still told from it, wherever focus is
        // in either.
        for (pane, shows) in [(6, 3), (3, 2), (5, 3)] {
            assert_eq!(apply(&mut workspace, &Change::Focus { pane }), Ok(()));
            assert_eq!(workspace.visible, Some(GroupId(shows)));
            // The one that shows is the last of them, and they are the
            // groups they were.
            assert_eq!(order(&workspace), [5 - shows, shows]);
        }
        assert_eq!((of(float(&workspace, 2)), of(float(&workspace, 3))), ((vec![2, 3], Some(3)), (vec![5, 6], Some(5))));
        assert!(!workspace.focus(9));
        let text = serde_json::to_string(&Change::Focus { pane: 4 }).unwrap();
        assert_eq!(text, r#"{"change":"focus","pane":4}"#);
    }

    #[test]
    fn a_new_pane_goes_where_it_is_asked_to_and_has_focus_when_it_should() {
        let mut workspace = workspace(group(1, &[1, 4], 1, Mode::Tile), vec![group(2, &[2, 3], 3, Mode::Tile)], Some(2));
        assert_eq!(workspace.add_pane(5, GroupId(1), Some(1), false), Ok(()));
        assert_eq!(of(&workspace.tiled), (vec![1, 5, 4], Some(1)));
        assert_eq!(workspace.add_pane(6, GroupId(1), None, true), Ok(()));
        assert_eq!(of(&workspace.tiled), (vec![1, 5, 4, 6], Some(6)));
        // In a float, which is the group it was, and shows still.
        assert_eq!(workspace.add_pane(7, GroupId(2), Some(2), true), Ok(()));
        assert_eq!((workspace.floats[0].clone(), workspace.visible), (group(2, &[2, 7, 3], 7, Mode::Tile), Some(GroupId(2))));
        // One it is to go after that is in another group, or nowhere: last.
        assert_eq!(workspace.add_pane(8, GroupId(2), Some(1), false), Ok(()));
        assert_eq!(of(&workspace.floats[0]), (vec![2, 7, 3, 8], Some(7)));
        // In a float that does not show, which does not show for it: the
        // one that shows still does, or none.
        workspace.add_float(10, GroupId(5));
        for shows in [Some(GroupId(5)), None] {
            workspace.visible = shows;
            assert_eq!(workspace.add_pane(11 + shows.map_or(0, |id| id.0), GroupId(2), None, true), Ok(()));
            assert_eq!((workspace.visible, workspace.check()), (shows, Ok(())));
        }
        assert_eq!(of(&workspace.floats[0]), (vec![2, 7, 3, 8, 16, 11], Some(11)));
        assert_eq!(workspace.check(), Ok(()));
        // In a group there is not, it is refused, and nothing is changed.
        let before = workspace.clone();
        assert_eq!(workspace.add_pane(9, GroupId(9), None, true), Err("the workspace has no group 9".into()));
        assert_eq!(workspace, before);
        let change = Change::AddPane { command: "sh".into(), cwd: None, beside: Some(1), group: GroupId(1), after: Some(1), focus: true };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        assert!(text.contains(r#""group":1,"#), "{text}");
    }

    #[test]
    fn a_pane_that_is_given_focus_in_a_deck_is_one_of_the_two_that_show() {
        let deck = |focused| workspace(group(1, &[1, 2, 3], focused, Mode::Deck), vec![group(2, &[4, 5, 6], 4, Mode::Deck)], None);
        for focused in [1, 2] {
            // A new one is the first, and the one that was is beside it.
            let mut new = deck(focused);
            assert_eq!(new.add_pane(7, GroupId(1), Some(focused), true), Ok(()));
            assert_eq!(of(&new.tiled), (vec![7, 1, 2, 3], Some(7)));
            // So is one that is tiled again.
            let mut tiled = deck(focused);
            assert_eq!(apply(&mut tiled, &Change::Tile { pane: 5 }), Ok(()));
            assert_eq!((of(&tiled.tiled), of(&tiled.floats[0])), ((vec![5, 1, 2, 3], Some(5)), (vec![4, 6], Some(4))));
            // One without focus is where it was asked to be.
            let mut behind = deck(focused);
            assert_eq!(behind.add_pane(7, GroupId(1), Some(2), false), Ok(()));
            assert_eq!(of(&behind.tiled), (vec![1, 2, 7, 3], Some(focused)));
            // But not in place of the one with focus.
            let mut between = deck(focused);
            assert_eq!(between.add_pane(7, GroupId(1), Some(1), false), Ok(()));
            let order = if focused == 1 { vec![1, 7, 2, 3] } else { vec![1, 2, 3, 7] };
            assert_eq!(of(&between.tiled), (order, Some(focused)));
            // One that is behind comes beside the first.
            let mut hidden = deck(focused);
            assert_eq!(apply(&mut hidden, &Change::Focus { pane: 3 }), Ok(()));
            assert_eq!(of(&hidden.tiled), (vec![1, 3, 2], Some(3)));
        }
        // And in a float.
        let mut float = deck(1);
        assert!(float.focus(6));
        assert_eq!(of(&float.floats[0]), (vec![4, 6, 5], Some(6)));
        assert_eq!(float.add_pane(7, GroupId(2), Some(6), true), Ok(()));
        assert_eq!(of(&float.floats[0]), (vec![7, 4, 6, 5], Some(7)));
        assert_eq!(float.check(), Ok(()));
    }

    #[test]
    fn a_pane_that_goes_leaves_focus_beside_it_and_a_float_goes_with_its_last() {
        let mut workspace = workspace(
            group(1, &[1, 2, 3], 2, Mode::Tile),
            vec![group(3, &[6], 6, Mode::Tile), group(2, &[4, 5], 5, Mode::Tile)],
            Some(2),
        );
        // Focus goes to the pane that takes its place, or the last.
        assert!(workspace.remove(2));
        assert_eq!(of(&workspace.tiled), (vec![1, 3], Some(3)));
        assert!(workspace.remove(3));
        assert_eq!(of(&workspace.tiled), (vec![1], Some(1)));
        // And in a float, which is the group it was, and shows still.
        assert!(workspace.remove(5));
        assert_eq!((float(&workspace, 2).clone(), workspace.visible), (group(2, &[4], 4, Mode::Tile), Some(GroupId(2))));
        // With its last pane the float goes, and the one left shows: it
        // is the one that showed last of those there are.
        assert!(workspace.remove(4));
        assert_eq!((workspace.floats.len(), workspace.visible), (1, Some(GroupId(3))));
        assert!(!workspace.remove(9));
        assert_eq!(workspace.check(), Ok(()));
        // The last tiled pane: the float that shows is the tiled panes,
        // the group it was, with its focus and its arrangement, and no
        // float shows. The group the tiled panes were is no more.
        workspace.floats.push(group(4, &[7, 8], 8, Mode::Grid));
        workspace.visible = Some(GroupId(4));
        assert!(workspace.remove(1));
        assert_eq!(workspace.tiled, group(4, &[7, 8], 8, Mode::Grid));
        assert_eq!((workspace.floats.clone(), workspace.visible), (vec![group(3, &[6], 6, Mode::Tile)], None));
        assert_eq!(workspace.check(), Ok(()));
        let gone = Change::Act { group: GroupId(1), act: Act::SetMode { mode: Mode::Deck } };
        assert_eq!(apply(&mut workspace, &gone), Err("the workspace has no group 1".into()));
        // With none showing, it is the first made: see the test of floats.
        for pane in [7, 8] {
            assert_eq!(apply(&mut workspace, &Change::Close { pane }), Ok(()));
        }
        assert_eq!((workspace.tiled.clone(), workspace.floats.len()), (group(3, &[6], 6, Mode::Tile), 0));
        // And the last of all leaves nothing.
        assert_eq!(apply(&mut workspace, &Change::Close { pane: 6 }), Ok(()));
        assert!(workspace.is_empty() && workspace.members().is_empty());
        assert!(apply(&mut workspace, &Change::Close { pane: 6 }).is_err());
    }

    #[test]
    fn the_float_that_showed_last_shows_when_the_one_that_shows_goes() {
        // Three floats, made as 2, 3 and 4, and shown in the order 2, 4, 3.
        let floats = vec![group(2, &[2], 2, Mode::Tile), group(3, &[3, 30], 3, Mode::Tile), group(4, &[4], 4, Mode::Tile)];
        let mut three = workspace(group(1, &[1], 1, Mode::Tile), floats, None);
        for shown in [2, 4, 3] {
            assert_eq!(apply(&mut three, &Change::ShowFloat { float: Some(GroupId(shown)) }), Ok(()));
        }
        assert_eq!((order(&three), three.visible), (vec![2, 4, 3], Some(GroupId(3))));
        // Put away and shown again by a pane of it having focus: the
        // order is as it was, and so it is when a pane of the one that
        // shows goes and others of it are left.
        assert_eq!(apply(&mut three, &Change::ShowFloat { float: None }), Ok(()));
        assert_eq!((order(&three), three.visible), (vec![2, 4, 3], None));
        assert_eq!(apply(&mut three, &Change::Focus { pane: 30 }), Ok(()));
        assert!(three.remove(30));
        assert_eq!((order(&three), three.visible), (vec![2, 4, 3], Some(GroupId(3))));
        // A float that does not show goes: nothing else changes.
        let mut other = three.clone();
        assert!(other.remove(2));
        assert_eq!((order(&other), other.visible), (vec![4, 3], Some(GroupId(3))));
        // The one that shows goes, closed or its shell ended, which are
        // one thing to a layout: the one that showed before it shows.
        assert!(three.remove(3));
        assert_eq!((order(&three), three.visible), (vec![2, 4], Some(GroupId(4))));
        assert_eq!(apply(&mut three, &Change::Close { pane: 4 }), Ok(()));
        assert_eq!((order(&three), three.visible), (vec![2], Some(GroupId(2))));
        assert_eq!(three.check(), Ok(()));
        // With none showing, none shows after one goes.
        let mut hidden = other.clone();
        assert_eq!(apply(&mut hidden, &Change::ShowFloat { float: None }), Ok(()));
        assert!(hidden.remove(3));
        assert_eq!((order(&hidden), hidden.visible), (vec![4], None));
        // A pane of the one that shows made a tiled pane: none shows, as
        // before, and a float it leaves is the last still.
        let mut tiled = workspace(group(1, &[1], 1, Mode::Tile), vec![group(2, &[2], 2, Mode::Tile), group(3, &[3, 30], 3, Mode::Tile)], Some(3));
        assert_eq!(apply(&mut tiled, &Change::Tile { pane: 30 }), Ok(()));
        assert_eq!((order(&tiled), tiled.visible), (vec![2, 3], None));
        // The last tiled pane goes with no float showing: the float that
        // was made first is the tiled panes, whichever showed last.
        let floats = vec![group(5, &[5], 5, Mode::Tile), group(2, &[2], 2, Mode::Grid), group(4, &[4], 4, Mode::Tile)];
        let mut promoted = workspace(group(1, &[1], 1, Mode::Tile), floats, None);
        assert!(promoted.remove(1));
        assert_eq!((promoted.tiled.clone(), order(&promoted), promoted.visible), (group(2, &[2], 2, Mode::Grid), vec![5, 4], None));
    }

    #[test]
    fn a_float_made_where_one_pane_fills_the_space_is_side_by_side_when_it_is_the_tiled_panes() {
        // A new float is arranged as a new float is, whatever its
        // workspace is, and keeps that as the tiled panes.
        let mut workspace = Workspace::new(GroupId(1), 1, Mode::Monocle);
        workspace.add_float(2, GroupId(2));
        assert!(workspace.remove(1));
        assert_eq!((workspace.tiled.clone(), workspace.floats.len(), workspace.visible), (group(2, &[2], 2, Mode::Tile), 0, None));
        assert_eq!(workspace.check(), Ok(()));
    }

    #[test]
    fn a_pane_goes_between_the_tiled_panes_and_a_float() {
        let mut workspace = workspace(group(1, &[1, 2, 3], 1, Mode::Tile), Vec::new(), None);
        // What a new float is known by is what the daemon gives for it,
        // which is asked for once for each, and not for one refused.
        let next = std::cell::Cell::new(1);
        let new = || {
            next.set(next.get() + 1);
            GroupId(next.get())
        };
        let change = |workspace: &mut Workspace, change: Change| apply_with(workspace, &change, new);
        // A float of its own, which shows; focus goes on beside it.
        assert_eq!(change(&mut workspace, Change::Float { pane: 1 }), Ok(()));
        assert_eq!(of(&workspace.tiled), (vec![2, 3], Some(2)));
        assert_eq!((workspace.floats.clone(), workspace.visible), (vec![group(2, &[1], 1, Mode::Tile)], Some(GroupId(2))));
        assert_eq!(change(&mut workspace, Change::Float { pane: 3 }), Ok(()));
        assert_eq!((workspace.floats[1].id, workspace.visible), (GroupId(3), Some(GroupId(3))));
        // A workspace needs a tiled pane, and a float is not floated.
        assert!(change(&mut workspace, Change::Float { pane: 2 }).is_err());
        assert!(change(&mut workspace, Change::Float { pane: 1 }).is_err());
        assert!(change(&mut workspace, Change::Tile { pane: 2 }).is_err());
        assert_eq!(next.get(), 3);
        // Back after the pane with focus, with focus, and no float shows.
        assert_eq!(change(&mut workspace, Change::Tile { pane: 1 }), Ok(()));
        assert_eq!(workspace.tiled, group(1, &[2, 1], 1, Mode::Tile));
        assert_eq!((workspace.floats.clone(), workspace.visible), (vec![group(3, &[3], 3, Mode::Tile)], None));
        // The float that went is not what the next is known by.
        assert_eq!(change(&mut workspace, Change::Float { pane: 2 }), Ok(()));
        assert_eq!(workspace.floats[1].id, GroupId(4));
    }

    #[test]
    fn a_group_is_arranged_as_asked_and_what_cannot_be_is_refused() {
        let mut workspace = workspace(group(1, &[1, 4], 1, Mode::Tile), vec![group(2, &[2, 3], 3, Mode::Tile)], None);
        let (tiled, float) = (GroupId(1), GroupId(2));
        for change in [
            Change::Act { group: tiled, act: Act::SetMode { mode: Mode::Grid } },
            Change::Act { group: tiled, act: Act::Navigate { motion: Motion::Right, moving: true } },
            Change::Act { group: float, act: Act::SetMode { mode: Mode::Grid } },
            Change::Act { group: float, act: Act::Navigate { motion: Motion::Left, moving: false } },
        ] {
            assert_eq!(apply(&mut workspace, &change), Ok(()), "{change:?}");
            let text = serde_json::to_string(&change).unwrap();
            assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        }
        // The pane with focus moved right, and has it still.
        assert_eq!(workspace.tiled, group(1, &[4, 1], 1, Mode::Grid));
        // Focus in the float went left, and the float is the group it was.
        assert_eq!(workspace.floats[0], group(2, &[2, 3], 2, Mode::Grid));
        workspace.visible = Some(float);
        let back = Change::Act { group: float, act: Act::Focus { pane: 3 } };
        assert_eq!(apply(&mut workspace, &back), Ok(()));
        assert_eq!((workspace.floats[0].clone(), workspace.visible), (group(2, &[2, 3], 3, Mode::Grid), Some(float)));
        // Which float shows.
        for shows in [None, Some(float), None] {
            assert_eq!(apply(&mut workspace, &Change::ShowFloat { float: shows }), Ok(()));
            assert_eq!(workspace.visible, shows);
        }
        let text = serde_json::to_string(&Change::ShowFloat { float: Some(float) }).unwrap();
        assert_eq!(text, r#"{"change":"show_float","float":2}"#);
        // What names a group there is not is refused, and a float that
        // is to show is a float: the tiled panes are not.
        let before = workspace.clone();
        for (refused, why) in [
            (Change::Act { group: GroupId(9), act: Act::MoveToMain }, "the workspace has no group 9"),
            (Change::ShowFloat { float: Some(GroupId(9)) }, "the workspace has no group 9"),
            (Change::ShowFloat { float: Some(tiled) }, "group 1 is not a float"),
            (Change::Focus { pane: 9 }, "the workspace has no pane 9"),
            (Change::Unknown, "this daemon does not know that change"),
        ] {
            assert_eq!(apply(&mut workspace, &refused), Err(why.into()), "{refused:?}");
            assert_eq!(workspace, before);
        }
    }

    #[test]
    fn what_is_not_a_workspace_is_told_from_one() {
        let sound = || workspace(group(1, &[1, 2], 1, Mode::Tile), vec![group(2, &[3], 3, Mode::Tile), group(3, &[4], 4, Mode::Tile)], Some(3));
        let broken: [(&str, fn(&mut Workspace)); 11] = [
            ("a float shows that is not the one that showed last", |w| w.visible = Some(GroupId(2))),
            ("the tiled panes show", |w| w.visible = Some(GroupId(1))),
            ("a group that is not there shows", |w| w.visible = Some(GroupId(9))),
            ("two floats are one group", |w| w.floats[1].id = GroupId(2)),
            ("a float is the group the tiled panes are", |w| w.floats[0].id = GroupId(1)),
            ("a float has no pane", |w| w.floats[0].arranged = crate::arrange::Group::default()),
            ("there are floats and no tiled pane", |w| w.tiled.arranged = crate::arrange::Group::default()),
            ("a pane is in two groups", |w| w.floats[0].arranged.panes.push(1)),
            ("a pane is twice in a group", |w| w.tiled.arranged.panes.push(1)),
            ("focus is on a pane of another group", |w| w.tiled.arranged.focused = Some(3)),
            ("a group with panes has no focus", |w| w.floats[1].arranged.focused = None),
        ];
        for (what, breaks) in broken {
            let mut workspace = sound();
            breaks(&mut workspace);
            assert!(workspace.check().is_err(), "{what}");
        }
        // One with no pane at all is one: it is what the last pane leaves.
        let mut empty = Workspace::new(GroupId(1), 1, Mode::Tile);
        assert!(empty.remove(1));
        assert_eq!((empty.check(), empty.is_empty()), (Ok(()), true));
    }
}

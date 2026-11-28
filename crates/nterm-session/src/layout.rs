//! How a workspace lays out its panes: what the session daemon keeps of a
//! workspace, and what a UI draws it from. Panes are known here by the
//! daemon's numbers for them.

use crate::protocol::PaneId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Bumped when a layout stops meaning what it did. One of another version
/// is not read: its panes are tiled.
pub const VERSION: u32 = 1;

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

/// Each mode's pane sizes within its groups, by pane; a missing pane weighs
/// 1.0. Kept per mode because modes group panes differently.
pub type Weights = BTreeMap<Mode, BTreeMap<PaneId, f32>>;

/// Reads `Weights`. A message has a pane's number as text, being the name
/// of a field, and inside a message that says its own kind serde hands
/// that text over as it is: so a number is read from either.
fn weights<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Weights, D::Error> {
    struct Pane(PaneId);
    impl<'de> Deserialize<'de> for Pane {
        fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            struct Number;
            impl serde::de::Visitor<'_> for Number {
                type Value = Pane;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("a pane's number")
                }
                fn visit_u64<E: serde::de::Error>(self, number: u64) -> Result<Pane, E> {
                    PaneId::try_from(number).map(Pane).map_err(E::custom)
                }
                fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Pane, E> {
                    text.parse().map(Pane).map_err(E::custom)
                }
            }
            from.deserialize_any(Number)
        }
    }
    impl PartialEq for Pane {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Eq for Pane {}
    impl PartialOrd for Pane {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Pane {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.0.cmp(&other.0)
        }
    }
    let read: BTreeMap<Mode, BTreeMap<Pane, f32>> = Deserialize::deserialize(from)?;
    let numbered = |panes: BTreeMap<Pane, f32>| panes.into_iter().map(|(pane, weight)| (pane.0, weight)).collect();
    Ok(read.into_iter().map(|(mode, panes)| (mode, numbered(panes))).collect())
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
impl Space {
    /// Whether a shell can be started by it: see `Cells::sound`.
    pub fn sound(&self) -> bool {
        let fits = |rect: crate::arrange::Rect| {
            [rect.left, rect.top, rect.right, rect.bottom].iter().all(|side| side.is_finite() && side.abs() <= 65536.0)
        };
        self.cells.sound() && fits(self.bounds) && fits(self.float) && (0.0..=1024.0).contains(&self.outer_gap) && (0.0..=1024.0).contains(&self.inner_gap)
    }
}

/// One workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub version: u32,
    pub layout: Mode,
    pub main_ratio: Option<f32>,
    /// The tiled panes, in order.
    pub panes: Vec<PaneId>,
    pub focused: Option<PaneId>,
    #[serde(deserialize_with = "weights")]
    pub weights: Weights,
    /// How a UI draws the workspace's frames and gaps, which only UIs read.
    pub appearance: Option<serde_json::Value>,
    pub floats: Vec<Float>,
    /// The float that shows, by the pane it is known by.
    pub visible_float: Option<PaneId>,
    /// Where floats are shown, when they were moved or resized: the top,
    /// bottom, left and right of the space left around them, as parts of
    /// the workspace.
    pub float_size: Option<[f32; 4]>,
    /// What the user called the workspace.
    pub name: Option<String>,
}

/// A float. Layouts kept before a float could hold several panes say only
/// `pane`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Float {
    /// The pane with focus, which the float is known by.
    pub pane: PaneId,
    /// Every pane in order, `pane` among them. Empty for `pane` alone.
    pub panes: Vec<PaneId>,
    pub layout: Option<Mode>,
    pub main_ratio: Option<f32>,
    #[serde(deserialize_with = "weights")]
    pub weights: Weights,
}

/// What goes from one workspace to another: see `Change::Move`.
#[derive(Clone, Debug, PartialEq)]
pub enum Moved {
    Pane(PaneId),
    Float(Float),
}

/// A change to a workspace's layout that the daemon makes when asked: see
/// `Control::LayoutChange`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    /// A float of one new pane, which shows.
    ///
    /// What a new pane runs is the same for every change that adds one,
    /// this, `AddPane` and `Make`: the program and arguments `args`,
    /// which the daemon writes as one line as its machine reads one; or
    /// with none, the line `command`; or with none or an empty one, what
    /// the UI that asks said its shells run, in `Control::Hello`; or with
    /// that empty too, the machine's own shell.
    ///
    /// And so is where its shell starts: in `cwd`, when one is named; or
    /// else in the folder the shell of pane `beside` is in, when a pane
    /// is named and its folder is known; or else where the UI that asks
    /// said its shells start, in `Control::Hello`; or else in the home
    /// folder. A folder that is not there is the home folder.
    AddFloat {
        #[serde(default)]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
    },
    /// A new pane in a group: the float `float` is a pane of, or the tiled
    /// panes. What it runs and where are as `AddFloat` says. It goes
    /// after `after`, or last, and has focus in its group if `focus` or
    /// nothing there has.
    AddPane {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
        #[serde(default)]
        float: Option<PaneId>,
        #[serde(default)]
        after: Option<PaneId>,
        #[serde(default)]
        focus: bool,
    },
    /// A pane goes from the workspace, and its shell is ended. Focus in
    /// its group goes to the pane that takes its place. A float goes with
    /// its last pane; a workspace left with floats and no tiled pane has
    /// the panes of one as its tiled panes: see `Workspace::remove`.
    Close { pane: PaneId },
    /// The workspace is made, laid out as `layout`: there was none of its
    /// name. The panes it holds are the daemon's, and are taken from the
    /// workspaces they were in. From then on only changes change it.
    New { layout: Workspace },
    /// The workspace is made, with one new pane: there was none of its
    /// name. What the pane runs and where are as `AddFloat` says. The
    /// workspace is arranged by `mode`, and called and drawn as said.
    /// `note` is the asker's own, which the daemon does not read: it is
    /// sent back with the change, in `Control::LayoutChanged`, and so the
    /// asker need keep nothing of what it asked to know what the
    /// workspace it is told of was for.
    Make {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
        #[serde(default)]
        mode: Mode,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        appearance: Option<serde_json::Value>,
    },
    /// `pane`, a pane of the daemon that is in another workspace or in
    /// none, is this workspace's last tiled pane and has focus. Nothing
    /// changes when the workspace has it.
    Take { pane: PaneId },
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
    /// focus, and has focus. No float shows.
    Tile { pane: PaneId },
    /// `pane` goes to workspace `to` of the same daemon, which is made if
    /// there is none: its last tiled pane, with focus. With `float`, the
    /// whole float `pane` is in goes, is a float there and shows. Both
    /// workspaces are as `Workspace::remove` leaves them: one with floats
    /// and no tiled pane has the panes of one as its tiled panes. The
    /// daemon says how both are laid out after, `to` first. `note` is
    /// the asker's own, as that of `Make` is.
    Move {
        pane: PaneId,
        to: String,
        #[serde(default)]
        float: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Focus goes to `pane`, which is in the workspace. One in a float is
    /// what its float is known by from then on, and that float shows.
    Focus { pane: PaneId },
    /// One thing a user does to a group of panes, which the daemon does to
    /// it: see `arrange::Act`. `float` says which group: a pane of the
    /// float it is, or nothing for the tiled panes.
    Act {
        #[serde(default)]
        float: Option<PaneId>,
        act: crate::arrange::Act<PaneId>,
    },
    /// The float that shows: the one `float` is a pane of, or none.
    ShowFloat {
        #[serde(default)]
        float: Option<PaneId>,
    },
    /// Where floats are shown: see `Workspace::float_size`. Nothing for
    /// where they are shown unless moved.
    SetFloatSize {
        #[serde(default)]
        size: Option<[f32; 4]>,
    },
    /// A change from a newer version.
    #[serde(other)]
    Unknown,
}

impl Change {
    /// What the asker sent with it for itself, which goes back with the
    /// answer.
    pub fn note(&self) -> Option<&str> {
        match self {
            Self::Make { note, .. } | Self::Move { note, .. } => note.as_deref(),
            _ => None,
        }
    }
}

impl Float {
    /// Every pane of the float, in order.
    pub fn all(&self) -> Vec<PaneId> {
        if self.panes.is_empty() { vec![self.pane] } else { self.panes.clone() }
    }
}

impl Workspace {
    /// Every pane the workspace holds, tiled and floating.
    pub fn members(&self) -> Vec<PaneId> {
        self.panes.iter().copied().chain(self.floats.iter().flat_map(Float::all)).collect()
    }

    /// A float of `pane` alone, which shows.
    pub fn add_float(&mut self, pane: PaneId) {
        self.floats.push(Float { pane, panes: vec![pane], ..Float::default() });
        self.visible_float = Some(pane);
    }

    /// Put new pane `pane` in a group: see `Change::AddPane`.
    pub fn add_pane(
        &mut self,
        pane: PaneId,
        float: Option<PaneId>,
        after: Option<PaneId>,
        focus: bool,
    ) -> Result<(), String> {
        let place = |panes: &mut Vec<PaneId>| {
            let at = after.and_then(|after| panes.iter().position(|pane| *pane == after));
            panes.insert(at.map_or(panes.len(), |at| at + 1), pane);
        };
        match float {
            None => {
                place(&mut self.panes);
                if focus || self.focused.is_none() {
                    self.focused = Some(pane);
                }
            }
            Some(inside) => {
                let float = self.float_of(inside)?;
                float.panes = float.all();
                place(&mut float.panes);
                if focus {
                    let known = float.pane;
                    float.pane = pane;
                    if self.visible_float == Some(known) {
                        self.visible_float = Some(pane);
                    }
                }
            }
        }
        Ok(())
    }

    /// Take `pane` out of the workspace. Focus in its group goes to the
    /// pane that takes its place, or the last. A float goes with its last
    /// pane, and then no float shows if it was the one that did. When that
    /// leaves floats and no tiled pane, the panes of the float that shows,
    /// or else of the first, are the tiled panes, arranged as they were.
    /// False when the workspace has no such pane.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        let found = self.take(pane);
        self.settle();
        found
    }

    /// Take `pane` out of its group, and its float with it when it is the
    /// last there. False when the workspace has no such pane.
    fn take(&mut self, pane: PaneId) -> bool {
        let next = |panes: &[PaneId], at: usize| panes.get(at.min(panes.len().saturating_sub(1))).copied();
        if let Some(at) = self.panes.iter().position(|tiled| *tiled == pane) {
            self.panes.remove(at);
            for weights in self.weights.values_mut() {
                weights.remove(&pane);
            }
            if self.focused == Some(pane) {
                self.focused = next(&self.panes, at);
            }
        } else if let Some(index) = self.floats.iter().position(|float| float.all().contains(&pane)) {
            let float = &mut self.floats[index];
            float.panes = float.all();
            let at = float.panes.iter().position(|inside| *inside == pane).unwrap_or(0);
            float.panes.remove(at);
            for weights in float.weights.values_mut() {
                weights.remove(&pane);
            }
            let shown = self.visible_float == Some(float.pane);
            match next(&float.panes, at) {
                Some(next) if float.pane == pane => {
                    float.pane = next;
                    if shown {
                        self.visible_float = Some(next);
                    }
                }
                Some(_) => {}
                None => {
                    self.floats.remove(index);
                    if shown {
                        self.visible_float = None;
                    }
                }
            }
        } else {
            return false;
        }
        true
    }

    /// A workspace with floats and no tiled pane has the panes of the float
    /// that shows, or else of the first, as its tiled panes.
    fn settle(&mut self) {
        if self.panes.is_empty() && !self.floats.is_empty() {
            let shows = self.floats.iter().position(|float| self.visible_float == Some(float.pane));
            let float = self.floats.remove(shows.unwrap_or(0));
            if shows.is_some() {
                self.visible_float = None;
            }
            self.panes = float.all();
            self.focused = Some(float.pane);
            self.layout = float.layout.unwrap_or(self.layout);
            self.main_ratio = float.main_ratio.or(self.main_ratio);
            self.weights = float.weights;
        }
    }

    /// Make tiled `pane` a float: see `Change::Float`.
    pub fn float(&mut self, pane: PaneId) -> Result<(), String> {
        if !self.panes.contains(&pane) {
            return Err(format!("the workspace has no tiled pane {pane}"));
        }
        if self.panes.len() == 1 {
            return Err("a workspace needs at least one tiled pane".into());
        }
        self.take(pane);
        self.add_float(pane);
        Ok(())
    }

    /// Make `pane` of a float a tiled pane: see `Change::Tile`.
    pub fn tile(&mut self, pane: PaneId) -> Result<(), String> {
        if !self.floats.iter().any(|float| float.all().contains(&pane)) {
            return Err(format!("the workspace has no floating pane {pane}"));
        }
        self.take(pane);
        self.visible_float = None;
        let focused = self.focused.and_then(|focused| self.panes.iter().position(|tiled| *tiled == focused));
        self.panes.insert(focused.map_or(self.panes.len(), |at| at + 1), pane);
        self.focused = Some(pane);
        Ok(())
    }

    /// Take out what `Change::Move` moves: `pane`, or with `float` the
    /// whole float it is in. `None` when the workspace has no such pane.
    pub fn take_out(&mut self, pane: PaneId, float: bool) -> Option<Moved> {
        let index = self.floats.iter().position(|float| float.all().contains(&pane));
        let moved = match index {
            Some(index) if float => {
                let float = self.floats.remove(index);
                if self.visible_float == Some(float.pane) {
                    self.visible_float = None;
                }
                Moved::Float(float)
            }
            _ if self.take(pane) => Moved::Pane(pane),
            _ => return None,
        };
        self.settle();
        Some(moved)
    }

    /// Take in what another workspace gave: a pane is the last tiled pane
    /// and has focus, a float shows.
    pub fn take_in(&mut self, moved: Moved) {
        match moved {
            Moved::Pane(pane) => {
                self.panes.push(pane);
                self.focused = Some(pane);
            }
            Moved::Float(float) => {
                self.visible_float = Some(float.pane);
                self.floats.push(float);
            }
        }
        self.settle();
    }

    /// Give `pane` focus. False when the workspace has no such pane.
    pub fn focus(&mut self, pane: PaneId) -> bool {
        if self.panes.contains(&pane) {
            self.focused = Some(pane);
            return true;
        }
        let Some(float) = self.floats.iter_mut().find(|float| float.all().contains(&pane)) else {
            return false;
        };
        float.pane = pane;
        self.visible_float = Some(pane);
        true
    }

    /// Make a change that needs nothing but the layout. Says why not
    /// otherwise, and the layout is as it was.
    pub fn apply(&mut self, change: &Change) -> Result<(), String> {
        match change {
            Change::Focus { pane } => {
                if !self.focus(*pane) {
                    return Err(format!("the workspace has no pane {pane}"));
                }
            }
            Change::Act { float, act } => {
                if !act.sound() {
                    return Err("what is done to a group is said in numbers".into());
                }
                let mut group = self.group(*float)?;
                group.act(act);
                self.set_group(*float, group)?;
            }
            Change::ShowFloat { float: None } => self.visible_float = None,
            Change::ShowFloat { float: Some(pane) } => self.visible_float = Some(self.float_of(*pane)?.pane),
            Change::SetFloatSize { size } => {
                if size.is_some_and(|size| size.iter().any(|side| !side.is_finite())) {
                    return Err("where floats are shown is four numbers".into());
                }
                self.float_size = *size;
            }
            Change::Close { pane } => {
                if !self.remove(*pane) {
                    return Err(format!("the workspace has no pane {pane}"));
                }
            }
            Change::Float { pane } => self.float(*pane)?,
            Change::Tile { pane } => self.tile(*pane)?,
            Change::SetName { name } => self.name = name.clone(),
            Change::SetAppearance { appearance } => self.appearance = appearance.clone(),
            Change::New { .. } | Change::Make { .. } => {
                return Err("a workspace is made by the daemon that keeps it".into());
            }
            Change::Move { .. } | Change::Take { .. } => {
                return Err("a pane is moved by the daemon that keeps both workspaces".into());
            }
            Change::AddFloat { .. } | Change::AddPane { .. } => return Err("a pane is added with its shell".into()),
            Change::Unknown => return Err("this daemon does not know that change".into()),
        }
        Ok(())
    }

    /// The float `pane` is in.
    /// A group of the workspace as what arranges panes knows one: the
    /// float `float` is a pane of, or the tiled panes.
    fn group(&mut self, float: Option<PaneId>) -> Result<crate::arrange::Group<PaneId>, String> {
        use crate::arrange::Group;
        Ok(match float {
            None => Group {
                panes: self.panes.clone(),
                focused: self.focused,
                layout: self.layout,
                main_ratio: self.main_ratio.unwrap_or(0.5),
                pane_weights: self.weights.clone(),
            },
            Some(pane) => {
                let float = self.float_of(pane)?;
                Group {
                    panes: float.all(),
                    focused: Some(float.pane),
                    layout: float.layout.unwrap_or_default(),
                    main_ratio: float.main_ratio.unwrap_or(0.5),
                    pane_weights: float.weights.clone(),
                }
            }
        })
    }

    /// The columns and rows of the shell of pane `pane`, as the UI that
    /// shows the workspace in `space` would draw it; for a pane its
    /// arrangement keeps behind another, as it is drawn once it has focus.
    /// None for a pane the workspace has not.
    pub fn grid_of(&self, pane: PaneId, space: &Space) -> Option<(u16, u16)> {
        use crate::arrange::{Group, Rect, Within};
        let within = |rect: Rect, outer_gap: f32, inner_gap: f32| Within {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            outer_gap,
            inner_gap,
        };
        let (group, within) = if self.panes.contains(&pane) {
            let group = Group {
                panes: self.panes.clone(),
                focused: self.focused,
                layout: self.layout,
                main_ratio: self.main_ratio.unwrap_or(0.5),
                pane_weights: self.weights.clone(),
            };
            // One tiled pane has the whole space.
            let (outer, inner) = if self.panes.len() == 1 { (0.0, 0.0) } else { (space.outer_gap, space.inner_gap) };
            (group, within(space.bounds, outer, inner))
        } else {
            let float = self.floats.iter().find(|float| float.all().contains(&pane))?;
            let group = Group {
                panes: float.all(),
                focused: Some(float.pane),
                layout: float.layout.unwrap_or_default(),
                main_ratio: float.main_ratio.unwrap_or(0.5),
                pane_weights: float.weights.clone(),
            };
            // One pane is the whole float; several keep a gap from its
            // frame, which is around them all.
            if group.panes.len() == 1 {
                return Some(space.cells.fit(space.float));
            }
            (group, within(space.float, space.inner_gap, space.inner_gap))
        };
        Some(space.cells.fit(group.rect_of(pane, &within)?))
    }

    /// Keep `group` as that group of the workspace: see `group`.
    fn set_group(&mut self, float: Option<PaneId>, group: crate::arrange::Group<PaneId>) -> Result<(), String> {
        match float {
            None => {
                self.panes = group.panes;
                self.focused = group.focused;
                self.layout = group.layout;
                self.main_ratio = Some(group.main_ratio);
                self.weights = group.pane_weights;
            }
            Some(pane) => {
                let float = self.float_of(pane)?;
                // A float is known by the pane with focus.
                let (was, now) = (float.pane, group.focused.unwrap_or(float.pane));
                float.pane = now;
                float.panes = group.panes;
                float.layout = Some(group.layout);
                float.main_ratio = Some(group.main_ratio);
                float.weights = group.pane_weights;
                if self.visible_float == Some(was) {
                    self.visible_float = Some(now);
                }
            }
        }
        Ok(())
    }

    fn float_of(&mut self, pane: PaneId) -> Result<&mut Float, String> {
        let float = self.floats.iter_mut().find(|float| float.all().contains(&pane));
        float.ok_or_else(|| format!("the workspace has no float with pane {pane}"))
    }

    /// Cut down to the panes `keep` accepts. Floats belong to a workspace,
    /// which needs a tiled pane: left without one, they are tiled.
    pub fn keep_only(&mut self, mut keep: impl FnMut(PaneId) -> bool) {
        self.panes.retain(|pane| keep(*pane));
        for float in &mut self.floats {
            float.panes = float.all();
            float.panes.retain(|pane| keep(*pane));
            // A float is known by the pane with focus, which may have gone.
            if !float.panes.contains(&float.pane) {
                if self.visible_float == Some(float.pane) {
                    self.visible_float = float.panes.first().copied();
                }
                float.pane = float.panes.first().copied().unwrap_or(float.pane);
            }
        }
        self.floats.retain(|float| !float.panes.is_empty());
        if self.panes.is_empty() {
            self.panes = self.floats.drain(..).flat_map(|float| float.panes).collect();
            self.visible_float = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_has_the_size_it_is_drawn_at_and_one_kept_behind_the_size_it_will_be() {
        use crate::arrange::{Cells, Rect};
        // Cells of 10 by 20 pixels and nothing kept clear: 100 by 30 of
        // them in the tiled space, 40 by 15 in a float's.
        let space = Space {
            cells: Cells { scale: 1.0, cell_width: 10, cell_height: 20, edge_x: 0, edge_y: 0, padding: 0.0 },
            bounds: Rect { left: 0.0, top: 0.0, right: 1000.0, bottom: 600.0 },
            outer_gap: 0.0,
            inner_gap: 0.0,
            float: Rect { left: 0.0, top: 0.0, right: 400.0, bottom: 300.0 },
        };
        let float = Float { pane: 4, panes: vec![4], ..Float::default() };
        let mut workspace =
            Workspace { panes: vec![1, 2, 3], focused: Some(1), layout: Mode::Monocle, floats: vec![float], ..Default::default() };
        // One pane fills the space, and each of the others will.
        for pane in [1, 2, 3] {
            assert_eq!(workspace.grid_of(pane, &space), Some((100, 30)));
        }
        // A deck shows two side by side: the third takes the second's place.
        workspace.layout = Mode::Deck;
        assert_eq!(workspace.grid_of(1, &space), Some((50, 30)));
        assert_eq!(workspace.grid_of(2, &space), workspace.grid_of(3, &space));
        assert_eq!(workspace.grid_of(3, &space), Some((50, 30)));
        // A float has the space of a float, shown or not.
        assert_eq!((workspace.visible_float, workspace.grid_of(4, &space)), (None, Some((40, 15))));
        assert_eq!(workspace.grid_of(9, &space), None);
    }

    #[test]
    fn a_layout_is_read_as_it_was_written_and_one_from_before_fills_in() {
        let float = Float { pane: 3, panes: vec![2, 3], layout: Some(Mode::Deck), ..Float::default() };
        let mut weights = Weights::new();
        weights.insert(Mode::Grid, [(1, 2.0)].into_iter().collect());
        let workspace = Workspace {
            version: VERSION,
            layout: Mode::HorizontalGrid,
            main_ratio: Some(0.6),
            panes: vec![1, 4],
            focused: Some(4),
            weights,
            floats: vec![float],
            visible_float: Some(3),
            name: Some("work".into()),
            ..Workspace::default()
        };
        let text = serde_json::to_string(&workspace).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&text).unwrap(), workspace);
        assert_eq!(workspace.members(), [1, 4, 2, 3]);
        // What a layout from before does not say is as a new workspace has
        // it, and a name it had for a mode is still read.
        let old: Workspace = serde_json::from_str(r#"{"panes":[1],"layout":"horizontal_deck"}"#).unwrap();
        assert_eq!((old.layout, old.version, old.floats.len()), (Mode::HorizontalGrid, 0, 0));
    }

    #[test]
    fn a_float_added_shows_and_a_change_from_a_newer_version_is_read_as_unknown() {
        let mut workspace = Workspace { panes: vec![1], ..Workspace::default() };
        workspace.add_float(5);
        assert_eq!((workspace.floats[0].all(), workspace.visible_float), (vec![5], Some(5)));
        assert_eq!(workspace.members(), [1, 5]);
        let change = Change::AddFloat { command: Some("yazi".into()), args: Vec::new(), cwd: None, beside: Some(1) };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        assert_eq!(serde_json::from_str::<Change>(r#"{"change":"swap","a":1}"#).unwrap(), Change::Unknown);
        // A whole layout, with the sizes it keeps by pane number.
        let mut layout = Workspace { panes: vec![1, 2], name: Some("n".into()), ..Workspace::default() };
        layout.weights.insert(Mode::Tile, [(2, 1.5)].into_iter().collect());
        let change = Change::New { layout };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        let mut workspace = Workspace::default();
        assert_eq!(workspace.apply(&Change::SetName { name: Some("called".into()) }), Ok(()));
        assert_eq!(workspace.name.as_deref(), Some("called"));
        assert!(workspace.apply(&change).is_err());
        assert!(workspace.apply(&Change::Take { pane: 1 }).is_err());
    }

    #[test]
    fn focus_goes_to_a_pane_of_the_workspace_and_a_float_is_known_by_the_one_with_it() {
        let float = Float { pane: 3, panes: vec![2, 3], ..Float::default() };
        let mut workspace = Workspace { panes: vec![1, 4], floats: vec![float], ..Workspace::default() };
        assert!(workspace.focus(4));
        assert_eq!((workspace.focused, workspace.visible_float), (Some(4), None));
        assert!(workspace.focus(2));
        assert_eq!((workspace.focused, workspace.floats[0].pane, workspace.visible_float), (Some(4), 2, Some(2)));
        assert!(!workspace.focus(9));
        let text = serde_json::to_string(&Change::Focus { pane: 4 }).unwrap();
        assert_eq!(text, r#"{"change":"focus","pane":4}"#);
    }

    #[test]
    fn a_new_pane_goes_where_it_is_asked_to_and_has_focus_when_it_should() {
        let float = Float { pane: 3, panes: vec![2, 3], ..Float::default() };
        let mut workspace =
            Workspace { panes: vec![1, 4], focused: Some(1), floats: vec![float], visible_float: Some(3), ..Workspace::default() };
        assert_eq!(workspace.add_pane(5, None, Some(1), false), Ok(()));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![1, 5, 4], Some(1)));
        assert_eq!(workspace.add_pane(6, None, None, true), Ok(()));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![1, 5, 4, 6], Some(6)));
        // In a float, which is known by the pane with focus.
        assert_eq!(workspace.add_pane(7, Some(2), Some(2), true), Ok(()));
        assert_eq!((workspace.floats[0].panes.clone(), workspace.floats[0].pane), (vec![2, 7, 3], 7));
        assert_eq!(workspace.visible_float, Some(7));
        assert!(workspace.add_pane(8, Some(1), None, true).is_err());
        // The first pane of a workspace has focus.
        let mut empty = Workspace::default();
        assert_eq!(empty.add_pane(1, None, None, false), Ok(()));
        assert_eq!(empty.focused, Some(1));
        let change = Change::AddPane { command: "sh".into(), args: Vec::new(), cwd: None, beside: Some(1), float: None, after: Some(1), focus: true };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
    }

    #[test]
    fn a_pane_that_goes_leaves_focus_beside_it_and_a_float_goes_with_its_last() {
        let float = |pane: PaneId, panes: &[PaneId]| Float { pane, panes: panes.to_vec(), ..Float::default() };
        let mut workspace = Workspace {
            panes: vec![1, 2, 3],
            focused: Some(2),
            floats: vec![float(5, &[4, 5]), float(6, &[6])],
            visible_float: Some(5),
            ..Workspace::default()
        };
        workspace.weights.insert(Mode::Tile, [(2, 2.0), (3, 1.5)].into_iter().collect());
        // Focus goes to the pane that takes its place, or the last.
        assert!(workspace.remove(2));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![1, 3], Some(3)));
        assert_eq!(workspace.weights[&Mode::Tile].keys().copied().collect::<Vec<_>>(), [3]);
        assert!(workspace.remove(3));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![1], Some(1)));
        // A float is known by the pane with focus, which may be the one.
        assert!(workspace.remove(5));
        assert_eq!((workspace.floats[0].all(), workspace.floats[0].pane, workspace.visible_float), (vec![4], 4, Some(4)));
        // With its last pane the float goes, and none shows.
        assert!(workspace.remove(4));
        assert_eq!((workspace.floats.len(), workspace.visible_float), (1, None));
        assert!(!workspace.remove(9));
        // The last tiled pane: a float's panes are the tiled ones.
        workspace.floats.push(Float { layout: Some(Mode::Grid), ..float(8, &[7, 8]) });
        workspace.visible_float = Some(8);
        assert!(workspace.remove(1));
        assert_eq!((workspace.panes.clone(), workspace.focused, workspace.layout), (vec![7, 8], Some(8), Mode::Grid));
        assert_eq!((workspace.floats.len(), workspace.floats[0].pane, workspace.visible_float), (1, 6, None));
        // And the last of all leaves nothing.
        for pane in [7, 8, 6] {
            assert_eq!(workspace.apply(&Change::Close { pane }), Ok(()));
        }
        assert!(workspace.members().is_empty());
        assert!(workspace.apply(&Change::Close { pane: 6 }).is_err());
    }

    #[test]
    fn a_pane_goes_between_the_tiled_panes_a_float_and_another_workspace() {
        let mut workspace = Workspace { panes: vec![1, 2, 3], focused: Some(1), ..Workspace::default() };
        // A float of its own, which shows; focus goes on beside it.
        assert_eq!(workspace.apply(&Change::Float { pane: 1 }), Ok(()));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![2, 3], Some(2)));
        assert_eq!((workspace.floats[0].all(), workspace.visible_float), (vec![1], Some(1)));
        assert_eq!(workspace.apply(&Change::Float { pane: 3 }), Ok(()));
        // A workspace needs a tiled pane, and a float is not floated.
        assert!(workspace.apply(&Change::Float { pane: 2 }).is_err());
        assert!(workspace.apply(&Change::Float { pane: 1 }).is_err());
        assert!(workspace.apply(&Change::Tile { pane: 2 }).is_err());
        // Back after the pane with focus, with focus, and no float shows.
        assert_eq!(workspace.apply(&Change::Tile { pane: 1 }), Ok(()));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![2, 1], Some(1)));
        assert_eq!((workspace.floats.len(), workspace.visible_float), (1, None));

        // To another workspace: a pane is its last, with focus.
        let mut other = Workspace { panes: vec![7], focused: Some(7), ..Workspace::default() };
        other.take_in(workspace.take_out(2, false).unwrap());
        assert_eq!((workspace.panes.clone(), other.panes.clone(), other.focused), (vec![1], vec![7, 2], Some(2)));
        // A float goes whole, and shows there.
        other.take_in(workspace.take_out(3, true).unwrap());
        assert_eq!((workspace.floats.len(), other.floats[0].all(), other.visible_float), (0, vec![3], Some(3)));
        assert_eq!(workspace.take_out(9, false), None);
        // One pane of a float, and the float goes with its last.
        workspace.take_in(other.take_out(3, false).unwrap());
        assert_eq!((workspace.panes.clone(), other.floats.len(), other.visible_float), (vec![1, 3], 0, None));
        // A float is the tiled panes of a workspace that has none.
        other.apply(&Change::Float { pane: 2 }).unwrap();
        let mut new = Workspace::default();
        new.take_in(other.take_out(2, true).unwrap());
        assert_eq!((new.panes.clone(), new.focused, new.floats.len(), new.visible_float), (vec![2], Some(2), 0, None));
        // The daemon moves a pane: it keeps both workspaces.
        assert!(new.apply(&Change::Move { pane: 2, to: "w".into(), float: false, note: None }).is_err());
    }

    #[test]
    fn a_group_is_arranged_as_asked_and_what_cannot_be_is_refused() {
        let float = Float { pane: 3, panes: vec![2, 3], ..Float::default() };
        let mut workspace = Workspace { panes: vec![1, 4], floats: vec![float], ..Workspace::default() };
        use crate::arrange::{Act, DividerId, Motion, Within};
        let within = Within { left: 0.0, top: 0.0, width: 1000.0, height: 800.0, outer_gap: 0.0, inner_gap: 0.0 };
        let wider = Act::MoveDivider { divider: DividerId::Between(2, 3), to: 600.0, within };
        for change in [
            Change::Act { float: None, act: Act::SetMode { mode: Mode::Grid } },
            Change::Act { float: Some(2), act: Act::SetMainRatio { ratio: 0.3 } },
            Change::Act { float: None, act: Act::SetMainRatio { ratio: 0.7 } },
            Change::Act { float: None, act: Act::Navigate { motion: Motion::Right, moving: true, within } },
            Change::Act { float: Some(3), act: Act::SetMode { mode: Mode::Grid } },
            Change::Act { float: Some(3), act: wider },
            Change::Act { float: Some(2), act: Act::Navigate { motion: Motion::Left, moving: false, within } },
        ] {
            assert_eq!(workspace.apply(&change), Ok(()), "{change:?}");
            let text = serde_json::to_string(&change).unwrap();
            assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        }
        // The pane with focus moved right; nothing had focus but the first.
        assert_eq!((workspace.layout, workspace.main_ratio), (Mode::Grid, Some(0.7)));
        assert_eq!((workspace.panes.clone(), workspace.focused), (vec![4, 1], None));
        // A float is known by the pane with focus, which went left.
        let float = &workspace.floats[0];
        assert_eq!((float.layout, float.main_ratio, float.pane), (Some(Mode::Grid), Some(0.6), 2));
        workspace.visible_float = Some(2);
        let back = Change::Act { float: Some(2), act: Act::Focus { pane: 3 } };
        assert_eq!(workspace.apply(&back), Ok(()));
        assert_eq!((workspace.floats[0].pane, workspace.visible_float), (3, Some(3)));
        // Which float shows, and where floats are shown.
        for (change, shows) in [
            (Change::ShowFloat { float: Some(2) }, Some(3)),
            (Change::ShowFloat { float: None }, None),
        ] {
            assert_eq!(workspace.apply(&change), Ok(()));
            assert_eq!(workspace.visible_float, shows);
        }
        let size = Change::SetFloatSize { size: Some([0.1, 0.2, 0.3, 0.4]) };
        assert_eq!(serde_json::from_str::<Change>(&serde_json::to_string(&size).unwrap()).unwrap(), size);
        assert_eq!(workspace.apply(&size), Ok(()));
        assert_eq!(workspace.float_size, Some([0.1, 0.2, 0.3, 0.4]));
        assert_eq!(workspace.apply(&Change::SetFloatSize { size: None }), Ok(()));
        assert_eq!(workspace.float_size, None);
        let before = workspace.clone();
        for refused in [
            Change::Act { float: Some(9), act: Act::Reset },
            Change::Act { float: None, act: Act::SetMainRatio { ratio: f32::NAN } },
            Change::Focus { pane: 9 },
            Change::ShowFloat { float: Some(1) },
            Change::SetFloatSize { size: Some([0.1, f32::NAN, 0.3, 0.4]) },
            Change::Unknown,
        ] {
            assert!(workspace.apply(&refused).is_err(), "{refused:?}");
            assert_eq!(workspace, before);
        }
    }

    #[test]
    fn a_float_whose_panes_have_gone_goes_and_floats_alone_are_tiled() {
        let float = Float { pane: 3, panes: vec![2, 3], ..Float::default() };
        let mut workspace =
            Workspace { panes: vec![1], floats: vec![float], visible_float: Some(3), ..Workspace::default() };
        workspace.keep_only(|pane| pane != 3);
        assert_eq!((workspace.floats[0].pane, workspace.visible_float), (2, Some(2)));
        workspace.keep_only(|pane| pane == 2);
        assert_eq!(workspace.panes, [2]);
        assert!(workspace.floats.is_empty() && workspace.visible_float.is_none());
    }
}

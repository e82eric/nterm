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
    pub weights: Weights,
}

/// A change to a workspace's layout that the daemon makes when asked: see
/// `Control::LayoutChange`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    /// A float of one new pane, which shows. The pane runs `command`, or
    /// what `beside` runs, in `cwd`, or in the folder `beside`'s shell is
    /// in when it is known.
    AddFloat {
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        beside: Option<PaneId>,
    },
    /// Focus goes to `pane`, which is in the workspace. One in a float is
    /// what its float is known by from then on, and that float shows.
    Focus { pane: PaneId },
    /// A change from a newer version.
    #[serde(other)]
    Unknown,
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
        let change = Change::AddFloat { command: Some("yazi".into()), cwd: None, beside: Some(1) };
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
        assert_eq!(serde_json::from_str::<Change>(r#"{"change":"swap","a":1}"#).unwrap(), Change::Unknown);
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

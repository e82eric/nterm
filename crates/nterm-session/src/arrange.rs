//! How a group of panes is arranged, and what each thing a user does to
//! one does to it: where the panes go, and how focus moves. A layout
//! gives its panes fixed shares of the space: nothing resizes one. The
//! session daemon decides with this and a window draws with it, so they
//! agree. Each layout is one type implementing `Arrange`.
//!
//! A group is of panes by the numbers their daemon knows them by, which
//! a window knows them by too.
use crate::layout::Mode;
use crate::protocol::PaneId;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The share of a group's space its first part has: the main pane's, or
/// the first half of a grid.
const FIRST_SHARE: f32 = 0.5;

/// A rectangle on the screen, in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Rect {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    fn center(&self) -> (f32, f32) {
        ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0)
    }
    fn shrink(&self, by: f32) -> Self {
        Self { left: self.left + by, top: self.top + by, right: self.right - by, bottom: self.bottom - by }
    }
}

/// How a UI's terminal fits cells into the space a pane is drawn in: with
/// it, whoever knows where a pane is knows how many columns and rows its
/// shell has. A pane's space is in points, as a `Rect` of a group is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cells {
    /// Pixels to a point.
    pub scale: f32,
    /// The size of a cell, in pixels.
    pub cell_width: u32,
    pub cell_height: u32,
    /// What the terminal keeps clear of cells at its left and right edges
    /// together, and at its top and bottom, in pixels.
    pub edge_x: u32,
    pub edge_y: u32,
    /// What a pane's frame keeps clear on each side of its terminal, in
    /// points.
    pub padding: f32,
}
impl Cells {
    /// The pixels a terminal has when its pane is drawn in `rect`: the
    /// frame's padding comes off, as much as leaves a point of the pane.
    /// It is worked out as the window that draws the pane works it out,
    /// step for step, so that the two never differ by a pixel: each edge
    /// is moved in by the padding, and what is between them is scaled.
    pub fn pixels(&self, rect: Rect) -> (u32, u32) {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let padding = self.padding.min((width.min(height) - 1.0).max(0.0) / 2.0);
        let across = |from: f32, to: f32| (((to - padding) - (from + padding)) * self.scale).round().max(1.0) as u32;
        (across(rect.left, rect.right), across(rect.top, rect.bottom))
    }

    /// The columns and rows of a terminal that many pixels wide and high:
    /// the whole cells there is room for, and one at the least.
    pub fn grid(&self, width: u32, height: u32) -> (u16, u16) {
        let count = |pixels: u32, edge: u32, cell: u32| {
            (pixels.saturating_sub(edge) / cell.max(1)).clamp(1, u16::MAX as u32) as u16
        };
        (count(width, self.edge_x, self.cell_width), count(height, self.edge_y, self.cell_height))
    }

    /// The pixels of a terminal of so many columns and rows, and no more.
    pub fn size(&self, columns: u16, rows: u16) -> [u32; 2] {
        [u32::from(columns) * self.cell_width + self.edge_x, u32::from(rows) * self.cell_height + self.edge_y]
    }

    /// The columns and rows of the shell of a pane drawn in `rect`.
    pub fn fit(&self, rect: Rect) -> (u16, u16) {
        let (width, height) = self.pixels(rect);
        self.grid(width, height)
    }

    /// Whether these are sizes a terminal could have: a daemon is not to
    /// start a shell by numbers that are not.
    pub fn sound(&self) -> bool {
        (0.25..=8.0).contains(&self.scale)
            && (1..=512).contains(&self.cell_width)
            && (1..=512).contains(&self.cell_height)
            && self.edge_x <= 4096
            && self.edge_y <= 4096
            && (0.0..=1024.0).contains(&self.padding)
    }
}

/// Where a group is laid out: the space it has, and the gaps around its
/// panes and between them. What a motion reaches depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Within {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub outer_gap: f32,
    pub inner_gap: f32,
}
impl Within {
    fn bounds(&self) -> Rect {
        Rect { left: self.left, top: self.top, right: self.left + self.width, bottom: self.top + self.height }
    }
}

/// The direction space is divided along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side: divides the width.
    X,
    /// Stacked: divides the height.
    Y,
}
impl Axis {
    pub fn cross(self) -> Self {
        match self {
            Self::X => Self::Y,
            Self::Y => Self::X,
        }
    }
}
/// Which part of the outer split holds the main pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    First,
    Second,
}
/// A focus or move request in a screen direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
}
impl Motion {
    pub fn backwards(self) -> bool {
        matches!(self, Self::Left | Self::Up)
    }
    /// How far `to` lies from `from` in this direction.
    fn along(self, from: (f32, f32), to: (f32, f32)) -> f32 {
        match self {
            Self::Left => from.0 - to.0,
            Self::Right => to.0 - from.0,
            Self::Up => from.1 - to.1,
            Self::Down => to.1 - from.1,
        }
    }
}

fn length(rect: Rect, axis: Axis) -> f32 {
    match axis {
        Axis::X => rect.width(),
        Axis::Y => rect.height(),
    }
}

/// The workspace area inside the outer gap, and the gap between panes.
struct Area {
    rect: Rect,
    gap: f32,
}
impl Area {
    /// Gaps shrink when the area is too small for them; `panes` is at least 1.
    fn new(within: &Within, panes: usize) -> Self {
        let bounds = within.bounds();
        let outer = within.outer_gap.min((bounds.width().min(bounds.height()) - 1.0).max(0.0) / 2.0);
        let rect = bounds.shrink(outer);
        let gap = within.inner_gap.min((rect.width().min(rect.height()) / panes as f32 - 1.0).max(0.0));
        Self { rect, gap }
    }
    /// Splits along `axis`, giving the first part `FIRST_SHARE` of the
    /// space but the gap.
    fn split(&self, axis: Axis) -> (Rect, Rect) {
        let (b, gap) = (self.rect, self.gap);
        let first = (length(self.rect, axis) - gap).max(0.0) * FIRST_SHARE;
        match axis {
            Axis::X => (Rect { right: b.left + first, ..b }, Rect { left: b.left + first + gap, ..b }),
            Axis::Y => (Rect { bottom: b.top + first, ..b }, Rect { top: b.top + first + gap, ..b }),
        }
    }
    /// Divides `rect` equally among `ids` along `axis`, with a gap between.
    fn partition(&self, rect: Rect, ids: &[PaneId], axis: Axis) -> Vec<(PaneId, Rect)> {
        let horizontal = axis == Axis::X;
        let panes = ids.len().max(1);
        let each = (length(rect, axis) - self.gap * (panes - 1) as f32).max(0.0) / panes as f32;
        let mut start = if horizontal { rect.left } else { rect.top };
        ids.iter()
            .enumerate()
            .map(|(i, id)| {
                let end = if i + 1 == ids.len() {
                    if horizontal { rect.right } else { rect.bottom }
                } else {
                    start + each
                };
                let pane =
                    if horizontal { Rect { left: start, right: end, ..rect } } else { Rect { top: start, bottom: end, ..rect } };
                start = end + self.gap;
                (*id, pane)
            })
            .collect()
    }
}

/// How a layout divides space: one split along `axis`, then each side's
/// panes stacked across it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Splits {
    axis: Axis,
    /// Positions in `panes` on each side, in screen order (left or top first).
    groups: [Range<usize>; 2],
}

impl Splits {
    fn rectangles(&self, w: &Group, area: &Area) -> Vec<(PaneId, Rect)> {
        let (first, second) = area.split(self.axis);
        let across = self.axis.cross();
        let [a, b] = &self.groups;
        let mut result = area.partition(first, &w.panes[a.clone()], across);
        result.extend(area.partition(second, &w.panes[b.clone()], across));
        result
    }
}

/// A layout's behavior. `Group` checks the shared preconditions first:
/// every method sees at least two panes, and `index` is the focused pane's
/// position in `w.panes`.
trait Arrange {
    /// How the layout divides space, or `None` when nothing is split. The
    /// default `rectangles` follows it.
    fn splits(&self, _w: &Group) -> Option<Splits> {
        None
    }
    /// Where each visible pane goes. The default lays out `splits`.
    fn rectangles(&self, w: &Group, area: &Area) -> Vec<(PaneId, Rect)> {
        match self.splits(w) {
            Some(splits) => splits.rectangles(w, area),
            None => vec![(w.panes[0], area.rect)],
        }
    }
    /// Reorders panes so the focused one is on screen, after focus, layout,
    /// or pane order changes. The default does nothing.
    fn reveal(&self, _w: &mut Group) {}
    /// The pane a motion from the focused pane reaches. The default is the
    /// nearest visible pane in that direction.
    fn target(&self, w: &Group, index: usize, motion: Motion, rects: &[(PaneId, Rect)]) -> Option<usize> {
        spatial_target(w, index, motion, rects)
    }
    /// Moves focus and returns whether anything changed.
    fn focus(&self, w: &mut Group, index: usize, motion: Motion, rects: &[(PaneId, Rect)]) -> bool {
        let Some(target) = self.target(w, index, motion, rects) else {
            return false;
        };
        let id = w.panes[target];
        w.focus(id);
        true
    }
    /// Moves the focused pane and returns whether anything changed. The
    /// default swaps it with `target`, keeping focus on it.
    fn move_pane(&self, w: &mut Group, index: usize, motion: Motion, rects: &[(PaneId, Rect)]) -> bool {
        let Some(target) = self.target(w, index, motion, rects) else {
            return false;
        };
        w.panes.swap(index, target);
        true
    }
    /// What `Act::MoveToMain` does. The default is SWM's: the focused pane
    /// and the first swap, or if that is the focused one, the first and the
    /// second. Focus stays where it was on the screen, so doing it again
    /// undoes it.
    fn promote(&self, w: &mut Group, index: usize) {
        w.panes.swap(0, index.max(1));
        w.focus(w.panes[index]);
    }
    /// The focused pane's 1-based number in the status bar.
    fn pane_number(&self, w: &Group, index: usize) -> usize {
        let _ = w;
        index + 1
    }
}

/// What arranges panes in a layout.
fn arrange(mode: Mode) -> &'static dyn Arrange {
    match mode {
        Mode::Tile => &Tile { main: Side::First },
        Mode::TileReversed => &Tile { main: Side::Second },
        Mode::Grid => &Grid { split: Axis::X },
        Mode::HorizontalGrid => &Grid { split: Axis::Y },
        Mode::Monocle => &Monocle,
        Mode::Deck => &Deck,
    }
}

/// One main pane beside a vertical stack of the rest.
struct Tile {
    main: Side,
}
impl Arrange for Tile {
    fn splits(&self, w: &Group) -> Option<Splits> {
        let (main, stack) = (0..1, 1..w.panes.len());
        Some(Splits {
            axis: Axis::X,
            groups: match self.main {
                Side::First => [main, stack],
                Side::Second => [stack, main],
            },
        })
    }
}

/// SimpleWindowManager's two-part grid: `floor(n/2)` panes in the first part
/// and the rest in the second, each divided across the other axis.
struct Grid {
    split: Axis,
}
impl Arrange for Grid {
    fn splits(&self, w: &Group) -> Option<Splits> {
        let half = w.panes.len() / 2;
        Some(Splits { axis: self.split, groups: [0..half, half..w.panes.len()] })
    }
    /// As in SWM, a grid has no main pane: the focused pane swaps with one
    /// beside it, left or right, and focus stays where it was on the
    /// screen, so doing it again undoes it. In columns that is the pane
    /// across the split. In rows it is the pane to the left in the row, or
    /// for the leftmost the one to its right; a pane alone in its row has
    /// only the one across the split to swap with.
    fn promote(&self, w: &mut Group, index: usize) {
        let half = w.panes.len() / 2;
        let row = if index < half { 0..half } else { half..w.panes.len() };
        let across = if self.split == Axis::Y && row.len() >= 2 {
            if index > row.start { index - 1 } else { index + 1 }
        } else if index >= half {
            (index - half).min(half - 1)
        } else {
            index + half
        };
        w.panes.swap(index, across);
        w.focus(w.panes[index]);
    }
}

/// The focused pane alone. Focus and moves follow list order, since hidden
/// panes have no screen position.
struct Monocle;
impl Arrange for Monocle {
    fn rectangles(&self, w: &Group, area: &Area) -> Vec<(PaneId, Rect)> {
        vec![(w.focused.unwrap_or(w.panes[0]), area.rect)]
    }
    fn target(&self, w: &Group, index: usize, motion: Motion, _: &[(PaneId, Rect)]) -> Option<usize> {
        Some(order_target(w.panes.len(), index, motion))
    }
    /// The focused pane is the first, the others keeping their order after
    /// it: a swap would show another.
    fn promote(&self, w: &mut Group, index: usize) {
        let id = w.panes.remove(index);
        w.panes.insert(0, id);
    }
}

/// The main pane beside one stack pane at a time, cycled like SimpleWindowManager.
/// As in SWM, pane order is the deck's only state: `panes[0]` is the main
/// pane and `panes[1]` the visible stack pane.
pub struct Deck;
impl Deck {
    /// Rotates the deck while focus stays on the selected side.
    pub fn cycle(w: &mut Group, forward: bool) {
        let n = w.panes.len();
        if n < 2 {
            return;
        }
        let Some(position) = w.panes.iter().position(|id| Some(*id) == w.focused) else {
            return;
        };
        if position == 0 {
            if forward {
                w.panes.rotate_left(1);
                w.panes.swap(0, 1);
            } else {
                w.panes.swap(0, n - 1);
            }
            w.focus(w.panes[0]);
        } else {
            // `reveal` keeps a focused stack pane in slot 1.
            if forward {
                w.panes[1..].rotate_left(1);
            } else {
                w.panes[1..].rotate_right(1);
            }
            w.focus(w.panes[1]);
        }
    }
}
impl Arrange for Deck {
    /// Only the main pane and the visible stack pane are laid out, one per
    /// side.
    fn splits(&self, _w: &Group) -> Option<Splits> {
        Some(Splits { axis: Axis::X, groups: [0..1, 1..2] })
    }
    /// Rotates the stack so a focused hidden pane comes to slot 1, as SWM
    /// does on arrange. Rotating keeps the stack's cyclic order.
    fn reveal(&self, w: &mut Group) {
        if let Some(position) = w.panes.iter().position(|id| Some(*id) == w.focused)
            && position > 1
        {
            w.panes[1..].rotate_left(position - 1);
        }
    }
    /// As in SWM: right from the main pane and left from the stack swap the
    /// two visible panes; up/down cycle the deck.
    fn move_pane(&self, w: &mut Group, index: usize, motion: Motion, _: &[(PaneId, Rect)]) -> bool {
        match motion {
            Motion::Down => Self::cycle(w, true),
            Motion::Up => Self::cycle(w, false),
            Motion::Right if index == 0 => w.panes.swap(0, 1),
            Motion::Left if index > 0 => w.panes.swap(0, index),
            Motion::Left | Motion::Right => return false,
        }
        true
    }
    /// Up/down cycle the deck; left focuses the main pane, right the stack.
    fn focus(&self, w: &mut Group, index: usize, motion: Motion, _: &[(PaneId, Rect)]) -> bool {
        match motion {
            Motion::Down => Self::cycle(w, true),
            Motion::Up => Self::cycle(w, false),
            Motion::Left => {
                let id = w.panes[0];
                w.focus(id);
            }
            Motion::Right if index == 0 => {
                let id = w.panes[1];
                w.focus(id);
            }
            Motion::Right => return false,
        }
        true
    }
    /// Cycling rotates `panes`, so number panes by creation order instead;
    /// IDs only increase.
    fn pane_number(&self, w: &Group, index: usize) -> usize {
        let id = w.panes[index];
        w.panes.iter().filter(|p| **p < id).count() + 1
    }
}

fn order_target(panes: usize, index: usize, motion: Motion) -> usize {
    if motion.backwards() { (index + panes - 1) % panes } else { (index + 1) % panes }
}
/// The nearest visible pane in the motion's direction, topmost or leftmost
/// on a tie, or list order when the focused pane is not on screen.
fn spatial_target(w: &Group, index: usize, motion: Motion, rects: &[(PaneId, Rect)]) -> Option<usize> {
    let focused = w.panes[index];
    let Some((_, from)) = rects.iter().find(|(id, _)| *id == focused) else {
        return Some(order_target(w.panes.len(), index, motion));
    };
    let center = from.center();
    // A target must share rows (left/right) or columns (up/down) with the
    // focused pane, so a pane in the next row is never "to the right".
    let beside = |r: &Rect| match motion {
        Motion::Left | Motion::Right => r.top < from.bottom && r.bottom > from.top,
        Motion::Up | Motion::Down => r.left < from.right && r.right > from.left,
    };
    // The nearest column (or row) wins; within it, the top (or leftmost)
    // pane, so a tall pane beside a stack always lands on the first one.
    let key = |r: &Rect| {
        let cross = match motion {
            Motion::Left | Motion::Right => r.top,
            Motion::Up | Motion::Down => r.left,
        };
        (motion.along(center, r.center()).round(), cross)
    };
    let (id, _) = rects
        .iter()
        .filter(|(id, r)| *id != focused && beside(r) && motion.along(center, r.center()) > 0.5)
        .min_by(|(_, a), (_, b)| {
            let (a, b) = (key(a), key(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        })?;
    w.panes.iter().position(|p| p == id)
}
/// Panes arranged by a layout: which they are and in what order, the one
/// with focus, and the layout. A workspace has one for its tiled panes,
/// and each of its floats is one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub panes: Vec<PaneId>,
    pub focused: Option<PaneId>,
    pub layout: Mode,
}
impl Default for Group {
    fn default() -> Self {
        Self { panes: Vec::new(), focused: None, layout: Mode::Tile }
    }
}
impl Group {
    pub fn focus(&mut self, id: PaneId) {
        self.focused = Some(id);
        self.reveal();
    }
    /// Put `pane` in, after pane `after`, or last when that is not there. It
    /// has focus if `focus` or nothing has. One that does is the first of a
    /// deck, as in SWM, with the one that was first beside it; one that does
    /// not leaves the pane with focus on screen.
    pub fn add(&mut self, pane: PaneId, after: Option<PaneId>, focus: bool) {
        let focus = focus || self.focused.is_none();
        let after = self.panes.iter().position(|id| Some(*id) == after);
        let at = match after {
            _ if focus && self.layout == Mode::Deck => 0,
            Some(at) => at + 1,
            None => self.panes.len(),
        };
        self.panes.insert(at, pane);
        if focus {
            self.focused = Some(pane);
        }
        self.reveal();
    }
    pub fn set_layout(&mut self, layout: Mode) {
        self.layout = layout;
        self.reveal();
    }
    /// Lets the layout reorder panes so the focused one is on screen, after
    /// focus, layout, or pane order changes.
    fn reveal(&mut self) {
        if self.panes.len() >= 2 {
            arrange(self.layout).reveal(self);
        }
    }
    fn focused_index(&self) -> Option<usize> {
        self.panes.iter().position(|id| Some(*id) == self.focused)
    }
    /// Where each visible pane goes, as decided by the layout. A single pane
    /// fills the area in every layout.
    pub fn rects(&self, within: &Within) -> Vec<(PaneId, Rect)> {
        if self.panes.is_empty() {
            return Vec::new();
        }
        let area = Area::new(within, self.panes.len());
        if let [only] = self.panes[..] {
            return vec![(only, area.rect)];
        }
        arrange(self.layout).rectangles(self, &area)
    }
    /// Where pane `pane` goes: where it is, or for one the layout keeps
    /// behind another, where it is once it has focus. None for a pane the
    /// group has not.
    pub fn rect_of(&self, pane: PaneId, within: &Within) -> Option<Rect> {
        let of = |group: &Self| group.rects(within).into_iter().find(|(id, _)| *id == pane).map(|(_, rect)| rect);
        of(self).or_else(|| {
            let mut shown = self.clone();
            shown.focused = Some(pane);
            shown.reveal();
            of(&shown)
        })
    }
    /// Moves focus, or with `moving` moves the focused pane. `rects` are this
    /// group's current rectangles. Returns whether anything changed.
    pub fn step(&mut self, motion: Motion, moving: bool, rects: &[(PaneId, Rect)]) -> bool {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return false;
        };
        let arrange = arrange(self.layout);
        if !moving {
            return arrange.focus(self, index, motion, rects);
        }
        let moved = arrange.move_pane(self, index, motion, rects);
        self.reveal();
        moved
    }
    /// Moves the focused pane as far as it goes toward `motion`, laid out
    /// `within`: in Monocle to the start or end of the stack, in Deck one
    /// step as `step` does, and otherwise swap after swap until nothing
    /// lies further that way. Returns whether anything changed.
    pub fn far(&mut self, motion: Motion, within: &Within) -> bool {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return false;
        };
        match self.layout {
            Mode::Monocle => {
                let id = self.panes.remove(index);
                let to = if motion.backwards() { 0 } else { self.panes.len() };
                self.panes.insert(to, id);
                return to != index;
            }
            Mode::Deck => {
                let rects = self.rects(within);
                return self.step(motion, true, &rects);
            }
            _ => {}
        }
        let mut moved = false;
        // Each swap goes strictly further, so there are at most n - 1.
        for _ in 1..self.panes.len() {
            let rects = self.rects(within);
            if !self.step(motion, true, &rects) {
                break;
            }
            moved = true;
        }
        moved
    }
    /// The focused pane's number for the status bar, or 0 without focus.
    pub fn pane_number(&self) -> usize {
        self.focused_index().map_or(0, |index| arrange(self.layout).pane_number(self, index))
    }

    /// Do `act` to the group, laid out `within`: what a motion reaches
    /// depends on it. Returns whether anything changed.
    pub fn act(&mut self, act: &Act, within: &Within) -> bool {
        let before = self.clone();
        match act {
            Act::Focus { pane } => {
                if self.panes.contains(pane) {
                    self.focus(*pane);
                }
            }
            Act::SetMode { mode } => self.set_layout(*mode),
            Act::Navigate { motion, moving } => {
                let rects = self.rects(within);
                self.step(*motion, *moving, &rects);
            }
            Act::MoveFar { motion } => {
                self.far(*motion, within);
            }
            Act::MoveToMain => {
                if let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) {
                    arrange(self.layout).promote(self, index);
                }
            }
        }
        *self != before
    }
}

/// One thing a user does to a group of panes. A window asks its session
/// daemon to do it, having tried it on the group as it has it to know
/// whether it would change anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    /// Focus goes to `pane`, which is in the group.
    Focus { pane: PaneId },
    SetMode { mode: Mode },
    /// Focus goes one pane in a direction, or with `moving` the pane with
    /// focus does, in the group as it is laid out where it is shown: the
    /// daemon that keeps a workspace knows where that is, see
    /// `layout::Space`.
    Navigate { motion: Motion, moving: bool },
    /// The pane with focus goes as far in a direction as the layout allows.
    MoveFar { motion: Motion },
    /// The pane with focus and the first swap, or if the first has it, that
    /// and the second. In a grid, which has no main pane, it swaps with one
    /// beside it, left or right. Focus stays where it was on the screen. In
    /// monocle the pane with focus is the first, and has it still.
    MoveToMain,
}
#[cfg(test)]
mod tests {
    use super::*;

    fn group(layout: Mode, panes: &[u32], focused: u32) -> Group {
        let mut group = Group { layout, panes: panes.to_vec(), ..Group::default() };
        group.focus(focused);
        group
    }
    const SCREEN: Within = Within { left: 0.0, top: 0.0, width: 1000.0, height: 800.0, outer_gap: 4.0, inner_gap: 4.0 };

    #[test]
    fn a_pane_has_the_whole_cells_its_terminal_has_room_for() {
        let cells = Cells { scale: 1.0, cell_width: 9, cell_height: 18, edge_x: 4, edge_y: 4, padding: 0.0 };
        // 724 pixels less 4 at the edges is 80 cells of 9; a pixel less is 79.
        assert_eq!(cells.grid(724, 436), (80, 24));
        assert_eq!(cells.grid(723, 435), (79, 23));
        // There is always a cell.
        assert_eq!(cells.grid(3, 0), (1, 1));
        // A pane's frame takes its padding off each side, and pixels are
        // whole: 364.4 points less 8 is 356 pixels, 39 cells and 4 over.
        let framed = Cells { padding: 4.0, ..cells };
        let rect = Rect { left: 10.0, top: 20.0, right: 374.4, bottom: 220.0 };
        assert_eq!(framed.pixels(rect), (356, 192));
        assert_eq!(framed.fit(rect), (39, 10));
        // One too small for its padding keeps a point.
        let small = Rect { left: 0.0, top: 0.0, right: 5.0, bottom: 5.0 };
        assert_eq!(framed.pixels(small), (1, 1));
        // On a screen with more pixels to a point both are scaled.
        let dense = Cells { scale: 1.5, cell_width: 14, cell_height: 27, edge_x: 8, ..cells };
        assert_eq!(dense.pixels(rect), (547, 300));
        assert_eq!(dense.fit(rect), (38, 10));
    }

    #[test]
    fn what_a_user_does_is_done_to_a_group_and_says_whether_it_changed_it() {
        let mut tiled = group(Mode::Tile, &[1, 2, 3], 1);
        let go = |motion, moving| Act::Navigate { motion, moving };
        // Focus follows the screen, and a move swaps with what it reaches.
        assert!(tiled.act(&go(Motion::Right, false), &SCREEN));
        assert!(tiled.act(&go(Motion::Down, false), &SCREEN));
        assert_eq!(tiled.focused, Some(3));
        assert!(!tiled.act(&go(Motion::Down, false), &SCREEN));
        assert!(tiled.act(&go(Motion::Left, true), &SCREEN));
        assert_eq!((tiled.panes.clone(), tiled.focused), (vec![3, 2, 1], Some(3)));
        assert!(tiled.act(&Act::MoveFar { motion: Motion::Right }, &SCREEN));
        assert_eq!((tiled.panes.clone(), tiled.focused), (vec![2, 3, 1], Some(3)));
        assert!(tiled.act(&Act::MoveToMain, &SCREEN));
        assert_eq!((tiled.panes.clone(), tiled.focused), (vec![3, 2, 1], Some(2)));
        // A layout gives its panes fixed shares: the main pane has half,
        // and the others share the rest equally.
        let rects = tiled.rects(&SCREEN);
        let width = |pane: u32| rects.iter().find(|(id, _)| *id == pane).map(|(_, rect)| rect.width()).unwrap();
        let height = |pane: u32| rects.iter().find(|(id, _)| *id == pane).map(|(_, rect)| rect.height()).unwrap();
        assert_eq!(width(3), width(2));
        assert_eq!((height(2), height(3)), (height(1), height(2) * 2.0 + 4.0));
        // A layout shows the pane with focus: a deck brings it forward.
        let mut deck = group(Mode::Tile, &[1, 2, 3, 4], 4);
        assert!(deck.act(&Act::SetMode { mode: Mode::Deck }, &SCREEN));
        assert_eq!(deck.panes, vec![1, 4, 2, 3]);
        assert!(deck.act(&Act::Focus { pane: 3 }, &SCREEN));
        assert_eq!(deck.panes[1], 3);
        assert!(!deck.act(&Act::Focus { pane: 9 }, &SCREEN));
    }

    #[test]
    fn move_to_main_swaps_with_the_first_and_focus_keeps_its_place() {
        // The position with focus, and the order after.
        let tile = [(0, [2, 1, 3, 4]), (1, [2, 1, 3, 4]), (2, [3, 2, 1, 4]), (3, [4, 2, 3, 1])];
        // A deck shows no more than two.
        for (mode, cases) in [(Mode::Tile, &tile[..]), (Mode::TileReversed, &tile[..]), (Mode::Deck, &tile[..2])] {
            for &(position, swapped) in cases {
                let before = group(mode, &[1, 2, 3, 4], position as u32 + 1);
                let mut panes = before.clone();
                assert!(panes.act(&Act::MoveToMain, &SCREEN));
                assert_eq!((&panes.panes[..], panes.focused), (&swapped[..], Some(swapped[position])), "{mode:?}, at {position}");
                // Again puts them back.
                assert!(panes.act(&Act::MoveToMain, &SCREEN));
                assert_eq!(panes, before);
            }
            assert!(!group(mode, &[1], 1).act(&Act::MoveToMain, &SCREEN));
        }
        // In monocle the pane that shows is the one that did.
        let mut monocle = group(Mode::Monocle, &[1, 2, 3, 4], 3);
        assert!(monocle.act(&Act::MoveToMain, &SCREEN));
        assert_eq!(monocle, group(Mode::Monocle, &[3, 1, 2, 4], 3));
        assert!(!monocle.act(&Act::MoveToMain, &SCREEN));
    }

    #[test]
    fn move_to_main_in_a_grid_swaps_left_and_right_and_focus_keeps_its_place() {
        // Panes, the focused position, and the position it swaps with. In
        // columns it is SimpleWindowManager's table: the pane across.
        let columns =
            [(2, 0, 1), (2, 1, 0), (4, 0, 2), (4, 1, 3), (4, 2, 0), (4, 3, 1), (5, 0, 2), (5, 1, 3), (5, 2, 0), (5, 3, 1), (5, 4, 1)];
        // In rows it is the pane beside it in its row, and only for a pane
        // alone in its row the one across.
        let rows = [
            (2, 0, 1), (2, 1, 0), (3, 0, 1), (3, 1, 2), (3, 2, 1), (4, 0, 1), (4, 1, 0), (4, 2, 3), (4, 3, 2),
            (5, 0, 1), (5, 1, 0), (5, 2, 3), (5, 3, 2), (5, 4, 3),
        ];
        for (mode, cases) in [(Mode::Grid, &columns[..]), (Mode::HorizontalGrid, &rows[..])] {
            for &(count, position, across) in cases {
                let panes: Vec<u32> = (1..=count).collect();
                let mut grid = group(mode, &panes, panes[position]);
                assert!(grid.act(&Act::MoveToMain, &SCREEN));
                let mut swapped = panes.clone();
                swapped.swap(position, across);
                assert_eq!((grid.panes.clone(), grid.focused), (swapped, Some(panes[across])), "{count} panes, at {position}");
                // Again puts them back.
                assert!(grid.act(&Act::MoveToMain, &SCREEN));
                assert_eq!((grid.panes.clone(), grid.focused), (panes.clone(), Some(panes[position])));
            }
            assert!(!group(mode, &[1], 1).act(&Act::MoveToMain, &SCREEN));
        }
    }

    #[test]
    fn an_act_is_read_as_it_was_written() {
        let acts = [Act::Focus { pane: 10 }, Act::Navigate { motion: Motion::Up, moving: true }, Act::MoveToMain];
        for act in &acts {
            let text = serde_json::to_string(act).unwrap();
            assert_eq!(&serde_json::from_str::<Act>(&text).unwrap(), act, "{text}");
        }
    }
}

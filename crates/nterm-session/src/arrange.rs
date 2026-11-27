//! How a group of panes is arranged, and what each thing a user does to
//! one does to it: where the panes go, what resizing does, and how focus
//! moves. The session daemon decides with this and a window draws with it,
//! so they agree. Each layout is one type implementing `Arrange`.
//!
//! A group is of panes by whatever names them: a window's own numbers for
//! its panes, or the daemon's.
use crate::layout::Mode;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range};

/// How far a resize key moves a divider, as a fraction of the space it
/// splits, and how far it moves when nudged.
pub const RESIZE_STEP: f32 = 0.05;
pub const NUDGE_RESIZE_STEP: f32 = 0.01;

/// What names a pane.
pub trait Id: Copy + Ord + std::fmt::Debug + 'static {}
impl<T: Copy + Ord + std::fmt::Debug + 'static> Id for T {}

/// A rectangle on the screen, in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Rect {
    /// What every rectangle joined to gives that rectangle.
    pub const NOTHING: Self =
        Self { left: f32::INFINITY, top: f32::INFINITY, right: f32::NEG_INFINITY, bottom: f32::NEG_INFINITY };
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
    fn union(&self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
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
    fn sound(&self) -> bool {
        [self.left, self.top, self.width, self.height, self.outer_gap, self.inner_gap]
            .iter()
            .all(|number| number.is_finite())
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

/// The smallest a pane gets along a divided axis, when it fits.
const MINIMUM: f32 = 48.0;

fn length(rect: Rect, axis: Axis) -> f32 {
    match axis {
        Axis::X => rect.width(),
        Axis::Y => rect.height(),
    }
}
/// The left (X) or top (Y) edge of `rect`.
fn start(rect: Rect, axis: Axis) -> f32 {
    match axis {
        Axis::X => rect.left,
        Axis::Y => rect.top,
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
    /// The space `split` divides along `axis`: everything but one gap.
    fn split_space(&self, axis: Axis) -> f32 {
        (length(self.rect, axis) - self.gap).max(0.0)
    }
    /// Splits along `axis`, giving the first part `ratio` (0.1 to 0.9) of the
    /// space, with at least `MINIMUM` pixels on each side when it fits.
    fn split(&self, axis: Axis, ratio: f32) -> (Rect, Rect) {
        let (b, gap) = (self.rect, self.gap);
        let available = self.split_space(axis);
        let minimum = MINIMUM.min(available / 2.0);
        let first = (available * ratio.clamp(0.1, 0.9)).clamp(minimum, available - minimum);
        match axis {
            Axis::X => (Rect { right: b.left + first, ..b }, Rect { left: b.left + first + gap, ..b }),
            Axis::Y => (Rect { bottom: b.top + first, ..b }, Rect { top: b.top + first + gap, ..b }),
        }
    }
    /// Each pane's guaranteed minimum, and the space shared out by weight,
    /// when `partition` divides `rect` among `panes` along `axis`.
    fn partition_space(&self, rect: Rect, panes: usize, axis: Axis) -> (f32, f32) {
        let panes = panes.max(1);
        let available = (length(rect, axis) - self.gap * (panes - 1) as f32).max(0.0);
        let minimum = MINIMUM.min(available / panes as f32);
        (minimum, (available - minimum * panes as f32).max(0.0))
    }
    /// Divides `rect` among `ids` along `axis` in proportion to their weights,
    /// keeping a `MINIMUM` per pane when it fits.
    fn partition<P: Id>(&self, rect: Rect, ids: &[P], axis: Axis, weights: Option<&BTreeMap<P, f32>>) -> Vec<(P, Rect)> {
        let horizontal = axis == Axis::X;
        let (minimum, extra) = self.partition_space(rect, ids.len(), axis);
        let total = total_weight(weights, ids);
        let mut start = if horizontal { rect.left } else { rect.top };
        ids.iter()
            .enumerate()
            .map(|(i, id)| {
                let end = if i + 1 == ids.len() {
                    if horizontal { rect.right } else { rect.bottom }
                } else {
                    start + minimum + extra * weight(weights, *id) / total
                };
                let pane =
                    if horizontal { Rect { left: start, right: end, ..rect } } else { Rect { top: start, bottom: end, ..rect } };
                start = end + self.gap;
                (*id, pane)
            })
            .collect()
    }
}

/// A pane's weight within its stack; panes without one weigh 1.
fn weight<P: Id>(weights: Option<&BTreeMap<P, f32>>, id: P) -> f32 {
    weights.and_then(|weights| weights.get(&id)).copied().unwrap_or(1.0)
}
fn total_weight<P: Id>(weights: Option<&BTreeMap<P, f32>>, ids: &[P]) -> f32 {
    ids.iter().map(|id| weight(weights, *id)).sum()
}

/// How a layout divides space: one split along `axis`, then each side's
/// panes stacked across it. Drawing, keyboard resizing and mouse resizing all
/// follow this, so they agree on which panes share a divider.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Splits {
    axis: Axis,
    /// The side whose share `main_ratio` is.
    main: Side,
    /// Positions in `panes` on each side, in screen order (left or top first).
    groups: [Range<usize>; 2],
}

/// A movable divider. Identified by the panes it separates rather than its
/// position, so it stays the same divider while the window or other panes
/// change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DividerId<P> {
    /// The outer split.
    Main,
    /// Between two neighbors in a stack.
    Between(P, P),
}
/// Where a divider is on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerAt<P> {
    pub id: DividerId<P>,
    /// The direction it moves: `X` for a vertical line.
    pub axis: Axis,
    /// Its position along `axis`, in the middle of the gap.
    pub at: f32,
    /// The gap it sits in.
    pub gap: f32,
    /// The rectangle it runs across, end to end.
    pub span: Rect,
}

impl Splits {
    fn pair_group<P: Id>(&self, w: &Group<P>, a: P, b: P) -> Option<Range<usize>> {
        self.groups.iter().find(|g| w.panes[(*g).clone()].windows(2).any(|p| p == [a, b])).cloned()
    }
    /// The dividers that can move: the outer split when there is space to
    /// divide, and those between neighbors in a stack with room above the
    /// minimum. `rects` are this layout's rectangles.
    fn dividers<P: Id>(&self, w: &Group<P>, area: &Area, rects: &[(P, Rect)]) -> Vec<DividerAt<P>> {
        let rect = |id| rects.iter().find(|(i, _)| *i == id).unwrap().1;
        let span = |ids: &[P]| ids.iter().fold(Rect::NOTHING, |r, id| r.union(rect(*id)));
        let end = |r: Rect, axis| start(r, axis) + length(r, axis) + area.gap / 2.0;
        let mut result = Vec::new();
        if area.split_space(self.axis) > 0.0 {
            let first = span(&w.panes[self.groups[0].clone()]);
            result.push(DividerAt {
                id: DividerId::Main,
                axis: self.axis,
                at: end(first, self.axis),
                gap: area.gap,
                span: area.rect,
            });
        }
        let across = self.axis.cross();
        for group in &self.groups {
            let ids = &w.panes[group.clone()];
            let whole = span(ids);
            if ids.len() < 2 || area.partition_space(whole, ids.len(), across).1 <= 0.0 {
                continue;
            }
            for pair in ids.windows(2) {
                result.push(DividerAt {
                    id: DividerId::Between(pair[0], pair[1]),
                    axis: across,
                    at: end(rect(pair[0]), across),
                    gap: area.gap,
                    span: whole,
                });
            }
        }
        result
    }
    /// Moves a divider so its center is at `to`, as far as the limits allow.
    /// Solves `split` or `partition` for the ratio or weights that put it
    /// there. `rects` are this layout's rectangles before the move.
    fn move_divider<P: Id>(&self, w: &mut Group<P>, area: &Area, rects: &[(P, Rect)], id: DividerId<P>, to: f32) {
        let edge = to - area.gap / 2.0;
        match id {
            DividerId::Main => {
                let available = area.split_space(self.axis);
                if available <= 0.0 {
                    return;
                }
                let first = (edge - start(area.rect, self.axis)) / available;
                let ratio = match self.main {
                    Side::First => first,
                    Side::Second => 1.0 - first,
                };
                w.main_ratio = ratio.clamp(0.1, 0.9);
            }
            DividerId::Between(a, b) => {
                let Some(group) = self.pair_group(w, a, b) else {
                    return;
                };
                let rect = |id| rects.iter().find(|(i, _)| *i == id).map(|(_, rect)| *rect);
                let (Some(ra), Some(rb)) = (rect(a), rect(b)) else { return };
                let across = self.axis.cross();
                let whole = w.panes[group.clone()]
                    .iter()
                    .filter_map(|id| rect(*id))
                    .fold(Rect::NOTHING, |r, rect| r.union(rect));
                // `partition` gives each pane the minimum plus a share of the
                // rest by weight, so `a`'s share of the pair's room above the
                // minimum is its share of their combined weight.
                let (minimum, _) = area.partition_space(whole, group.len(), across);
                let room = length(ra, across) + length(rb, across) - 2.0 * minimum;
                if room <= 0.0 {
                    return;
                }
                let share = ((edge - start(ra, across) - minimum) / room).clamp(0.05, 0.95);
                let total = weight(w.sizes(), a) + weight(w.sizes(), b);
                let weights = w.weights_mut();
                weights.insert(a, total * share);
                weights.insert(b, total * (1.0 - share));
            }
        }
    }
    fn rectangles<P: Id>(&self, w: &Group<P>, area: &Area) -> Vec<(P, Rect)> {
        let ratio = match self.main {
            Side::First => w.main_ratio,
            Side::Second => 1.0 - w.main_ratio,
        };
        let (first, second) = area.split(self.axis, ratio);
        let across = self.axis.cross();
        let [a, b] = &self.groups;
        let mut result = area.partition(first, &w.panes[a.clone()], across, w.sizes());
        result.extend(area.partition(second, &w.panes[b.clone()], across, w.sizes()));
        result
    }
}

/// A layout's behavior. `Group` checks the shared preconditions first:
/// every method sees at least two panes, and `index` is the focused pane's
/// position in `w.panes`.
trait Arrange<P: Id> {
    /// How the layout divides space, or `None` when nothing is split. The
    /// default `rectangles` and `resize` follow it.
    fn splits(&self, _w: &Group<P>) -> Option<Splits> {
        None
    }
    /// Where each visible pane goes. The default lays out `splits`.
    fn rectangles(&self, w: &Group<P>, area: &Area) -> Vec<(P, Rect)> {
        match self.splits(w) {
            Some(splits) => splits.rectangles(w, area),
            None => vec![(w.panes[0], area.rect)],
        }
    }
    /// Reorders panes so the focused one is on screen, after focus, layout,
    /// or pane order changes. The default does nothing.
    fn reveal(&self, _w: &mut Group<P>) {}
    /// Moves a divider on the focused pane's edge along `axis`: the outer
    /// split, or within its side of `splits` the one before it, or with
    /// `far` the one after it, by `step` of the space they share: positive
    /// moves it right or down.
    fn resize(&self, w: &mut Group<P>, index: usize, axis: Axis, far: bool, step: f32) {
        let Some(splits) = self.splits(w) else {
            return;
        };
        if axis == splits.axis {
            resize_main(w, step, splits.main == Side::Second);
        } else if let Some(group) = splits.groups.into_iter().find(|g| g.contains(&index)) {
            resize_within(w, index, group, far, step);
        }
    }
    /// The pane a motion from the focused pane reaches. The default is the
    /// nearest visible pane in that direction.
    fn target(&self, w: &Group<P>, index: usize, motion: Motion, rects: &[(P, Rect)]) -> Option<usize> {
        spatial_target(w, index, motion, rects)
    }
    /// Moves focus and returns whether anything changed.
    fn focus(&self, w: &mut Group<P>, index: usize, motion: Motion, rects: &[(P, Rect)]) -> bool {
        let Some(target) = self.target(w, index, motion, rects) else {
            return false;
        };
        let id = w.panes[target];
        w.focus(id);
        true
    }
    /// Moves the focused pane and returns whether anything changed. The
    /// default swaps it with `target`, keeping focus on it.
    fn move_pane(&self, w: &mut Group<P>, index: usize, motion: Motion, rects: &[(P, Rect)]) -> bool {
        let Some(target) = self.target(w, index, motion, rects) else {
            return false;
        };
        w.panes.swap(index, target);
        true
    }
    /// The focused pane's 1-based number in the status bar.
    fn pane_number(&self, w: &Group<P>, index: usize) -> usize {
        let _ = w;
        index + 1
    }
}

/// What arranges panes in a layout.
fn arrange<P: Id>(mode: Mode) -> &'static dyn Arrange<P> {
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
impl<P: Id> Arrange<P> for Tile {
    fn splits(&self, w: &Group<P>) -> Option<Splits> {
        let (main, stack) = (0..1, 1..w.panes.len());
        Some(Splits {
            axis: Axis::X,
            main: self.main,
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
impl<P: Id> Arrange<P> for Grid {
    fn splits(&self, w: &Group<P>) -> Option<Splits> {
        let half = w.panes.len() / 2;
        Some(Splits { axis: self.split, main: Side::First, groups: [0..half, half..w.panes.len()] })
    }
}

/// The focused pane alone. Focus and moves follow list order, since hidden
/// panes have no screen position.
struct Monocle;
impl<P: Id> Arrange<P> for Monocle {
    fn rectangles(&self, w: &Group<P>, area: &Area) -> Vec<(P, Rect)> {
        vec![(w.focused.unwrap_or(w.panes[0]), area.rect)]
    }
    fn target(&self, w: &Group<P>, index: usize, motion: Motion, _: &[(P, Rect)]) -> Option<usize> {
        Some(order_target(w.panes.len(), index, motion))
    }
}

/// The main pane beside one stack pane at a time, cycled like SimpleWindowManager.
/// As in SWM, pane order is the deck's only state: `panes[0]` is the main
/// pane and `panes[1]` the visible stack pane.
pub struct Deck;
impl Deck {
    /// Rotates the deck while focus stays on the selected side.
    pub fn cycle<P: Id>(w: &mut Group<P>, forward: bool) {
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
impl<P: Id> Arrange<P> for Deck {
    /// Only the main pane and the visible stack pane are laid out, one per
    /// side, so only the outer split resizes.
    fn splits(&self, _w: &Group<P>) -> Option<Splits> {
        Some(Splits { axis: Axis::X, main: Side::First, groups: [0..1, 1..2] })
    }
    /// Rotates the stack so a focused hidden pane comes to slot 1, as SWM
    /// does on arrange. Rotating keeps the stack's cyclic order.
    fn reveal(&self, w: &mut Group<P>) {
        if let Some(position) = w.panes.iter().position(|id| Some(*id) == w.focused)
            && position > 1
        {
            w.panes[1..].rotate_left(position - 1);
        }
    }
    /// As in SWM: right from the main pane and left from the stack swap the
    /// two visible panes; up/down cycle the deck.
    fn move_pane(&self, w: &mut Group<P>, index: usize, motion: Motion, _: &[(P, Rect)]) -> bool {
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
    fn focus(&self, w: &mut Group<P>, index: usize, motion: Motion, _: &[(P, Rect)]) -> bool {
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
    fn pane_number(&self, w: &Group<P>, index: usize) -> usize {
        let id = w.panes[index];
        w.panes.iter().filter(|p| **p < id).count() + 1
    }
}

fn order_target(panes: usize, index: usize, motion: Motion) -> usize {
    if motion.backwards() { (index + panes - 1) % panes } else { (index + 1) % panes }
}
/// The nearest visible pane in the motion's direction, topmost or leftmost
/// on a tie, or list order when the focused pane is not on screen.
fn spatial_target<P: Id>(w: &Group<P>, index: usize, motion: Motion, rects: &[(P, Rect)]) -> Option<usize> {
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
/// Moves the outer split. With the main pane on the second side, growing the
/// first part shrinks the main pane.
fn resize_main<P: Id>(w: &mut Group<P>, delta: f32, reversed: bool) {
    let sign = if reversed { -1.0 } else { 1.0 };
    w.main_ratio = (w.main_ratio + sign * delta).clamp(0.1, 0.9);
}
/// Moves the divider between the focused pane and a neighbor in `group`: the
/// one before it, or with `far` the one after it, or whichever it has. Keeps
/// each pane at least 5% of the pair's combined weight.
fn resize_within<P: Id>(w: &mut Group<P>, index: usize, group: Range<usize>, far: bool, delta: f32) {
    if !group.contains(&index) || group.len() < 2 {
        return;
    }
    let i = index - group.start;
    let boundary = if far { i.min(group.len() - 2) } else { i.saturating_sub(1) };
    let (a, b) = (w.panes[group.start + boundary], w.panes[group.start + boundary + 1]);
    let before = weight(w.sizes(), a);
    let after = weight(w.sizes(), b);
    let total = before + after;
    let resized = (before + delta * total).clamp(total * 0.05, total * 0.95);
    let weights = w.weights_mut();
    weights.insert(a, resized);
    weights.insert(b, total - resized);
}

/// Panes arranged by a layout: which they are and in what order, the one
/// with focus, the layout and the sizes it gives them. A workspace has one
/// for its tiled panes, and each of its floats is one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Group<P: Ord> {
    pub panes: Vec<P>,
    pub focused: Option<P>,
    pub layout: Mode,
    pub main_ratio: f32,
    /// Each layout's pane sizes within its groups, by pane; a missing pane
    /// weighs 1.0. Kept per layout because layouts group panes differently.
    pub pane_weights: BTreeMap<Mode, BTreeMap<P, f32>>,
}
impl<P: Ord> Default for Group<P> {
    fn default() -> Self {
        Self { panes: Vec::new(), focused: None, layout: Mode::Tile, main_ratio: 0.5, pane_weights: BTreeMap::new() }
    }
}
impl<P: Id> Group<P> {
    pub fn focus(&mut self, id: P) {
        self.focused = Some(id);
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
            arrange::<P>(self.layout).reveal(self);
        }
    }
    pub fn remove(&mut self, id: P) {
        let position = self.panes.iter().position(|p| *p == id).unwrap_or(0);
        self.panes.retain(|p| *p != id);
        for weights in self.pane_weights.values_mut() {
            weights.remove(&id);
        }
        if self.focused == Some(id) {
            self.focused = self.panes.get(position.min(self.panes.len().saturating_sub(1))).copied();
        }
        self.reveal();
    }
    /// The current layout's pane weights, when any pane has one.
    fn sizes(&self) -> Option<&BTreeMap<P, f32>> {
        self.pane_weights.get(&self.layout)
    }
    pub fn weights_mut(&mut self) -> &mut BTreeMap<P, f32> {
        self.pane_weights.entry(self.layout).or_default()
    }
    fn focused_index(&self) -> Option<usize> {
        self.panes.iter().position(|id| Some(*id) == self.focused)
    }
    /// Where each visible pane goes, as decided by the layout. A single pane
    /// fills the area in every layout.
    pub fn rects(&self, within: &Within) -> Vec<(P, Rect)> {
        if self.panes.is_empty() {
            return Vec::new();
        }
        let area = Area::new(within, self.panes.len());
        if let [only] = self.panes[..] {
            return vec![(only, area.rect)];
        }
        arrange::<P>(self.layout).rectangles(self, &area)
    }
    /// Where pane `pane` goes: where it is, or for one the layout keeps
    /// behind another, where it is once it has focus. None for a pane the
    /// group has not.
    pub fn rect_of(&self, pane: P, within: &Within) -> Option<Rect> {
        let of = |group: &Self| group.rects(within).into_iter().find(|(id, _)| *id == pane).map(|(_, rect)| rect);
        of(self).or_else(|| {
            let mut shown = self.clone();
            shown.focused = Some(pane);
            shown.reveal();
            of(&shown)
        })
    }
    /// The dividers the mouse can move, in screen order.
    pub fn dividers_in(&self, within: &Within) -> Vec<DividerAt<P>> {
        let Some(splits) = self.splits() else {
            return Vec::new();
        };
        let area = Area::new(within, self.panes.len());
        splits.dividers(self, &area, &self.rects(within))
    }
    /// Moves a divider so its center is at `to` along its axis, as far as
    /// minimum sizes allow. Does nothing if the divider no longer exists.
    pub fn drag(&mut self, within: &Within, id: DividerId<P>, to: f32) {
        let Some(splits) = self.splits() else {
            return;
        };
        let area = Area::new(within, self.panes.len());
        let rects = self.rects(within);
        splits.move_divider(self, &area, &rects, id, to);
    }
    fn splits(&self) -> Option<Splits> {
        if self.panes.len() < 2 {
            return None;
        }
        arrange::<P>(self.layout).splits(self)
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
        let step = if nudge { NUDGE_RESIZE_STEP } else { RESIZE_STEP };
        let step = if forward { step } else { -step };
        arrange::<P>(self.layout).resize(self, index, axis, far, step);
    }
    /// Moves focus, or with `moving` moves the focused pane. `rects` are this
    /// group's current rectangles. Returns whether anything changed.
    pub fn step(&mut self, motion: Motion, moving: bool, rects: &[(P, Rect)]) -> bool {
        let Some(index) = self.focused_index().filter(|_| self.panes.len() >= 2) else {
            return false;
        };
        let arrange = arrange::<P>(self.layout);
        if !moving {
            return arrange.focus(self, index, motion, rects);
        }
        let moved = arrange.move_pane(self, index, motion, rects);
        self.reveal();
        moved
    }
    /// Which ways the move keys can move the focused pane, given this
    /// group's current `rects`: left, right, up and down.
    pub fn sides(&self, rects: &[(P, Rect)]) -> [bool; 4] {
        [Motion::Left, Motion::Right, Motion::Up, Motion::Down].map(|motion| self.clone().step(motion, true, rects))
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
        self.focused_index().map_or(0, |index| arrange::<P>(self.layout).pane_number(self, index))
    }

    /// Do `act` to the group. Returns whether anything changed.
    pub fn act(&mut self, act: &Act<P>) -> bool {
        let before = self.clone();
        match act {
            Act::Focus { pane } => {
                if self.panes.contains(pane) {
                    self.focus(*pane);
                }
            }
            Act::SetMode { mode } => self.set_layout(*mode),
            Act::SetMainRatio { ratio } => self.main_ratio = ratio.clamp(0.1, 0.9),
            Act::Navigate { motion, moving, within } => {
                let rects = self.rects(within);
                self.step(*motion, *moving, &rects);
            }
            Act::MoveFar { motion, within } => {
                self.far(*motion, within);
            }
            Act::Resize { horizontal, far, forward, nudge } => self.resize_by(*horizontal, *far, *forward, *nudge),
            Act::MoveToMain => {
                if let Some(index) = self.focused_index() {
                    let id = self.panes.remove(index);
                    self.panes.insert(0, id);
                }
            }
            Act::Reset => {
                self.main_ratio = 0.5;
                self.pane_weights.remove(&self.layout);
            }
            Act::MoveDivider { divider, to, within } => self.drag(within, *divider, *to),
        }
        // Sizes that say nothing are not kept.
        self.pane_weights.retain(|_, weights| !weights.is_empty());
        let mut before = before;
        before.pane_weights.retain(|_, weights| !weights.is_empty());
        *self != before
    }
}

/// One thing a user does to a group of panes. A window asks its session
/// daemon to do it, and does it itself to a group the daemon does not keep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act<P> {
    /// Focus goes to `pane`, which is in the group.
    Focus { pane: P },
    SetMode { mode: Mode },
    /// The main pane's share of the group, 0.1 to 0.9.
    SetMainRatio { ratio: f32 },
    /// Focus goes one pane in a direction, or with `moving` the pane with
    /// focus does, in the group as it is laid out `within`.
    Navigate { motion: Motion, moving: bool, within: Within },
    /// The pane with focus goes as far in a direction as the layout allows.
    MoveFar { motion: Motion, within: Within },
    /// A divider on an edge of the pane with focus moves one step: see
    /// `Group::resize_by`.
    Resize { horizontal: bool, far: bool, forward: bool, nudge: bool },
    /// The pane with focus is the first.
    MoveToMain,
    /// The layout's sizes are as they were at first.
    Reset,
    /// A divider is dragged: its middle goes to `to` along its axis, in the
    /// group as it is laid out `within`.
    MoveDivider { divider: DividerId<P>, to: f32, within: Within },
}
impl<P: Copy> Act<P> {
    /// The same of panes by other names, which `name` gives. `None` when
    /// a pane has none.
    pub fn of<Q>(&self, name: impl Fn(P) -> Option<Q>) -> Option<Act<Q>> {
        Some(match self {
            Self::Focus { pane } => Act::Focus { pane: name(*pane)? },
            Self::SetMode { mode } => Act::SetMode { mode: *mode },
            Self::SetMainRatio { ratio } => Act::SetMainRatio { ratio: *ratio },
            Self::Navigate { motion, moving, within } => {
                Act::Navigate { motion: *motion, moving: *moving, within: *within }
            }
            Self::MoveFar { motion, within } => Act::MoveFar { motion: *motion, within: *within },
            Self::Resize { horizontal, far, forward, nudge } => {
                Act::Resize { horizontal: *horizontal, far: *far, forward: *forward, nudge: *nudge }
            }
            Self::MoveToMain => Act::MoveToMain,
            Self::Reset => Act::Reset,
            Self::MoveDivider { divider, to, within } => {
                let divider = match divider {
                    DividerId::Main => DividerId::Main,
                    DividerId::Between(a, b) => DividerId::Between(name(*a)?, name(*b)?),
                };
                Act::MoveDivider { divider, to: *to, within: *within }
            }
        })
    }
    /// Whether its numbers are numbers.
    pub fn sound(&self) -> bool {
        match self {
            Self::SetMainRatio { ratio } => ratio.is_finite(),
            Self::Navigate { within, .. } | Self::MoveFar { within, .. } => within.sound(),
            Self::MoveDivider { to, within, .. } => to.is_finite() && within.sound(),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(layout: Mode, panes: &[u32], focused: u32) -> Group<u32> {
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
        let go = |motion, moving| Act::Navigate { motion, moving, within: SCREEN };
        // Focus follows the screen, and a move swaps with what it reaches.
        assert!(tiled.act(&go(Motion::Right, false)));
        assert!(tiled.act(&go(Motion::Down, false)));
        assert_eq!(tiled.focused, Some(3));
        assert!(!tiled.act(&go(Motion::Down, false)));
        assert!(tiled.act(&go(Motion::Left, true)));
        assert_eq!((tiled.panes.clone(), tiled.focused), (vec![3, 2, 1], Some(3)));
        assert!(tiled.act(&Act::MoveFar { motion: Motion::Right, within: SCREEN }));
        assert_eq!(tiled.panes[0], 2);
        assert!(tiled.act(&Act::MoveToMain));
        assert_eq!(tiled.panes, vec![3, 2, 1]);
        assert!(!tiled.act(&Act::MoveToMain));
        // Sizes, by the keys and by a divider that is dragged, and back.
        assert!(tiled.act(&Act::Resize { horizontal: true, far: false, forward: true, nudge: false }));
        assert!((tiled.main_ratio - 0.55).abs() < 1e-6);
        let between = tiled.dividers_in(&SCREEN).into_iter().find(|d| d.id == DividerId::Between(2, 1)).unwrap();
        assert!(tiled.act(&Act::MoveDivider { divider: between.id, to: between.at + 100.0, within: SCREEN }));
        assert!(tiled.pane_weights[&Mode::Tile][&2] > tiled.pane_weights[&Mode::Tile][&1]);
        assert!(tiled.act(&Act::Reset));
        assert_eq!((tiled.main_ratio, tiled.pane_weights.is_empty()), (0.5, true));
        assert!(!tiled.act(&Act::Reset));
        // A layout shows the pane with focus: a deck brings it forward.
        let mut deck = group(Mode::Tile, &[1, 2, 3, 4], 4);
        assert!(deck.act(&Act::SetMode { mode: Mode::Deck }));
        assert_eq!(deck.panes, vec![1, 4, 2, 3]);
        assert!(deck.act(&Act::Focus { pane: 3 }));
        assert_eq!(deck.panes[1], 3);
        assert!(!deck.act(&Act::Focus { pane: 9 }));
        assert!(deck.act(&Act::SetMainRatio { ratio: 2.0 }));
        assert_eq!(deck.main_ratio, 0.9);
    }

    #[test]
    fn an_act_is_the_same_of_panes_by_other_names_and_in_a_message() {
        let acts: Vec<Act<u64>> = vec![
            Act::Focus { pane: 10 },
            Act::Navigate { motion: Motion::Up, moving: true, within: SCREEN },
            Act::MoveDivider { divider: DividerId::Between(10, 20), to: 12.5, within: SCREEN },
            Act::MoveDivider { divider: DividerId::Main, to: 1.0, within: SCREEN },
            Act::Resize { horizontal: false, far: true, forward: false, nudge: true },
            Act::Reset,
        ];
        let name = |pane: u64| u32::try_from(pane / 10).ok().filter(|number| *number < 3);
        for act in &acts {
            let named = act.of(name).unwrap();
            let text = serde_json::to_string(&named).unwrap();
            assert_eq!(serde_json::from_str::<Act<u32>>(&text).unwrap(), named, "{text}");
            assert!(named.sound());
        }
        assert_eq!(acts[0].of(name), Some(Act::Focus { pane: 1 }));
        // A pane with no name there, and numbers that are none.
        assert_eq!(Act::Focus { pane: 90u64 }.of(name), None);
        assert!(!Act::<u32>::SetMainRatio { ratio: f32::NAN }.sound());
        let nowhere = Within { width: f32::INFINITY, ..SCREEN };
        assert!(!Act::<u32>::MoveFar { motion: Motion::Left, within: nowhere }.sound());
    }
}

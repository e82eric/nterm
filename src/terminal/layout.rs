//! A window's side of how panes are arranged. What each layout decides,
//! where panes go, what resizing does and how focus moves, is
//! `nterm_session::arrange`, which the session daemon decides with too.
//! Here is what a window adds: its own rectangles and its gaps.
use super::workspace::{Appearance, Group};
use egui::Rect;
use nterm_session::arrange;
pub(super) use nterm_session::arrange::{Axis, Motion, Within};
#[cfg(test)]
pub(super) use nterm_session::arrange::Deck;
#[cfg(test)]
use super::workspace::Layout;

/// A movable divider, by the panes it separates.
pub(super) type DividerId = arrange::DividerId<u64>;
/// Where a divider is on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DividerAt {
    pub(super) id: DividerId,
    /// The direction it moves: `X` for a vertical line.
    pub(super) axis: Axis,
    /// Its position along `axis`, in the middle of the gap.
    pub(super) at: f32,
    /// The gap it sits in.
    pub(super) gap: f32,
    /// The rectangle it runs across, end to end.
    pub(super) span: Rect,
}

/// Where a group is laid out: in `bounds`, with the gaps of `style`.
pub(super) fn within(bounds: Rect, style: &Appearance) -> Within {
    Within {
        left: bounds.left(),
        top: bounds.top(),
        width: bounds.width(),
        height: bounds.height(),
        outer_gap: style.outer_gap,
        inner_gap: style.inner_gap,
    }
}
fn seen(rect: arrange::Rect) -> Rect {
    Rect::from_min_max(egui::pos2(rect.left, rect.top), egui::pos2(rect.right, rect.bottom))
}
#[cfg(test)]
fn told(rects: &[(u64, Rect)]) -> Vec<(u64, arrange::Rect)> {
    let told = |rect: &Rect| arrange::Rect { left: rect.left(), top: rect.top(), right: rect.right(), bottom: rect.bottom() };
    rects.iter().map(|(id, rect)| (*id, told(rect))).collect()
}

/// A group as a window sees it: laid out in a rectangle of the window's,
/// with the gaps its appearance gives.
pub(super) trait Laid {
    /// Where each visible pane goes. A single pane fills the area.
    fn rectangles(&self, bounds: Rect, style: &Appearance) -> Vec<(u64, Rect)>;
    /// The dividers the mouse can move, in screen order.
    fn dividers(&self, bounds: Rect, style: &Appearance) -> Vec<DividerAt>;
    /// Which ways the move keys can move the focused pane: left, right, up
    /// and down.
    fn move_sides(&self, bounds: Rect, style: &Appearance) -> [bool; 4];
    #[cfg(test)]
    fn move_divider(&mut self, bounds: Rect, style: &Appearance, id: DividerId, to: f32);
    #[cfg(test)]
    fn navigate(&mut self, motion: Motion, moving: bool, rects: &[(u64, Rect)]) -> bool;
    #[cfg(test)]
    fn move_far(&mut self, motion: Motion, bounds: Rect, style: &Appearance) -> bool;
    #[cfg(test)]
    fn weights(&self) -> std::collections::BTreeMap<u64, f32>;
}
impl Laid for Group {
    fn rectangles(&self, bounds: Rect, style: &Appearance) -> Vec<(u64, Rect)> {
        self.rects(&within(bounds, style)).into_iter().map(|(id, rect)| (id, seen(rect))).collect()
    }
    fn dividers(&self, bounds: Rect, style: &Appearance) -> Vec<DividerAt> {
        let seen = |d: arrange::DividerAt<u64>| DividerAt { id: d.id, axis: d.axis, at: d.at, gap: d.gap, span: seen(d.span) };
        self.dividers_in(&within(bounds, style)).into_iter().map(seen).collect()
    }
    fn move_sides(&self, bounds: Rect, style: &Appearance) -> [bool; 4] {
        self.sides(&self.rects(&within(bounds, style)))
    }
    #[cfg(test)]
    fn move_divider(&mut self, bounds: Rect, style: &Appearance, id: DividerId, to: f32) {
        self.drag(&within(bounds, style), id, to);
    }
    #[cfg(test)]
    fn navigate(&mut self, motion: Motion, moving: bool, rects: &[(u64, Rect)]) -> bool {
        self.step(motion, moving, &told(rects))
    }
    #[cfg(test)]
    fn move_far(&mut self, motion: Motion, bounds: Rect, style: &Appearance) -> bool {
        self.far(motion, &within(bounds, style))
    }
    #[cfg(test)]
    fn weights(&self) -> std::collections::BTreeMap<u64, f32> {
        self.pane_weights.get(&self.layout).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace(layout: Layout, panes: &[u64], focused: u64) -> Group {
        let mut w = Group::default();
        w.layout = layout;
        w.panes = panes.to_vec();
        w.focus(focused);
        w
    }
    fn rects(w: &Group) -> Vec<(u64, Rect)> {
        let bounds = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        w.rectangles(bounds, &Appearance::default())
    }
    #[test]
    fn tile_focus_follows_the_screen_and_moves_swap_with_the_target() {
        let mut w = workspace(Layout::Tile, &[1, 2, 3], 1);
        let r = rects(&w);
        assert!(w.navigate(Motion::Right, false, &r));
        assert_eq!(w.focused, Some(2));
        assert!(w.navigate(Motion::Down, false, &r));
        assert_eq!(w.focused, Some(3));
        // Nothing lies further down.
        assert!(!w.navigate(Motion::Down, false, &r));
        assert!(w.navigate(Motion::Left, true, &r));
        assert_eq!(w.panes, vec![3, 2, 1]);
        assert_eq!(w.focused, Some(3));
    }
    #[test]
    fn moving_from_a_tall_pane_lands_on_the_top_one_beside_it() {
        for (layout, motion) in [
            (Layout::Tile, Motion::Right),
            (Layout::TileReversed, Motion::Left),
        ] {
            let mut w = workspace(layout, &[1, 2, 3, 4], 1);
            let r = rects(&w);
            assert!(w.navigate(motion, false, &r), "{layout:?}");
            assert_eq!(w.focused, Some(2), "{layout:?}");
        }
        // Horizontal grid, one pane on top and two below: down goes left.
        let mut w = workspace(Layout::HorizontalGrid, &[1, 2, 3], 1);
        let r = rects(&w);
        assert!(w.navigate(Motion::Down, false, &r));
        assert_eq!(w.focused, Some(2));
    }
    #[test]
    fn tile_and_grid_up_and_down_stay_in_the_column() {
        for layout in [Layout::Tile, Layout::TileReversed, Layout::Grid] {
            // Tile: main pane beside two stacked. Grid: one left, two right.
            let mut w = workspace(layout, &[1, 2, 3], 1);
            let r = rects(&w);
            assert!(!w.navigate(Motion::Up, false, &r), "{layout:?}");
            assert!(!w.navigate(Motion::Down, false, &r), "{layout:?}");
        }
    }
    #[test]
    fn horizontal_grid_left_and_right_stay_in_the_row() {
        // One pane on top, two below.
        let mut w = workspace(Layout::HorizontalGrid, &[1, 2, 3], 2);
        let r = rects(&w);
        assert!(!w.navigate(Motion::Left, false, &r));
        assert!(w.navigate(Motion::Right, false, &r));
        assert_eq!(w.focused, Some(3));
        assert!(!w.navigate(Motion::Right, false, &r));
        assert!(w.navigate(Motion::Up, false, &r));
        assert_eq!(w.focused, Some(1));
        assert!(!w.navigate(Motion::Left, false, &r));
        assert!(!w.navigate(Motion::Right, false, &r));
    }
    #[test]
    fn monocle_follows_list_order() {
        let mut w = workspace(Layout::Monocle, &[1, 2, 3], 1);
        let r = rects(&w);
        assert!(w.navigate(Motion::Left, false, &r));
        assert_eq!(w.focused, Some(3));
    }
    #[test]
    fn deck_moves_match_swm() {
        let mut w = workspace(Layout::Deck, &[1, 2, 3], 2);
        let r = rects(&w);
        // Up/down cycle the stack, like focusing.
        assert!(w.navigate(Motion::Down, true, &r));
        assert_eq!((w.panes.clone(), w.focused), (vec![1, 3, 2], Some(3)));
        // Left swaps the visible stack pane with the main pane.
        assert!(w.navigate(Motion::Left, true, &r));
        assert_eq!((w.panes.clone(), w.focused), (vec![3, 1, 2], Some(3)));
        assert!(!w.navigate(Motion::Left, true, &r));
        // Right swaps back.
        assert!(w.navigate(Motion::Right, true, &r));
        assert_eq!((w.panes.clone(), w.focused), (vec![1, 3, 2], Some(3)));
        assert!(!w.navigate(Motion::Right, true, &r));
    }
    #[test]
    fn deck_left_and_right_switch_between_main_and_stack() {
        let mut w = workspace(Layout::Deck, &[1, 2, 3], 3);
        let r = rects(&w);
        assert!(w.navigate(Motion::Left, false, &r));
        assert_eq!(w.focused, Some(1));
        assert!(w.navigate(Motion::Right, false, &r));
        assert_eq!(w.focused, Some(3));
        assert!(!w.navigate(Motion::Right, false, &r));
    }
    #[test]
    fn deck_keeps_a_focused_stack_pane_visible_through_main_focus() {
        let mut w = workspace(Layout::Deck, &[1, 2, 3, 4, 5], 1);
        // Clicking or Lua-focusing a hidden pane rotates it into view.
        w.focus(4);
        assert_eq!(w.panes, vec![1, 4, 5, 2, 3]);
        let r = rects(&w);
        assert!(w.navigate(Motion::Left, false, &r));
        assert_eq!(w.focused, Some(1));
        assert_eq!(rects(&w)[1].0, 4);
        assert!(w.navigate(Motion::Right, false, &r));
        assert_eq!(w.focused, Some(4));
        // Closing the visible stack pane shows the next one.
        w.remove(4);
        assert_eq!((w.panes[1], w.focused), (5, Some(5)));
    }
    #[test]
    fn deck_numbers_panes_by_creation_order_through_cycling() {
        let mut w = workspace(Layout::Deck, &[1, 2, 3], 2);
        assert_eq!(w.pane_number(), 2);
        Deck::cycle(&mut w, true);
        assert_eq!(w.focused, Some(3));
        assert_eq!(w.pane_number(), 3);
        w.layout = Layout::Tile;
        assert_eq!(w.pane_number(), 2);
    }
}

//! A window's side of how panes are arranged. What each layout decides,
//! where panes go and how focus moves, is
//! `nterm_session::arrange`, which the session daemon decides with too.
//! Here is what a window adds: its own rectangles and its gaps.
use super::workspace::{Appearance, Group};
use egui::Rect;
use nterm_session::arrange;
use nterm_session::protocol::PaneId;
pub(super) use nterm_session::arrange::{Motion, Within};
#[cfg(test)]
pub(super) use nterm_session::arrange::Deck;
#[cfg(test)]
use super::workspace::Layout;

/// Where `group`, a float's or the tiled panes, is laid out in `bounds`
/// with the gaps of `style`: as its daemon reckons it.
fn within(group: &Group, bounds: Rect, float: bool, style: &Appearance) -> Within {
    let bounds = arrange::Rect { left: bounds.left(), top: bounds.top(), right: bounds.right(), bottom: bounds.bottom() };
    nterm_session::layout::within(bounds, float, group.panes.len(), style.outer_gap, style.inner_gap)
}
fn seen(rect: arrange::Rect) -> Rect {
    Rect::from_min_max(egui::pos2(rect.left, rect.top), egui::pos2(rect.right, rect.bottom))
}
#[cfg(test)]
fn told(rects: &[(PaneId, Rect)]) -> Vec<(PaneId, arrange::Rect)> {
    let told = |rect: &Rect| arrange::Rect { left: rect.left(), top: rect.top(), right: rect.right(), bottom: rect.bottom() };
    rects.iter().map(|(id, rect)| (*id, told(rect))).collect()
}

/// A group as a window sees it: laid out in a rectangle of the window's,
/// with the gaps its appearance gives a float's panes (`float`) or the
/// tiled ones.
pub(super) trait Laid {
    /// Where each visible pane goes. A single pane fills the area.
    fn rectangles(&self, bounds: Rect, float: bool, style: &Appearance) -> Vec<(PaneId, Rect)>;
    /// Which ways the move keys can move the focused pane: left, right, up
    /// and down.
    fn move_sides(&self, bounds: Rect, float: bool, style: &Appearance) -> [bool; 4];
    /// Whether there is space around its panes, where their frames are
    /// painted: not around one tiled pane, whatever gaps `style` has.
    fn spaced(&self, bounds: Rect, float: bool, style: &Appearance) -> bool;
    #[cfg(test)]
    fn navigate(&mut self, motion: Motion, moving: bool, rects: &[(PaneId, Rect)]) -> bool;
    #[cfg(test)]
    fn move_far(&mut self, motion: Motion, bounds: Rect, style: &Appearance) -> bool;
}
impl Laid for Group {
    fn rectangles(&self, bounds: Rect, float: bool, style: &Appearance) -> Vec<(PaneId, Rect)> {
        self.rects(&within(self, bounds, float, style)).into_iter().map(|(id, rect)| (id, seen(rect))).collect()
    }
    fn move_sides(&self, bounds: Rect, float: bool, style: &Appearance) -> [bool; 4] {
        self.sides(&self.rects(&within(self, bounds, float, style)))
    }
    fn spaced(&self, bounds: Rect, float: bool, style: &Appearance) -> bool {
        let within = within(self, bounds, float, style);
        within.inner_gap > 0.0 || within.outer_gap > 0.0
    }
    #[cfg(test)]
    fn navigate(&mut self, motion: Motion, moving: bool, rects: &[(PaneId, Rect)]) -> bool {
        self.step(motion, moving, &told(rects))
    }
    #[cfg(test)]
    fn move_far(&mut self, motion: Motion, bounds: Rect, style: &Appearance) -> bool {
        self.far(motion, &within(self, bounds, false, style))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workspace(layout: Layout, panes: &[PaneId], focused: PaneId) -> Group {
        let mut w = Group::default();
        w.layout = layout;
        w.panes = panes.to_vec();
        w.focus(focused);
        w
    }
    fn rects(w: &Group) -> Vec<(PaneId, Rect)> {
        let bounds = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        w.rectangles(bounds, false, &Appearance::default())
    }
    #[test]
    fn a_window_draws_a_group_where_its_daemon_reckons_it() {
        use nterm_session::{arrange::Cells, layout::Space};
        let tiled = Rect::from_min_size(egui::pos2(3.0, 5.0), egui::vec2(1000.0, 800.0));
        let float = Rect::from_min_size(egui::pos2(103.0, 85.0), egui::vec2(800.0, 640.0));
        let said = |rect: Rect| arrange::Rect { left: rect.left(), top: rect.top(), right: rect.right(), bottom: rect.bottom() };
        // As the window passes it for the tiled panes: the gaps it was
        // given, also for one pane.
        let style = Appearance { outer_gap: 6.0, inner_gap: 4.0, ..Appearance::default() };
        for panes in [1, 2, 3] {
            assert_eq!((style.tiled(panes).outer_gap, style.tiled(panes).inner_gap), (6.0, 4.0));
        }
        let space = Space {
            cells: Cells { scale: 1.0, cell_width: 9, cell_height: 18, edge_x: 0, edge_y: 0, padding: 0.0 },
            bounds: said(tiled),
            outer_gap: style.outer_gap,
            inner_gap: style.inner_gap,
            float: said(float),
        };
        for layout in [Layout::Tile, Layout::Monocle, Layout::Deck, Layout::Grid] {
            for (floats, panes) in [(false, &[1][..]), (false, &[1, 2, 3]), (true, &[1]), (true, &[1, 2])] {
                let group = workspace(layout, panes, 1);
                let drawn = group.rectangles(if floats { float } else { tiled }, floats, &style);
                assert_eq!(told(&drawn), group.rects(&space.within(floats, panes.len())), "{layout:?} {floats} {panes:?}");
                // One pane is all of the space, a float's too, and one
                // tiled pane has no frame painted around it.
                if let [only] = panes {
                    assert_eq!(drawn, [(*only, if floats { float } else { tiled })]);
                }
                if !floats {
                    assert_eq!(group.spaced(tiled, false, &style.tiled(panes.len())), panes.len() > 1);
                }
                // A float's panes are a gap in from its edge.
                if floats && panes.len() == 2 && layout != Layout::Monocle {
                    assert_eq!((drawn[0].1.left(), drawn[0].1.top()), (float.left() + 4.0, float.top() + 4.0), "{layout:?}");
                }
            }
        }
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
        // Only the arithmetic: a deck with its panes rotated numbers
        // them by their ids. That a window's panes have the ids their
        // daemon gives, so that a deck taken numbers its panes as the
        // window that left it did, is not what this shows.
        let taken = workspace(Layout::Deck, &[1, 4, 2, 3], 4);
        assert_eq!((taken.pane_number(), taken.panes.len()), (4, 4));
    }
}

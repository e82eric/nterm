//! How a workspace is painted, for the window that shows it and for its
//! miniature in the picker alike: see `miniature`. Only painting is here.
//! What a window does to the panes it shows, as sizing their shells, is not.
use super::{
    layout::Laid as _,
    workspace::{Appearance, Group, Layout},
};
use egui::{Painter, Rect};
use nterm_session::{layout::Workspace as Saved, protocol::PaneId};

/// How much of the background is laid over what is behind a float.
pub(super) const DIM: f32 = 90.0 / 255.0;

/// A workspace to paint.
pub(super) struct Painting<'a> {
    pub(super) layout: &'a Saved,
    pub(super) style: &'a Appearance,
    /// Where its tiled panes go.
    pub(super) content: Rect,
    /// Where the float that shows goes.
    pub(super) float: Rect,
    /// Whether what has focus is highlighted.
    pub(super) marked: bool,
}

impl Painting<'_> {
    fn shown_float(&self) -> Option<&nterm_session::layout::Group> {
        self.layout.floats.iter().find(|float| Some(float.id) == self.layout.visible)
    }

    /// Paint the tiled panes. `picture` paints what a pane shows in the place
    /// it is given for it, whose corners have the radius it is given.
    pub(super) fn tiled(&self, painter: &Painter, mut picture: impl FnMut(&Painter, PaneId, Rect, f32)) {
        let group = &self.layout.tiled.arranged;
        let style = self.style.tiled(group.panes.len());
        let framed = group.spaced(self.content, false, &style);
        let marked = self.marked && self.shown_float().is_none();
        for (pane, rect) in visible(group, self.content, false, &style) {
            if framed {
                style.paint_frame(painter, rect, marked && group.focused == Some(pane));
            }
            painter.rect_filled(rect, style.corner_radius, crate::colors::palette().background);
            picture(painter, pane, style.content_rect(rect), style.content_radius(rect));
        }
    }

    /// Paint where the tiled pane with focus is among those the layout hides,
    /// unless a float shows.
    pub(super) fn tiled_dots(&self, painter: &Painter) {
        if self.shown_float().is_none() {
            pane_dots(painter, &self.layout.tiled.arranged, self.content, false, self.style);
        }
    }

    /// Paint the float that shows, if one does, over the tiled panes, which it
    /// dims by `dim`. `picture` is as for `tiled`.
    pub(super) fn float(&self, painter: &Painter, dim: f32, mut picture: impl FnMut(&Painter, PaneId, Rect, f32)) {
        let Some(shown) = self.shown_float() else { return };
        let (group, style, rect) = (&shown.arranged, self.style, self.float);
        let background = crate::colors::palette().background;
        painter.rect_filled(self.content, 0.0, background.gamma_multiply(dim));
        // With several panes the highlight is on the one with focus, also when
        // the layout shows one of them at a time.
        let several = group.panes.len() > 1;
        style.paint_frame(painter, rect, self.marked && !several);
        painter.rect_filled(rect, style.corner_radius, background);
        // The float's frame is around them all, so they cast no shadows.
        let inside = Appearance { shadow_size: 0.0, ..style.clone() };
        for (pane, rect) in visible(group, rect, true, style) {
            if several {
                inside.paint_frame(painter, rect, self.marked && group.focused == Some(pane));
            }
            picture(painter, pane, style.content_rect(rect), style.content_radius(rect));
        }
        pane_dots(painter, group, rect, true, style);
        // Where the float is among the workspace's, in the order they were
        // made.
        let made = self.layout.made_first();
        if made.len() > 1 {
            let position = made.iter().position(|float| float.id == shown.id).unwrap_or(0) + 1;
            dots(painter, rect, position, made.len());
        }
    }
}

/// The panes of `group` that its layout shows and that have any room.
fn visible(group: &Group, bounds: Rect, float: bool, style: &Appearance) -> impl Iterator<Item = (PaneId, Rect)> {
    let rects = group.rectangles(bounds, float, style);
    rects.into_iter().filter(|(_, rect)| rect.width() >= 1.0 && rect.height() >= 1.0)
}

/// Layouts that hide panes show where the focused one sits among them.
fn pane_dots(painter: &Painter, group: &Group, bounds: Rect, float: bool, style: &Appearance) {
    let hides = match group.layout {
        Layout::Monocle => group.panes.len() > 1,
        Layout::Deck => group.panes.len() > 2,
        _ => false,
    };
    let focused = visible(group, bounds, float, style).find(|(pane, _)| group.focused == Some(*pane));
    if let Some((_, rect)) = focused.filter(|_| hides) {
        dots(painter, rect, group.pane_number(), group.panes.len());
    }
}

/// Shows where the visible pane sits among panes the layout hides:
/// pagination dots set into the right of its top border, the current one
/// in the accent colour. Past `MAX_DOTS` panes it shows "N / M" instead.
fn dots(
    painter: &Painter,
    rect: Rect,
    position: usize,
    count: usize,
) {
    const MAX_DOTS: usize = 9;
    const RADIUS: f32 = 3.0;
    const SPACING: f32 = 11.0;
    let palette = crate::colors::palette();
    let y = rect.top();
    let galley = (count > MAX_DOTS).then(|| {
        painter.layout_no_wrap(
            format!("{position} / {count}"),
            egui::FontId::monospace(11.0),
            palette.accent,
        )
    });
    let width = galley
        .as_ref()
        .map_or(SPACING * (count - 1) as f32 + RADIUS * 2.0, |galley| {
            galley.size().x
        });
    // Cut the border behind the indicator so it sits in the line, clear
    // of the rounded corner.
    let size = egui::vec2(width + 14.0, RADIUS * 2.0 + 4.0);
    let gap =
        egui::Rect::from_center_size(egui::pos2(rect.right() - 18.0 - size.x / 2.0, y), size);
    painter.rect_filled(gap, 0.0, palette.background);
    if let Some(galley) = galley {
        let at = gap.center() - galley.size() / 2.0;
        painter.galley(at, galley, palette.accent);
        return;
    }
    let first = gap.center().x - SPACING * (count - 1) as f32 / 2.0;
    for index in 0..count {
        let center = egui::pos2(first + SPACING * index as f32, y);
        if index + 1 == position {
            painter.circle_filled(center, RADIUS, palette.accent);
        } else {
            painter.circle_filled(center, RADIUS - 0.5, palette.muted_text);
        }
    }
}

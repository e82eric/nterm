//! A small drawing of a workspace or of a waiting session, in the preview
//! of the picker of workspaces.
//!
//! Every pane keeps the last frame its terminal drew, also while its
//! workspace is hidden, and a hidden terminal goes on drawing as its shell
//! writes. The miniature of a workspace is what the window would paint with
//! those frames, made smaller as a whole: see `workspace_paint`. No terminal
//! draws again for it.
//!
//! A waiting session has no panes here. Once the selection has rested on
//! its row, its daemon is asked for the rows that each of its shells shows,
//! and again every so often. A grid draws them as a pane of this window would
//! be drawn, on a thread of its own; the preview of the session whose row the
//! selection left is drawn until each has a frame. The daemon does not count
//! any of it as showing the session.

use super::{TerminalView, shown::ShownWorkspaces, workspace::PaneAt, workspace_paint::Painting};
use crate::actions::AppAction;
use crate::grid::live::{Fit, Live};
use crate::grid::{PainterFactory, Picture};
use nfm_page_renderer::{PaintCallback, Shrunk};
use nterm_session::{layout::Workspace as Saved, protocol::PaneId};
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// Session `id` of `listing`, waiting in its daemon: how its daemon last
/// said it is laid out, and the shells to look at to draw it, which are
/// the tiled ones and those of the float that shows. `None` when it is
/// not waiting.
fn to_look_at(listing: &crate::session::Listing, id: &str) -> Option<(Saved, Vec<PaneId>)> {
    let saved = listing.sessions.iter().find(|session| session.id == id).and_then(super::workspace_picker::waits)?;
    let inside: &[PaneId] = saved.visible_float().map_or(&[], |float| &float.arranged.panes);
    let shells = saved.tiled.arranged.panes.iter().chain(inside).copied().filter(|pane| listing.has_shell(*pane)).collect();
    Some((saved.clone(), shells))
}

/// The gap around the miniature inside the preview, in points.
const MARGIN: f32 = 6.0;
/// The shortest time between two pictures of a waiting session's shell. A
/// shell that writes much is not worth more of them.
const PICTURES: Duration = Duration::from_millis(50);
/// How long the selection rests on a row before its session is looked at. A
/// grid is made for each shell where the window draws, and takes that much of
/// a frame: a selection that is moving makes none.
const REST: Duration = Duration::from_millis(100);
/// How long the preview of the row the selection left is still drawn while
/// the next is not ready. One that never is must not leave it there.
const STALE: Duration = Duration::from_secs(1);

/// The waiting session whose row is selected, and what its shells show.
struct Peek {
    /// How its daemon said the session is laid out when it was first looked
    /// at. None for one that waited no more by then, which has no panes
    /// either.
    layout: Option<Saved>,
    /// Each shell of its tiled panes and of the float that shows.
    panes: Vec<Looking>,
}

impl Peek {
    /// Whether every pane has a frame, so that drawing this shows the
    /// session. One with no panes waits for nothing.
    fn ready(&self) -> bool {
        self.panes.iter().all(|looking| looking.drawn.is_some())
    }

    /// Look at each shell a waiting session shows. One that cannot be looked
    /// at comes back with no panes, so that it is not asked about again every
    /// frame.
    fn open(ctx: &egui::Context, held: &crate::session::Held, painters: &PainterFactory) -> Self {
        // One that waits no more has nothing to look at.
        let listing = crate::session::sessions(&held.place);
        let looked_at = listing.and_then(|listing| {
            let (layout, shells) = to_look_at(&listing, &held.id)?;
            let look = |pane| Looking::at(ctx, &listing, pane, painters);
            Some((layout, shells.into_iter().filter_map(look).collect()))
        });
        let (layout, panes) = looked_at.unzip();
        Self { layout, panes: panes.unwrap_or_default() }
    }
}

/// Which of two previews of waiting sessions is drawn: `new`, of the row
/// selected, once it is `ready`, and until then `old`, of the row the
/// selection left, so that nothing empty is drawn between the two. With no
/// old one the new one is drawn as far as it has come.
fn shown<'a, T>(new: Option<&'a T>, ready: bool, old: Option<&'a T>) -> Option<&'a T> {
    match (new, old) {
        (Some(new), _) if ready => Some(new),
        (_, Some(old)) => Some(old),
        (new, None) => new,
    }
}

/// Where the selection is among the waiting sessions, and since when: what
/// decides when one is looked at. With it, what is kept of the row the
/// selection has left.
struct Rest {
    selected: Option<crate::session::Held>,
    since: Instant,
    /// The preview of the row the selection left, drawn until the next one
    /// is ready.
    left: Option<Peek>,
}

impl Default for Rest {
    fn default() -> Self {
        Self { selected: None, since: Instant::now(), left: None }
    }
}

impl Rest {
    /// The selection is on `selected` at `now`: a waiting session's row, or
    /// some other row or none. Whether it has just moved there, and how long
    /// until it has rested there: nothing once it has.
    fn on(&mut self, selected: Option<&crate::session::Held>, now: Instant) -> (bool, Duration) {
        let moved = self.selected.as_ref() != selected;
        if moved {
            self.selected = selected.cloned();
            self.since = now;
        }
        (moved, REST.saturating_sub(now.saturating_duration_since(self.since)))
    }
}

/// One of a waiting session's shells, looked at.
struct Looking {
    pane: PaneId,
    live: Live,
    picture: RefCell<Picture>,
    /// When `picture` was last given one.
    drawn: Option<Instant>,
    _watch: crate::session::Watch,
}

impl Looking {
    fn at(ctx: &egui::Context, listing: &crate::session::Listing, pane: PaneId, painters: &PainterFactory) -> Option<Self> {
        let woken = ctx.clone();
        let live = painters.live(move || crate::app::wake(&woken));
        let live = live.map_err(|error| crate::error_log::error("pane", "A waiting shell is not drawn", &error)).ok()?;
        let watch = listing.watch(pane, live.feeder())?;
        Some(Self { pane, live, picture: RefCell::new(painters.picture()), drawn: None, _watch: watch })
    }

    /// Show what was drawn since, if the last has been seen for long enough.
    fn refresh(&mut self, ctx: &egui::Context, painters: &PainterFactory) {
        let scale = ctx.pixels_per_point();
        if let Some(cells) = painters.cells(scale) {
            self.live.fit(Fit::Cells(cells), scale);
        }
        let left = self.drawn.map_or(Duration::ZERO, |at| PICTURES.saturating_sub(at.elapsed()));
        if !left.is_zero() {
            ctx.request_repaint_after(left);
        } else if let Some(frame) = self.live.take() {
            self.picture.get_mut().show(frame);
            self.drawn = Some(Instant::now());
        }
        self.picture.get_mut().set_fill(crate::colors::palette().background);
    }
}

/// The largest rectangle shaped like `content` that fits the middle of
/// `preview`, with the margin around it. `None` when nothing useful fits.
fn fit(preview: egui::Rect, content: egui::Vec2) -> Option<egui::Rect> {
    if content.x < 1.0 || content.y < 1.0 {
        return None;
    }
    let room = preview.size() - egui::Vec2::splat(MARGIN * 2.0);
    let scale = (room.x / content.x).min(room.y / content.y);
    let size = content * scale;
    if size.x < 16.0 || size.y < 16.0 {
        return None;
    }
    Some(egui::Rect::from_center_size(preview.center(), size))
}

/// How the window draws a workspace, as its configuration says: a
/// miniature is drawn as the workspace would be.
pub(super) struct Style<'a> {
    /// How a workspace is drawn whose daemon says nothing of it.
    pub(super) configured: &'a super::workspace::Appearance,
    pub(super) floating_padding: Option<crate::config::FloatingPadding>,
}

/// The preview of the picker of workspaces: what the waiting session shows
/// whose row is selected, and what is kept of the row the selection has left.
/// A workspace of the window needs nothing kept: it is drawn by the frames its
/// own terminals have.
#[derive(Default)]
pub(super) struct Miniature {
    peek: Option<Peek>,
    rest: Rest,
}

impl Miniature {
    /// With the window's picker showing a preview for `selected`, the
    /// action of its row and where its preview is, draw it small in the
    /// middle of the preview: one of the window's `workspaces`, or a
    /// waiting session. `content` is where the window lays out its panes.
    /// Called every frame: it also looks at a waiting session, and no more, as
    /// the selection changes. `painters` make what draws one, and `on_screen`
    /// are the panes that the window shows.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        content: egui::Rect,
        selected: Option<(AppAction, egui::Rect)>,
        workspaces: &ShownWorkspaces,
        style: &Style,
        painters: &PainterFactory,
        on_screen: &[PaneAt],
    ) {
        let session = match &selected {
            Some((AppAction::AttachSession(held), _)) => Some(held),
            _ => None,
        };
        // What draws a session is made here, in the frame. So it waits until
        // the selection rests: a row passed over costs nothing.
        let (moved, wait) = self.rest.on(session, Instant::now());
        if moved {
            // What was drawn for the row left stays to be drawn until the
            // next session's is ready. One that had not come that far does
            // not, and neither does any when the row is not a session's:
            // such a row has its own preview, or none, at once.
            if let Some(peek) = self.peek.take().filter(Peek::ready) {
                self.rest.left = Some(peek);
            }
            if session.is_none() {
                self.rest.left = None;
            }
        }
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
        } else if self.peek.is_none() {
            self.peek = session.map(|held| Peek::open(ctx, held, painters));
        }
        for looking in self.peek.iter_mut().flat_map(|peek| &mut peek.panes) {
            looking.refresh(ctx, painters);
        }
        // The one left goes when the next can be drawn in its place, or has
        // had long enough to.
        if self.rest.left.is_some() {
            let stale = STALE.saturating_sub(self.rest.since.elapsed());
            if stale.is_zero() || self.peek.as_ref().is_some_and(Peek::ready) {
                self.rest.left = None;
            } else {
                ctx.request_repaint_after(stale);
            }
        }
        let Some((action, preview)) = selected else { return };
        let Some(frame) = fit(preview, content.size()) else { return };
        match action {
            // A workspace of this window, by the frames its own terminals
            // keep.
            AppAction::SelectWorkspaceId(id) => {
                let Some(workspace) = workspaces.by_id(id) else { return };
                let picture = |pane, shrunk| {
                    let laid_out = on_screen.contains(&PaneAt { workspace: id, pane });
                    Some(workspace.terminal(pane)?.terminal().miniature(shrunk, laid_out))
                };
                draw(ctx, content, frame, &workspace.layout, style, picture);
            }
            // A waiting session, by those of the grids that draw it.
            AppAction::AttachSession(_) => {
                let new = self.peek.as_ref();
                let ready = new.is_some_and(Peek::ready);
                let peek = shown(new, ready, self.rest.left.as_ref());
                let Some(peek) = peek.filter(|peek| !peek.panes.is_empty()) else { return };
                let Some(layout) = &peek.layout else { return };
                let picture = |pane, shrunk| {
                    let looking = peek.panes.iter().find(|looking| looking.pane == pane)?;
                    Some(looking.picture.borrow_mut().small(shrunk))
                };
                draw(ctx, content, frame, layout, style, picture);
            }
            _ => {}
        }
    }
}

/// Paint a workspace laid out as `layout` as the window does in `content`,
/// and shrink that to `frame`. `picture` gives what paints a pane, with its
/// last frame in it. That frame has the size its terminal had when it drew,
/// and is not fitted to the pane: it is cut off, or leaves room.
fn draw(
    ctx: &egui::Context,
    content: egui::Rect,
    frame: egui::Rect,
    layout: &Saved,
    style: &Style,
    picture: impl Fn(PaneId, Shrunk) -> Option<PaintCallback>,
) {
    let shrink = frame.width() / content.width();
    // Above the picker, which is drawn in its own layer.
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("workspace-miniature"));
    let around = content.expand(MARGIN / 2.0 / shrink);
    let painter = egui::Painter::new(ctx.clone(), layer, around);
    painter.rect_filled(around, 2.0 / shrink, crate::colors::palette().background);
    let picture = |painter: &egui::Painter, pane, rect: egui::Rect, radius: f32| {
        let scale = ctx.pixels_per_point();
        let shrunk = Shrunk { size: (rect.size() * scale).into(), radius: radius * scale };
        if let Some(callback) = picture(pane, shrunk) {
            painter.add(egui::PaintCallback { rect, callback });
        }
    };
    // As the window draws it when it is the current one, or will when
    // it has taken it.
    let own = super::workspace::appearance(layout);
    let painting = Painting {
        layout,
        style: own.as_ref().unwrap_or(style.configured),
        content,
        float: TerminalView::floating_rect(content, style.floating_padding),
        marked: true,
    };
    let painter = painter.with_clip_rect(content);
    painting.tiled(&painter, picture);
    painting.tiled_dots(&painter);
    painting.float(&painter, picture);
    let to_frame = egui::emath::TSTransform::new(frame.min - content.min * shrink, shrink);
    ctx.transform_layer_shapes(layer, to_frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::workspace_picker::tests::{group as daemons, pane, session};
    use nterm_session::layout::{GroupId, Mode};
    use nterm_session::protocol::{PaneInfo, SessionInfo};

    #[test]
    fn a_waiting_session_is_drawn_as_its_daemon_has_it() {
        let saved = Saved {
            tiled: daemons(3, &[1, 2, 3, 4], 4, Mode::Deck),
            floats: vec![daemons(8, &[7], 7, Mode::Tile), daemons(5, &[5, 6], 6, Mode::Grid)],
            visible: Some(GroupId(5)),
            name: None,
            appearance: Some(serde_json::json!({"inner_gap": 20})),
        };
        assert_eq!(saved.check(), Ok(()));
        let panes: Vec<PaneInfo> = (1..=7).map(|number| pane(number, None)).collect();
        let of = |saved: &Saved, shown| {
            let info = SessionInfo { shown, ..session("a", saved.clone(), &panes) };
            to_look_at(&crate::session::Listing::of(vec![info]), "a")
        };
        // It is laid out as its daemon says, whole: nothing is moved to
        // show it.
        let (layout, shells) = of(&saved, false).unwrap();
        assert_eq!(layout, saved);
        // The shells of the tiled panes and of the float that shows,
        // which its daemon says by its group, and not the hidden one's.
        assert_eq!(shells, [1, 2, 3, 4, 5, 6]);
        // Drawn as the session says, where it says and that can be drawn.
        let drawn = super::super::workspace::appearance;
        assert_eq!(drawn(&layout).map(|appearance| appearance.inner_gap), Some(20.0));
        let invalid = Saved { appearance: Some(serde_json::json!({"inner_gap": 1e9})), ..saved.clone() };
        assert!(drawn(&of(&invalid, false).unwrap().0).is_none());
        // With no float showing none is drawn, and its shells are not
        // looked at.
        let (hidden, shells) = of(&Saved { visible: None, ..saved.clone() }, false).unwrap();
        assert_eq!((hidden.visible, shells), (None, vec![1, 2, 3, 4]));
        // One a window shows is not waiting, and neither is one not there.
        assert!(of(&saved, true).is_none());
        assert!(to_look_at(&crate::session::Listing::of(Vec::new()), "a").is_none());
    }

    #[test]
    fn the_miniature_keeps_the_workspace_shape_in_the_middle_of_the_preview() {
        let preview = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(824.0, 212.0));
        let frame = fit(preview, egui::vec2(1600.0, 800.0)).unwrap();
        // All the height, less the margins: 400 by 200.
        assert_eq!(frame.size(), egui::vec2(400.0, 200.0));
        assert_eq!(frame.center(), preview.center());
        // A tall workspace is limited by height too, and a preview too small
        // for anything shows nothing.
        assert_eq!(fit(preview, egui::vec2(400.0, 800.0)).unwrap().size(), egui::vec2(100.0, 200.0));
        assert!(fit(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(40.0, 20.0)), egui::vec2(1600.0, 800.0)).is_none());
    }

    #[test]
    fn a_session_is_looked_at_once_the_selection_has_rested_on_its_row() {
        use crate::session::Held;
        let (one, two) = (Held::from("one"), Held::from("two"));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut rest = Rest { selected: None, since: start, left: None };
        // Onto a row: it has moved, and has all the rest to wait.
        assert_eq!(rest.on(Some(&one), at(0)), (true, REST));
        // Still there: it has not moved, and waits what is left, then nothing.
        assert_eq!(rest.on(Some(&one), at(40)), (false, REST - Duration::from_millis(40)));
        assert_eq!(rest.on(Some(&one), at(100)), (false, Duration::ZERO));
        assert_eq!(rest.on(Some(&one), at(5000)), (false, Duration::ZERO));
        // A row passed over starts the wait again, as does the next.
        assert_eq!(rest.on(Some(&two), at(5010)), (true, REST));
        assert_eq!(rest.on(Some(&one), at(5050)), (true, REST));
        assert_eq!(rest.on(Some(&one), at(5149)), (false, Duration::from_millis(1)));
    }

    #[test]
    fn the_preview_of_the_row_left_is_drawn_until_the_next_is_ready() {
        let (new, old) = ("new", "old");
        // Nothing made yet for the row selected: the one left is drawn.
        assert_eq!(shown(None, false, Some(&old)), Some(&old));
        // Made, with no frame yet: still the one left.
        assert_eq!(shown(Some(&new), false, Some(&old)), Some(&old));
        // Ready: the new one, whether or not the one left is still held.
        assert_eq!(shown(Some(&new), true, Some(&old)), Some(&new));
        assert_eq!(shown(Some(&new), true, None), Some(&new));
        // None left, as for the first row: the new one as far as it has come.
        assert_eq!(shown(Some(&new), false, None), Some(&new));
        assert_eq!(shown::<&str>(None, false, None), None);
    }

    /// What `draw` paints of a window 1000 by 800 points at half the size, at
    /// 100, 50, and the panes it asks the pictures of.
    fn painted(layout: &Saved) -> (Vec<egui::epaint::ClippedShape>, Vec<(PaneId, Shrunk)>) {
        let ctx = egui::Context::default();
        let content = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let frame = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(500.0, 400.0));
        let style = Style { configured: &Default::default(), floating_padding: None };
        let asked = std::cell::RefCell::new(Vec::new());
        let picture = |pane, shrunk| {
            asked.borrow_mut().push((pane, shrunk));
            Some(std::sync::Arc::new(()) as PaintCallback)
        };
        let mut output = ctx.run_ui(Default::default(), |ui| draw(ui.ctx(), content, frame, layout, &style, picture));
        output.textures_delta.clear();
        (output.shapes, asked.into_inner())
    }

    /// The widths and colors of the lines around panes and floats.
    fn borders(shapes: &[egui::epaint::ClippedShape]) -> Vec<(f32, egui::Color32)> {
        let border = |shape: &egui::epaint::ClippedShape| match &shape.shape {
            egui::Shape::Rect(rect) if !rect.stroke.is_empty() => Some((rect.stroke.width, rect.stroke.color)),
            _ => None,
        };
        shapes.iter().filter_map(border).collect()
    }

    #[test]
    fn a_pane_is_painted_as_large_as_in_the_window_and_then_shrunk() {
        let layout = Saved { tiled: daemons(1, &[1], 1, Mode::Tile), floats: Vec::new(), visible: None, name: None, appearance: None };
        let (shapes, asked) = painted(&layout);
        // All of the window, less the padding of 4 around it.
        assert_eq!(asked, [(1, Shrunk { size: [992.0, 792.0], radius: 0.0 })]);
        let places: Vec<_> = shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Callback(callback) => Some(callback.rect),
            _ => None,
        }).collect();
        assert_eq!(places, [egui::Rect::from_min_max(egui::pos2(102.0, 52.0), egui::pos2(598.0, 448.0))]);
    }

    #[test]
    fn a_miniature_has_the_borders_the_window_has() {
        let palette = crate::colors::palette();
        let of = |panes: &[PaneId], floats: Vec<nterm_session::layout::Group>| {
            let visible = floats.first().map(|float| float.id);
            borders(&painted(&Saved { tiled: daemons(1, panes, panes[0], Mode::Tile), floats, visible, name: None, appearance: None }).0)
        };
        let (focused, other) = ((0.75, palette.accent), (0.75, palette.border));
        // One pane has none, and of several the one with focus stands out.
        assert_eq!(of(&[1], Vec::new()), []);
        assert_eq!(of(&[1, 2], Vec::new()), [focused, other]);
        // A float has the focus: it, or the pane of it that has it.
        assert_eq!(of(&[1, 2], vec![daemons(8, &[3], 3, Mode::Tile)]), [other, other, focused]);
        assert_eq!(of(&[1], vec![daemons(8, &[3, 4], 4, Mode::Tile)]), [other, other, focused]);
    }
}

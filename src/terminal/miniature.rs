//! A small drawing of a workspace or of a waiting session, in the preview
//! of the picker of workspaces.
//!
//! Every pane keeps the last frame its terminal drew, also while its
//! workspace is hidden, and a hidden terminal goes on drawing as its shell
//! writes. The miniature of a workspace is those frames, drawn smaller and
//! laid out as the workspace lays out its panes. Nothing is drawn again for
//! it. A markdown pane has the last frame of its text there, without its
//! diagrams and the lines under its headings, which are not in it. Another
//! web pane is blank, and so are all of a waiting session's.
//!
//! A waiting session has no panes here. Once the selection has rested on
//! its row, a pane is made for each of its shells that only looks; the
//! preview of the session whose row it left is drawn until those have
//! frames. A looking pane only looks: it is the size the shell's terminal
//! has in the daemon, it is given that terminal's screen,
//! and it asks for the screen again every so often. It has no shell, takes
//! no input, and the daemon does not count it as showing the session. Its
//! frames are drawn like any other pane's.

use super::{
    Terminal, TerminalView,
    layout::Laid as _,
    shown::{Make, ShownWorkspaces},
};
use crate::actions::AppAction;
use nterm_session::{layout::Workspace as Saved, protocol::PaneId};
use std::time::{Duration, Instant};

/// Session `id` of `listing`, waiting in its daemon: how its daemon last
/// said it is laid out, and the shells to look at to draw it, which are
/// the tiled ones and those of the float that shows. `None` when it is
/// not waiting.
fn to_look_at(listing: &crate::session::Listing, id: &str) -> Option<(Saved, Vec<crate::session::Look>)> {
    let saved = listing.sessions.iter().find(|session| session.id == id).and_then(super::workspace_picker::waits)?;
    let float = saved.visible.and_then(|id| saved.floats.iter().find(|float| float.id == id));
    let inside: &[PaneId] = float.map_or(&[], |float| &float.arranged.panes);
    let shells = saved.tiled.arranged.panes.iter().chain(inside).filter_map(|pane| listing.look(*pane)).collect();
    Some((saved.clone(), shells))
}

/// The gap around the miniature inside the preview, in points.
const MARGIN: f32 = 6.0;
/// How much of what is behind a floating pane still shows, as in the window.
const DIM: f32 = 90.0 / 255.0;
/// How often a waiting session's screens are asked for again.
const REFRESH: Duration = Duration::from_secs(1);
/// How long the selection rests on a row before panes are made to look at
/// its session, and before those that looked at the row it left are
/// destroyed. Both are done where the window draws, and take that much of a
/// frame for each shell: a selection that is moving does neither.
const REST: Duration = Duration::from_millis(100);
/// How long the preview of the row the selection left is still drawn while
/// the next is not ready. One that never is must not leave it there.
const STALE: Duration = Duration::from_secs(1);
/// The pixels a looking pane is given until it has said how big its cells
/// are. Any size with room for a grid does.
const FIRST: [u32; 2] = [640, 480];

/// The waiting session whose row is selected, and the panes looking at it.
struct Peek {
    /// How its daemon said the session is laid out when the panes were
    /// made. None for one that waited no more by then, which has no
    /// panes either.
    layout: Option<Saved>,
    /// A pane for each shell of its tiled panes and of the float that
    /// shows.
    panes: Vec<Looking>,
    asked: Instant,
}

impl Peek {
    /// Whether every pane has a frame of the size it is drawn at, so that
    /// drawing this shows the session. One with no panes waits for nothing.
    fn ready(&self) -> bool {
        self.panes.iter().all(|looking| {
            let size = looking.pane.miniature().map(|(_, size)| size);
            looking.pixels.is_some() && size == looking.pixels
        })
    }

    fn into_panes(self) -> impl Iterator<Item = Terminal> {
        self.panes.into_iter().map(|looking| looking.pane)
    }

    /// Panes that look at each shell a waiting session shows, made with
    /// `make`. One that cannot be looked at comes back with no panes, so
    /// that it is not asked about again every frame.
    fn open(held: &crate::session::Held, make: Make) -> Self {
        // One that waits no more has nothing to look at.
        let listing = crate::session::sessions(&held.place);
        let (layout, shells) = listing.and_then(|listing| to_look_at(&listing, &held.id)).unzip();
        let mut panes = Vec::new();
        for shell in shells.unwrap_or_default() {
            let number = shell.info().pane;
            let grid = [shell.info().size.cols, shell.info().size.rows];
            let look = crate::session::Start::Look(Box::new(shell));
            let Ok(pane) = make(&look, &held.place) else { continue };
            panes.push(Looking { number, grid, pixels: None, pane });
        }
        Self { layout, panes, asked: Instant::now() }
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
/// decides when panes are made to look at one. With it, what is kept of the
/// rows the selection has left.
struct Rest {
    selected: Option<crate::session::Held>,
    since: Instant,
    /// The preview of the row the selection left, drawn until the next one
    /// is ready.
    left: Option<Peek>,
    /// Panes that are destroyed once the selection rests.
    closing: Vec<Terminal>,
}

impl Default for Rest {
    fn default() -> Self {
        Self { selected: None, since: Instant::now(), left: None, closing: Vec::new() }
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

/// A pane that looks at one of a waiting session's shells.
struct Looking {
    /// The daemon's number for the pane looked at.
    number: u32,
    /// The grid that pane's terminal has.
    grid: [u16; 2],
    /// The pixels this pane needs to have that grid, once its cells' size
    /// is known. It takes them some time after it is given them, and its
    /// frames before then are not shown.
    pixels: Option<[u32; 2]>,
    pane: Terminal,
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

/// Where `rect`, a part of `from`, lands when `from` is drawn as `to`.
fn place(rect: egui::Rect, from: egui::Rect, to: egui::Rect) -> egui::Rect {
    let scale = to.width() / from.width();
    egui::Rect::from_min_size(
        to.min + (rect.min - from.min) * scale,
        rect.size() * scale,
    )
}

/// The largest rectangle shaped like `size` at the top left of `rect`. A
/// pane's last frame has the shape the pane had when it drew, which is
/// not always the shape of its place now.
fn keep_shape(rect: egui::Rect, size: [u32; 2]) -> egui::Rect {
    let size = egui::vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    egui::Rect::from_min_size(rect.min, size * scale)
}

/// The last frame of a pane, and where it is in the pane. All of it in pixels.
pub(super) struct Last {
    pub(super) callback: crate::painter::PaintCallback,
    pub(super) size: [u32; 2],
    /// Where its top left is in the pane, which was `pane` large.
    pub(super) at: [u32; 2],
    pub(super) pane: [u32; 2],
}

impl Last {
    /// A frame that is all of its pane.
    fn whole((callback, size): (crate::painter::PaintCallback, [u32; 2])) -> Self {
        Self { callback, size, at: [0; 2], pane: size }
    }

    /// Where it is drawn, with its pane at the top left of `rect`.
    fn place(&self, rect: egui::Rect) -> egui::Rect {
        let pane = keep_shape(rect, self.pane);
        let scale = pane.width() / self.pane[0].max(1) as f32;
        let points = |[x, y]: [u32; 2]| egui::vec2(x as f32, y as f32) * scale;
        egui::Rect::from_min_size(pane.min + points(self.at), points(self.size))
    }
}

/// How the window draws a workspace, as its configuration says: a
/// miniature is drawn as the workspace would be.
pub(super) struct Style<'a> {
    /// How a workspace is drawn whose daemon says nothing of it.
    pub(super) configured: &'a super::workspace::Appearance,
    pub(super) floating_padding: Option<crate::config::FloatingPadding>,
}

/// The preview of the picker of workspaces: the panes that look at the
/// waiting session whose row is selected, and what is kept of the rows the
/// selection has left. A workspace of the window needs nothing kept: it is
/// drawn by the frames its own terminals have.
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
    /// Called every frame: it also makes, with `make`, and drops the panes
    /// that look at a waiting session as the selection changes.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        content: egui::Rect,
        selected: Option<(AppAction, egui::Rect)>,
        workspaces: &mut ShownWorkspaces,
        style: &Style,
        make: Make,
    ) {
        let session = match &selected {
            Some((AppAction::AttachSession(held), _)) => Some(held),
            _ => None,
        };
        // Making the panes that look at a session, and destroying those
        // that looked at the last, is work done here, in the frame. So it
        // waits until the selection rests: a row passed over costs nothing.
        let (moved, wait) = self.rest.on(session, Instant::now());
        if moved {
            let rest = &mut self.rest;
            // What was drawn for the row left stays to be drawn until the
            // next session's is ready. One that had not come that far does
            // not, and neither does any when the row is not a session's:
            // such a row has its own preview, or none, at once.
            let mut gone = Vec::new();
            match self.peek.take() {
                Some(peek) if peek.ready() => gone.extend(rest.left.replace(peek)),
                Some(peek) => gone.push(peek),
                None => {}
            }
            if session.is_none() {
                gone.extend(rest.left.take());
            }
            rest.closing.extend(gone.into_iter().flat_map(Peek::into_panes));
        }
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
        } else {
            workspaces.destroy_later(self.rest.closing.drain(..));
            if self.peek.is_none() {
                self.peek = session.map(|held| Peek::open(held, make));
            }
        }
        // The one left goes when the next can be drawn in its place, or has
        // had long enough to.
        if self.rest.left.is_some() {
            let stale = STALE.saturating_sub(self.rest.since.elapsed());
            if stale.is_zero() || self.peek.as_ref().is_some_and(Peek::ready) {
                let left = self.rest.left.take();
                workspaces.destroy_later(left.into_iter().flat_map(Peek::into_panes));
            } else {
                ctx.request_repaint_after(stale);
            }
        }
        self.refresh(ctx);
        let Some((action, preview)) = selected else { return };
        let Some(frame) = fit(preview, content.size()) else { return };
        // Above the picker, which is drawn in its own layer.
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("workspace-miniature"));
        let painter = ctx.layer_painter(layer);
        match action {
            // A workspace of this window, by the frames its own terminals
            // keep.
            AppAction::SelectWorkspaceId(id) => {
                let Some(workspace) = workspaces.by_id(id) else { return };
                let last = |pane| match workspace.terminal(pane) {
                    Some(pane) => pane.terminal().miniature().map(Last::whole),
                    None => workspace.webs.get(&pane)?.miniature(ctx.pixels_per_point()),
                };
                draw(&painter, content, frame, &workspace.layout, style, last);
            }
            // A waiting session, by those of the panes looking at it.
            AppAction::AttachSession(_) => {
                let new = self.peek.as_ref();
                let ready = new.is_some_and(Peek::ready);
                let peek = shown(new, ready, self.rest.left.as_ref());
                let Some(peek) = peek.filter(|peek| !peek.panes.is_empty()) else { return };
                let Some(layout) = &peek.layout else { return };
                // Each only at the size of the pane it looks at: a frame
                // of another is from before it had that size, and one
                // with no pixels yet has no frame to show either.
                let last = |number| {
                    let looking = peek.panes.iter().find(|looking| looking.number == number)?;
                    let last = Last::whole(looking.pane.miniature()?);
                    (last.size == looking.pixels.unwrap_or_default()).then_some(last)
                };
                draw(&painter, content, frame, layout, style, last);
            }
            _ => {}
        }
    }

    /// Keep the looking panes at their sizes, which is also what lets each
    /// ask for its first screen, and ask for the screens again when due.
    fn refresh(&mut self, ctx: &egui::Context) {
        let Some(peek) = &mut self.peek else { return };
        let scale = ctx.pixels_per_point();
        let again = peek.asked.elapsed() >= REFRESH;
        for Looking { grid, pixels, pane, .. } in &mut peek.panes {
            let [width, height] = pixels.unwrap_or(FIRST);
            let size = egui::vec2(width as f32, height as f32) / scale;
            pane.resize(egui::Rect::from_min_size(egui::Pos2::ZERO, size), scale);
            if pixels.is_none()
                && let Some((extra, cell)) = pane.pixel_metrics()
            {
                *pixels = Some([
                    u32::from(grid[0]) * cell[0] + extra[0],
                    u32::from(grid[1]) * cell[1] + extra[1],
                ]);
                ctx.request_repaint();
            }
            if again {
                pane.look_again();
            }
        }
        if again {
            peek.asked = Instant::now();
        }
        if !peek.panes.is_empty() {
            ctx.request_repaint_after(REFRESH);
        }
    }

    /// Stop looking at a waiting session. Its panes are destroyed with the
    /// others of `workspaces` that have closed.
    pub(super) fn close(&mut self, workspaces: &mut ShownWorkspaces) {
        // And what is kept from the rows the selection left.
        let peeks = self.peek.take().into_iter().chain(self.rest.left.take());
        workspaces.destroy_later(peeks.flat_map(Peek::into_panes));
        workspaces.destroy_later(self.rest.closing.drain(..));
    }

    /// Take the latest frame of each looking pane. True if any had one.
    pub(super) fn acquire_frames(&mut self) -> bool {
        let Some(peek) = &mut self.peek else { return false };
        let mut acquired = false;
        for looking in &mut peek.panes {
            acquired |= looking.pane.acquire_frame();
        }
        acquired
    }
}

/// Draw a workspace laid out as `layout` small: what the window
/// draws in `content`, in `frame`. `last` gives the last frame of a pane.
fn draw(
    painter: &egui::Painter,
    content: egui::Rect,
    frame: egui::Rect,
    layout: &Saved,
    style: &Style,
    last: impl Fn(PaneId) -> Option<Last>,
) {
    let palette = crate::colors::palette();
    let outline = |rect: egui::Rect, focused: bool| {
        let color = if focused { palette.accent } else { palette.border };
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, color), egui::StrokeKind::Inside);
    };
    // A pane's frame keeps its own shape wherever it is put. A pane
    // that has never been shown has nothing to draw.
    let draw = |pane: PaneId, rect: egui::Rect| {
        if let Some(last) = last(pane) {
            painter.with_clip_rect(rect).add(egui::PaintCallback { rect: last.place(rect), callback: last.callback });
        }
    };
    // As the window draws it when it is the current one, or will when
    // it has taken it.
    let own = super::workspace::appearance(layout);
    let own = own.as_ref().unwrap_or(style.configured);
    let floating = layout.visible.and_then(|id| layout.floats.iter().find(|float| float.id == id));
    painter.rect_filled(frame.expand(MARGIN / 2.0), 2.0, palette.background);
    let tiled = &layout.tiled.arranged;
    for (pane, rect) in tiled.rectangles(content, false, own) {
        let rect = place(rect, content, frame).shrink(0.5);
        if rect.width() < 1.0 || rect.height() < 1.0 {
            continue;
        }
        draw(pane, rect);
        outline(rect, floating.is_none() && tiled.focused == Some(pane));
    }
    // The float that shows, over the tiled panes, which it dims as in
    // the window, with its panes laid out in it.
    if let Some(group) = floating.map(|float| &float.arranged) {
        let whole = TerminalView::floating_rect(content, style.floating_padding);
        painter.rect_filled(frame, 0.0, palette.background.gamma_multiply(DIM));
        painter.rect_filled(place(whole, content, frame), 0.0, palette.background);
        let several = group.panes.len() > 1;
        for (pane, rect) in group.rectangles(whole, true, own) {
            let rect = place(rect, content, frame);
            draw(pane, rect);
            if several {
                outline(rect, group.focused == Some(pane));
            }
        }
        outline(place(whole, content, frame), !several);
    }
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
        let looked = |shells: &[crate::session::Look]| shells.iter().map(|shell| shell.info().pane).collect::<Vec<_>>();
        assert_eq!(looked(&shells), [1, 2, 3, 4, 5, 6]);
        // Drawn as the session says, where it says and that can be drawn.
        let drawn = super::super::workspace::appearance;
        assert_eq!(drawn(&layout).map(|appearance| appearance.inner_gap), Some(20.0));
        let invalid = Saved { appearance: Some(serde_json::json!({"inner_gap": 1e9})), ..saved.clone() };
        assert!(drawn(&of(&invalid, false).unwrap().0).is_none());
        // With no float showing none is drawn, and its shells are not
        // looked at.
        let (hidden, shells) = of(&Saved { visible: None, ..saved.clone() }, false).unwrap();
        assert_eq!((hidden.visible, looked(&shells)), (None, vec![1, 2, 3, 4]));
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
        let mut rest = Rest { selected: None, since: start, left: None, closing: Vec::new() };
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
        // Onto a row that is no session's, which is waited on as well:
        // the panes that looked at the one before go when it has rested.
        assert_eq!(rest.on(None, at(6000)), (true, REST));
        assert_eq!(rest.on(None, at(6100)), (false, Duration::ZERO));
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

    #[test]
    fn panes_keep_their_places_in_the_miniature() {
        let content = egui::Rect::from_min_size(egui::pos2(0.0, 30.0), egui::vec2(1000.0, 500.0));
        let frame = egui::Rect::from_min_size(egui::pos2(600.0, 100.0), egui::vec2(200.0, 100.0));
        let right_half = egui::Rect::from_min_size(egui::pos2(500.0, 30.0), egui::vec2(500.0, 500.0));
        assert_eq!(
            place(right_half, content, frame),
            egui::Rect::from_min_size(egui::pos2(700.0, 100.0), egui::vec2(100.0, 100.0))
        );
    }

    #[test]
    fn a_page_is_where_it_was_in_its_pane() {
        let callback = egui_wgpu::Callback::new_paint_callback(egui::Rect::NOTHING, Nothing).callback;
        let last = Last { callback, size: [700, 300], at: [40, 20], pane: [800, 400] };
        let cell = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 200.0));
        // The pane is a quarter as large, at the top.
        assert_eq!(last.place(cell), egui::Rect::from_min_size(egui::pos2(20.0, 15.0), egui::vec2(175.0, 75.0)));
    }

    struct Nothing;
    impl egui_wgpu::CallbackTrait for Nothing {
        fn paint(&self, _: egui::PaintCallbackInfo, _: &mut egui_wgpu::wgpu::RenderPass<'static>, _: &egui_wgpu::CallbackResources) {}
    }

    #[test]
    fn a_frame_keeps_its_shape_in_its_place() {
        let cell = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 100.0));
        // Twice as wide as tall, as the place is: it fills it.
        assert_eq!(keep_shape(cell, [800, 400]), cell);
        // Square: as tall as the place, at its left.
        assert_eq!(
            keep_shape(cell, [500, 500]),
            egui::Rect::from_min_size(cell.min, egui::vec2(100.0, 100.0))
        );
    }
}

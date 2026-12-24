//! Web panes in a window: the panes of a workspace that have no shell and
//! show a page, which a program had their daemon show. See
//! `nterm_session::web`, and `crate::web_pane` for what shows the page.
//!
//! A web pane is a pane of its workspace's layout as any other is: it is
//! tiled, floated, given focus and closed by the same changes, asked of
//! its daemon. Here it has no terminal: it is kept beside the workspace's
//! terminals, and what is done to a terminal is not done to it.
//!
//! One whose page is markdown is drawn by nterm itself: see
//! `super::markdown`.

use super::TerminalView;
use super::markdown::Markdown;
use super::workspace::{Appearance, PaneAt};
use crate::grid::PainterFactory;
use crate::picker::font::Typography;
use nterm_session::{protocol::PaneId, web::Bundle};
use std::{cell::RefCell, rc::Rc};

/// A web pane of a workspace of this window.
pub(crate) struct Web {
    /// The connection to its daemon it was described over, by its number
    /// here: its files come over that one.
    daemon: u64,
    /// What its daemon calls it.
    title: String,
    /// Why its page is not shown, where it is not: this window shows none
    /// of that daemon's, or the page could not be shown.
    note: Option<String>,
    /// Its daemon says its page is markdown: no other is shown in it, as
    /// this window was not asked whether it shows that daemon's pages.
    is_markdown: bool,
    /// That page, once its files have come. What is drawn at the pane's
    /// place has it too, for the frame.
    markdown: Option<Rc<RefCell<Markdown>>>,
    /// What the mouse last did over the page, as the page is told it.
    #[cfg(windows)]
    mouse: Mouse,
    /// What shows the page, once its files have come.
    #[cfg(windows)]
    page: Option<crate::web_pane::WebPane>,
}

/// What the mouse last did over a page.
#[cfg(windows)]
#[derive(Default)]
struct Mouse {
    /// It is over the page, which has been told so.
    over: bool,
    /// A button that went down on the page is still held: the page is
    /// told of the mouse wherever it goes.
    held: bool,
    /// The last press: when, where, of which button, and how many times
    /// in a row it has been pressed there.
    pressed: Option<(std::time::Instant, egui::Pos2, egui::PointerButton, u32)>,
}

/// What is at a web pane's place this frame, for the window to draw.
pub(super) struct WebShown {
    pub(super) at: PaneAt,
    rect: egui::Rect,
    /// The page itself shows, under what nterm draws: nterm draws
    /// nothing here, and takes away what it has.
    live: bool,
    /// The page nterm draws here.
    markdown: Option<Rc<RefCell<Markdown>>>,
    /// What to say where neither shows.
    says: String,
}

impl WebShown {
    pub(super) fn paint(&self, ui: &mut egui::Ui) {
        let palette = crate::colors::palette();
        if let Some(page) = &self.markdown {
            ui.painter().rect_filled(self.rect, 0.0, palette.background);
            page.borrow_mut().paint(ui);
            return;
        }
        let painter = ui.painter();
        #[cfg(windows)]
        if self.live {
            painter.add(crate::painter::hole(self.rect));
            return;
        }
        painter.rect_filled(self.rect, 0.0, palette.background);
        if !self.live {
            let font = egui::FontId::monospace(13.0);
            let text = painter.layout(self.says.clone(), font, palette.muted_text, (self.rect.width() - 24.0).max(1.0));
            let at = self.rect.center() - text.size() / 2.0;
            painter.with_clip_rect(self.rect).galley(at, text, palette.muted_text);
        }
    }
}

impl Web {
    /// The web pane its daemon described with `adopt`, of a workspace of
    /// `place`. Its daemon is asked for its files if this window shows
    /// that daemon's pages at all.
    pub(super) fn adopt(adopt: &crate::session::Adopt, place: &crate::session::Place) -> Self {
        let pane = adopt.info.pane;
        // Nothing of markdown runs here, whichever machine it is from.
        let is_markdown = adopt.info.web.as_ref().is_some_and(|web| web.markdown);
        let shown = match is_markdown {
            true => Ok(()),
            false if cfg!(windows) => crate::session::web_panes(place),
            false => crate::session::web_panes(place).and(Err("a page is shown by a window on Windows".to_owned())),
        };
        let note = match shown {
            Ok(()) => (!crate::session::web_ready(place, adopt.daemon(), pane)).then(|| "the connection to its daemon is lost".to_owned()),
            Err(why) => Some(why),
        };
        Self {
            daemon: adopt.daemon(),
            title: adopt.info.title.clone().unwrap_or_default(),
            note,
            is_markdown,
            markdown: None,
            #[cfg(windows)]
            mouse: Mouse::default(),
            #[cfg(windows)]
            page: None,
        }
    }

    pub(super) fn title(&self) -> &str {
        &self.title
    }

    /// What a miniature of its workspace shows of it, at `scale` pixels to a
    /// point: a markdown page's text, if it has been shown.
    pub(super) fn miniature(&self, scale: f32) -> Option<super::miniature::Last> {
        self.markdown.as_ref()?.borrow().miniature(scale)
    }

    pub(super) fn is_markdown(&self) -> bool {
        self.is_markdown
    }

    /// The keys typed this frame, for the pane they go to: a markdown page
    /// takes them here. Another has the keyboard itself.
    pub(super) fn keys(&self, ctx: &egui::Context) {
        if let Some(page) = &self.markdown {
            page.borrow_mut().keys(ctx);
        }
    }

    /// Show the page whose files have come, in place of the one it shows
    /// if it does.
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn load(&mut self, bundle: Bundle, painter_factory: &PainterFactory, parent: *mut std::ffi::c_void, ctx: &egui::Context) -> Result<(), String> {
        if bundle.as_markdown().is_some() != self.is_markdown {
            return Err("its files are not of the kind its daemon said".into());
        }
        if self.is_markdown {
            match &self.markdown {
                Some(page) => page.borrow_mut().load(bundle),
                None => self.markdown = Some(Rc::new(RefCell::new(Markdown::new(bundle, painter_factory.painter())))),
            }
            return Ok(());
        }
        #[cfg(windows)]
        return match &mut self.page {
            Some(page) => {
                page.load(bundle);
                Ok(())
            }
            None => crate::web_pane::WebPane::open(parent, bundle, ctx).map(|page| self.page = Some(page)),
        };
        #[cfg(not(windows))]
        Err("a page is shown by a window on Windows".into())
    }

    /// Whether the connection it was described over is lost: it is then
    /// known to no connection its place has next.
    pub(super) fn lost(&self, place: &crate::session::Place) -> bool {
        crate::session::connection_lost(place, self.daemon)
    }

    /// It is shown here no more.
    pub(super) fn close(self, place: &crate::session::Place, pane: PaneId) {
        crate::session::web_gone(place, self.daemon, pane);
    }

    /// Whether its page has the keyboard, and not nterm.
    pub(super) fn focused(&self) -> bool {
        #[cfg(windows)]
        return self.page.as_ref().is_some_and(|page| page.focused());
        #[cfg(not(windows))]
        false
    }

    /// What it says where its page does not show.
    fn says(&self) -> String {
        let title = if self.title.is_empty() { "Web pane" } else { &self.title };
        match &self.note {
            Some(note) => format!("{title}\n\nNot shown: {note}"),
            None => title.to_owned(),
        }
    }

    /// One frame of the pane: take the files its daemon has sent, say
    /// where the page is, tell it of the mouse if `reached` says nothing
    /// of nterm's takes that, and see to who has the keyboard. `floating`
    /// is whether the pane is a float's. `rect` is where the pane
    /// is drawn, or none when it is not; `active`, whether it is the pane
    /// the keys go to; `typography`, how the text of the terminals beside
    /// it is drawn. Gives what to draw at its place, and whether a
    /// press on the page asks for the pane to have focus.
    #[cfg_attr(not(windows), allow(unused_variables))]
    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        at: PaneAt,
        place: &crate::session::Place,
        painter_factory: &PainterFactory,
        parent: *mut std::ffi::c_void,
        ctx: &egui::Context,
        rect: Option<egui::Rect>,
        floating: bool,
        reached: bool,
        active: bool,
        typography: Option<&Typography>,
    ) -> (Option<WebShown>, bool) {
        let mut shown = rect.map(|rect| WebShown { at, rect, live: false, markdown: None, says: String::new() });
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut asks_focus = false;
        // The files, when they come, and again when others take their
        // place.
        if let Some(files) = crate::session::web_files(place, self.daemon, at.pane) {
            self.note = Bundle::decode(&files).and_then(|bundle| self.load(bundle, painter_factory, parent, ctx)).err();
            match &self.note {
                None => crate::session::window_log(format_args!("web pane {}: its page's {} bytes are loaded", at.pane, files.len())),
                Some(why) => {
                    crate::session::window_log(format_args!("web pane {}: its page is not shown: {why}", at.pane));
                    self.markdown = None;
                    #[cfg(windows)]
                    {
                        self.page = None;
                    }
                }
            }
        }
        if let (Some(page), Some(shown)) = (&self.markdown, &mut shown) {
            // The window has the keyboard, and not only the pane.
            let active = active && ctx.input(|input| input.viewport().focused != Some(false));
            page.borrow_mut().place(ctx, shown.rect, typography, active, reached);
            shown.markdown = Some(page.clone());
        }
        #[cfg(windows)]
        {
            if let Some(error) = self.page.as_ref().and_then(|page| page.failed()) {
                crate::session::window_log(format_args!("web pane {}: its page is not shown: {error}", at.pane));
                (self.page, self.note) = (None, Some(error));
            }
            if let Some(page) = &mut self.page {
                let scale = ctx.pixels_per_point();
                let pixel = |point: f32| (point * scale).round() as i32;
                let where_ = rect.map(|rect| [pixel(rect.left()), pixel(rect.top()), pixel(rect.right()), pixel(rect.bottom())]);
                let live = page.place(where_, floating);
                if let Some(shown) = &mut shown {
                    shown.live = live;
                }
                // A press on the page asks for the pane to have focus, as
                // one on any pane does.
                let over = rect.filter(|_| live && reached);
                asks_focus = self.mouse.tell(page, ctx, over) && !active;
                if active && reached {
                    // The keys go to this pane, which is its page.
                    if live {
                        page.take_focus();
                    }
                } else if page.focused() {
                    // And to another, or to something of nterm's that shows
                    // over the page, a picker or a key table: nterm has
                    // the keyboard.
                    page.release_focus();
                }
            }
        }
        if let Some(shown) = &mut shown {
            shown.says = self.says();
        }
        (shown, asks_focus)
    }
}

#[cfg(windows)]
impl Mouse {
    /// Tell `page` what the mouse did this frame, if it is the page's:
    /// `over` is where the page is, if the mouse reaches it there. True
    /// if a button went down on the page.
    fn tell(&mut self, page: &crate::web_pane::WebPane, ctx: &egui::Context, over: Option<egui::Rect>) -> bool {
        use crate::web_pane::Mouse as Told;
        let scale = ctx.pixels_per_point();
        let pixels = |at: egui::Pos2| [(at.x * scale).round() as i32, (at.y * scale).round() as i32];
        let on = |at: egui::Pos2| over.is_some_and(|rect| rect.contains(at));
        let (events, at, buttons, modifiers) = ctx.input(|input| {
            let mine = |event: &&egui::Event| {
                use egui::Event::*;
                matches!(event, PointerMoved(_) | PointerButton { .. } | MouseWheel { .. } | PointerGone)
            };
            let pointer = &input.pointer;
            let buttons = [pointer.primary_down(), pointer.secondary_down(), pointer.middle_down()];
            (input.events.iter().filter(mine).cloned().collect::<Vec<_>>(), pointer.latest_pos(), buttons, input.modifiers)
        });
        let mut pressed_here = false;
        for event in events {
            match event {
                egui::Event::PointerMoved(to) if self.held || on(to) => {
                    self.over = true;
                    page.mouse(Told::Move, pixels(to), buttons, modifiers);
                }
                egui::Event::PointerButton { pos, button, pressed: true, .. } if on(pos) => {
                    let now = std::time::Instant::now();
                    let again = self.pressed.filter(|(when, at, last, _)| {
                        *last == button && now.duration_since(*when).as_millis() < 500 && at.distance(pos) < 4.0
                    });
                    let clicks = again.map_or(1, |(.., clicks)| clicks + 1);
                    self.pressed = Some((now, pos, button, clicks));
                    (self.held, self.over, pressed_here) = (true, true, true);
                    page.mouse(Told::Button { button, pressed: true, clicks }, pixels(pos), buttons, modifiers);
                }
                egui::Event::PointerButton { pos, button, pressed: false, .. } if self.held => {
                    page.mouse(Told::Button { button, pressed: false, clicks: 1 }, pixels(pos), buttons, modifiers);
                    self.held = buttons.iter().any(|down| *down);
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let Some(at) = at.filter(|at| on(*at)) else { continue };
                    // A notch of the wheel is three lines, as Windows has it.
                    let notches = match unit {
                        egui::MouseWheelUnit::Point => delta / 50.0,
                        egui::MouseWheelUnit::Line => delta / 3.0,
                        egui::MouseWheelUnit::Page => delta * 3.0,
                    };
                    if notches.y != 0.0 {
                        page.mouse(Told::Wheel { notches: notches.y, sideways: false }, pixels(at), buttons, modifiers);
                    }
                    if notches.x != 0.0 {
                        page.mouse(Told::Wheel { notches: -notches.x, sideways: true }, pixels(at), buttons, modifiers);
                    }
                }
                _ => {}
            }
        }
        // Gone from the page, which is told so once.
        let still = self.held || at.is_some_and(on);
        if self.over && !still {
            page.mouse(Told::Leave, [0, 0], buttons, modifiers);
        }
        self.over = still;
        if still {
            ctx.set_cursor_icon(page.cursor());
        }
        pressed_here
    }
}

impl TerminalView {
    /// Whether a page of this window has the keyboard: the window has it
    /// then as far as its user is concerned, though Windows says the
    /// nterm window has not.
    pub(super) fn web_focused(&self) -> bool {
        self.workspaces.iter().any(|workspace| workspace.webs.values().any(Web::focused))
    }

    /// The web pane at `at`, if that is one.
    pub(super) fn web(&self, at: PaneAt) -> Option<&Web> {
        self.workspaces.by_id(at.workspace)?.webs.get(&at.pane)
    }

    /// One frame of every web pane of the window: see `Web::frame`. Those
    /// of the workspace that shows, `shown`, are where the window lays
    /// their panes out: `rects` are its tiled panes and `float_rects`
    /// those of the float that shows. Every other is hidden. Gives what
    /// to draw at the place of each that has one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_webs(
        &mut self,
        ctx: &egui::Context,
        painter_factory: &PainterFactory,
        shown: u64,
        rects: &[(PaneId, egui::Rect)],
        float_rects: &[(PaneId, egui::Rect)],
        style: &Appearance,
        floating_style: &Appearance,
        picker_active: bool,
    ) -> Vec<WebShown> {
        if !self.workspaces.iter().any(|workspace| !workspace.webs.is_empty()) {
            return Vec::new();
        }
        let on = |rects: &[(PaneId, egui::Rect)], pane: PaneId| rects.iter().find(|(id, _)| *id == pane).map(|(_, rect)| *rect);
        let float_shows = self.workspaces.visible_float().is_some();
        // Anything of nterm's that may be drawn where a page is, and takes
        // the mouse there: it is not asked where each of them is.
        let covered = picker_active
            || self.key_table.is_some()
            || self.toasts.showing()
            || egui::Popup::is_any_open(ctx)
            || self.workspaces.current().is_some_and(|w| w.terminals.values().filter_map(super::workspace::ShellPane::live).any(|pane| pane.covers()));
        let active = self.workspaces.active_pane();
        let parent = self.window.native;
        // A markdown page's text is drawn as that of the first terminal of
        // the workspace: the tiled panes are before those of a float.
        let first = self.workspaces.current().filter(|workspace| workspace.webs.values().any(Web::is_markdown)).and_then(|workspace| {
            let groups = std::iter::once(&workspace.layout.tiled).chain(&workspace.layout.floats);
            let mut panes = groups.flat_map(|group| &group.arranged.panes);
            panes.find(|pane| workspace.terminal(**pane).is_some()).map(|pane| PaneAt { workspace: workspace.id, pane: *pane })
        });
        let typography = first.and_then(|at| self.workspaces.terminal_mut(at)).map(|pane| pane.picker_typography(ctx));
        let mut drawn = Vec::new();
        let mut asks_focus = None;
        for workspace in self.workspaces.iter_mut() {
            let (id, place) = (workspace.id, workspace.place.clone());
            // What each is called now, which a program may have changed.
            let listed = crate::session::sessions(&place);
            let called = |pane: PaneId| {
                let mut panes = listed.as_ref()?.sessions.iter().flat_map(|session| &session.panes);
                panes.find(|info| info.pane == pane && info.web.is_some())?.title.clone()
            };
            for (pane, web) in &mut workspace.webs {
                let at = PaneAt { workspace: id, pane: *pane };
                if let Some(title) = called(*pane).filter(|title| *title != web.title) {
                    web.title = title;
                }
                let floating = (id == shown).then(|| on(float_rects, *pane)).flatten();
                let rect = match floating {
                    Some(rect) => Some(floating_style.content_rect(rect)),
                    None => (id == shown).then(|| on(rects, *pane)).flatten().map(|rect| {
                        rect.shrink(style.padding.min((rect.width().min(rect.height()) - 1.0).max(0.0) / 2.0))
                    }),
                };
                let rect = rect.filter(|rect| rect.width() >= 1.0 && rect.height() >= 1.0);
                // A float that shows is over every tiled pane.
                let reached = !covered && (floating.is_some() || !float_shows);
                let (shown, asks) = web.frame(at, &place, painter_factory, parent, ctx, rect, floating.is_some(), reached, active == Some(at), typography.as_ref());
                drawn.extend(shown);
                if asks {
                    asks_focus = Some(at);
                }
            }
        }
        // Only a pane the keys can reach: one of the float that shows, or
        // a tiled one while none does.
        if let Some(at) = asks_focus.filter(|at| at.workspace == shown) {
            let reached = if float_shows { float_rects } else { rects };
            if on(reached, at.pane).is_some() {
                self.workspaces.give_focus(at.pane);
            }
        }
        drawn
    }
}

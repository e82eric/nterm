//! The web pane spike's place in a window: a page shown over one pane,
//! which keeps its shell beneath it. See `crate::web_pane`.

use super::TerminalView;
use super::workspace::{Appearance, PaneAt};
use nterm_session::protocol::PaneId;

/// The window's web pane, and the pane it is over.
pub(super) struct Web {
    at: PaneAt,
    #[cfg(windows)]
    pane: crate::web_pane::WebPane,
}

/// What is at the web pane's place this frame, for the window to draw
/// over the pane's terminal.
pub(super) struct WebShown {
    pub(super) at: PaneAt,
    rect: egui::Rect,
    /// A picture of the page, where that stands in for it.
    picture: Option<egui::TextureId>,
    /// The page itself shows, which Windows draws over whatever is here.
    live: bool,
}

impl WebShown {
    pub(super) fn paint(&self, painter: &egui::Painter) {
        let palette = crate::colors::palette();
        match self.picture {
            Some(picture) => {
                let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(picture, self.rect, whole, egui::Color32::WHITE);
            }
            None => {
                painter.rect_filled(self.rect, 0.0, palette.background);
                if !self.live {
                    painter.text(
                        self.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Web pane",
                        egui::FontId::monospace(13.0),
                        palette.muted_text,
                    );
                }
            }
        }
    }
}

impl TerminalView {
    /// Show the spike's page over the active pane, or close the one that
    /// shows. The page is the folder `NTERM_WEB_SPIKE` names, or the
    /// spike's own.
    pub(super) fn toggle_web_pane(&mut self, ctx: &egui::Context) {
        if let Some(_web) = self.web.take() {
            #[cfg(windows)]
            self.show_notice(
                "Web pane closed",
                format!("{} requests for something outside its files were refused", _web.pane.refused()),
            );
            ctx.request_repaint();
            return;
        }
        #[cfg(windows)]
        {
            use crate::web_pane::{Bundle, WebPane};
            let Some(at) = self.workspaces.active_pane() else { return };
            let bundle = match std::env::var_os("NTERM_WEB_SPIKE") {
                Some(folder) => Bundle::read(std::path::Path::new(&folder)),
                None => Ok(Bundle::demo()),
            };
            match bundle.and_then(|bundle| WebPane::open(self.window.native, bundle, ctx)) {
                Ok(pane) => self.web = Some(Web { at, pane }),
                Err(error) => self.show_error("Web pane could not be shown", error),
            }
        }
        #[cfg(not(windows))]
        self.show_notice("Web pane", "A web pane is shown on Windows only".into());
    }

    /// Say where the web pane is this frame and whether it is covered,
    /// and get what is to be drawn at its place. `rects` are the tiled
    /// panes and `float_rects` those of the float that shows, as the
    /// window lays them out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_web(
        &mut self,
        ctx: &egui::Context,
        shown: u64,
        rects: &[(PaneId, egui::Rect)],
        float_rects: &[(PaneId, egui::Rect)],
        style: &Appearance,
        floating_style: &Appearance,
        picker_active: bool,
    ) -> Option<WebShown> {
        #[cfg(not(windows))]
        {
            let _ = (ctx, shown, rects, float_rects, style, floating_style, picker_active);
            None
        }
        #[cfg(windows)]
        {
            let at = self.web.as_ref()?.at;
            if let Some(error) = self.web.as_ref()?.pane.failed() {
                self.web = None;
                self.show_error("Web pane closed", error);
                return None;
            }
            // It goes with the pane it is over.
            if self.workspaces.terminal(at).is_none() {
                self.web = None;
                return None;
            }
            let on = |rects: &[(PaneId, egui::Rect)]| {
                rects.iter().find(|(id, _)| *id == at.pane && at.workspace == shown).map(|(_, rect)| *rect)
            };
            let floating = on(float_rects);
            let rect = match floating {
                Some(rect) => Some(floating_style.content_rect(rect)),
                None => on(rects).map(|rect| {
                    rect.shrink(style.padding.min((rect.width().min(rect.height()) - 1.0).max(0.0) / 2.0))
                }),
            };
            let rect = rect.filter(|rect| rect.width() >= 1.0 && rect.height() >= 1.0);
            // Anything of nterm's that may be drawn where the page is: it
            // is not asked where each of them is.
            let covered = picker_active
                || self.key_table.is_some()
                || !self.toasts.is_empty()
                || (floating.is_none() && self.workspaces.visible_float().is_some())
                || egui::Popup::is_any_open(ctx)
                || self.workspaces.current().is_some_and(|w| w.terminals.values().any(|pane| pane.covers()));
            let web = self.web.as_mut()?;
            // A press nterm sees was not on the page, which has the
            // keyboard until it is taken back.
            if web.pane.focused() && ctx.input(|i| i.pointer.any_pressed()) {
                web.pane.release_focus();
            }
            let scale = ctx.pixels_per_point();
            let place = rect.map(|rect| {
                let pixel = |point: f32| (point * scale).round() as i32;
                [pixel(rect.left()), pixel(rect.top()), pixel(rect.right()), pixel(rect.bottom())]
            });
            let shown = web.pane.place(place, covered);
            let rect = rect?;
            Some(match shown {
                crate::web_pane::Shown::Live => WebShown { at, rect, picture: None, live: true },
                crate::web_pane::Shown::Picture(picture) => WebShown { at, rect, picture: Some(picture), live: false },
                crate::web_pane::Shown::Nothing => WebShown { at, rect, picture: None, live: false },
            })
        }
    }
}

//! A window with no workspace.
//!
//! A window is made before anything is known about a daemon, and stays
//! when its last workspace goes. It asks what to show, with the picker of
//! workspaces: each place's row there says how the connection to it is.
//! While it waits for a workspace it has asked for, it says so.

use super::{TerminalView, pane::PaneStatus};
use crate::graphics as glow;

impl TerminalView {
    /// What the status bar shows in place of a pane's status: the window
    /// waits for a workspace it asked for. Its picker says what it is when
    /// that is up.
    pub(super) fn empty_status(&self) -> PaneStatus<'static> {
        let palette = crate::colors::palette();
        PaneStatus {
            label: "STARTING",
            accent: palette.muted_text,
            separator: palette.panel_background,
            detail: None,
        }
    }

    /// A frame of a window with no workspace.
    pub(super) fn update_empty(&mut self, ui: &mut egui::Ui, gl: &glow::Context) {
        let ctx = ui.ctx().clone();
        let available = ui.max_rect();
        let status_height = self.status_height().min(available.height());
        let status = egui::Rect::from_min_max(
            egui::pos2(available.left(), available.bottom() - status_height),
            available.max,
        );
        let content = egui::Rect::from_min_max(available.min, status.right_top());
        ui.painter().rect_filled(content, 0.0, crate::colors::palette().background);

        // Where a workspace would be shown, which a daemon asked to make
        // one is told; and what the daemons have made is taken up. A
        // window that has a workspace by that is no longer this: the
        // picker it asked with goes, and the next frame draws the
        // workspace.
        let float = self.floating_rect_for(content);
        self.workspaces.say_space(content, float, ctx.pixels_per_point(), &self.picker_bindings.workspace_appearance);
        self.apply_layout_changes(gl);
        if !self.workspaces.is_empty() {
            // Any other page stays over the workspace that came.
            if self.shows_workspaces() {
                self.close_window_picker();
            }
            ctx.request_repaint();
            return;
        }
        // The window's own shortcuts. What needs a workspace is taken and
        // does nothing (see `execute_action`); the keys nothing takes are
        // the picker's.
        let context = self.action_context();
        let (shortcut, _) = ui.input_mut(|i| self.picker_bindings.consume_when(&mut i.events, |a, m| context.allows(a, m)));
        if let Some(action) = shortcut {
            self.execute_action(action, false, &ctx, gl);
        }
        self.key_table = None;
        // A workspace was asked for, and its daemon has yet to answer: the
        // window waits, with no picker. Its answer, its refusal or the
        // loss of its connection ends the wait where they are taken up,
        // in `apply_layout_changes`.
        if self.workspaces.waits() {
            if self.shows_workspaces() {
                self.close_window_picker();
            }
            say(ui.painter(), content, "Starting the shell");
        }
        if !self.pages.is_empty() {
            // There is nothing under the picker to go back to, so Escape
            // on its first page does nothing: it does not close what is
            // the whole of the window, nor start a shell nobody chose. On
            // a page over it, a remote's or one a row showed, it goes
            // back a page.
            if self.pages.len() == 1 && self.shows_workspaces() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            }
            let action = self.show_window_picker(&ctx, content, None, gl);
            // The selected session, small, in the picker's preview.
            self.show_miniature(&ctx, content, gl);
            // What was chosen is done as in any window. A workspace asked
            // for by it is here when its daemon says so.
            if let Some(action) = action {
                self.execute_action(action, false, &ctx, gl);
            }
        }
        // With nothing asked for the window asks what to show: as it
        // starts, and again when its picker has gone with nothing chosen.
        if self.pages.is_empty() && !self.workspaces.waits() {
            self.open_workspace_picker(&ctx, None);
        }
        // What a Lua function asked for here that answers later.
        self.answer_laters(&ctx);
        self.show_mode_status(ui, status, &[]);
        self.toasts.show(&ctx, content, egui::Id::new("window-toasts"), None, 0.0);
    }
}

/// `title`, in the middle of `content`: of a window with no workspace,
/// or of a pane with no shell to show.
pub(super) fn say(painter: &egui::Painter, content: egui::Rect, title: &str) {
    let palette = crate::colors::palette();
    let painter = painter.with_clip_rect(content);
    let width = (content.width() - 48.0).max(0.0);
    let title = painter.layout(title.to_owned(), egui::FontId::monospace(15.0), palette.text, width);
    let at = content.center() - title.size() / 2.0;
    painter.galley(at, title, palette.text);
}

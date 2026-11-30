//! A window with no terminal in it, and why.
//!
//! When shells are kept in the session daemon, a window is made before
//! anything is known about the daemon. Until it has a terminal it says what
//! it is waiting for, asks which session to show, or says that the daemon
//! cannot be reached and offers to try again.

use super::{TerminalView, pane::PaneStatus};
use crate::{graphics as glow, session::Status};

/// What a window with no workspace shows. It is what the window's daemon
/// and what the window has asked of it say, each frame: nothing of it is
/// kept.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Page {
    /// A workspace was asked for, and its daemon has yet to answer.
    Starting,
    /// The session daemon is being reached.
    Connecting,
    /// The window asks what to show, with its picker of workspaces and
    /// sessions: a session that waits in the daemon, or a new one in a
    /// folder.
    Choose,
    /// The daemon could not be reached, or was and has gone.
    Unavailable { lost: bool, reason: String },
}

impl Page {
    fn label(&self) -> &'static str {
        match self {
            Self::Starting => "STARTING",
            Self::Connecting => "CONNECTING",
            Self::Choose => "SESSIONS",
            Self::Unavailable { .. } => "NO DAEMON",
        }
    }
}

/// The page of a window with no workspace, whose daemon is as `status`
/// says, and which is `waiting` for a workspace it asked for. A workspace
/// asked for is what the window waits on, whatever its daemon is doing.
pub(super) fn page(status: &Status, waiting: bool) -> Page {
    match status {
        _ if waiting => Page::Starting,
        Status::Idle | Status::Connecting => Page::Connecting,
        Status::Connected => Page::Choose,
        Status::Unavailable(reason) => Page::Unavailable { lost: false, reason: reason.clone() },
        Status::Lost => Page::Unavailable { lost: true, reason: String::new() },
    }
}

impl TerminalView {
    /// What the status bar shows in place of a pane's status.
    pub(super) fn empty_status(&self) -> PaneStatus<'static> {
        let palette = crate::colors::palette();
        let status = crate::session::status(&crate::session::home());
        PaneStatus {
            label: page(&status, !self.asked.is_empty()).label(),
            accent: palette.muted_text,
            separator: palette.panel_background,
            detail: None,
            pipe_status: None,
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
        self.say_space(content, float, ctx.pixels_per_point());
        self.apply_layout_changes(gl);
        if !self.workspaces.is_empty() {
            self.close_window_picker();
            ctx.request_repaint();
            return;
        }
        // A window just opened has yet to ask for its daemon.
        let home = crate::session::home();
        let now = crate::session::status(&home);
        if now == Status::Idle {
            crate::session::connect(&home);
            ctx.request_repaint();
        }
        self.key_table = None;
        // The picker is there on the page that asks what to show, and on
        // no other: a daemon that has gone, or a workspace asked for,
        // takes it away.
        let page = page(&now, !self.asked.is_empty());
        match (&page, self.window_picker.is_some()) {
            (Page::Choose, false) => self.open_workspace_picker(&ctx),
            (Page::Choose, true) => {}
            (_, _) => self.close_window_picker(),
        }
        match page {
            // Its answer, its refusal or the loss of its connection ends
            // the wait where they are taken up, in `apply_layout_changes`.
            Page::Starting => {
                say(ui, content, "Starting the shell", "");
            }
            Page::Connecting => {
                say(ui, content, "Connecting to the session daemon", "");
            }
            Page::Choose => {
                // There is nothing under the picker to go back to, so
                // Escape on its first page does nothing: it does not
                // close what is the whole of the window, nor start a
                // shell nobody chose. On a remote's page it goes back
                // to the first, as the picker closing there does.
                if self.window_picker_page.is_none() {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                }
                let action = self.show_window_picker(&ctx, content);
                // The selected session, small, in the picker's preview.
                let style = self.picker_bindings.workspace_appearance.clone();
                self.show_miniature(&ctx, content, &style, gl);
                // What was chosen is done as in any window. A workspace
                // asked for by it is here when its daemon says so.
                if let Some(crate::picker::Action::Execute(action)) = action {
                    self.execute_action(action, false, &ctx, gl);
                }
                // A picker that has gone with nothing asked for is there
                // again in the next frame, on its first page.
                if self.window_picker.is_none() {
                    ctx.request_repaint();
                }
            }
            Page::Unavailable { lost, reason } => {
                // A daemon on this machine is lost only by ending. One on
                // another is lost with the connection, and may well be there.
                let remote = crate::session::remote().map(|remote| remote.name);
                let title = match (&remote, lost) {
                    (Some(name), true) => format!("The connection to {name} was lost"),
                    (Some(name), false) => format!("{name} cannot be reached"),
                    (None, true) => "The session daemon has gone".into(),
                    (None, false) => "The session daemon cannot be reached".into(),
                };
                let detail = match (&remote, lost) {
                    (Some(_), true) => "Its shells run on there, unless it has gone too.",
                    (None, true) => "The shells it was running ended with it.",
                    (_, false) => reason.as_str(),
                };
                let below = say(ui, content, &title, detail);
                if retry(ui, content, below) {
                    crate::session::connect(&home);
                    ctx.request_repaint();
                }
            }
        }
        self.show_mode_status(ui, status, &[]);
        self.toasts.show(&ctx, content, egui::Id::new("window-toasts"), None, 0.0);
    }
}

/// A title and what is behind it, in the middle of `content`. Returns the
/// height at which they end.
fn say(ui: &egui::Ui, content: egui::Rect, title: &str, detail: &str) -> f32 {
    let palette = crate::colors::palette();
    let painter = ui.painter().with_clip_rect(content);
    let width = (content.width() - 48.0).max(0.0);
    let title =
        painter.layout(title.to_owned(), egui::FontId::monospace(15.0), palette.text, width);
    let detail = painter.layout(
        detail.trim().to_owned(),
        egui::FontId::monospace(13.0),
        palette.muted_text,
        width,
    );
    let gap = if detail.size().y > 0.0 { 10.0 } else { 0.0 };
    let top = content.center().y - (title.size().y + gap + detail.size().y) / 2.0;
    let left = |width: f32| content.center().x - width / 2.0;
    let detail_top = top + title.size().y + gap;
    let bottom = detail_top + detail.size().y;
    painter.galley(egui::pos2(left(title.size().x), top), title, palette.text);
    painter.galley(egui::pos2(left(detail.size().x), detail_top), detail, palette.muted_text);
    bottom
}

/// The offer to try again, under what `say` wrote. True when it is taken,
/// by the button or by Enter.
fn retry(ui: &mut egui::Ui, content: egui::Rect, below: f32) -> bool {
    let size = egui::vec2(132.0, 28.0);
    let rect = egui::Rect::from_center_size(
        egui::pos2(content.center().x, below + 18.0 + size.y / 2.0),
        size,
    );
    let clicked = ui.put(rect, egui::Button::new("Retry  (Enter)")).clicked();
    clicked || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

#[cfg(test)]
mod tests {
    use super::{Page, page};
    use crate::session::Status;

    /// The page is what the daemon's state says, and a workspace asked
    /// for comes before any of it.
    #[test]
    fn the_page_is_what_the_daemon_and_what_was_asked_say() {
        let unreached = Status::Unavailable("no such pipe".into());
        let pages = [
            (Status::Idle, Page::Connecting),
            (Status::Connecting, Page::Connecting),
            (Status::Connected, Page::Choose),
            (unreached, Page::Unavailable { lost: false, reason: "no such pipe".into() }),
            (Status::Lost, Page::Unavailable { lost: true, reason: String::new() }),
        ];
        for (status, shown) in pages {
            assert_eq!(page(&status, false), shown, "{status:?}");
            assert_eq!(page(&status, true), Page::Starting, "{status:?}");
        }
    }
}

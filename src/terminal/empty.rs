//! A window with no terminal in it, and why.
//!
//! When shells are kept in the session daemon, a window is made before
//! anything is known about the daemon. Until it has a terminal it says what
//! it is waiting for, asks which session to show, or says that the daemon
//! cannot be reached and offers to try again.

use super::{TerminalView, pane::PaneStatus, workspace::Request};
use crate::{graphics as glow, session::Status};

pub(super) enum Empty {
    /// The session daemon is being reached.
    Connecting,
    /// The window asks what to show, with its picker of workspaces and
    /// sessions: a session that waits in the daemon, or a new one in a
    /// folder.
    Choose,
    /// The daemon could not be reached, or was and has gone.
    Unavailable { lost: bool, reason: String },
    /// A daemon has been asked for the window's first shell, or is about
    /// to be, and has yet to say it runs: there is no pane until it does.
    Starting,
}

impl Empty {
    fn label(&self) -> &'static str {
        match self {
            Self::Connecting => "CONNECTING",
            Self::Choose => "SESSIONS",
            Self::Unavailable { .. } => "NO DAEMON",
            Self::Starting => "STARTING",
        }
    }
}

impl TerminalView {
    /// Whether the window has a tiled terminal. Floats alone do not keep
    /// a window.
    pub(super) fn has_panes(&self) -> bool {
        self.workspaces.iter().any(|w| !w.gone())
    }

    /// What the status bar shows in place of a pane's status.
    pub(super) fn empty_status(&self) -> PaneStatus<'static> {
        let palette = crate::colors::palette();
        PaneStatus {
            label: self.empty.as_ref().map_or("", Empty::label),
            accent: palette.muted_text,
            separator: palette.panel_background,
            detail: None,
            pipe_status: None,
        }
    }

    /// Before a frame: a window whose terminals all went with the daemon
    /// stays, to say so. One whose last terminal was closed, or whose last
    /// shell ended, closes as usual.
    pub(super) fn note_daemon_loss(&mut self) {
        if self.empty.is_some() || self.close_requested || self.has_panes() {
            return;
        }
        let (lost, reason) = match crate::session::status(&crate::session::home()) {
            Status::Lost => (true, String::new()),
            Status::Unavailable(reason) => (false, reason),
            _ => return,
        };
        // Nothing of what the window knew of the daemon holds any more.
        for workspace in &mut self.workspaces {
            workspace.session = None;
        }
        self.close_window_picker();
        self.key_table = None;
        self.empty = Some(Empty::Unavailable { lost, reason });
        self.context.request_repaint();
    }

    /// A frame of a window without a terminal.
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

        let now = crate::session::status(&crate::session::home());
        let Some(empty) = self.empty.take() else { return };
        let before = std::mem::discriminant(&empty);
        self.empty = match empty {
            Empty::Connecting => match now {
                Status::Idle => {
                    crate::session::connect(&crate::session::home());
                    Some(Empty::Connecting)
                }
                Status::Connecting => {
                    say(ui, content, "Connecting to the session daemon", "");
                    Some(Empty::Connecting)
                }
                Status::Unavailable(reason) => Some(Empty::Unavailable { lost: false, reason }),
                Status::Lost => Some(Empty::Unavailable { lost: true, reason: String::new() }),
                Status::Connected => {
                    // Ask what to show: a session that waits, or a new one.
                    self.open_workspace_picker(&ctx);
                    Some(Empty::Choose)
                }
            },
            // The daemon went while the choice was open: say so next frame.
            Empty::Choose if now != Status::Connected => {
                self.close_window_picker();
                Some(Empty::Connecting)
            }
            // While the picker is open the window waits. Once it has gone,
            // what was chosen is done.
            Empty::Choose => {
                let action = self.show_window_picker(&ctx, content);
                // The selected session, small, in the picker's preview.
                let style = self.picker_bindings.workspace_appearance.clone();
                self.show_miniature(&ctx, content, &style, gl);
                if self.window_picker.is_some() {
                    Some(Empty::Choose)
                } else {
                    self.chosen(action, &ctx, gl)
                }
            }
            // The pane is here: the window is one with a terminal.
            Empty::Starting if !self.tiled.is_empty() => None,
            // What was asked for was refused, or its daemon has gone:
            // which is said, and the window asks again what to show.
            Empty::Starting if !self.has_panes() => Some(Empty::Connecting),
            Empty::Starting => {
                // Its daemon starts the shell at the size its pane will
                // have here, which it is told; and what it answers is
                // taken up, as in a window with terminals.
                let style = self.workspace().appearance.as_ref().unwrap_or(&self.picker_bindings.workspace_appearance).clone();
                let float = self.floating_rect_for(content);
                self.say_space(content, &style, float, ctx.pixels_per_point());
                self.save_sessions();
                self.apply_layout_changes(gl);
                if self.tiled.is_empty() {
                    // Without it the daemon cannot be asked: it is said.
                    let waits = if self.space.is_none() { "The size of the terminal's cells is not known yet." } else { "" };
                    say(ui, content, "Starting the shell", waits);
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    Some(Empty::Starting)
                } else {
                    None
                }
            }
            // Another window asked again, and it is under way or done.
            Empty::Unavailable { .. } if matches!(now, Status::Connecting | Status::Connected) => {
                Some(Empty::Connecting)
            }
            Empty::Unavailable { lost, reason } => {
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
                    crate::session::connect(&crate::session::home());
                    Some(Empty::Connecting)
                } else {
                    Some(Empty::Unavailable { lost, reason })
                }
            }
        };
        // What this frame drew is what the window was. Draw what it has
        // become: nothing else asks for the frame, and a terminal just made
        // starts its shell only once it has been laid out.
        if self.empty.as_ref().map(std::mem::discriminant) != Some(before) {
            ctx.request_repaint();
        }
        self.show_mode_status(ui, status, &[]);
        self.toasts.show(&ctx, content, egui::Id::new("window-toasts"), None, 0.0);
    }

    /// The picker has gone. What was chosen is done as in any window; a
    /// window still without a terminal after that, by Escape or because the
    /// session could not be shown, starts a shell.
    fn chosen(
        &mut self,
        action: Option<crate::picker::Action>,
        ctx: &egui::Context,
        gl: &glow::Context,
    ) -> Option<Empty> {
        if let Some(crate::picker::Action::Execute(action)) = action {
            // A remote's page is the picker again, to choose from what the
            // remote holds: the window goes on asking.
            let asks_again = matches!(action, crate::actions::AppAction::PlacePage(_));
            self.execute_action(action, false, ctx, gl);
            if asks_again && self.window_picker.is_some() {
                return Some(Empty::Choose);
            }
        }
        if !self.has_panes() {
            return self.first_shell(gl);
        }
        // A workspace was asked for, in a folder: its shell is yet to run.
        if self.tiled.is_empty() {
            return Some(Empty::Starting);
        }
        // A session that was waiting is shown, and no shell is started:
        // what nterm was started to run is not run, here or later.
        if let Some(first) = crate::session::first_command() {
            crate::session::first_shell_started();
            self.show_notice("Not run", format!("{first}: a session that was waiting was opened instead."));
        }
        None
    }

    /// The window's first terminal, on a new shell. On failure the window
    /// stays empty and says why.
    fn first_shell(&mut self, gl: &glow::Context) -> Option<Empty> {
        match self.workspace_request(Request::CreatePane(Default::default()), gl) {
            Ok(_) => self.tiled.is_empty().then_some(Empty::Starting),
            Err(reason) => Some(Empty::Unavailable { lost: false, reason }),
        }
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

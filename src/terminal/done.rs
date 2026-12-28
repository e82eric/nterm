//! What is done at a live pane, sent to its shell's daemon in the order it was
//! done in. What of it is the window's, its links and what an input method
//! composes, is done here.
use super::{Terminal, Watched};
use crate::grid::lines::CELL;
use crate::grid::live::{Pointed, Shows, To};
use crate::input::{At, Event};
use nterm_session::input::{Button, Input, Mods, Mouse, MouseAct, Picture};
use std::time::{Duration, Instant};

/// How long the daemon has to say what is selected.
const SELECTED_WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Doing {
    /// The buttons that are down: left, right and middle.
    down: [bool; 3],
    /// Where the left one was pressed, until the mouse leaves the cell.
    clicks: Option<[u16; 2]>,
    composed: String,
    /// Where the input method was last said to put its window.
    composed_at: Option<egui::Rect>,
    /// What is selected has been asked for: the number of that, and since when.
    asked: Option<(u32, Instant)>,
    asks: u32,
    /// Something may have been selected since it was last asked.
    may_be_selected: bool,
}

impl Terminal {
    /// Do `events` at the pane.
    pub(super) fn done(&mut self, events: Vec<Event>) {
        events.into_iter().for_each(|event| self.do_one(event));
    }

    fn do_one(&mut self, event: Event) {
        match event {
            Event::Input(input) => {
                if let Input::Key(key) = &input {
                    self.watched.live.typed();
                    self.doing.may_be_selected |= key.bound.is_some();
                }
                self.session.done(&input);
            }
            Event::Typed { keys, or, from } => self.typed(keys, or, from),
            Event::Composed(text) => {
                self.watched.live.compose(&text);
                self.doing.composed = text;
            }
            Event::Mouse { act: MouseAct::Wheel { turned, pixels }, .. } if self.kept.is_some() => {
                self.wheel_copy(turned[1], pixels);
            }
            Event::Mouse { act, mods, at } => self.mouse(act, mods, at),
        }
    }

    fn mouse(&mut self, act: MouseAct, mods: Mods, at: [f32; 2]) {
        let shows = self.watched.live.shows();
        let cell = self.cell_at(at);
        let doing = &mut self.doing;
        doing.clicks.take_if(|clicked| *clicked != cell);
        let act = match act {
            MouseAct::Move => {
                // The daemon wants to know only for a program or a selection.
                if !shows.modes.mouse && !doing.down.contains(&true) {
                    return;
                }
                act
            }
            MouseAct::Press { button, .. } => {
                doing.down[button as usize] = true;
                let mut link = None;
                if button == Button::Left {
                    (doing.clicks, doing.may_be_selected) = (Some(cell), true);
                    link = self.watched.link_at(cell, false).and_then(|to| match to {
                        To::Read { cells, .. } => Some(cells),
                        To::Said(_) => None,
                    });
                }
                MouseAct::Press { button, link }
            }
            MouseAct::Release { button, .. } => {
                doing.down[button as usize] = false;
                let clicked = button == Button::Left && doing.clicks.take().is_some();
                let to = self.watched.link_at(cell, true).filter(|_| clicked && opens_links(mods, shows.modes.mouse));
                let followed = to.is_some();
                if let Some(to) = to {
                    self.open(to);
                }
                MouseAct::Release { button, followed }
            }
            MouseAct::Wheel { .. } => act,
        };
        // There is no program that it could be for.
        if self.is_page() {
            return;
        }
        let picture = Picture { size: self.size, edges: shows.edges };
        self.session.done(&Input::Mouse(Mouse { act, mods, at, picture }));
    }

    fn cell_at(&self, at: [f32; 2]) -> [u16; 2] {
        let Shows { edges, lines, .. } = self.watched.live.shows();
        let (width, height) = self.cells();
        let (columns, rows) = self.grid_size();
        if let Some(lines) = lines {
            let hundredths = |axis: usize, size: u32| ((at[axis] - edges[axis] as f32) * CELL as f32 / size.max(1) as f32).max(0.0) as u32;
            let (across, down) = (hundredths(0, width), hundredths(1, height));
            let y = lines.partition_point(|(top, _)| *top <= down.into()).saturating_sub(1);
            let size = lines.get(y).map_or(CELL, |(_, size)| u32::from(*size).max(1));
            let last = (u32::from(columns) * CELL / size).max(1) - 1;
            return [(across / size).min(last) as u16, y as u16];
        }
        let cell = |axis: usize, size: u32, count: u16| {
            let cell = (at[axis] - edges[axis] as f32) / size.max(1) as f32;
            (cell as u16).min(count.saturating_sub(1))
        };
        [cell(0, width, columns), cell(1, height, rows)]
    }

    /// Give the shell the keys, clicks and turns of the wheel over `rect` in
    /// this pass; not the keys if `keyboard_blocked`. The wheel scrolls its copy
    /// instead if there is one, and `copying` the keys are for copy mode on that.
    pub(in crate::terminal) fn forward(&mut self, ui: &egui::Ui, rect: egui::Rect, keyboard_blocked: bool, copying: bool) {
        let pane = At { rect, scale: self.scale, size: self.size, keyboard_blocked, copying, page: self.is_page() };
        let events = ui.input(|input| input.events.clone());
        let events = if copying { crate::input::copying(&events, ui, &pane) } else { crate::input::events(&events, ui, &pane) };
        // A page has no other mode to open one in.
        self.point(ui, rect, keyboard_blocked || copying && !self.is_page());
        self.done(events);
        self.compose_at(ui, rect, keyboard_blocked || copying);
    }

    /// Give the shell, or copy mode, what was typed in `events`, which came
    /// before a shortcut of the window's.
    pub(in crate::terminal) fn typed_before(&mut self, events: &[egui::Event], ui: &egui::Ui, copying: bool) {
        let pane = At { rect: egui::Rect::NOTHING, scale: self.scale, size: self.size, keyboard_blocked: false, copying, page: self.is_page() };
        let events = if copying { crate::input::copying(events, ui, &pane) } else { crate::input::events(events, ui, &pane) };
        self.done(events);
    }

    /// Have the link underlined that the mouse is over, if a click opens it.
    fn point(&self, ui: &egui::Ui, rect: egui::Rect, blocked: bool) {
        let (mods, at) = ui.input(|input| (input.modifiers, input.pointer.hover_pos()));
        let at = at.filter(|at| rect.contains(*at) && !blocked && !ui.ctx().egui_wants_pointer_input());
        self.watched.live.point(at.map(|at| {
            let at = (at - rect.min) * self.scale;
            let mods = Mods { shift: mods.shift, ctrl: mods.ctrl, alt: mods.alt };
            Pointed { cell: self.cell_at([at.x, at.y]), opens: opens_links(mods, self.watched.live.shows().modes.mouse) }
        }));
    }

    /// Have the input method compose at the cursor. It is told of another place
    /// only when it composes: with each letter typed it would hold that up.
    fn compose_at(&mut self, ui: &egui::Ui, rect: egui::Rect, keyboard_blocked: bool) {
        if keyboard_blocked || !self.focused || ui.ctx().egui_wants_keyboard_input() {
            self.end_composing();
            return;
        }
        let shows = self.watched.live.shows();
        let (width, height) = self.cells();
        let cell = |[x, y]: [u16; 2]| {
            let [left, top] = shows.edges;
            let at = egui::vec2((left + u32::from(x) * width) as f32, (top + u32::from(y) * height) as f32);
            let size = egui::vec2(width as f32, height as f32);
            egui::Rect::from_min_size(rect.min + at / self.scale, size / self.scale)
        };
        if self.doing.composed_at.is_none() || !self.doing.composed.is_empty() {
            self.doing.composed_at = shows.cursor.map(cell).or(self.doing.composed_at);
        }
        let at = self.doing.composed_at.unwrap_or(rect);
        ui.output_mut(|output| {
            output.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Terminal,
                rect: at,
                cursor_rect: at,
                should_interrupt_composition: false,
            });
        });
    }

    /// What is typed goes elsewhere now, and what was being composed with it.
    pub(in crate::terminal) fn end_composing(&mut self) {
        self.doing.composed_at = None;
        if !std::mem::take(&mut self.doing.composed).is_empty() {
            self.watched.live.compose("");
        }
    }

    /// Open the link `to` as this machine opens links. Text that names a file
    /// from the shell's folder on is that file.
    fn open(&mut self, to: To) {
        let link = match to {
            To::Said(link) => link,
            To::Read { text, .. } => {
                let file = self.pwd().filter(|_| !std::path::Path::new(&text).is_absolute());
                let file = file.and_then(|folder| std::path::absolute(std::path::Path::new(&folder).join(&text)).ok());
                file.filter(|file| file.exists()).map_or(text, |file| file.to_string_lossy().into_owned())
            }
        };
        // Its text can be anyone's, and what a file is opened with could be the file.
        if self.is_page() && !is_address(&link) {
            self.show_error("The link was not opened", format!("A page opens web and mail addresses only: {link}"));
            return;
        }
        let mut command = if cfg!(windows) {
            let mut command = std::process::Command::new("rundll32");
            command.arg("url.dll,FileProtocolHandler");
            command
        } else {
            std::process::Command::new("xdg-open")
        };
        command.arg(&link).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match command.spawn() {
            // Whatever comes of it is waited for, or it would stay a zombie.
            Ok(mut opened) => drop(std::thread::spawn(move || opened.wait())),
            Err(error) => self.show_error("The link could not be opened", format!("{link}: {error}")),
        }
    }

    /// The text selected at the live terminal, or in copy mode: none while the
    /// daemon is asked for it. The window is woken when it has said.
    pub(in crate::terminal) fn selected_text(&mut self) -> Option<String> {
        let doing = &mut self.doing;
        if let Some((ask, since)) = doing.asked {
            let said = self.wake.selected.lock().unwrap().take().filter(|(of, _)| *of == ask);
            if let Some((_, text)) = said {
                doing.asked = None;
                doing.may_be_selected = !text.is_empty();
                return Some(text);
            }
            let left = SELECTED_WAIT.saturating_sub(since.elapsed());
            if left.is_zero() || self.session.lost() {
                doing.asked = None;
                return Some(String::new());
            }
            self.wake.context.request_repaint_after(left);
            return None;
        }
        if self.kept.is_none() && !doing.may_be_selected && !self.watched.live.shows().modes.selected {
            return Some(String::new());
        }
        doing.asks += 1;
        doing.asked = Some((doing.asks, Instant::now()));
        self.session.ask_selected(doing.asks);
        self.wake.context.request_repaint_after(SELECTED_WAIT);
        None
    }

    /// Put on the window's clipboard what was copied at the pane, or by its
    /// program if programs may.
    pub(in crate::terminal) fn drain_clipboard(&self, ctx: &egui::Context) {
        if let Some(text) = self.wake.clipboard_text.lock().unwrap().take() {
            ctx.copy_text(text);
        }
    }
}

impl Watched {
    /// The link at `cell`, as it was found for a click there that `opens` it or
    /// not.
    fn link_at(&self, cell: [u16; 2], opens: bool) -> Option<To> {
        self.live.link().filter(|link| link.at.cell == cell && (link.at.opens || !opens)).map(|link| link.to)
    }
}

impl super::Wake {
    /// The daemon says what is selected, asked for with `ask`.
    pub(crate) fn selected(&self, ask: u32, text: String) {
        *self.selected.lock().unwrap() = Some((ask, text));
        self.draw();
    }

    /// `text` was copied at the pane, by its user or a program.
    pub(crate) fn copied(&self, text: String) {
        *self.clipboard_text.lock().unwrap() = Some(text);
        self.draw();
    }
}

/// Whether `link` is of the web or of mail.
fn is_address(link: &str) -> bool {
    let scheme = link.split_once(':').map_or("", |(scheme, _)| scheme);
    ["http", "https", "mailto"].iter().any(|known| scheme.eq_ignore_ascii_case(known))
}

/// Whether a click with `mods` held opens a link: with Ctrl alone, and with
/// Shift too where a program is told of clicks without it.
fn opens_links(mods: Mods, told: bool) -> bool {
    mods.ctrl && !mods.alt && mods.shift == told
}

#[cfg(test)]
#[test]
fn a_page_opens_addresses_and_no_files() {
    let is = |links: &[&str], wanted| links.iter().all(|link| is_address(link) == wanted);
    assert!(is(&["https://example.com/a", "HTTP://example.com", "mailto:a@example.com"], true));
    assert!(is(&["file:///C:/a.exe", r"C:\a.exe", "a/b.md", "ms-settings:x", "", "https"], false));
}

//! Quick select over the pane's held copy of the terminal: its hints, made,
//! paged and made again over the copy, and drawn on it as labels.
use super::pane::Ended;
use super::surface::Terminal;
use crate::config::quick_selects::{Accept, Definition};
use crate::ghostty_ffi::{
    self, SnapshotCell, SnapshotCellRange, SnapshotDecorationLayer, SnapshotDecorationStyle,
    SnapshotView, SnapshotViewportOptions,
};
use nfm_egui::quick_select::{InputAction, Purpose, QuickSelect as Labels};
use std::rc::Rc;

/// Quick select, from when it is asked for: waiting for the held copy,
/// which it asks the terminal for each frame (`frame`), or open over it.
pub(super) enum QuickSelect {
    /// Of this definition.
    Waiting(Rc<Definition>),
    Open(Box<Open>),
}

/// An open quick select and the definition its hints came from. Paging and
/// resizing make the hints again with its patterns; a label runs its action.
pub(super) struct Open {
    state: Labels,
    definition: Rc<Definition>,
}

impl QuickSelect {
    /// Quick select of `definition` over the held copy `generation`, for
    /// `purpose`, its labels drawn. None when there is none to show: a
    /// toast says why if the copy could not be read or the labels drawn.
    pub(super) fn open(
        terminal: &mut Terminal,
        definition: Rc<Definition>,
        generation: u64,
        from_copy: bool,
        purpose: Purpose,
    ) -> Option<Self> {
        let Some(view) = terminal.view(generation) else {
            terminal.show_error(
                "Quick select unavailable",
                "Unable to read the terminal snapshot".into(),
            );
            return None;
        };
        let hints = Open::over(terminal, definition, generation, from_copy, view, purpose)?;
        terminal.context().request_repaint();
        if !hints.draw(terminal) {
            terminal.show_error(
                "Quick select failed",
                "Unable to display selection labels".into(),
            );
            return None;
        }
        Some(Self::Open(Box::new(hints)))
    }

    /// Each frame: quick select waiting opens once the terminal has the
    /// held copy, `from_copy` if copy mode is on over it; or it says why it
    /// could not, and ends. Nothing while the copy is still asked for.
    pub(super) fn frame(&mut self, terminal: &mut Terminal, from_copy: bool) -> Option<Ended> {
        let Self::Waiting(definition) = self else {
            return None;
        };
        let opened = match terminal.read_held()? {
            Ok(generation) => Self::open(terminal, definition.clone(), generation, from_copy, Purpose::Navigate),
            Err(why) => {
                terminal.show_error("Quick select unavailable", why);
                None
            }
        };
        match opened {
            Some(hints) => {
                *self = hints;
                None
            }
            None => Some(Ended::Nothing),
        }
    }

    /// What the status bar says of it: its name, and its own status once
    /// it is open.
    pub(super) fn status(&self) -> (&'static str, Option<String>) {
        let Self::Open(open) = self else {
            return ("QUICK SELECT", None);
        };
        let label = match open.state.purpose() {
            Purpose::YankLines { .. } => "YANK LINES",
            Purpose::Navigate => "QUICK SELECT",
        };
        (label, Some(open.state.status_text()))
    }

    /// Where a linewise yank starts, if it is one: a resize carries it.
    pub(super) fn origin(&self) -> Option<SnapshotCell> {
        let Self::Open(open) = self else {
            return None;
        };
        match open.state.purpose() {
            Purpose::YankLines { origin } => Some(origin),
            Purpose::Navigate => None,
        }
    }

    /// The hints again over the reflowed copy, in `view`; a linewise yank
    /// starts from `origin`, where the reflow moved its row.
    pub(super) fn resized(
        &self,
        terminal: &Terminal,
        view: SnapshotView,
        origin: Option<SnapshotCell>,
    ) -> Option<Self> {
        let open = match self {
            Self::Open(open) => open,
            Self::Waiting(definition) => return Some(Self::Waiting(definition.clone())),
        };
        let purpose = origin.map_or(Purpose::Navigate, |origin| Purpose::YankLines { origin });
        let state = &open.state;
        Open::over(terminal, open.definition.clone(), state.generation, state.from_copy, view, purpose)
            .map(|open| Self::Open(Box::new(open)))
    }

    /// Run `events`: typing narrows the labels, which are drawn again, and a
    /// page makes the hints again over the next screen. A chosen label does
    /// what it does: copies here, or ends with its match, for the pane to
    /// paste, land on, or hand to a Lua action. None while it stays open.
    pub(super) fn keys(
        &mut self,
        terminal: &mut Terminal,
        ctx: &egui::Context,
        events: &[egui::Event],
    ) -> Option<Ended> {
        let open = match self {
            Self::Open(open) => open,
            // Only Escape, which leaves.
            Self::Waiting(_) => {
                let escape = ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                return escape.then_some(Ended::Nothing);
            }
        };
        let mut changed = false;
        for index in 0..events.len() {
            match open.state.input(events, index) {
                InputAction::Page(down) => {
                    let generation = open.state.generation;
                    let Some(view) = terminal.view(generation) else {
                        terminal.show_error(
                            "Quick select failed",
                            "The saved terminal view has expired. Open quick select again.".into(),
                        );
                        return Some(Ended::Nothing);
                    };
                    let view = Labels::paged_view(view, down);
                    let read = |row| terminal.row(generation, row);
                    let Some(state) = open.state.at(view, read, |_| true) else {
                        return Some(Ended::Nothing);
                    };
                    open.state = state;
                    changed = true;
                }
                InputAction::Changed => changed = true,
                InputAction::None => {}
                InputAction::Cancel => return Some(Ended::Nothing),
                InputAction::Select { cell, shifted } => {
                    return Some(open.choose(terminal, ctx, cell, shifted));
                }
            }
        }
        if changed {
            if !open.draw(terminal) {
                return Some(Ended::Nothing);
            }
            ctx.request_repaint();
        }
        None
    }

    /// Draw the labels on the held copy; None while it waits, with none to
    /// draw. Whether they could be.
    pub(super) fn draw(&self, terminal: &Terminal) -> Option<bool> {
        match self {
            Self::Open(open) => Some(open.draw(terminal)),
            Self::Waiting(_) => None,
        }
    }
}

impl Open {
    /// The hints of `definition` over the held copy `generation`, in `view`,
    /// for `purpose`. None when its rows cannot be read.
    fn over(
        terminal: &Terminal,
        definition: Rc<Definition>,
        generation: u64,
        from_copy: bool,
        view: SnapshotView,
        purpose: Purpose,
    ) -> Option<Self> {
        let mut state = Labels::new_matching(
            generation,
            from_copy,
            view,
            &definition.patterns,
            &definition.alphabet,
            |row| terminal.row(generation, row),
            |_| true,
        )?;
        state.set_purpose(purpose);
        Some(Self { state, definition })
    }

    /// Do what the label at `cell` does.
    fn choose(
        &self,
        terminal: &mut Terminal,
        ctx: &egui::Context,
        cell: SnapshotCell,
        shifted: bool,
    ) -> Ended {
        match self.accept(shifted) {
            Accept::Navigate => {
                return match self.state.purpose() {
                    Purpose::Navigate => Ended::Land(self.state.generation, cell),
                    Purpose::YankLines { origin } => Ended::YankLines(origin, cell),
                };
            }
            Accept::Copy => {
                if let Some((_, text)) = self.read(terminal, cell, "Quick select copy failed") {
                    ctx.copy_text(text);
                }
            }
            Accept::Paste => {
                if let Some((_, text)) = self.read(terminal, cell, "Quick select paste failed") {
                    return Ended::Text(text);
                }
            }
            // Run like a picker callback: `item.text` is the match, and
            // `app:navigate(item)` enters copy mode there. The held copy
            // stays while it runs.
            Accept::Lua(callback) => {
                if let Some((range, text)) = self.read(terminal, cell, "Quick select action failed") {
                    return Ended::Action(Box::new(crate::picker::CustomAction {
                        callback,
                        text: text.clone(),
                        filesystem: false,
                        range: Some(range),
                        value: text,
                        params: Default::default(),
                        accepted: false,
                    }));
                }
            }
        }
        Ended::Nothing
    }

    /// The hint at `cell` and its text, or else the error, titled `failure`.
    fn read(
        &self,
        terminal: &mut Terminal,
        cell: SnapshotCell,
        failure: &str,
    ) -> Option<(SnapshotCellRange, String)> {
        let read = self.text(terminal, cell);
        if read.is_none() {
            terminal.show_error(failure, "Unable to read the selected text".into());
        }
        read.map(|(range, text)| (range, String::from_utf8_lossy(&text).into_owned()))
    }

    /// What a chosen label does: a linewise yank lands in copy mode, Shift
    /// pastes, and otherwise the definition says.
    pub(super) fn accept(&self, shifted: bool) -> Accept {
        match self.state.purpose() {
            Purpose::YankLines { .. } => Accept::Navigate,
            Purpose::Navigate if shifted => Accept::Paste,
            Purpose::Navigate => self.definition.action.clone(),
        }
    }

    /// The hint starting at `target` and its text, as Ghostty formats a
    /// selection: Unicode, and soft-wrapped rows joined.
    fn text(&self, terminal: &Terminal, target: SnapshotCell) -> Option<(SnapshotCellRange, Vec<u8>)> {
        let range = self
            .state
            .hints
            .iter()
            .find(|hint| hint.range.start == target)?
            .range;
        let text = terminal.copied_text(self.state.generation, range, false, false).ok()?;
        Some((range, text))
    }

    /// Draw the labels, and the origin row of a linewise yank, on the held
    /// copy, scrolled to the screen the hints were made for.
    fn draw(&self, terminal: &Terminal) -> bool {
        let quick = &self.state;
        let palette = crate::colors::palette();
        let ranges: Vec<_> = quick.visible_hints().map(|hint| hint.range).collect();
        let text: Vec<_> = quick
            .cell_text()
            .into_iter()
            .map(|hint| ghostty_ffi::SnapshotCellText {
                cell: hint.cell,
                codepoint: hint.codepoint,
                style: SnapshotDecorationStyle {
                    foreground_rgb: crate::colors::rgb(palette.accent),
                    background_rgb: crate::colors::rgb(palette.background),
                    flags: 7,
                },
                bold: true,
            })
            .collect();
        let style = SnapshotDecorationStyle {
            foreground_rgb: crate::colors::rgb(palette.selection_text),
            background_rgb: crate::colors::rgb(palette.selection_background),
            flags: 3,
        };
        // Linewise yanks start from the origin row, so mark it with a
        // cursorline bar. It sits after the hints because earlier layers win.
        let origin_row = quick.origin_row().map(|y| SnapshotCellRange {
            start: SnapshotCell { x: 0, y },
            end: SnapshotCell {
                x: quick.view.columns.saturating_sub(1) as _,
                y,
            },
        });
        let mut layers = vec![SnapshotDecorationLayer {
            ranges: ranges.as_ptr(),
            range_count: ranges.len(),
            style,
        }];
        if let Some(range) = &origin_row {
            layers.push(SnapshotDecorationLayer {
                ranges: range,
                range_count: 1,
                style: SnapshotDecorationStyle {
                    foreground_rgb: crate::colors::rgb(palette.cursor_line_text),
                    background_rgb: crate::colors::rgb(palette.cursor_line_background),
                    flags: 3,
                },
            });
        }
        let viewport = SnapshotViewportOptions {
            top_row: &quick.view.viewport_top,
            ..Default::default()
        };
        terminal.draw_held(&layers, &text, &viewport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfm_egui::copy_mode::TextRow;

    #[test]
    fn a_label_yanks_lines_pastes_with_shift_or_does_what_its_definition_says() {
        let definition = Rc::new(Definition {
            label: "Copy".into(),
            patterns: vec![nfm_egui::quick_select::big_words().clone()],
            action: Accept::Copy,
            alphabet: Default::default(),
        });
        let view = SnapshotView {
            viewport_rows: 1,
            total_rows: 1,
            columns: 8,
            ..Default::default()
        };
        let read = |_| {
            Some(TextRow {
                text: "word".into(),
                columns: (0..4).collect(),
                wraps_to_next: false,
            })
        };
        let (patterns, alphabet) = (&definition.patterns, &definition.alphabet);
        let state = Labels::new_matching(1, false, view, patterns, alphabet, read, |_| true);
        let mut hints = Open {
            state: state.unwrap(),
            definition,
        };
        assert!(matches!(hints.accept(false), Accept::Copy));
        assert!(matches!(hints.accept(true), Accept::Paste));
        let origin = SnapshotCell { x: 0, y: 0 };
        hints.state.set_purpose(Purpose::YankLines { origin });
        assert!(matches!(hints.accept(false), Accept::Navigate));
        assert!(matches!(hints.accept(true), Accept::Navigate));
    }
}

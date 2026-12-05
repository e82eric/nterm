//! Quick select over the pane's held copy of the terminal: its hints, made,
//! paged and made again over the copy, and drawn on it as labels.
use super::pane::Ended;
use super::surface::{Terminal, read_row};
use crate::config::quick_selects::{Accept, Definition};
use crate::ghostty_ffi::{
    self, Host, SnapshotCell, SnapshotCellRange, SnapshotDecorationLayer, SnapshotDecorationStyle,
    SnapshotView, SnapshotViewportOptions,
};
use nfm_egui::quick_select::{InputAction, Purpose, QuickSelect};
use std::rc::Rc;

/// An open quick select and the definition its hints came from. Paging and
/// resizing make the hints again with its patterns; a label runs its action.
pub(super) struct Hints {
    state: QuickSelect,
    definition: Rc<Definition>,
}

impl Hints {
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
        let Some(view) = ghostty_ffi::snapshot_view(terminal.host(), generation) else {
            terminal.show_error(
                "Quick select unavailable",
                "Unable to read the terminal snapshot".into(),
            );
            return None;
        };
        let hints = Self::over(terminal.host(), definition, generation, from_copy, view, purpose)?;
        terminal.context().request_repaint();
        if !hints.draw(terminal) {
            terminal.show_error(
                "Quick select failed",
                "Unable to display selection labels".into(),
            );
            return None;
        }
        Some(hints)
    }

    /// The hints of `definition` over the held copy `generation`, in `view`,
    /// for `purpose`. None when its rows cannot be read.
    fn over(
        host: *mut Host,
        definition: Rc<Definition>,
        generation: u64,
        from_copy: bool,
        view: SnapshotView,
        purpose: Purpose,
    ) -> Option<Self> {
        let mut state = QuickSelect::new_matching(
            generation,
            from_copy,
            view,
            &definition.patterns,
            &definition.alphabet,
            |row| read_row(host, generation, row),
            |_| true,
        )?;
        state.set_purpose(purpose);
        Some(Self { state, definition })
    }

    /// What the status bar says of it: its name, and its own status.
    pub(super) fn status(&self) -> (&'static str, String) {
        let label = match self.state.purpose() {
            Purpose::YankLines { .. } => "YANK LINES",
            Purpose::Navigate => "QUICK SELECT",
        };
        (label, self.state.status_text())
    }

    /// Where a linewise yank starts, if it is one: a resize carries it.
    pub(super) fn origin(&self) -> Option<SnapshotCell> {
        match self.state.purpose() {
            Purpose::YankLines { origin } => Some(origin),
            Purpose::Navigate => None,
        }
    }

    /// The hints again over the reflowed copy, in `view`; a linewise yank
    /// starts from `origin`, where the reflow moved its row.
    pub(super) fn resized(
        &self,
        host: *mut Host,
        view: SnapshotView,
        origin: Option<SnapshotCell>,
    ) -> Option<Self> {
        let purpose = origin.map_or(Purpose::Navigate, |origin| Purpose::YankLines { origin });
        let state = &self.state;
        Self::over(
            host,
            self.definition.clone(),
            state.generation,
            state.from_copy,
            view,
            purpose,
        )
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
        let host = terminal.host();
        let mut changed = false;
        for index in 0..events.len() {
            match self.state.input(events, index) {
                InputAction::Page(down) => {
                    let generation = self.state.generation;
                    let Some(view) = ghostty_ffi::snapshot_view(host, generation) else {
                        terminal.show_error(
                            "Quick select failed",
                            "The saved terminal view has expired. Open quick select again.".into(),
                        );
                        return Some(Ended::Nothing);
                    };
                    let view = QuickSelect::paged_view(view, down);
                    let read = |row| read_row(host, generation, row);
                    let Some(state) = self.state.at(view, read, |_| true) else {
                        return Some(Ended::Nothing);
                    };
                    self.state = state;
                    changed = true;
                }
                InputAction::Changed => changed = true,
                InputAction::None => {}
                InputAction::Cancel => return Some(Ended::Nothing),
                InputAction::Select { cell, shifted } => {
                    return Some(self.choose(terminal, ctx, cell, shifted));
                }
            }
        }
        if changed {
            if !self.draw(terminal) {
                return Some(Ended::Nothing);
            }
            ctx.request_repaint();
        }
        None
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
            Accept::Navigate => return Ended::Cell(self.state.purpose(), cell),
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
        let read = self.text(terminal.host(), cell);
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
    fn text(
        &self,
        host: *mut Host,
        target: SnapshotCell,
    ) -> Option<(SnapshotCellRange, Vec<u8>)> {
        let range = self
            .state
            .hints
            .iter()
            .find(|hint| hint.range.start == target)?
            .range;
        let mut result = ghostty_ffi::SnapshotSelectionText::default();
        if !unsafe {
            ghostty_ffi::nterm_host_snapshot_selection_text(
                host,
                self.state.generation,
                range,
                false,
                false,
                &mut result,
            )
        } {
            return None;
        }
        // Owned before the native result is freed.
        let text = if result.len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.text, result.len) }.to_vec()
        };
        unsafe { ghostty_ffi::nterm_host_snapshot_selection_text_free(&mut result) };
        Some((range, text))
    }

    /// Draw the labels, and the origin row of a linewise yank, on the held
    /// copy, scrolled to the screen the hints were made for.
    pub(super) fn draw(&self, terminal: &Terminal) -> bool {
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
        let state = QuickSelect::new_matching(1, false, view, patterns, alphabet, read, |_| true);
        let mut hints = Hints {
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

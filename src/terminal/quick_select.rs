//! Quick select over the pane's held copy of the terminal: its hints, made,
//! paged and made again over the copy, and drawn on it as labels.
use super::snapshot::read_row;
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
    pub(super) state: QuickSelect,
    definition: Rc<Definition>,
}

impl Hints {
    /// The hints of `definition` over the held copy `generation`, in `view`,
    /// for `purpose`. None when its rows cannot be read.
    pub(super) fn over(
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

    /// Run `events`: typing narrows the labels, and a page makes the hints
    /// again over the next screen; then `Changed`, for the labels to be drawn
    /// again. Stops at a cancel or a chosen label. An error when the held
    /// copy has expired.
    pub(super) fn keys(
        &mut self,
        host: *mut Host,
        events: &[egui::Event],
    ) -> Result<InputAction, String> {
        let mut changed = false;
        for index in 0..events.len() {
            match self.state.input(events, index) {
                InputAction::Page(down) => {
                    let generation = self.state.generation;
                    let mut view = SnapshotView::default();
                    if !unsafe {
                        ghostty_ffi::nterm_host_snapshot_view(host, generation, &mut view)
                    } {
                        return Err(
                            "The saved terminal view has expired. Open quick select again.".into(),
                        );
                    }
                    let view = QuickSelect::paged_view(view, down);
                    let read = |row| read_row(host, generation, row);
                    let Some(state) = self.state.at(view, read, |_| true) else {
                        return Ok(InputAction::Cancel);
                    };
                    self.state = state;
                    changed = true;
                }
                InputAction::Changed => changed = true,
                InputAction::None => {}
                done @ (InputAction::Cancel | InputAction::Select { .. }) => return Ok(done),
            }
        }
        Ok(if changed {
            InputAction::Changed
        } else {
            InputAction::None
        })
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
    pub(super) fn text(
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

    /// Draw the labels, and the origin row of a linewise yank, with the copy
    /// scrolled to the screen the hints were made for.
    pub(super) fn draw(&self, host: *mut Host) -> bool {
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
        unsafe {
            ghostty_ffi::nterm_host_snapshot_apply_cell_text(
                host,
                quick.generation,
                layers.as_ptr(),
                layers.len(),
                text.as_ptr(),
                text.len(),
                &viewport,
            )
        }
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

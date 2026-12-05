//! Copy mode over the pane's held copy of the terminal: its cursor, its
//! selection and searches, the search bar over it, and how it is drawn on
//! the copy and carried through a resize.
#[path = "command_blocks.rs"]
mod command_blocks;
use super::snapshot::{Snapshot, read_row};
use crate::ghostty_ffi::{
    self, Host, SnapshotCell, SnapshotCellRange, SnapshotDecorationLayer, SnapshotDecorationStyle,
    SnapshotView, SnapshotViewportOptions,
};
use crate::search::{SearchUi, SnapshotSearchAdapter};
use nfm_egui::copy_mode::{CopyMode, CopySelection, TextRow, VisualMode};

/// Copy mode, on over the held copy `generation`. Dropping it leaves.
pub(super) struct Copy {
    pub(super) generation: u64,
    pub(super) mode: CopyMode,
    /// The step of the current yank pulse; the mode holds its range and expiry.
    pub(super) pulse: Option<usize>,
    boundaries: command_blocks::Boundaries,
    /// The search bar over copy mode; closed while not `active`.
    pub(super) bar: SearchUi,
    pub(super) worker: SnapshotSearchAdapter,
    /// Ghostty's cursor over the held copy that copy mode's searches, the
    /// bar's included, read with; 0 until one is made.
    cursor: usize,
    /// Copy mode's search, which a resize runs again: the query, whether it
    /// is a regex, and whether n goes forward.
    pub(super) query: Option<(String, bool, bool)>,
    pub(super) refresh: Option<u64>,
}

impl Copy {
    /// Copy mode over the held copy `generation`, its cursor where the
    /// terminal's is, drawn, and scrolled into view with `padding` rows
    /// around it; with `bar`, the search bar opened while it was waited
    /// for. Or why it could not start.
    pub(super) fn at(
        host: *mut Host,
        snapshot: &Snapshot,
        generation: u64,
        padding: u32,
        bar: SearchUi,
        ctx: egui::Context,
    ) -> Result<Self, String> {
        const LOST: &str = "Could not locate the cursor in the saved terminal view. Try again.";
        let mut state = ghostty_ffi::snapshot_view(host, generation).ok_or(LOST)?;
        state.cursor =
            ghostty_ffi::resolve_snapshot_cell(host, generation, state.cursor, false).ok_or(LOST)?;
        let mut mode = command_blocks::copy_mode();
        mode.set_scroll_padding(padding);
        mode.start(generation, state);
        let copy = Self {
            generation,
            mode,
            pulse: None,
            boundaries: Default::default(),
            bar,
            worker: SnapshotSearchAdapter::new(ctx),
            cursor: 0,
            query: None,
            refresh: None,
        };
        if !copy.draw(host, snapshot, true) {
            return Err(LOST.into());
        }
        Ok(copy)
    }

    /// Ghostty's cursor that copy mode's searches read the held copy with,
    /// made the first time.
    pub(super) fn search_cursor(&mut self, host: *mut Host) -> Result<usize, String> {
        if self.cursor == 0 {
            self.cursor =
                unsafe { ghostty_ffi::nterm_host_snapshot_cursor_new(host, self.generation) } as usize;
        }
        match self.cursor {
            0 => Err("Unable to create snapshot cursor".into()),
            cursor => Ok(cursor),
        }
    }

    /// Stop searching and let go of the search cursor, which a reflow
    /// would leave pointing at the old rows.
    fn forget_search_cursor(&mut self) {
        self.worker.cancel_and_wait();
        if self.cursor != 0 {
            unsafe { ghostty_ffi::nterm_host_snapshot_cursor_free(self.cursor as *mut _) };
            self.cursor = 0;
        }
    }

    /// Before a reflow: stop searching, and add to `cells` the positions
    /// copy mode keeps, for the reflow to carry; see `reflowed`.
    pub(super) fn cells(
        &mut self,
        host: *mut Host,
        rows: u64,
        cells: &mut Vec<SnapshotCell>,
    ) -> Result<Anchors, String> {
        self.forget_search_cursor();
        let document = SnapshotNavigationDocument::new(host, self.generation, rows);
        capture(&self.mode, &document, cells)
    }

    /// After a reflow to `view`: put back what `cells` carried, and forget
    /// the prompts found before.
    pub(super) fn reflowed(
        &mut self,
        host: *mut Host,
        anchors: Anchors,
        cells: &[SnapshotCell],
        view: SnapshotView,
    ) -> Result<(), String> {
        let document = SnapshotNavigationDocument::new(host, self.generation, view.total_rows);
        restore(&mut self.mode, anchors, cells, view, &document)?;
        self.boundaries.clear();
        Ok(())
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        self.forget_search_cursor();
    }
}

impl Copy {
    /// Ask copy mode's controller over the held copy for an update, with
    /// `ask`, the prompts found with `patterns`: a yank pulses. The held
    /// copy gone (`expired`) or the controller failing is an error.
    pub(super) fn run(
        &mut self,
        host: *mut Host,
        patterns: &std::sync::Arc<crate::config::prompts::Patterns>,
        expired: &str,
        ask: impl FnOnce(
            nfm_egui::copy_controller::CopyController<'_, SnapshotNavigationDocument<'_>>,
        ) -> Result<nfm_egui::copy_controller::CopyUpdate, String>,
    ) -> Result<nfm_egui::copy_controller::CopyUpdate, String> {
        use nfm_egui::copy_controller::{CopyController, CopyEffect};
        let view = ghostty_ffi::snapshot_view(host, self.generation).ok_or(expired)?;
        let document = SnapshotNavigationDocument {
            commands: Some(command_blocks::Commands {
                boundaries: &self.boundaries,
                patterns,
                columns: view.columns,
            }),
            ..SnapshotNavigationDocument::new(host, self.generation, view.total_rows)
        };
        let update = ask(CopyController::new(&mut self.mode, &document, view))?;
        if update.effects.iter().any(|effect| matches!(effect, CopyEffect::CopyText { .. })) {
            self.pulse = Some(0);
        }
        Ok(update)
    }

    /// Where the prompt `count` commands after the cursor, or before it,
    /// starts: None if the prompts could not be found, and Some(None) if
    /// there is none there.
    pub(super) fn prompt(
        &self,
        host: *mut Host,
        patterns: &std::sync::Arc<crate::config::prompts::Patterns>,
        forward: bool,
        count: u32,
    ) -> Option<Option<SnapshotCell>> {
        let boundaries =
            self.boundaries.get(host, self.generation, self.mode.total_rows(), patterns)?;
        Some(command_blocks::jump_target(&boundaries, self.mode.cursor.y, forward, count))
    }

    /// The text copy mode has selected, if any.
    pub(super) fn selected_text(&self, host: *mut Host) -> String {
        if let Some(text) = self.mode.reflow_selection_text() {
            return text.to_owned();
        }
        let document = SnapshotNavigationDocument::new(host, self.generation, self.mode.total_rows());
        let selection =
            self.mode.visual_selection_to(self.mode.cursor, |row| read_row(host, self.generation, row));
        use nfm_egui::copy_controller::CopyNavigationDocument;
        selection
            .and_then(|selection| document.selection_text(&selection).ok())
            .unwrap_or_default()
    }

    /// The line the cursor is on, and the part of it before the cursor. A
    /// line that wraps is given whole.
    pub(super) fn cursor_line(&self, host: *mut Host) -> Option<(String, String)> {
        let (mut line, byte) =
            self.mode.line_under_cursor(|row| read_row(host, self.generation, row))?;
        // A terminal row is blank cells out to the window's width.
        line.truncate(line.trim_end().len());
        let before = line[..byte.min(line.len())].to_owned();
        Some((line, before))
    }

    /// Draw copy mode on the held copy, its cursor scrolled into view if
    /// `reveal`.
    pub(super) fn draw(&self, host: *mut Host, snapshot: &Snapshot, reveal: bool) -> bool {
        let cursor = self.mode.cursor;
        let viewport = SnapshotViewportOptions {
            reveal: if reveal { &cursor } else { std::ptr::null() },
            padding_rows: self.mode.scroll_padding(),
            ..Default::default()
        };
        self.draw_in(host, snapshot, &viewport)
    }

    /// Draw copy mode on the held copy, scrolled as `viewport` asks.
    pub(super) fn draw_in(
        &self,
        host: *mut Host,
        snapshot: &Snapshot,
        viewport: *const SnapshotViewportOptions,
    ) -> bool {
        let generation = self.generation;
        let cell = self.mode.cursor;
        let range = SnapshotCellRange {
            start: cell,
            end: cell,
        };
        let caret_layer = SnapshotDecorationLayer {
            ranges: &range,
            range_count: 1,
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().background),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette()
                        .copy_cursor_background
                        .unwrap_or(crate::colors::palette().accent),
                ),
                // Bit 3 marks the caret so cursor shaders can track it.
                flags: 3 | 8,
            },
        };
        let selection = self
            .mode
            .visual_selection_to(cell, |row| read_row(host, generation, row));
        let selection_ranges = self
            .mode
            .reflow_selection_ranges()
            .map(<[_]>::to_vec)
            .unwrap_or_else(|| {
                decoration_ranges(
                    host,
                    generation,
                    selection.as_ref().map(|selection| selection.range),
                    selection
                        .as_ref()
                        .is_some_and(|selection| selection.rectangle),
                    viewport,
                )
            });
        let selection_layer = selection.map(|_| SnapshotDecorationLayer {
            ranges: selection_ranges.as_ptr(),
            range_count: selection_ranges.len(),
            style: copy_selection_style(),
        });
        let matches_layer = SnapshotDecorationLayer {
            ranges: self.mode.search_matches().as_ptr(),
            range_count: self.mode.search_matches().len(),
            style: SnapshotDecorationStyle {
                foreground_rgb: crate::colors::rgb(crate::colors::palette().search_match_text),
                background_rgb: crate::colors::rgb(
                    crate::colors::palette().search_match_background,
                ),
                flags: 3,
            },
        };
        let yank = self.mode.yank_highlight_range();
        let yank_ranges = decoration_ranges(
                    host,
            generation,
            yank,
            self.mode.yank_highlight_is_rectangle(),
            viewport,
        );
        let yank_layer = yank.map(|_| SnapshotDecorationLayer {
            ranges: yank_ranges.as_ptr(),
            range_count: yank_ranges.len(),
            style: copy_yank_style(nfm_egui::copy_mode::yank_pulse_strength(
                self.pulse.unwrap_or(0),
            )),
        });
        // The bar's picked match, or else the one under the cursor.
        let matches = self.mode.search_matches();
        let active_match = if self.bar.active {
            self.bar.selected.and_then(|index| matches.get(index))
        } else {
            matches.iter().find(|range| {
                (range.start.y, range.start.x) <= (cell.y, cell.x)
                    && (cell.y, cell.x) <= (range.end.y, range.end.x)
            })
        };
        let mut layers =
            copy_decoration_layers(caret_layer, selection_layer, yank_layer, matches_layer);
        if let Some(range) = active_match {
            // Earlier layers win. Keep cursor/yank precedence, but color the
            // whole active match before ordinary search matches.
            let index = layers.len() - 1;
            layers.insert(index, active_search_layer(range));
        }
        snapshot.apply(host, &layers, &[], viewport)
    }
}

fn decoration_ranges(
    host: *mut Host,
    generation: u64,
    range: Option<SnapshotCellRange>,
    rectangle: bool,
    viewport: *const SnapshotViewportOptions,
) -> Vec<SnapshotCellRange> {
    let Some(range) = range else {
        return Vec::new();
    };
    if !rectangle {
        return vec![range];
    }
    let Some(view) = ghostty_ffi::snapshot_view(host, generation)
        .filter(|view| view.viewport_rows != 0)
    else {
        return Vec::new();
    };
    let height = u64::from(view.viewport_rows);
    let max_top = view.total_rows.saturating_sub(height);
    let mut top = view.viewport_top.min(max_top);
    // These pointers borrow local values for this decoration call only.
    if let Some(options) = unsafe { viewport.as_ref() } {
        if let Some(requested) = unsafe { options.top_row.as_ref() } {
            top = (*requested).min(max_top);
        } else if let Some(cell) = unsafe { options.reveal.as_ref() } {
            let padding = u64::from(options.padding_rows).min((height - 1) / 2);
            if cell.y < top + padding {
                top = cell.y.saturating_sub(padding);
            } else if cell.y > top + height - 1 - padding {
                top = cell.y.saturating_sub(height - 1 - padding);
            }
            top = top.min(max_top);
        }
    }
    nfm_egui::copy_mode::rectangle_row_ranges(range, top, height)
}

// The renderer uses the first matching decoration. Yank feedback must cover the
// caret, even when the copied range contains only the caret's cell.
fn copy_selection_style() -> SnapshotDecorationStyle {
    SnapshotDecorationStyle {
        foreground_rgb: 0,
        background_rgb: crate::colors::rgb(crate::colors::palette().selection_background),
        // Invert original colors on non-default backgrounds.
        flags: 2 | 16,
    }
}

/// The yank pulse background at `strength`, from the terminal background up to
/// the selection color pushed toward the text color: lighter on dark themes and
/// darker on light ones, so it always stands out from the selection.
fn yank_pulse_background(palette: &crate::colors::UiPalette, strength: f32) -> egui::Color32 {
    let peak = crate::colors::blend(palette.selection_background, palette.text, 0.30);
    crate::colors::blend(palette.background, peak, strength)
}

fn copy_yank_style(strength: f32) -> SnapshotDecorationStyle {
    SnapshotDecorationStyle {
        foreground_rgb: 0,
        background_rgb: crate::colors::rgb(yank_pulse_background(
            &crate::colors::palette(),
            strength,
        )),
        // Only the background changes, so the copied text keeps its colors;
        // cells with a colored background invert, as in the selection.
        flags: 2 | 16,
    }
}

fn active_search_layer(range: &SnapshotCellRange) -> SnapshotDecorationLayer {
    let palette = crate::colors::palette();
    SnapshotDecorationLayer {
        ranges: std::ptr::from_ref(range),
        range_count: 1,
        style: SnapshotDecorationStyle {
            foreground_rgb: crate::colors::rgb(palette.background),
            background_rgb: crate::colors::rgb(palette.match_highlight),
            flags: 3,
        },
    }
}

fn copy_decoration_layers(
    caret: SnapshotDecorationLayer,
    selection: Option<SnapshotDecorationLayer>,
    yank: Option<SnapshotDecorationLayer>,
    matches: SnapshotDecorationLayer,
) -> Vec<SnapshotDecorationLayer> {
    let mut layers = Vec::with_capacity(4);
    if let Some(layer) = yank {
        layers.push(layer);
    }
    layers.push(caret);
    if let Some(layer) = selection {
        layers.push(layer);
    }
    layers.push(matches);
    layers
}

/// Synchronous copy-controller access; the pane keeps the snapshot alive for
/// this input call. Native pointers are never sent to an asynchronous worker.
pub(super) struct SnapshotNavigationDocument<'a> {
    host: *mut Host,
    generation: u64,
    rows: u64,
    /// Present when copy mode's controller runs, where `ic`/`ac` select
    /// commands.
    commands: Option<command_blocks::Commands<'a>>,
}
impl SnapshotNavigationDocument<'_> {
    fn new(host: *mut Host, generation: u64, rows: u64) -> Self {
        Self { host, generation, rows, commands: None }
    }
}
impl nfm_egui::copy_controller::CopyNavigationDocument for SnapshotNavigationDocument<'_> {
    fn host_object(
        &self,
        key: char,
        object: nfm_egui::copy_mode::WordObject,
        count: u32,
        cursor: SnapshotCell,
    ) -> Result<Option<CopySelection>, String> {
        match (&self.commands, key) {
            (Some(commands), command_blocks::OBJECT_KEY) => commands.selection(
                self.host,
                self.generation,
                self.rows,
                object,
                count,
                cursor.y,
            ),
            _ => Ok(None),
        }
    }
    fn text_row(&self, row: u64) -> Result<Option<TextRow>, String> {
        if row >= self.rows {
            return Ok(None);
        }
        read_row(self.host, self.generation, row)
            .map(Some)
            .ok_or_else(|| "Unable to read copy-mode snapshot row".into())
    }
    fn resolve_cell(&self, cell: SnapshotCell, right: bool) -> Result<SnapshotCell, String> {
        ghostty_ffi::resolve_snapshot_cell(self.host, self.generation, cell, right)
            .ok_or_else(|| "Unable to resolve copy-mode snapshot cell".into())
    }
    fn selection_text(&self, selection: &CopySelection) -> Result<String, String> {
        let mut result = ghostty_ffi::SnapshotSelectionText::default();
        if !unsafe {
            ghostty_ffi::nterm_host_snapshot_selection_text(
                self.host,
                self.generation,
                selection.range,
                selection.trim,
                selection.rectangle,
                &mut result,
            )
        } {
            return Err("The selected text is no longer available".into());
        }
        let text = if result.len == 0 {
            Ok(String::new())
        } else if result.text.is_null() {
            Err("Unable to read selected text".into())
        } else {
            let bytes = unsafe { std::slice::from_raw_parts(result.text, result.len) };
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|error| error.to_string())
        };
        unsafe { ghostty_ffi::nterm_host_snapshot_selection_text_free(&mut result) };
        let mut text = text?;
        if selection.linewise {
            text.push('\n');
        }
        Ok(text)
    }
}

pub(super) struct Anchors {
    offset: usize,
    has_anchor: bool,
    range_count: usize,
    text: Option<String>,
}

fn capture<D: nfm_egui::copy_controller::CopyNavigationDocument>(
    mode: &CopyMode,
    document: &D,
    cells: &mut Vec<SnapshotCell>,
) -> Result<Anchors, String> {
    let offset = cells.len();
    cells.push(mode.cursor);
    if let Some(anchor) = mode.visual_anchor {
        cells.push(anchor);
    }
    let mut read_error = None;
    let selection = mode.visual_selection_to(mode.cursor, |row| match document.text_row(row) {
        Ok(row) => row,
        Err(error) => {
            read_error = Some(error);
            None
        }
    });
    if let Some(error) = read_error {
        return Err(error);
    }
    if mode.visual_anchor.is_some() && selection.is_none() {
        return Err("Unable to preserve selection during resize".into());
    }
    let text = match mode.reflow_selection_text() {
        Some(text) => Some(text.to_owned()),
        None => selection
            .as_ref()
            .map(|s| document.selection_text(s))
            .transpose()?,
    };
    let ranges = if let Some(ranges) = mode.reflow_selection_ranges() {
        ranges.to_vec()
    } else if let Some(selection) = selection {
        if selection.rectangle {
            nfm_egui::copy_mode::rectangle_row_ranges(selection.range, 0, mode.total_rows())
        } else {
            vec![selection.range]
        }
    } else {
        Vec::new()
    };
    for range in &ranges {
        cells.extend([range.start, range.end]);
    }
    Ok(Anchors {
        offset,
        has_anchor: mode.visual_anchor.is_some(),
        range_count: ranges.len(),
        text,
    })
}

fn restore<D: nfm_egui::copy_controller::CopyNavigationDocument>(
    mode: &mut CopyMode,
    anchors: Anchors,
    cells: &[SnapshotCell],
    view: SnapshotView,
    document: &D,
) -> Result<(), String> {
    let cursor = cells[anchors.offset];
    let anchor = anchors.has_anchor.then(|| cells[anchors.offset + 1]);
    let start = anchors.offset + 1 + usize::from(anchors.has_anchor);
    let ranges = cells[start..start + anchors.range_count * 2]
        .chunks_exact(2)
        .map(|pair| SnapshotCellRange {
            start: pair[0],
            end: pair[1],
        })
        .collect();
    mode.apply_reflow(view, cursor, anchor, ranges, anchors.text);
    if mode.visual_mode == VisualMode::Linewise
        && let Some(range) = mode
            .reflow_selection_ranges()
            .and_then(|ranges| ranges.first())
            .copied()
    {
        // Reflow tracks text positions, so a pin in old trailing blanks can
        // land at the last text cell. Linewise highlighting still covers the
        // entire logical line, including all of its new wrapped rows.
        let mut read_error = None;
        let expanded = mode.linewise_range_between(range.start, range.end, |row| {
            match document.text_row(row) {
                Ok(row) => row,
                Err(error) => {
                    read_error = Some(error);
                    None
                }
            }
        });
        if let Some(error) = read_error {
            return Err(error);
        }
        let expanded = expanded.ok_or("Unable to restore linewise selection after resize")?;
        let text = mode.reflow_selection_text().map(str::to_owned);
        mode.apply_reflow(view, cursor, anchor, vec![expanded], text);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_search_layer_uses_full_match_and_distinct_configured_color() {
        let range = SnapshotCellRange {
            start: SnapshotCell { x: 3, y: 2 },
            end: SnapshotCell { x: 8, y: 3 },
        };
        let layer = active_search_layer(&range);
        assert_eq!(layer.ranges, std::ptr::from_ref(&range));
        assert_eq!(layer.range_count, 1);
        assert_eq!(layer.style.flags, 3);
        assert_eq!(
            layer.style.background_rgb,
            crate::colors::rgb(crate::colors::palette().match_highlight)
        );
        assert_eq!(
            layer.style.foreground_rgb,
            crate::colors::rgb(crate::colors::palette().background)
        );
    }

    #[test]
    fn yank_pulse_stands_out_from_the_selection_and_fades() {
        use crate::colors::{ThemeColors, UiPalette, contrast};
        let theme = |background, foreground, selection_background| {
            UiPalette::from_theme(&ThemeColors {
                background,
                foreground,
                selection_background,
                selection_foreground: 0,
                selection_flags: 1,
                ansi: [0; 16],
            })
        };
        // Dark, light, and light with a white selection.
        for palette in [
            theme(0x1e1e1e, 0xd4d4d4, 0x264f78),
            theme(0xffffff, 0x333333, 0xadd6ff),
            theme(0xffffff, 0x333333, 0xffffff),
        ] {
            let stand_out = |color| contrast(color, palette.background);
            let peak = yank_pulse_background(&palette, 1.0);
            assert!(stand_out(peak) > stand_out(palette.selection_background));
            let faded = yank_pulse_background(&palette, nfm_egui::copy_mode::YANK_PULSE[4]);
            assert!(stand_out(faded) < stand_out(peak));
        }
        // Only the background changes, and colored cells invert like the selection.
        assert_eq!(copy_yank_style(1.0).flags, copy_selection_style().flags);
    }

    #[test]
    fn single_cell_yank_takes_precedence_over_caret_and_restores_after_expiry() {
        let range = SnapshotCellRange {
            start: SnapshotCell { x: 0, y: 0 },
            end: SnapshotCell { x: 0, y: 0 },
        };
        let layer = |color| SnapshotDecorationLayer {
            ranges: &range,
            range_count: 1,
            style: SnapshotDecorationStyle {
                foreground_rgb: 0,
                background_rgb: color,
                flags: 3,
            },
        };
        let active = copy_decoration_layers(layer(1), Some(layer(2)), Some(layer(3)), layer(4));
        assert_eq!(active[0].style.background_rgb, 3);
        assert_eq!(active[1].style.background_rgb, 1);
        assert_eq!(active[0].ranges, &range as *const _);
        assert_eq!(active[0].range_count, 1);
        let expired = copy_decoration_layers(layer(1), Some(layer(2)), None, layer(4));
        assert_eq!(expired[0].style.background_rgb, 1);
        assert_eq!(expired.len(), 3);
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use nfm_egui::copy_controller::CopyNavigationDocument;
    use nfm_egui::copy_mode::{CopyAction, Motion};

    struct Document;
    impl CopyNavigationDocument for Document {
        fn text_row(&self, y: u64) -> Result<Option<TextRow>, String> {
            Ok((y < 3).then(|| TextRow {
                text: "abcdefgh".into(),
                columns: (0..8).collect(),
                wraps_to_next: false,
            }))
        }
        fn resolve_cell(&self, cell: SnapshotCell, _: bool) -> Result<SnapshotCell, String> {
            Ok(cell)
        }
        fn selection_text(&self, _: &CopySelection) -> Result<String, String> {
            Ok("bcd\nbcd\nbcd".into())
        }
    }

    #[test]
    fn snapshot_resize_captures_every_block_segment_and_restores_exact_text() {
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Blockwise);
        mode.moved(Motion::CharacterJump, SnapshotCell { x: 3, y: 2 });
        let mut cells = Vec::new();
        let anchors = capture(&mode, &Document, &mut cells).unwrap();
        assert_eq!(anchors.range_count, 3);
        assert_eq!(anchors.text.as_deref(), Some("bcd\nbcd\nbcd"));
        // Cursor/anchor duplicate two of the six row-segment endpoints.
        assert_eq!(cells.len(), 8);
        for cell in &mut cells {
            cell.y += 10;
        }
        let resized = SnapshotView {
            total_rows: 20,
            columns: 4,
            ..view
        };
        restore(&mut mode, anchors, &cells, resized, &Document).unwrap();
        assert_eq!(mode.cursor, SnapshotCell { x: 3, y: 12 });
        assert_eq!(mode.visual_anchor, Some(SnapshotCell { x: 1, y: 10 }));
        assert_eq!(mode.reflow_selection_text(), Some("bcd\nbcd\nbcd"));
        assert_eq!(mode.reflow_selection_ranges().unwrap().len(), 3);
        let mut next = Vec::new();
        let second = capture(&mode, &Document, &mut next).unwrap();
        assert_eq!(second.text.as_deref(), Some("bcd\nbcd\nbcd"));
    }

    #[test]
    fn snapshot_resize_block_movement_keeps_rectangle_after_widening() {
        use nfm_egui::copy_controller::CopyController;
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 4,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Blockwise);
        mode.moved(Motion::CharacterJump, SnapshotCell { x: 3, y: 1 });
        let mut cells = Vec::new();
        let anchors = capture(&mode, &Document, &mut cells).unwrap();
        let widened = SnapshotView { columns: 8, ..view };
        restore(&mut mode, anchors, &cells, widened, &Document).unwrap();
        assert!(mode.reflow_selection_ranges().is_some());
        for motion in [Motion::Down, Motion::Left] {
            CopyController::new(&mut mode, &Document, widened)
                .execute(CopyAction::Motion {
                    motion,
                    count: 1,
                    explicit_count: false,
                })
                .unwrap();
            assert_eq!(mode.visual_mode, VisualMode::Blockwise);
            let selection = mode
                .visual_selection_to(mode.cursor, |row| Document.text_row(row).unwrap())
                .unwrap();
            assert!(selection.rectangle);
            assert_eq!(selection.range.start, SnapshotCell { x: 1, y: 0 });
        }
        assert_eq!(mode.cursor, SnapshotCell { x: 2, y: 2 });
        assert!(mode.reflow_selection_ranges().is_none());
    }

    #[test]
    fn snapshot_resize_linewise_selection_expands_translated_text_to_full_wrapped_rows() {
        struct WrappedDocument;
        impl CopyNavigationDocument for WrappedDocument {
            fn text_row(&self, y: u64) -> Result<Option<TextRow>, String> {
                Ok((y < 3).then(|| TextRow {
                    text: "abc".into(),
                    columns: vec![0, 1, 2],
                    wraps_to_next: y < 2,
                }))
            }
            fn resolve_cell(&self, cell: SnapshotCell, _: bool) -> Result<SnapshotCell, String> {
                Ok(cell)
            }
            fn selection_text(&self, _: &CopySelection) -> Result<String, String> {
                Ok("original selected text\n".into())
            }
        }
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Linewise);
        for columns in [4, 16, 6] {
            // Simulate translated endpoints landing inside a wrapped logical
            // line and at its last text cell instead of the row's right edge.
            let cells = [
                SnapshotCell { x: 1, y: 1 },
                SnapshotCell { x: 1, y: 1 },
                SnapshotCell { x: 0, y: 1 },
                SnapshotCell { x: 2, y: 2 },
            ];
            restore(
                &mut mode,
                Anchors {
                    offset: 0,
                    has_anchor: true,
                    range_count: 1,
                    text: Some("original selected text\n".into()),
                },
                &cells,
                SnapshotView { columns, ..view },
                &WrappedDocument,
            )
            .unwrap();
            assert_eq!(
                mode.visual_selection_to(mode.cursor, |row| {
                    WrappedDocument.text_row(row).unwrap()
                })
                .unwrap()
                .range,
                SnapshotCellRange {
                    start: SnapshotCell { x: 0, y: 0 },
                    end: SnapshotCell {
                        x: columns - 1,
                        y: 2
                    },
                }
            );
            assert_eq!(
                mode.reflow_selection_text(),
                Some("original selected text\n")
            );
            let mut next = Vec::new();
            capture(&mode, &WrappedDocument, &mut next).unwrap();
            assert_eq!(next[2], SnapshotCell { x: 0, y: 0 });
            assert_eq!(
                next[3],
                SnapshotCell {
                    x: columns - 1,
                    y: 2
                }
            );
            mode.moved_with_rows(Motion::Down, SnapshotCell { x: 1, y: 2 }, |row| {
                WrappedDocument.text_row(row).unwrap()
            });
            assert_eq!(mode.visual_mode, VisualMode::Linewise);
            assert_eq!(mode.cursor, SnapshotCell { x: 1, y: 2 });
            assert_eq!(
                mode.visual_selection_to(mode.cursor, |row| {
                    WrappedDocument.text_row(row).unwrap()
                })
                .unwrap()
                .range
                .start,
                SnapshotCell { x: 0, y: 0 }
            );
        }
    }

    #[test]
    fn snapshot_resize_character_selection_captures_cursor_anchor_and_range() {
        let mut mode = CopyMode::default();
        let view = SnapshotView {
            cursor: SnapshotCell { x: 1, y: 0 },
            total_rows: 3,
            columns: 8,
            viewport_rows: 3,
            viewport_top: 0,
        };
        mode.start(1, view);
        mode.toggle_visual(VisualMode::Characterwise);
        mode.moved(Motion::Right, SnapshotCell { x: 3, y: 0 });
        let mut cells = Vec::new();
        capture(&mode, &Document, &mut cells).unwrap();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0], cells[3]);
        assert_eq!(cells[1], cells[2]);
    }
}

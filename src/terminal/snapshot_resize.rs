//! Coordinate an in-place frozen-terminal resize without retaining its old pages.
use super::*;

impl TerminalPane {
    pub(super) fn resize_snapshot(&mut self) -> Result<(), String> {
        let Some(generation) = self.terminal.held() else {
            return Ok(());
        };
        let (columns, rows) = self.terminal.grid_size();
        let Some(before) = ghostty_ffi::snapshot_view(self.terminal.host(), generation) else {
            return Err("Snapshot unavailable during resize".into());
        };
        if before.columns == u32::from(columns) && before.viewport_rows == u32::from(rows) {
            return Ok(());
        }
        // Every page that reads the snapshot gets ready, not only the one
        // showing; one still capturing it closes them all.
        let mut capturing = false;
        for picker in self
            .pages
            .iter_mut()
            .filter_map(crate::picker::Page::picker_mut)
        {
            capturing |= picker.prepare_snapshot_resize();
        }
        if capturing {
            drop(self.take_pages());
            if !self.snapshot_read() {
                return Ok(());
            }
        }
        let mut cells = Vec::new();
        let anchors = match &mut self.copy {
            Some(copy) => Some(copy.cells(self.terminal.host(), before.total_rows, &mut cells)?),
            None => None,
        };
        let purpose = self
            .quick_select
            .as_ref()
            .map(|quick| {
                if let QuickSelectPurpose::YankLines { origin } = quick.state.purpose() {
                    let index = cells.len();
                    cells.push(origin);
                    Some(index)
                } else {
                    None
                }
            })
            .flatten();
        // Ghostty carries every retained position through the reflow in place.
        if !self.terminal.reflow_held(&mut cells) {
            return Err("Unable to reflow snapshot".into());
        }
        let Some(view) = ghostty_ffi::snapshot_view(self.terminal.host(), generation) else {
            return Err("Resized snapshot unavailable".into());
        };
        if let (Some(copy), Some(anchors)) = (&mut self.copy, anchors) {
            copy.reflowed(self.terminal.host(), anchors, &cells, view)?;
        }
        let origin = purpose.map(|index| cells[index]);
        self.quick_select = (self.quick_select.as_ref())
            .and_then(|quick| quick.resized(self.terminal.host(), view, origin));
        // The bar finds its query again from the first match; where its view
        // was when it opened is gone with the reflow.
        if let Some(copy) = &mut self.copy {
            copy.bar.selected = None;
            copy.bar.opened_top = None;
        }
        if self.search_active() {
            self.queue_search();
        } else if let Some((pattern, regex, _)) = self.copy.as_ref().and_then(|copy| copy.query.clone()) {
            self.restart_copy_search(pattern, regex)?;
        }
        if self.shown_copy().is_some() && self.quick_select.is_none() {
            // Reflow preserves the old viewport's text position, but a shorter
            // viewport can leave the translated selection cursor off screen.
            // Reveal it using the same scroll padding as ordinary movement.
            if !self.draw_copy(true) {
                return Err("Unable to reveal copy-mode cursor after resize".into());
            }
        } else {
            self.refresh_decorations();
        }
        Ok(())
    }
}

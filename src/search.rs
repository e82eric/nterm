use crate::terminal::HeldRows;
pub(crate) use nfm_egui::search_service::SearchResult;
use nfm_egui::search_service::{SearchService, SearchTicket};
use std::sync::Arc;

/// The search bar over copy mode. Its matches are copy mode's search; the
/// bar picks one of them, and copy mode's cursor moves there only on Enter.
#[derive(Default)]
pub(crate) struct SearchUi {
    pub(crate) backward: bool,
    pub(crate) active: bool,
    pub(crate) query: String,
    pub(crate) regex: bool,
    pub(crate) error: Option<String>,
    /// Which of copy mode's matches is picked.
    pub(crate) selected: Option<usize>,
    /// Where copy mode's view was scrolled when the bar opened: shown again
    /// while nothing is picked, and on Escape. None once a resize moved it.
    pub(crate) opened_top: Option<u64>,
    pub(crate) focus_requested: bool,
    pub(crate) query_revision: u64,
    pub(crate) waiting: bool,
}

impl SearchUi {
    /// The bar's search has `result`: it becomes copy mode's search, in the
    /// bar's direction for n and N, and the match picked is the next one
    /// from copy mode's cursor. A query in error finds nothing.
    pub(crate) fn found(&mut self, mode: &mut nfm_egui::copy_mode::CopyMode, result: SearchResult) {
        let matches = if result.error.is_some() { Vec::new() } else { result.matches };
        mode.begin_search(result.query_revision, !self.backward, 1);
        let next = mode.finish_search(result.query_revision, matches);
        self.selected = next.and_then(|next| mode.search_matches().iter().position(|range| range.start == next));
        self.error = result.error;
        self.waiting = false;
    }

    /// The query field, drawn in the status bar's free space so it never
    /// covers terminal rows. `matches` is how many copy mode has.
    pub(crate) fn show_bar(
        &mut self,
        ctx: &egui::Context,
        rect: egui::Rect,
        pending: bool,
        matches: usize,
    ) -> SearchUiAction {
        if !self.active {
            return SearchUiAction::default();
        }

        let mut query_changed = false;
        let mut mode_changed = false;
        let mut navigate = None;
        let mut close = false;
        let mut accept = false;
        let palette = crate::colors::palette();
        let font = egui::FontId::monospace(13.0);
        let height = (rect.height() - 4.0).max(1.0);

        egui::Area::new("terminal-search".into())
            // Matches the status chips, which sit 1pt below the bar's center.
            .fixed_pos(rect.min + egui::vec2(0.0, 1.0))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .movable(false)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                ui.visuals_mut().text_cursor.stroke = egui::Stroke::new(2.0, palette.text);
                ui.visuals_mut().selection.bg_fill = palette.selection_background;
                ui.visuals_mut().selection.stroke.color = palette.selection_text;
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        egui::RichText::new(if self.backward { "?" } else { "/" })
                            .font(font.clone())
                            .color(palette.accent),
                    );

                    let (count, status_color) = if pending {
                        ("…".to_owned(), palette.muted_text)
                    } else if self.error.is_some() {
                        ("SEARCH ERROR".to_owned(), palette.accent)
                    } else {
                        let picked = self.selected.map_or(0, |selected| selected + 1);
                        (format!("{picked}/{matches}"), palette.muted_text)
                    };
                    let mode = if self.regex { "REGEX" } else { "LITERAL" };
                    // The query keeps priority in narrow bars: the mode drops
                    // out first, then the count.
                    let available = ui.available_width();
                    let status = [format!("{count}   ·   {mode}"), count]
                        .into_iter()
                        .map(|text| {
                            ui.painter()
                                .layout_no_wrap(text, font.clone(), status_color)
                        })
                        .find(|galley| available >= galley.size().x + 120.0);
                    let status_width = status.as_ref().map_or(0.0, |galley| galley.size().x);
                    let input_width =
                        (available - status_width - ui.spacing().item_spacing.x).max(1.0);
                    let response = ui.add_sized(
                        [input_width, height],
                        egui::TextEdit::singleline(&mut self.query)
                            .frame(egui::Frame::NONE)
                            .font(font.clone())
                            .vertical_align(egui::Align::Center)
                            .text_color(palette.text),
                    );
                    if self.focus_requested {
                        response.request_focus();
                        self.focus_requested = false;
                    }
                    query_changed = response.changed();

                    if let Some(status) = status {
                        let (status_rect, status_response) = ui.allocate_exact_size(
                            egui::vec2(status_width, height),
                            egui::Sense::hover(),
                        );
                        ui.painter().galley(
                            egui::pos2(
                                status_rect.left(),
                                status_rect.center().y - status.size().y / 2.0,
                            ),
                            status,
                            status_color,
                        );
                        if let Some(error) = &self.error {
                            status_response.on_hover_text(error);
                        }
                    }

                    if response.has_focus() || response.lost_focus() {
                        if ui.input(|input| input.modifiers.ctrl && input.key_pressed(egui::Key::R))
                        {
                            self.regex = !self.regex;
                            self.error = None;
                            mode_changed = true;
                        }
                        let search_key = ui.input(|input| {
                            if input.modifiers.ctrl && input.key_pressed(egui::Key::N) {
                                Some(false)
                            } else if input.modifiers.ctrl && input.key_pressed(egui::Key::P) {
                                Some(true)
                            } else {
                                None
                            }
                        });
                        if search_key.is_some() {
                            navigate = search_key;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                            accept = true;
                        }
                        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                    }
                });
            });

        SearchUiAction {
            changed: query_changed || mode_changed,
            navigate,
            close,
            accept,
        }
    }
}

#[derive(Default)]
pub(crate) struct SearchUiAction {
    pub(crate) changed: bool,
    pub(crate) navigate: Option<bool>,
    pub(crate) close: bool,
    pub(crate) accept: bool,
}
pub(crate) struct SnapshotSearchAdapter {
    service: SearchService,
    ticket: Option<SearchTicket>,
}
impl SnapshotSearchAdapter {
    pub(crate) fn new(ctx: egui::Context) -> Self {
        Self {
            service: SearchService::new(move || crate::app::wake(&ctx)),
            ticket: None,
        }
    }
    pub(crate) fn submit(
        &mut self,
        generation: u64,
        rows: Arc<HeldRows>,
        query: String,
        regex: bool,
    ) -> Result<u64, String> {
        let ticket = self.service.submit(generation, rows, query, regex)?;
        let revision = ticket.query_revision;
        self.ticket = Some(ticket);
        Ok(revision)
    }
    pub(crate) fn cancel(&mut self) {
        self.ticket = None;
        self.service.cancel();
    }
    pub(crate) fn take_latest_result(&mut self) -> Result<Option<SearchResult>, String> {
        self.service.take_latest_result()
    }
}

#[cfg(test)]
mod tests {
    use super::SearchUi;
    use crate::ghostty_ffi::{SnapshotCell, SnapshotCellRange};

    #[test]
    fn the_bar_picks_the_next_match_from_copy_modes_cursor_and_n_keeps_its_direction() {
        // Newest first, as the search gives them.
        let matches: Vec<_> = [14, 8, 2]
            .into_iter()
            .map(|x| SnapshotCellRange {
                start: SnapshotCell { x, y: 10 },
                end: SnapshotCell { x: x + 1, y: 10 },
            })
            .collect();
        let result = |error: Option<&str>| super::SearchResult {
            document_revision: 1,
            query_revision: 3,
            matches: matches.clone(),
            error: error.map(Into::into),
        };
        for (backward, picked, next) in [(false, 0, 2), (true, 2, 14)] {
            let mut mode = nfm_egui::copy_mode::CopyMode::default();
            mode.cursor = SnapshotCell { x: 8, y: 10 };
            let mut search = SearchUi { backward, ..Default::default() };
            search.found(&mut mode, result(None));
            assert_eq!(search.selected, Some(picked));
            // Enter lands on it; n goes on in the bar's direction.
            mode.cursor = matches[picked].start;
            assert_eq!(mode.navigate_search(false, 1), Some(SnapshotCell { x: next, y: 10 }));
        }
        let mut mode = nfm_egui::copy_mode::CopyMode::default();
        let mut search = SearchUi::default();
        search.found(&mut mode, result(Some("invalid regex")));
        assert_eq!((search.selected, mode.search_matches().len()), (None, 0));
        assert!(search.error.is_some());
    }
}

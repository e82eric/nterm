use nterm_session::copying::Found;

/// The search bar over copy mode. Its matches are copy mode's search, in the
/// session daemon; the bar picks one of them, and copy mode's cursor moves there
/// only on Enter.
#[derive(Default)]
pub(crate) struct SearchUi {
    pub(crate) backward: bool,
    pub(crate) active: bool,
    pub(crate) query: String,
    pub(crate) regex: bool,
    pub(crate) focus_requested: bool,
    /// What was typed before it could be, in its first pass.
    pub(crate) typed: Vec<egui::Event>,
}

impl SearchUi {
    /// The query field, drawn in the status bar's free space so it never
    /// covers terminal rows, and what was `found` for it.
    pub(crate) fn show_bar(
        &mut self,
        ctx: &egui::Context,
        rect: egui::Rect,
        pending: bool,
        found: Option<&Found>,
    ) -> SearchUiAction {
        if !self.active {
            return SearchUiAction::default();
        }

        let error = found.and_then(|found| found.error.as_ref());
        let mut query_changed = false;
        let mut mode_changed = false;
        let mut navigate = None;
        let mut close = false;
        let mut accept = false;
        let palette = crate::colors::palette();
        let font = egui::FontId::monospace(13.0);
        let height = (rect.height() - 4.0).max(1.0);

        // Its first pass only finds how large it is, and takes nothing.
        let (area, field) = (egui::Id::new("terminal-search"), egui::Id::new("terminal-search-query"));
        if ctx.memory(|memory| memory.area_rect(area).is_none()) {
            ctx.input_mut(|input| self.typed.append(&mut input.events));
            ctx.request_repaint();
        } else {
            // It has the keys before it is shown: some may have come with the one
            // that opened it.
            if std::mem::take(&mut self.focus_requested) {
                ctx.memory_mut(|memory| memory.request_focus(field));
            }
            let typed = std::mem::take(&mut self.typed);
            ctx.input_mut(|input| drop(input.events.splice(0..0, typed)));
        }
        // Escape has taken them from it by now.
        let has_keys = ctx.memory(|memory| memory.has_focus(field) || memory.had_focus_last_frame(field));
        // What comes with the key that closes it, after that, is not for it.
        let closes = |event: &egui::Event| {
            matches!(event, egui::Event::Key { key: egui::Key::Enter | egui::Key::Escape, pressed: true, .. })
        };
        let later = if has_keys {
            ctx.input_mut(|input| {
                let closed = input.events.iter().position(closes);
                closed.map_or_else(Vec::new, |at| crate::input::typed_after(&mut input.events, at))
            })
        } else {
            Vec::new()
        };

        egui::Area::new(area)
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
                    } else if error.is_some() {
                        ("SEARCH ERROR".to_owned(), palette.accent)
                    } else {
                        let (picked, matches) = found.map_or((0, 0), |found| (found.picked.map_or(0, |picked| picked + 1), found.matches));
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
                            .id(field)
                            .frame(egui::Frame::NONE)
                            .font(font.clone())
                            .vertical_align(egui::Align::Center)
                            .text_color(palette.text),
                    );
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
                        if let Some(error) = error {
                            status_response.on_hover_text(error);
                        }
                    }

                    if has_keys {
                        if ui.input(|input| input.modifiers.ctrl && input.key_pressed(egui::Key::R))
                        {
                            self.regex = !self.regex;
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
            later,
        }
    }
}

#[derive(Default)]
pub(crate) struct SearchUiAction {
    pub(crate) changed: bool,
    pub(crate) navigate: Option<bool>,
    pub(crate) close: bool,
    pub(crate) accept: bool,
    /// What was typed after the key that closed the bar.
    pub(crate) later: Vec<egui::Event>,
}

#[cfg(test)]
mod tests {
    use super::SearchUi;

    #[test]
    fn what_comes_with_the_key_that_opens_the_bar_is_typed_in_it() {
        let ctx = egui::Context::default();
        let text = |text: &str| egui::Event::Text(text.into());
        // The first time it is shown, and once it has been.
        for _ in 0..2 {
            let mut bar = SearchUi { active: true, focus_requested: true, ..SearchUi::default() };
            for events in [vec![text("a"), text("b")], vec![text("c")], Vec::new()] {
                let input = egui::RawInput { events, ..Default::default() };
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 24.0));
                let mut output = ctx.run_ui(input, |ui| drop(bar.show_bar(ui.ctx(), rect, false, None)));
                output.textures_delta.clear();
            }
            assert_eq!(bar.query, "abc");
        }
    }

    #[test]
    fn what_comes_with_the_key_that_closes_the_bar_is_not_for_it() {
        let text = |text: &str| egui::Event::Text(text.into());
        let press = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        // In the pass that opens it, and in a later one.
        for (key, passes) in [(egui::Key::Enter, 0), (egui::Key::Escape, 0), (egui::Key::Enter, 2), (egui::Key::Escape, 2)] {
            let ctx = egui::Context::default();
            let mut bar = SearchUi { active: true, focus_requested: true, ..SearchUi::default() };
            let mut show = |events: Vec<egui::Event>| {
                let input = egui::RawInput { events, ..Default::default() };
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 24.0));
                let mut done = Default::default();
                let mut output = ctx.run_ui(input, |ui| done = bar.show_bar(ui.ctx(), rect, false, None));
                output.textures_delta.clear();
                done
            };
            let first = show(vec![text("a")]);
            assert!(!first.accept && !first.close && first.later.is_empty());
            for _ in 0..passes {
                assert!(!show(Vec::new()).close);
            }
            let done = show(vec![text("b"), press(key), text("n"), press(egui::Key::J), text("j")]);
            assert_eq!((done.accept, done.close), (key == egui::Key::Enter, key == egui::Key::Escape));
            assert_eq!(done.later, [text("n"), press(egui::Key::J), text("j")]);
            assert!(done.close || bar.query == "ab");
        }
    }
}

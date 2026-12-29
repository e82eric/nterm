//! Quick select over the daemon's copy of the pane's rows, which finds what it
//! hints: the letters each hint has are given here, typed here, and drawn on the
//! copy's screen as labels.
use super::marks::{Label, Layer, Marks, Paint};
use super::pane::Ended;
use super::surface::Terminal;
use crate::config::quick_selects::{Accept, Definition};
use crate::input::{is_typed, typed_after};
use nfm_egui::copy_mode::{CellPosition, CellRange, View};
use nfm_egui::quick_select::{InputAction, Purpose, QuickSelect as Letters};
use nterm_session::copying::{Copying, Hints};
use std::rc::Rc;

/// Quick select, from when it is asked for.
pub(super) struct QuickSelect {
    /// Its patterns are what is hinted; a label runs its action.
    definition: Rc<Definition>,
    /// Once the daemon has said what is hinted, and until a page or a resize
    /// has other hints.
    hinted: Option<Hinted>,
    /// What was typed while it had not.
    typed: Vec<egui::Event>,
}

struct Hinted {
    letters: Letters,
    hints: Hints,
}

impl QuickSelect {
    /// Quick select of `definition` over the copy that there is of the pane's
    /// rows, or one of them as they are now.
    pub(super) fn open(terminal: &mut Terminal, definition: Rc<Definition>) -> Self {
        terminal.keep();
        let patterns = definition.patterns.iter().map(|pattern| pattern.as_str().to_owned()).collect();
        terminal.copying(Copying::Hints { patterns });
        Self { definition, hinted: None, typed: Vec::new() }
    }

    /// One that a key of copy mode opened, for the daemon to say its hints next.
    pub(super) fn opened(definition: Rc<Definition>) -> Self {
        Self { definition, hinted: None, typed: Vec::new() }
    }

    /// The pane has another size, and the daemon other hints.
    pub(super) fn resized(&mut self) {
        self.hinted = None;
    }

    /// These are its hints now, unless there are to be others for the size that
    /// the pane has by now.
    pub(super) fn take(&mut self, terminal: &Terminal, hints: Hints) {
        let [columns, rows] = hints.size;
        if (columns, rows) != terminal.grid_size() {
            return;
        }
        let view = View {
            viewport_top: hints.top.into(),
            total_rows: hints.top + u64::from(rows),
            viewport_rows: rows.into(),
            columns: columns.into(),
            ..View::default()
        };
        let ranges = hints.hints.iter().map(|hint| hint.range).collect();
        let mut letters = Letters::of_matches(0, false, view, ranges, &self.definition.alphabet);
        letters.set_purpose(hints.origin.map_or(Purpose::Navigate, |origin| Purpose::YankLines { origin }));
        let hinted = Hinted { letters, hints };
        hinted.draw(terminal);
        self.hinted = Some(hinted);
    }

    /// What the status bar says of it: its name, and its own status once
    /// it is open.
    pub(super) fn status(&self) -> (&'static str, Option<String>) {
        let Some(hinted) = &self.hinted else {
            return ("QUICK SELECT", None);
        };
        let label = match hinted.letters.purpose() {
            Purpose::YankLines { .. } => "YANK LINES",
            Purpose::Navigate => "QUICK SELECT",
        };
        (label, Some(hinted.letters.status_text()))
    }

    /// Run `events`: typing narrows the labels, which are drawn again, and a
    /// page has the daemon hint the next screen: what comes after that is run once
    /// it has. A chosen label does what it does: copies here, or ends with its
    /// match, for the pane to paste, land on, or hand to a Lua action. None while
    /// it stays open, or else what was typed after the key that ended it, too.
    pub(super) fn keys(&mut self, terminal: &mut Terminal, ctx: &egui::Context, events: &[egui::Event]) -> Option<(Ended, Vec<egui::Event>)> {
        let mut events = [std::mem::take(&mut self.typed).as_slice(), events].concat();
        // Escape does not wait.
        if self.hinted.is_none() {
            let escape = |event: &egui::Event| matches!(event, egui::Event::Key { key: egui::Key::Escape, pressed: true, .. });
            if let Some(at) = events.iter().position(escape) {
                return Some((Ended::Nothing, typed_after(&mut events, at)));
            }
            events.retain(is_typed);
            self.typed = events;
            return None;
        }
        let mut changed = false;
        for index in 0..events.len() {
            let Some(hinted) = &mut self.hinted else { break };
            match hinted.letters.input(&events, index) {
                InputAction::Page(down) => {
                    terminal.copying(Copying::PageHints { down });
                    self.hinted = None;
                    self.typed = typed_after(&mut events, index);
                    break;
                }
                InputAction::Changed => changed = true,
                InputAction::None => {}
                InputAction::Cancel => return Some((Ended::Nothing, typed_after(&mut events, index))),
                InputAction::Select { cell, shifted } => {
                    let accept = accept(&self.definition, hinted.letters.purpose(), shifted);
                    return Some((hinted.choose(terminal, ctx, cell, accept), typed_after(&mut events, index)));
                }
            }
        }
        if let Some(hinted) = self.hinted.as_ref().filter(|_| changed) {
            hinted.draw(terminal);
            ctx.request_repaint();
        }
        None
    }
}

/// What a chosen label does: a linewise yank lands in copy mode, Shift
/// pastes, and otherwise the definition says.
fn accept(definition: &Definition, purpose: Purpose, shifted: bool) -> Accept {
    match purpose {
        Purpose::YankLines { .. } => Accept::Navigate,
        Purpose::Navigate if shifted => Accept::Paste,
        Purpose::Navigate => definition.action.clone(),
    }
}

impl Hinted {
    /// Do what the label at `cell` does: `accept`.
    fn choose(&self, terminal: &mut Terminal, ctx: &egui::Context, cell: CellPosition, accept: Accept) -> Ended {
        let Some(hint) = self.hints.hints.iter().find(|hint| hint.range.start == cell) else { return Ended::Nothing };
        match accept {
            Accept::Navigate => match self.letters.purpose() {
                Purpose::Navigate => Ended::Land(terminal.keep(), cell),
                Purpose::YankLines { .. } => Ended::YankLines(cell),
            },
            Accept::Copy => {
                ctx.copy_text(hint.text.clone());
                Ended::Nothing
            }
            Accept::Paste => Ended::Text(hint.text.clone()),
            // Run like a picker callback: `item.text` is the match, and
            // `app:navigate(item)` enters copy mode there. The copy stays while
            // it runs.
            Accept::Lua(callback) => Ended::Action(Box::new(crate::picker::CustomAction {
                callback,
                text: hint.text.clone(),
                filesystem: false,
                range: Some(hint.range),
                value: hint.text.clone(),
                params: Default::default(),
                accepted: false,
            })),
        }
    }

    /// Have the labels drawn, and the origin row of a linewise yank, on the
    /// screen that has the hints.
    fn draw(&self, terminal: &Terminal) {
        let quick = &self.letters;
        let palette = crate::colors::palette();
        let labels = (quick.cell_text().into_iter())
            .map(|hint| Label {
                cell: hint.cell,
                letter: char::from_u32(hint.codepoint).expect("a letter"),
                paint: Paint { foreground: Some(palette.accent), background: palette.background, inverts: false },
            })
            .collect();
        let hints = Layer {
            ranges: quick.visible_hints().map(|hint| hint.range).collect(),
            paint: Paint {
                foreground: Some(palette.selection_text),
                background: palette.selection_background,
                inverts: false,
            },
        };
        // Linewise yanks start from the origin row, so mark it with a
        // cursorline bar. It sits after the hints because earlier layers win.
        let origin = Layer {
            ranges: (quick.origin_row().into_iter())
                .map(|y| CellRange {
                    start: CellPosition { x: 0, y },
                    end: CellPosition { x: quick.view.columns.saturating_sub(1), y },
                })
                .collect(),
            paint: Paint {
                foreground: Some(palette.cursor_line_text),
                background: palette.cursor_line_background,
                inverts: false,
            },
        };
        let marks = Marks { layers: vec![hints, origin], labels, hollow: None };
        terminal.label(self.hints.number, marks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_yanks_lines_pastes_with_shift_or_does_what_its_definition_says() {
        let definition = Definition {
            label: "Copy".into(),
            patterns: vec![nfm_egui::quick_select::big_words().clone()],
            action: Accept::Copy,
            alphabet: Default::default(),
        };
        let accept = |purpose, shifted| accept(&definition, purpose, shifted);
        assert!(matches!(accept(Purpose::Navigate, false), Accept::Copy));
        assert!(matches!(accept(Purpose::Navigate, true), Accept::Paste));
        let yank = Purpose::YankLines { origin: CellPosition { x: 0, y: 0 } };
        assert!(matches!(accept(yank, false), Accept::Navigate));
        assert!(matches!(accept(yank, true), Accept::Navigate));
    }
}

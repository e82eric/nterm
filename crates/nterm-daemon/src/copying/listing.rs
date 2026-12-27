//! What a picker lists of a copy of a pane's rows: what matches a pattern, or
//! the commands typed at prompts.
use nfm_copy_mode::copy_mode::{CellPosition, CellRange, TextRow};
use nterm_session::held::HeldRows;
use nterm_session::prompts::{LinePrompt, Patterns, command_start};
use nterm_session::protocol::CopyLists;
use regex::Regex;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A copy as it is when a picker of it is asked for.
pub(crate) struct Copied {
    pub(crate) rows: Arc<HeldRows>,
    pub(crate) patterns: Arc<Patterns>,
}

impl Copied {
    /// Give `add` each row of the picker, the newest first, until `stop`.
    pub(crate) fn list(&self, lists: &CopyLists, regex: &Regex, stop: &AtomicBool, mut add: impl FnMut(&str, CellRange)) {
        let mut seen = lists.unique.then(HashSet::new);
        let read = |y| self.rows.trimmed_row(y).expect("one of its rows");
        let mut end = self.rows.len();
        while end > 0 && !stop.load(Ordering::Acquire) {
            let mut line = vec![read(end - 1)];
            // The rows before it that go on in it.
            while let Some(before) = (end - line.len() as u64).checked_sub(1) {
                let row = read(before);
                if !row.wraps_to_next {
                    break;
                }
                line.push(row);
            }
            line.reverse();
            let first = end - line.len() as u64;
            let (text, cells) = joined(first, &line);
            let mut items = if lists.prompts {
                Vec::from_iter(command(&text, &cells, self.rows.prompt(first), &self.patterns))
            } else {
                matches(&text, &cells, regex)
            };
            items.reverse();
            for (text, range) in items {
                if seen.as_mut().is_none_or(|seen| seen.insert(text.to_owned())) {
                    add(text, range);
                }
            }
            end = first;
        }
    }
}

/// The text of a line of these rows, and the cell of each of its bytes.
fn joined(first: u64, rows: &[TextRow]) -> (String, Vec<CellPosition>) {
    let text = rows.iter().map(|row| row.text.as_str()).collect();
    let cells = (first..).zip(rows).flat_map(|(y, row)| row.columns.iter().map(move |&x| CellPosition { x, y })).collect();
    (text, cells)
}

/// What matches `regex` in the line, but for what is blank.
fn matches<'a>(text: &'a str, cells: &[CellPosition], regex: &Regex) -> Vec<(&'a str, CellRange)> {
    (regex.find_iter(text))
        .filter(|found| !found.as_str().trim().is_empty())
        .map(|found| (found.as_str(), CellRange { start: cells[found.start()], end: cells[found.end() - 1] }))
        .collect()
}

/// The command typed at a prompt in the line. That has one when OSC 133 marks
/// it, as `prompt` says, or one of the patterns matches it.
fn command<'a>(text: &'a str, cells: &[CellPosition], prompt: LinePrompt, patterns: &Patterns) -> Option<(&'a str, CellRange)> {
    let typed = &text[command_start(patterns, text, cells, prompt)?..];
    let command = typed.trim();
    let start = text.len() - typed.trim_start().len();
    (!command.is_empty()).then(|| (command, CellRange { start: cells[start], end: cells[start + command.len() - 1] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(rows: HeldRows, patterns: Patterns, regex: &str, prompts: bool, unique: bool) -> Vec<(String, CellRange)> {
        let copied = Copied { rows: Arc::new(rows), patterns: Arc::new(patterns) };
        let lists = CopyLists { regex: regex.into(), prompts, unique, source_order: false };
        let mut found = Vec::new();
        let stop = AtomicBool::new(false);
        copied.list(&lists, &Regex::new(regex).unwrap(), &stop, |text, range| found.push((text.to_owned(), range)));
        // One that is closed is not read any further, whether it has rows or not.
        stop.store(true, Ordering::Release);
        copied.list(&lists, &Regex::new(regex).unwrap(), &stop, |_, _| panic!("it is stopped"));
        found
    }

    fn range(start: (u32, u64), end: (u32, u64)) -> CellRange {
        let cell = |(x, y)| CellPosition { x, y };
        CellRange { start: cell(start), end: cell(end) }
    }

    #[test]
    fn what_matches_is_listed_the_newest_first_with_its_cells() {
        let words = |unique| listed(HeldRows::of(8, &["one two", "a one  thr ee", ""]), Patterns::none(), r"\S+", false, unique);
        let all = [
            ("ee", range((3, 2), (4, 2))),
            // It wraps.
            ("thr", range((7, 1), (1, 2))),
            ("one", range((2, 1), (4, 1))),
            ("a", range((0, 1), (0, 1))),
            ("two", range((4, 0), (6, 0))),
            ("one", range((0, 0), (2, 0))),
        ];
        assert_eq!(words(false), all.map(|(text, range)| (text.to_owned(), range)));
        // The newest of the same text.
        assert_eq!(words(true), all[..5].iter().map(|(text, range)| ((*text).to_owned(), *range)).collect::<Vec<_>>());
    }

    #[test]
    fn spaces_that_end_a_line_are_not_listed_and_those_where_it_wraps_are() {
        let lines = HeldRows::of(5, &["Comp     ", "word next", "     "]);
        let found = listed(lines, Patterns::none(), ".+", false, false);
        assert_eq!(found, [("word next".to_owned(), range((0, 2), (3, 3))), ("Comp ".to_owned(), range((0, 0), (4, 0)))]);
    }

    #[test]
    fn commands_are_found_by_their_marks_and_then_by_the_patterns() {
        let patterns = Patterns::compile(&[r"^\d+:\d+>\s*".into()]).unwrap();
        let rows = HeldRows::of(20, &["0:000> k", "plain output", "0:000> ", "0:000>  dv /t "]);
        let found = listed(rows, patterns.clone(), "unused", true, false);
        assert_eq!(found, [("dv /t".to_owned(), range((8, 3), (12, 3))), ("k".to_owned(), range((7, 0), (7, 0)))]);
        // What was typed at a marked prompt starts at the cell the shell said.
        let (text, cells) = joined(0, &[HeldRows::of(9, &["$ git log -3"]).row(0).unwrap(), HeldRows::of(9, &["-3"]).row(0).unwrap()]);
        let marked = |input| LinePrompt { marked: true, input };
        let (command, at) = super::command(&text, &cells, marked(Some(CellPosition { x: 2, y: 0 })), &patterns).unwrap();
        assert_eq!((command, at), ("git log-3", range((2, 0), (1, 1))));
        assert!(super::command("PS C:\\> ", &[CellPosition { x: 0, y: 0 }; 8], marked(None), &patterns).is_none());
    }
}

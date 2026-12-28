//! The lines of a page: a document whose lines are not all alike, as those of a terminal
//! are. They wrap between words, and can have larger text, or a figure.
use super::{HeldRows, Kind, Line, Lines, Place, Row};
use crate::lines::document::{Document, Drawing};
use crate::lines::pictures::Pictures;
use crate::lines::{CELL, Colors, Figure, Form, Span, Style};
use nfm_copy_mode::copy_mode::{self, Heights};
use std::collections::HashMap;
use std::sync::Arc;

/// Copy mode counts heights as the drawing does.
const _: () = assert!(CELL == copy_mode::CELL);

/// The cells that a row keeps for text beside its hang, at least: a page too narrow for
/// that goes without.
const LEAST: u32 = 8;

/// How a line is laid out: see `Paragraph`.
pub(super) struct Layout {
    words: bool,
    hang: Line,
    /// An index into `Lines::styles`, or zero.
    pub(super) fill: usize,
    size: u16,
    rule: Option<[u8; 3]>,
    space: u16,
    figure: Option<Drawing>,
}

impl Line {
    pub(super) fn is_blank(&self) -> bool {
        self.cells == 0 && self.layout.as_ref().is_none_or(|layout| layout.figure.is_none())
    }

    /// How many of its cells there are in as much room as so many of the page's take.
    pub(super) fn sized(&self, columns: u32) -> u32 {
        self.layout.as_ref().map_or(columns, |layout| (columns * CELL / u32::from(layout.size)).max(1))
    }

    /// How many cells the rows after its first start with that are none of its own.
    pub(super) fn hang(&self, columns: u32) -> u32 {
        let hang = self.layout.as_ref().map_or(0, |layout| layout.hang.cells);
        if hang + LEAST <= self.sized(columns) { hang } else { 0 }
    }

    /// How many of its own the row has that starts with cell `start`.
    pub(super) fn room(&self, columns: u32, start: u32) -> u32 {
        self.sized(columns) - if start > 0 { self.hang(columns) } else { 0 }
    }

    /// Whether each of its cells is a space, if it wraps between words.
    pub(super) fn words(&self) -> Option<Vec<bool>> {
        self.layout.as_ref().filter(|layout| layout.words)?;
        let mut spaces = vec![false; self.cells as usize];
        for piece in self.pieces(0, self.cells).filter(|piece| matches!(piece.kind, Kind::Narrow | Kind::Blank)) {
            for (cell, char) in (piece.cell as usize..).zip(piece.text.chars()) {
                spaces[cell] = char == ' ';
            }
        }
        Some(spaces)
    }
}

/// The start of the last word before which all of the row from `start` on fits into the
/// cells up to `end`. The spaces before it need not.
pub(super) fn word_after(spaces: &[bool], start: u32, end: u32) -> Option<u32> {
    let mut end = end as usize;
    if spaces.get(end) != Some(&true) {
        let before = spaces[start as usize..end].iter().rposition(|space| *space)?;
        end = start as usize + before;
    }
    // One of spaces alone is no word.
    spaces[start as usize..end].iter().position(|space| !space)?;
    Some((end + spaces[end..].iter().take_while(|space| **space).count()) as u32)
}

impl Row<'_> {
    /// How many of its cells are seen: a space that ends it may have no room.
    pub(super) fn seen(&self, columns: u32) -> u32 {
        self.to.min(self.from + self.line.room(columns, self.from))
    }

    /// The cells before its own, as a line.
    pub(super) fn before(&self) -> Option<&Line> {
        self.line.layout.as_ref().filter(|_| self.indent > 0).map(|layout| &layout.hang)
    }

    /// The style of the cells after its line, and how many there are.
    pub(super) fn fill(&self, columns: u32) -> Option<(usize, u32)> {
        let layout = self.line.layout.as_ref().filter(|layout| layout.fill > 0 && !self.wraps)?;
        let taken = self.indent + self.to - self.from;
        self.line.sized(columns).checked_sub(taken).filter(|free| *free > 0).map(|free| (layout.fill, free))
    }

    /// What it is as a line of a page.
    pub(super) fn form(&self, columns: u32, cell: [u32; 2]) -> Option<Form> {
        let layout = self.line.layout.as_ref()?;
        let column = self.indent + self.to - self.from;
        let figure = layout.figure.filter(|_| !self.wraps).map(|figure| {
            let room = columns.saturating_sub(column).max(1);
            // Its width in cells: a cell is 20 high for it, and so many wide.
            let wide = 20.0 * cell[0].max(1) as f32 / cell[1].max(1) as f32;
            let [width, height] = [figure.size[0] / wide, figure.size[1] / 20.0];
            let shown = (room as f32 / width).min(1.0);
            let size = [width, height].map(|side| ((side * shown * CELL as f32).round() as u32).max(1));
            Figure { number: figure.number, column: column.min(columns - 1) as u16, size, frame: None }
        });
        let ends = !self.wraps;
        let space = if ends { u32::from(layout.space) } else { 0 };
        // A figure takes whole cells, so that the text after it is among them again.
        let text = figure.map_or(0, |figure| figure.size[1].div_ceil(CELL) * CELL).max(layout.size.into());
        let form = Form { height: text + space, size: layout.size, rule: layout.rule.filter(|_| ends), figure };
        (form != Form::default()).then_some(form)
    }
}

impl HeldRows {
    /// The lines of `document`, `columns` wide, of cells of this size in pixels.
    pub fn laid_out(document: &Document, colors: &Colors, columns: u16, cell: [u32; 2]) -> Self {
        let mut styles = vec![Style::default()];
        let mut known = HashMap::from([(styles[0], 0)]);
        let ids: Vec<usize> = (document.styles.iter())
            .map(|style| {
                *known.entry(*style).or_insert_with(|| {
                    styles.push(*style);
                    styles.len() - 1
                })
            })
            .collect();
        let id = |style: u16| usize::from(style).checked_sub(1).map_or(0, |style| ids[style]);
        let line = |spans: &[Span]| {
            let mut line = Line::default();
            spans.iter().for_each(|span| line.push(&span.text, id(span.style)));
            line
        };
        let lines = document.paragraphs.iter().map(|paragraph| {
            let layout = Layout {
                words: paragraph.words,
                hang: line(&paragraph.hang),
                fill: id(paragraph.fill),
                size: paragraph.size,
                rule: paragraph.rule,
                space: paragraph.space,
                figure: paragraph.figure,
            };
            Line { layout: Some(Box::new(layout)), ..line(&paragraph.spans) }
        });
        let lines = Lines {
            lines: lines.collect(),
            styles,
            colors: colors.clone(),
            cursor: Place { line: 0, cell: 0 },
            pictures: Pictures::default(),
            pictured: Vec::new(),
        };
        let none = Self { lines: Arc::new(lines), columns: 0, starts: Vec::new(), heights: Some(Arc::default()), cell };
        let laid = none.fitted(columns.max(1).into(), cell);
        if laid.starts.is_empty() { laid.ending(1, 0) } else { laid }
    }

    /// How high its rows are, if they are not all a cell.
    pub fn heights(&self) -> Option<&Heights> {
        self.heights.as_deref()
    }

    /// The heights of the rows that start there, `columns` wide.
    pub(super) fn heights_of(&self, starts: &[Place], columns: u32, cell: [u32; 2]) -> Heights {
        let next = starts.iter().skip(1).map(Some).chain([None]);
        Heights::new(starts.iter().zip(next).map(|(start, next)| {
            let line = self.line(start.line);
            let next = next.filter(|next| next.line == start.line);
            let indent = if start.cell > 0 { line.hang(columns) } else { 0 };
            let row = Row { line, from: start.cell, to: next.map_or(line.cells, |next| next.cell), wraps: next.is_some(), indent };
            row.form(columns, cell).unwrap_or_default().height
        }))
    }
}

#[cfg(test)]
mod tests;

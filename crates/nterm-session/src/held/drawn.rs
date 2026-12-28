//! The rows of a held copy that are in view, as a grid draws them.
use super::{HeldRows, Kind, Place, Row};
use crate::form;
use crate::lines::pictures::{Pictures, Placed};
use crate::lines::{Colors, Cursor, Line, Page, Prompt, Span, Styles, Text, push};
use bincode::Options;
use nfm_copy_mode::copy_mode::{Top, View};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Some rows of a held copy, to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Which row of the copy its first is.
    pub first: u64,
    /// How many lines are before that, and how many there are in all.
    pub lines: [u32; 2],
    page: Page,
    /// Those of the page, which does not say them when it is sent.
    colors: Colors,
}

impl Part {
    /// The part as it is sent.
    pub fn encode(&self) -> Vec<u8> {
        form().serialize(self).expect("a part serializes")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        form().deserialize(bytes).map_err(|error| error.to_string())
    }

    /// Its rows as those of a copy that has no others.
    pub fn rows(self) -> Result<HeldRows, String> {
        self.page.check()?;
        HeldRows::new(&self.colors, Pictures::default(), std::iter::once(Ok(self.page)))
    }
}

impl HeldRows {
    /// The `count` rows from `first` on, without the pictures in them.
    pub fn part(&self, first: u64, count: u32) -> Part {
        let line = |start: Option<&Place>| start.map_or(0, |start| start.line);
        let lines = [line(self.starts.get(first as usize)), line(self.starts.last()) + 1];
        let rows = first..first + u64::from(count);
        Part { first, lines, page: self.page_of(rows, count, 0), colors: self.lines.colors.clone() }
    }

    /// The `count` rows on both sides of row `y`, as far as there are so many.
    pub fn around(&self, y: u64, count: u64) -> Part {
        let first = y.saturating_sub(count);
        self.part(first, ((y + count + 1).min(self.len()) - first) as u32)
    }

    /// The `height` rows from `top` on.
    pub fn page(&self, top: impl Into<Top>, height: u32) -> Page {
        let top = top.into();
        // Of a page there may be fewer in view, as none of them is lower than a cell.
        let rows = if self.heights().is_some() { self.view(top, height).visible() } else { top.row..top.row + u64::from(height) };
        self.page_of(rows, height, top.into)
    }

    /// These rows as a page that is so many cells high, with so many of them over its top.
    fn page_of(&self, rows: Range<u64>, height: u32, above: u32) -> Page {
        let mut styles = Styles::default();
        let lines = rows
            .map(|y| self.shown(y).map_or_else(Line::default, |row| self.drawn(&row, &mut styles)))
            .collect();
        Page {
            columns: self.columns as u16,
            rows: height as u16,
            lines,
            above,
            styles: styles.list,
            links: Vec::new(),
            colors: Some(self.lines.colors.clone()),
            cursor: Cursor::default(),
        }
    }

    /// A view of it that starts there, and is so many cells high.
    pub fn view(&self, top: Top, height: u32) -> View<'_> {
        View { cursor: self.cursor(), viewport_top: top, total_rows: self.len(), viewport_rows: height, columns: self.columns(), heights: self.heights() }
    }

    /// The pictures in the `height` rows from `top` on.
    pub fn pictures_from(&self, top: u64, height: u32) -> Pictures {
        let Pictures { cell, placed } = &self.lines.pictures;
        let placed = (placed.iter().zip(&self.lines.pictured))
            .filter_map(|(placed, (place, [right, down]))| {
                let at = self.cell(*place);
                let y = at.y as i64 + i64::from(*down) - top as i64;
                let rows = (placed.offset[1] + placed.size[1]).div_ceil(cell[1].max(1));
                let seen = y < i64::from(height) && y + i64::from(rows) > 0;
                seen.then(|| Placed { cell: [at.x as i32 + right, y as i32], ..placed.clone() })
            })
            .collect();
        Pictures { cell: *cell, placed }
    }

    fn drawn(&self, row: &Row, styles: &mut Styles) -> Line {
        let mut spans = Vec::new();
        let mut draw = |style: usize, text| push(&mut spans, Span { style: styles.place(self.lines.styles[style]), link: 0, text });
        let to = row.seen(self.columns);
        let hang = row.before().into_iter().flat_map(|hang| hang.pieces(0, hang.cells));
        for piece in hang.chain(row.line.pieces(row.from, to)) {
            let text = match piece.kind {
                Kind::Narrow => Text::Narrow(piece.text.into()),
                Kind::Wide => Text::Wide(piece.text.into()),
                Kind::Cluster(cells) => Text::Cluster { text: piece.text.into(), cells: cells as u8 },
                Kind::Blank | Kind::Filler => Text::Blank(piece.text.chars().count() as u16),
            };
            draw(piece.style, text);
        }
        if row.line.layout.is_some() {
            if let Some((style, cells)) = row.fill(self.columns) {
                draw(style, Text::Blank(cells as u16));
            }
        } else if row.to - row.from < self.columns {
            // Of a row that goes on only the cell before a wide character is free.
            draw(row.style_after(), if row.wraps { Text::Filler } else { Text::Blank(1) });
        }
        if spans.last().is_some_and(|last| last.style == 0 && matches!(last.text, Text::Blank(_))) {
            spans.pop();
        }
        // Whether there is a mark is all that is drawn of one: the row's
        // background is then not drawn on into the padding.
        let marked = row.line.prompts.iter().any(|cells| cells.start < row.to && row.from < cells.end);
        Line { spans, prompt: if marked { Prompt::Primary } else { Prompt::None }, wraps: row.wraps, hang: row.indent as u16, form: row.form(self.columns, self.cell), ..Line::default() }
    }
}

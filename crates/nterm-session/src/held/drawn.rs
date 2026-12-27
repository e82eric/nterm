//! The rows of a held copy that are in view, as a grid draws them.
use super::{HeldRows, Kind, Row};
use crate::lines::pictures::{Pictures, Placed};
use crate::lines::{Colors, Cursor, Line, Page, Prompt, Span, Styles, Text, push};
use serde::{Deserialize, Serialize};

/// Some rows of a held copy, to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Which row of the copy its first is.
    pub first: u64,
    page: Page,
    /// Those of the page, which does not say them when it is sent.
    colors: Colors,
}

impl Part {
    /// Its rows as those of a copy that has no others.
    pub fn rows(self) -> Result<HeldRows, String> {
        HeldRows::new(&self.colors, Pictures::default(), std::iter::once(Ok(self.page)))
    }
}

impl HeldRows {
    /// The `count` rows from `first` on, without the pictures in them.
    pub fn part(&self, first: u64, count: u32) -> Part {
        Part { first, page: self.page(first, count), colors: self.lines.colors.clone() }
    }

    /// The `height` rows from `top` on.

    pub fn page(&self, top: u64, height: u32) -> Page {
        let mut styles = Styles::default();
        let lines = (top..top + u64::from(height))
            .map(|y| self.shown(y).map_or_else(Line::default, |row| self.drawn(&row, &mut styles)))
            .collect();
        Page {
            columns: self.columns as u16,
            rows: height as u16,
            lines,
            styles: styles.list,
            links: Vec::new(),
            colors: Some(self.lines.colors.clone()),
            cursor: Cursor::default(),
        }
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
        for piece in row.line.pieces(row.from, row.to) {
            let text = match piece.kind {
                Kind::Narrow => Text::Narrow(piece.text.into()),
                Kind::Wide => Text::Wide(piece.text.into()),
                Kind::Cluster(cells) => Text::Cluster { text: piece.text.into(), cells: cells as u8 },
                Kind::Blank | Kind::Filler => Text::Blank(piece.text.chars().count() as u16),
            };
            draw(piece.style, text);
        }
        if row.to - row.from < self.columns {
            // Of a row that goes on only the cell before a wide character is free.
            draw(row.style_after(), if row.wraps { Text::Filler } else { Text::Blank(1) });
        }
        if spans.last().is_some_and(|last| last.style == 0 && matches!(last.text, Text::Blank(_))) {
            spans.pop();
        }
        // Whether there is a mark is all that is drawn of one: the row's
        // background is then not drawn on into the padding.
        let marked = row.line.prompts.iter().any(|cells| cells.start < row.to && row.from < cells.end);
        Line { spans, prompt: if marked { Prompt::Primary } else { Prompt::None }, wraps: row.wraps, ..Line::default() }
    }
}

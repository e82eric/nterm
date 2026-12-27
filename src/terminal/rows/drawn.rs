//! The rows of a held copy that are in view, as a grid draws them, with what
//! is marked on them.
use super::{HeldRows, Kind, Row};
use nfm_egui::copy_mode::{CellPosition, CellRange};
use crate::grid::cells::{push, rgb};
use egui::Color32;
use nterm_session::lines::pictures::{Pictures, Placed};
use nterm_session::lines::{Color, Colors, Cursor, Line, Page, Prompt, Style, Styles, Text, Underline};

/// What is drawn on the rows.
#[derive(Default, PartialEq)]
pub(crate) struct Marks {
    /// A cell has the colors of the first that covers it. A wide character
    /// has those of its first half.
    pub(crate) layers: Vec<Layer>,
    pub(crate) labels: Vec<Label>,
}

#[derive(PartialEq)]
pub(crate) struct Layer {
    pub(crate) ranges: Vec<CellRange>,
    pub(crate) paint: Paint,
}

/// The colors of cells that are marked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Paint {
    /// None for the text's own.
    pub(crate) foreground: Option<Color32>,
    pub(crate) background: Color32,
    /// A cell with a background of its own is not given these: its colors
    /// change places.
    pub(crate) inverts: bool,
}

/// A character in place of the one in a cell, whatever layers cover that.
#[derive(PartialEq)]
pub(crate) struct Label {
    pub(crate) cell: CellPosition,
    pub(crate) letter: char,
    pub(crate) paint: Paint,
}

/// What is on a cell: one of the layers or of the labels.
#[derive(Clone, Copy, PartialEq)]
enum On {
    Nothing,
    Layer(u16),
    Label(u16),
}

impl Marks {
    /// What is on each cell of `height` rows from `top` on.
    fn on(&self, top: u64, height: u32, columns: u32) -> Vec<On> {
        let columns = columns as usize;
        let mut on = vec![On::Nothing; height as usize * columns];
        for (at, layer) in self.layers.iter().enumerate().rev() {
            for range in &layer.ranges {
                for y in range.start.y.max(top)..=range.end.y.min(top + u64::from(height) - 1) {
                    let row = (y - top) as usize * columns;
                    let first = if y == range.start.y { range.start.x as usize } else { 0 };
                    let last = if y == range.end.y { range.end.x as usize } else { columns - 1 };
                    on[row + first..=row + last].fill(On::Layer(at as u16));
                }
            }
        }
        for (label, at) in self.labels.iter().zip(0..) {
            on[(label.cell.y - top) as usize * columns + label.cell.x as usize] = On::Label(at);
        }
        on
    }
}

impl Paint {
    /// `style`, marked. The colors it is not given are its own, as they are
    /// seen: an inverse cell's have changed places.
    fn over(&self, style: &Style, colors: &Colors) -> Style {
        let mut style = *style;
        let or = |color, default| if color == Color::Default { Color::Rgb(default) } else { color };
        if style.flags & Style::INVERSE != 0 {
            (style.foreground, style.background) = (or(style.background, colors.background), or(style.foreground, colors.foreground));
            style.flags &= !Style::INVERSE;
        }
        let behind = match style.background {
            Color::Default => colors.background,
            Color::Palette(index) => colors.palette[usize::from(index)],
            Color::Rgb(rgb) => rgb,
        };
        if self.inverts && behind != colors.background {
            (style.foreground, style.background) = (Color::Rgb(behind), or(style.foreground, colors.foreground));
            return style;
        }
        if let Some(color) = self.foreground {
            style.foreground = Color::Rgb(rgb(color));
        }
        style.background = Color::Rgb(rgb(self.background));
        style
    }
}

impl HeldRows {
    /// The `height` rows from `top` on, with `marks` on them. The labels are
    /// all in them.
    pub(crate) fn page(&self, top: u64, height: u32, marks: &Marks) -> Page {
        let on = marks.on(top, height, self.columns);
        let mut styles = Styles::default();
        let lines = (top..)
            .zip(on.chunks(self.columns as usize))
            .map(|(y, on)| self.shown(y).map_or_else(Line::default, |row| self.drawn(&row, on, marks, &mut styles)))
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
    pub(crate) fn pictures_from(&self, top: u64, height: u32) -> Pictures {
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

    fn drawn(&self, row: &Row, on: &[On], marks: &Marks, styles: &mut Styles) -> Line {
        let known = |style: usize| &self.lines.styles[style];
        let mut spans = Vec::new();
        // The cells of the line that have been drawn are those before `at`.
        // One before `end` may be a wide character's, whose second half is
        // past it.
        let (mut at, mut end) = (row.from, row.from);
        for on in on.chunk_by(PartialEq::eq) {
            end += on.len() as u32;
            let mut draw = |style: usize, text: Text| {
                let style = match on[0] {
                    On::Nothing => *known(style),
                    On::Layer(layer) => marks.layers[usize::from(layer)].paint.over(known(style), &self.lines.colors),
                    On::Label(label) => Style {
                        underline: Underline::Single,
                        flags: Style::BOLD,
                        ..marks.labels[usize::from(label)].paint.over(known(style), &self.lines.colors)
                    },
                };
                push(&mut spans, styles.place(style), text);
            };
            if let On::Label(label) = on[0] {
                draw(row.style(at), Text::Narrow(marks.labels[usize::from(label)].letter.into()));
                at = end;
                continue;
            }
            // There may be a label on the first half.
            if at < end.min(row.to) && row.line.second_half(at) {
                draw(row.style(at), Text::Blank(1));
                at += 1;
            }
            for piece in row.line.pieces(at, end.min(row.to)) {
                let chars = piece.text.chars().count() as u32;
                let (text, cells) = match piece.kind {
                    Kind::Narrow => (Text::Narrow(piece.text.into()), chars),
                    Kind::Wide => (Text::Wide(piece.text.into()), chars * 2),
                    Kind::Cluster(cells) => (Text::Cluster { text: piece.text.into(), cells: cells as u8 }, cells),
                    Kind::Blank | Kind::Filler => (Text::Blank(chars as u16), chars),
                };
                draw(piece.style, text);
                at = piece.cell + cells;
            }
            if at == row.to && at < end {
                draw(row.style(at), Text::Blank(1));
                at += 1;
            }
            if at < end {
                draw(0, Text::Blank((end - at) as u16));
                at = end;
            }
        }
        if spans.last().is_some_and(|last| last.style == 0 && matches!(last.text, Text::Blank(_))) {
            spans.pop();
        }
        // Whether there is a mark is all that is drawn of one: the row's
        // background is then not drawn on into the padding.
        let marked = row.line.prompts.iter().any(|cells| cells.start < row.to && row.from < cells.end);
        Line { spans, prompt: if marked { Prompt::Primary } else { Prompt::None }, ..Line::default() }
    }
}

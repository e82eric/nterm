//! The rows of a held copy of a terminal, its history included, as plain
//! data: what copy mode, search, quick select and the history pickers read.
//!
//! Text is kept by the line, however many rows a line takes, so at another
//! width only where the rows start is other. A cell has the same place in its
//! line at every width, which is how positions are carried from one to
//! another.
use crate::config::prompts::{LinePrompt, Patterns};
use nfm_egui::copy_mode::{CellPosition, CellRange, TextRow};
use nfm_egui::styled_document::{ColumnStyleRun, Style};
use nterm_session::lines::{self, Color, Colors, Page, Prompt, Text, Underline, pictures::Pictures};
use std::collections::HashMap;
use std::iter::repeat_n;
use std::ops::Range;
use std::sync::Arc;

mod drawn;
pub(crate) use drawn::{Label, Layer, Marks, Paint};

/// A held copy, to read.
#[derive(Clone)]
pub(crate) struct Held {
    pub(crate) generation: u64,
    pub(crate) rows: Arc<HeldRows>,
}

pub(crate) struct HeldRows {
    lines: Arc<Lines>,
    columns: u32,
    /// Where each row starts.
    starts: Vec<Place>,
}

struct Lines {
    lines: Vec<Line>,
    /// The first is that of a cell without one.
    styles: Vec<lines::Style>,
    colors: Colors,
    /// Where the terminal's cursor is.
    cursor: Place,
    pictures: Pictures,
    /// Where each of those is: at a cell, or so far from one.
    pictured: Vec<(Place, [i32; 2])>,
}

/// A cell, by its line and how many cells of the line are before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: u32,
    cell: u32,
}

#[derive(Default)]
struct Line {
    /// With a space for each cell that nothing was printed in.
    text: String,
    /// Where the last printed character of `text` ends.
    printed: usize,
    runs: Vec<Run>,
    /// How many it has. Cells after them are blank.
    cells: u32,
    primary: bool,
    marked: bool,
    /// Those of the rows that OSC 133 left a mark on, as the daemon wrapped
    /// it.
    prompts: Vec<Range<u32>>,
    /// The first cell of what was typed at a prompt.
    input: Option<u32>,
}

/// Cells of one row the daemon sent, all of one kind.
struct Run {
    /// The first of its cells, and of its bytes.
    cell: u32,
    byte: usize,
    kind: Kind,
    /// An index into `Lines::styles`.
    style: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Narrow,
    Wide,
    /// One character of several codepoints, and how many cells it takes.
    Cluster(u32),
    Blank,
    /// None: the cell that a row was left short by, before the wide character
    /// that did not fit in it. It is no part of the line, but has a style.
    Filler,
}

/// The characters of a run that start in some cells.
struct Piece<'a> {
    text: &'a str,
    cell: u32,
    kind: Kind,
    style: usize,
}

/// A row: the cells of its line that it shows.
struct Row<'a> {
    line: &'a Line,
    from: u32,
    to: u32,
    /// Whether the line goes on in the next row.
    wraps: bool,
}

impl Kind {
    /// How many cells a character takes.
    fn width(self) -> u32 {
        match self {
            Self::Narrow | Self::Blank | Self::Filler => 1,
            Self::Wide => 2,
            Self::Cluster(cells) => cells,
        }
    }
}

impl Piece<'_> {
    fn blank(&self) -> bool {
        self.kind == Kind::Blank
    }

    /// The cell of each byte.
    fn cells(&self) -> impl Iterator<Item = u32> {
        let step = if let Kind::Cluster(_) = self.kind { 0 } else { self.kind.width() };
        (self.text.chars().zip(0..)).flat_map(move |(char, at)| repeat_n(self.cell + at * step, char.len_utf8()))
    }
}

static EMPTY: Line = Line {
    text: String::new(),
    printed: 0,
    runs: Vec::new(),
    cells: 0,
    primary: false,
    marked: false,
    prompts: Vec::new(),
    input: None,
};

impl Line {
    fn push(&mut self, text: &Text, style: usize) {
        let (kind, cells) = match text {
            Text::Narrow(text) => (Kind::Narrow, text.chars().count()),
            Text::Wide(text) => (Kind::Wide, text.chars().count() * 2),
            Text::Cluster { cells, .. } => (Kind::Cluster(u32::from(*cells)), usize::from(*cells)),
            Text::Blank(cells) => (Kind::Blank, usize::from(*cells)),
            Text::Filler => (Kind::Filler, 0),
        };
        self.runs.push(Run { cell: self.cells, byte: self.text.len(), kind, style });
        self.cells += cells as u32;
        match text {
            Text::Narrow(text) | Text::Wide(text) | Text::Cluster { text, .. } => {
                self.text.push_str(text);
                self.printed = self.text.len();
            }
            _ => self.text.extend(repeat_n(' ', cells)),
        }
    }

    /// Its text, without the blank cells at its end.
    fn printed(&self) -> &str {
        &self.text[..self.printed]
    }

    /// The characters that start in the cells `from` to `to`, that one not
    /// included.
    fn pieces(&self, from: u32, to: u32) -> impl Iterator<Item = Piece<'_>> {
        let first = self.runs.partition_point(|run| run.cell <= from).saturating_sub(1);
        (first..self.runs.len()).take_while(move |&at| self.runs[at].cell < to).filter_map(move |at| {
            let run = &self.runs[at];
            let (end, bytes) = self.runs.get(at + 1).map_or((self.cells, self.text.len()), |next| (next.cell, next.byte));
            let (text, width) = (&self.text[run.byte..bytes], run.kind.width());
            let skipped = from.saturating_sub(run.cell).div_ceil(width);
            let taken = (to.min(end) - run.cell).div_ceil(width).checked_sub(skipped).filter(|taken| *taken > 0)?;
            let text = if let Kind::Cluster(_) = run.kind {
                text
            } else {
                let cut = |text: &str, chars: u32| text.char_indices().nth(chars as usize).map_or(text.len(), |(byte, _)| byte);
                let text = &text[cut(text, skipped)..];
                &text[..cut(text, taken)]
            };
            Some(Piece { text, cell: run.cell + skipped * width, kind: run.kind, style: run.style })
        })
    }

    /// Whether `cell` is the second half of a wide character.
    fn second_half(&self, cell: u32) -> bool {
        let run = self.runs[..self.runs.partition_point(|run| run.cell <= cell)].last();
        cell < self.cells && run.is_some_and(|run| (cell - run.cell) % run.kind.width() == 1)
    }

    /// The first cell of each row it takes at `columns`. A wide character
    /// that would be cut in two starts the next row.
    fn starts(&self, columns: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(0), move |start| {
            let next = start + columns;
            (next < self.cells).then(|| if columns > 1 && self.second_half(next) { next - 1 } else { next })
        })
    }
}

impl Row<'_> {
    /// The style of a cell of its line, or of the one after its last: that
    /// has one if it was left free before a wide character.
    fn style(&self, cell: u32) -> usize {
        let runs = &self.line.runs;
        let run = if cell < self.to {
            runs[..runs.partition_point(|run| run.cell <= cell)].last()
        } else {
            runs.iter().rev().find(|run| run.cell == cell && run.kind == Kind::Filler)
        };
        run.map_or(0, |run| run.style)
    }
}

impl HeldRows {
    /// The rows of a history as `lines::encode_history` packs it.
    pub(crate) fn unpack(history: &[u8]) -> Result<Self, String> {
        let (colors, pictures, pages) = lines::decode_history(history)?;
        Self::new(&colors, pictures, pages)
    }

    /// The rows of these pages, as the terminal they are of wrapped them, with
    /// the pictures among them. A long history is large while it is in pages, so
    /// each is let go before the next is taken.
    pub(crate) fn new(colors: &Colors, pictures: Pictures, pages: impl Iterator<Item = Result<Page, String>>) -> Result<Self, String> {
        let mut columns = 0;
        let mut styles = vec![lines::Style::default()];
        let mut known = HashMap::from([(styles[0], 0)]);
        let mut cursor = Place { line: 0, cell: 0 };
        let mut lines: Vec<Line> = Vec::new();
        let mut starts = Vec::new();
        let mut wrapped = false;
        for page in pages {
            let page = page?;
            if !starts.is_empty() && columns != u32::from(page.columns) {
                return Err("pages that are not of one history".into());
            }
            columns = u32::from(page.columns);
            let ids: Vec<usize> = (page.styles.iter())
                .map(|style| {
                    *known.entry(*style).or_insert_with(|| {
                        styles.push(*style);
                        styles.len() - 1
                    })
                })
                .collect();
            let blank = lines::Line::default();
            for y in 0..page.rows {
                let row = page.lines.get(usize::from(y)).unwrap_or(&blank);
                if !wrapped {
                    lines.push(Line::default());
                }
                wrapped = row.wraps;
                let place = Place { line: lines.len() as u32 - 1, cell: lines[lines.len() - 1].cells };
                starts.push(place);
                let line = lines.last_mut().expect("the row's");
                for span in &row.spans {
                    line.push(&span.text, usize::from(span.style).checked_sub(1).map_or(0, |style| ids[style]));
                }
                // The blank cells at its end that are part of its line: all,
                // if that goes on, and otherwise those up to the cursor. A
                // prompt that is blank has one.
                let mut least = u32::from(row.prompt != Prompt::None);
                if let Some([x, _]) = page.cursor.at.filter(|at| at[1] == y) {
                    cursor = Place { cell: place.cell + u32::from(x), ..place };
                    least = u32::from(x) + 1;
                }
                match row.spans.last() {
                    Some(lines::Span { text: Text::Filler, .. }) => least = 0,
                    _ if row.wraps => least = columns,
                    _ => {}
                }
                if let Some(missing) = (place.cell + least).checked_sub(line.cells).filter(|missing| *missing > 0) {
                    line.push(&Text::Blank(missing as u16), 0);
                }
                line.primary |= row.prompt_cells && row.prompt == Prompt::Primary;
                line.marked |= row.prompt_cells && row.prompt != Prompt::None;
                if row.prompt != Prompt::None {
                    let start = line.prompts.pop_if(|cells| cells.end == place.cell).map_or(place.cell, |cells| cells.start);
                    line.prompts.push(start..line.cells);
                }
                line.input = line.input.or(row.input_column.map(|column| place.cell + u32::from(column)));
            }
        }
        if starts.is_empty() {
            return Err("a history without rows".into());
        }
        // One that begins outside the rows is as far from the nearest of their
        // cells.
        let pictured = (pictures.placed.iter())
            .map(|placed| {
                let [x, y] = placed.cell;
                let at = [x.clamp(0, columns as i32 - 1), y.clamp(0, starts.len() as i32 - 1)];
                let start = starts[at[1] as usize];
                (Place { cell: start.cell + at[0] as u32, ..start }, [x - at[0], y - at[1]])
            })
            .collect();
        let lines = Lines { lines, styles, colors: colors.clone(), cursor, pictures, pictured };
        Ok(Self { lines: Arc::new(lines), columns, starts })
    }

    /// How many of its rows are blank after the last that is not, or that
    /// the cursor is in.
    pub(crate) fn blank(&self) -> usize {
        self.starts.iter().rev().take_while(|start| self.line(start.line).cells == 0).count()
    }

    /// The same text `columns` wide, without the blank rows at the end.
    pub(crate) fn rewrapped(&self, columns: u32) -> Self {
        let mut starts = if columns == self.columns {
            self.starts.clone()
        } else {
            (self.lines.lines.iter().zip(0..))
                .flat_map(|(line, number)| line.starts(columns).map(move |cell| Place { line: number, cell }))
                .collect()
        };
        starts.truncate(starts.iter().rposition(|start| self.line(start.line).cells > 0).map_or(0, |last| last + 1));
        Self { lines: self.lines.clone(), columns, starts }
    }

    /// With `blank` blank rows after the last, or as many as make `least` rows
    /// in all.
    pub(crate) fn ending(mut self, blank: usize, least: usize) -> Self {
        let next = self.starts.last().map_or(0, |last| last.line + 1);
        let blank = blank.max(least.saturating_sub(self.starts.len()));
        self.starts.extend((next..).map(|line| Place { line, cell: 0 }).take(blank));
        self
    }

    /// As the rows of a terminal whose screen is made `columns` by `height`
    /// cells, from `was` rows. It is how many blank ones are at the end that
    /// takes this: see `resize` of Ghostty's PageList.zig.
    pub(crate) fn resized(&self, columns: u32, was: usize, height: usize) -> Self {
        let rows = self.rewrapped(columns);
        let (cursor, now) = (self.cursor().y as usize, rows.cursor().y as usize);
        let mut total = self.starts.len();
        // A lower screen has fewer of them, and a higher one more, unless the
        // cursor is in the last row.
        let pulls = cursor + 1 == total;
        let resize = |total: usize, blank: usize| match height.checked_sub(was) {
            None => total - blank.min(was - height),
            Some(more) => total + if pulls { 0 } else { more },
        };
        let narrower = columns < self.columns;
        if narrower {
            total = resize(total, self.blank());
        }
        if columns != self.columns {
            // As many stay after the cursor as there were, but for the rows
            // before it on the screen that lines are continued in.
            let screen = if narrower { height } else { was };
            let wrapped = |rows: &Self, total: usize, cursor: usize| {
                (total.saturating_sub(screen)..=cursor).filter(|y| rows.starts[*y].cell > 0).count()
            };
            let more = wrapped(&rows, rows.starts.len(), now).saturating_sub(wrapped(self, total, cursor));
            total = rows.starts.len().max(now + (total - cursor).saturating_sub(more));
        }
        if !narrower {
            total = resize(total, total - rows.starts.len());
        }
        rows.ending(0, total.max(height))
    }

    pub(crate) fn len(&self) -> u64 {
        self.starts.len() as u64
    }

    pub(crate) fn columns(&self) -> u32 {
        self.columns
    }

    fn line(&self, line: u32) -> &Line {
        // Those of rows added at the end are not there.
        self.lines.lines.get(line as usize).unwrap_or(&EMPTY)
    }

    fn shown(&self, y: u64) -> Option<Row<'_>> {
        let y = usize::try_from(y).ok()?;
        let start = self.starts.get(y)?;
        let line = self.line(start.line);
        let next = self.starts.get(y + 1).filter(|next| next.line == start.line);
        Some(Row { line, from: start.cell, to: next.map_or(line.cells, |next| next.cell), wraps: next.is_some() })
    }

    fn place(&self, cell: CellPosition) -> Option<Place> {
        let start = self.starts.get(usize::try_from(cell.y).ok()?)?;
        (cell.x < self.columns).then_some(Place { cell: start.cell + cell.x, ..*start })
    }

    /// Where `cell` is of `before`, these rows at another width. Past the end
    /// of its line it can only be as far as there are columns.
    pub(crate) fn carried(&self, before: &Self, cell: CellPosition) -> Option<CellPosition> {
        Some(self.cell(before.place(cell)?))
    }

    /// All its pictures, each where the terminal had it.
    pub(crate) fn pictures(&self) -> &Pictures {
        &self.lines.pictures
    }

    /// Where the terminal's cursor is.
    pub(crate) fn cursor(&self) -> CellPosition {
        self.cell(self.lines.cursor)
    }

    fn cell(&self, place: Place) -> CellPosition {
        let y = self.starts.partition_point(|start| *start <= place) - 1;
        let start = self.starts[y];
        let x = if start.line == place.line { place.cell - start.cell } else { 0 };
        CellPosition { x: x.min(self.columns - 1), y: y as u64 }
    }

    /// `cell`, moved off the second half of a wide character: to its first
    /// half, or past it if `snap_right`.
    pub(crate) fn resolve(&self, cell: CellPosition, snap_right: bool) -> Option<CellPosition> {
        let (place, row) = (self.place(cell)?, self.shown(cell.y)?);
        let x = if place.cell >= row.to || !row.line.second_half(place.cell) {
            cell.x
        } else if snap_right && cell.x + 1 < self.columns {
            cell.x + 1
        } else {
            cell.x.saturating_sub(1)
        };
        Some(CellPosition { x, ..cell })
    }

    /// The text of row `y`, without the blank cells at its end.
    pub(crate) fn row(&self, y: u64) -> Option<TextRow> {
        let row = self.shown(y)?;
        let (mut text, mut columns, mut printed) = (String::new(), Vec::new(), 0);
        for piece in row.line.pieces(row.from, row.to) {
            text.push_str(piece.text);
            columns.extend(piece.cells().map(|cell| cell - row.from));
            if !piece.blank() {
                printed = text.len();
            }
        }
        text.truncate(printed);
        columns.truncate(printed);
        Some(TextRow { text, columns, wraps_to_next: row.wraps })
    }

    /// The styles of all cells of row `y`.
    pub(crate) fn styles(&self, y: u64) -> Vec<ColumnStyleRun> {
        let Some(row) = self.shown(y) else {
            return Vec::new();
        };
        // The cells after the last piece are plain, but the first of them may
        // have been left free.
        let end = row.to - row.from;
        let starts = (row.line.pieces(row.from, row.to))
            .map(|piece| (piece.cell - row.from, piece.style))
            .chain([(end, row.style(row.to)), (self.columns.min(end + 1), 0)]);
        let mut runs: Vec<ColumnStyleRun> = Vec::new();
        for (start, style) in starts {
            let style = resolved(&self.lines.styles[style], &self.lines.colors);
            match runs.last_mut() {
                Some(last) if last.style == style => {}
                last => {
                    if let Some(last) = last {
                        last.columns.end = start;
                    }
                    runs.push(ColumnStyleRun { columns: start..self.columns, style });
                }
            }
        }
        runs.retain(|run| !run.columns.is_empty());
        runs
    }

    /// The text of `range`: rows that wrapped are joined, and blank cells
    /// and rows are left out where nothing follows them. With `trim`, so are
    /// spaces at the end of a line. With `rectangle`, only the columns that
    /// the range starts and ends in are taken of each row. None when the
    /// range is not in these rows.
    ///
    /// It is what Ghostty gives for a selection. That has a newline for
    /// every blank row, also for one in the middle of a line.
    pub(crate) fn text(&self, range: CellRange, trim: bool, rectangle: bool) -> Option<String> {
        let CellRange { start, mut end } = range;
        self.place(start)?;
        self.place(end)?;
        // The cell left free before a wide character goes for that.
        let filler = |x: u32, row: &Row| row.wraps && x >= row.to - row.from;
        if !rectangle && filler(end.x, &self.shown(end.y)?) {
            end = CellPosition { x: 0, y: end.y + 1 };
        }
        let (mut text, mut newlines, mut spaces) = (String::new(), 0, 0);
        for y in start.y..=end.y {
            let row = self.shown(y)?;
            let first = if rectangle || y == start.y { start.x } else { 0 };
            let last = if rectangle || y == end.y { end.x } else { self.columns - 1 };
            if filler(first, &row) {
                continue;
            }
            let from = row.from + first - u32::from(first > 0 && row.line.second_half(row.from + first));
            let to = row.to.min(row.from + last + 1);
            if row.line.pieces(from, to).all(|piece| piece.blank()) {
                newlines += 1;
                continue;
            }
            text.extend(repeat_n('\n', newlines));
            newlines = usize::from(!row.wraps);
            if row.from == 0 {
                spaces = 0;
            }
            for piece in row.line.pieces(from, to) {
                let printed = match piece.kind {
                    Kind::Blank => "",
                    _ if trim => piece.text.trim_end_matches(' '),
                    _ => piece.text,
                };
                if !printed.is_empty() {
                    text.extend(repeat_n(' ', std::mem::take(&mut spaces)));
                    text.push_str(printed);
                }
                spaces += piece.text.len() - printed.len();
            }
            // Blank cells after a line's end are not part of it, but count
            // here as they do for Ghostty.
            if !row.wraps {
                spaces += (row.from + last + 1).saturating_sub(row.to.max(from)) as usize;
            }
        }
        Some(text)
    }

    /// The first row of each line that starts a command: a shell marked it
    /// as a prompt with OSC 133, or one of the patterns matches it.
    pub(crate) fn commands(&self, patterns: &Patterns) -> Vec<u64> {
        (self.starts.iter().zip(0..))
            .filter(|(start, _)| {
                let line = self.line(start.line);
                start.cell == 0 && (line.primary || patterns.prefix_end(line.printed()).is_some())
            })
            .map(|(_, y)| y)
            .collect()
    }

    /// What OSC 133 says of the line row `y` is of.
    pub(crate) fn prompt(&self, y: u64) -> LinePrompt {
        let Some(start) = usize::try_from(y).ok().and_then(|y| self.starts.get(y)) else {
            return LinePrompt::default();
        };
        let line = self.line(start.line);
        let input = line.input.map(|cell| {
            let y = self.starts.partition_point(|at| *at <= Place { cell, ..*start }) - 1;
            CellPosition { x: cell - self.starts[y].cell, y: y as u64 }
        });
        LinePrompt { marked: line.marked, input }
    }
}

impl nfm_egui::search_service::SearchDocument for HeldRows {
    fn visit_text(
        &self,
        visitor: &mut dyn FnMut(&[u8], &[CellPosition], bool) -> Result<(), String>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let mut cells = Vec::new();
        for y in 0..self.len() {
            let row = self.shown(y).expect("one of its rows");
            if row.from == 0 {
                cells.clear();
            }
            for piece in row.line.pieces(row.from, row.to) {
                cells.extend(piece.cells().map(|cell| CellPosition { x: cell - row.from, y }));
            }
            if !row.wraps {
                if cancelled() {
                    return Err("Search cancelled".into());
                }
                let text = row.line.printed();
                visitor(text.as_bytes(), &cells[..text.len()], true)?;
            }
        }
        Ok(())
    }
}

/// `style` as a preview has it. Its background is only one of its own: the
/// default one is the preview's.
fn resolved(style: &lines::Style, colors: &Colors) -> Style {
    let color = |color| {
        let [r, g, b] = match color {
            Color::Default => return None,
            Color::Palette(index) => colors.palette[usize::from(index)],
            Color::Rgb(rgb) => rgb,
        };
        Some(egui::Color32::from_rgb(r, g, b))
    };
    let [r, g, b] = colors.foreground;
    let flags = [
        lines::Style::BOLD,
        lines::Style::ITALIC,
        lines::Style::STRIKETHROUGH,
        lines::Style::INVERSE,
        lines::Style::INVISIBLE,
        lines::Style::FAINT,
    ];
    Style {
        foreground: color(style.foreground).or(Some(egui::Color32::from_rgb(r, g, b))),
        background: color(style.background),
        underline_color: color(style.underline_color),
        flags: flags.iter().zip(0..).map(|(flag, bit)| u8::from(style.flags & flag != 0) << bit).sum(),
        underline: style.underline != Underline::None,
    }
}

#[cfg(test)]
pub(crate) mod tests;

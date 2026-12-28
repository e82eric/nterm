//! What these rows say is compared with what Ghostty says of a terminal of its
//! own that it reads and rewraps.
use super::*;
use crate::terminal::marks::{Label, Layer, Marks, Paint};
use nfm_egui::search_service::SearchDocument;
use crate::grid::tests::on_app_thread;
use nterm_session::lines::native;

enum Raw {}

unsafe extern "C" {
    fn ghostty_rows_twin_new(columns: u16, rows: u16) -> *mut Raw;
    fn ghostty_rows_twin_free(twin: *mut Raw);
    fn ghostty_rows_twin_write(twin: *mut Raw, bytes: *const u8, len: usize);
    fn ghostty_rows_twin_total(twin: *const Raw) -> u64;
    fn ghostty_rows_twin_rows(twin: *mut Raw, first: u64, count: u16) -> *const native::Rows;
    fn ghostty_rows_twin_text(
        twin: *mut Raw,
        start: CellPosition,
        end: CellPosition,
        trim: bool,
        rectangle: bool,
        len: *mut usize,
    ) -> *const u8;
    fn ghostty_rows_twin_resize(twin: *mut Raw, columns: u16, rows: u16, cells: *mut CellPosition, count: usize) -> bool;
    fn ghostty_twin_rows_free(rows: *const native::Rows);
}

/// Ghostty's terminal.
struct Twin(*mut Raw);

/// One of its rows.
struct TwinRow {
    /// Each cell as it is drawn.
    cells: Vec<(String, lines::Style)>,
    text: TextRow,
    primary: bool,
    marked: bool,
    input: Option<u32>,
}

impl TwinRow {
    /// Whether nothing is printed in its last cell, which is `x`.
    fn free(&self, x: u32) -> bool {
        x as usize == self.cells.len() - 1 && self.cells[x as usize].0.is_empty()
    }
}

impl Twin {
    fn new(columns: u16, rows: u16, output: &str) -> Self {
        let twin = Self(unsafe { ghostty_rows_twin_new(columns, rows) });
        assert!(!twin.0.is_null());
        // A pane's has colors of its own, which are set here.
        let output = format!("\x1b]10;#dddddd\x07\x1b]11;#111111\x07{output}");
        unsafe { ghostty_rows_twin_write(twin.0, output.as_ptr(), output.len()) };
        twin
    }

    fn total(&self) -> u64 {
        unsafe { ghostty_rows_twin_total(self.0) }
    }

    /// Read as the session daemon reads its own.
    fn held(&self, columns: u16) -> HeldRows {
        let read = |first| {
            let rows = unsafe { ghostty_rows_twin_rows(self.0, first, lines::history_step(columns)) };
            let rows = unsafe { native::Taken::new(rows, ghostty_twin_rows_free) }?;
            Some((rows.count(), rows))
        };
        HeldRows::unpack(&lines::encode_history(&Default::default(), read, native::Taken::page).unwrap()).unwrap()
    }

    /// Up to `count` of its rows from `first` on, as they are.
    fn page(&self, first: u64, count: u16) -> lines::Page {
        unsafe { native::take(ghostty_rows_twin_rows(self.0, first, count), ghostty_twin_rows_free) }.unwrap()
    }

    fn row(&self, y: u64) -> TwinRow {
        let page = self.page(y, 1);
        let line = page.lines.first().cloned().unwrap_or_default();
        let cells = drawn(&page, 0).0;
        // A blank cell is a space where something is printed after it.
        let (mut text, mut columns) = (String::new(), Vec::new());
        let printed = cells.iter().rposition(|(text, _)| !text.is_empty()).map_or(0, |last| last + 1);
        for (x, (cell, _)) in (0..).zip(&cells[..printed]) {
            text += match cell.as_str() {
                "" => " ",
                "…" => "",
                cell => cell,
            };
            columns.resize(text.len(), x);
        }
        TwinRow {
            cells,
            text: TextRow { text, columns, wraps_to_next: line.wraps },
            primary: line.prompt_cells && line.prompt == Prompt::Primary,
            marked: line.prompt_cells && line.prompt != Prompt::None,
            input: line.input_column.map(u32::from),
        }
    }

    /// Whether `ours` is its position `theirs`. It may leave one of a wide
    /// character at the end of the row that the character did not fit in.
    fn agrees(&self, ours: CellPosition, theirs: CellPosition) -> bool {
        let row = self.row(theirs.y);
        ours == theirs || row.free(theirs.x) && ours == at(0, theirs.y + 1)
    }

    fn text(&self, range: CellRange, trim: bool, rectangle: bool) -> String {
        let mut len = 0;
        let text = unsafe { ghostty_rows_twin_text(self.0, range.start, range.end, trim, rectangle, &mut len) };
        assert!(!text.is_null(), "{range:?}");
        String::from_utf8(unsafe { std::slice::from_raw_parts(text, len) }.to_vec()).unwrap()
    }

    fn resize(&self, columns: u16, rows: u16, cells: &mut [CellPosition]) {
        assert!(unsafe { ghostty_rows_twin_resize(self.0, columns, rows, cells.as_mut_ptr(), cells.len()) });
    }
}

impl Drop for Twin {
    fn drop(&mut self) {
        unsafe { ghostty_rows_twin_free(self.0) };
    }
}

fn at(x: u32, y: u64) -> CellPosition {
    CellPosition { x, y }
}

/// Numbers that are the same each time a test runs.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % end
    }

    /// Lines of all kinds: long and short, wide characters and those of
    /// several codepoints, spaces and blank cells at their ends and in them,
    /// colors, prompts.
    fn output(&mut self, lines: usize, columns: u16) -> String {
        const PIECES: [&str; 15] = [
            "word ", "a", "界", "語文", "e\u{301}", "👩\u{200d}🚀", "   ", "\x1b[3C", "\x1b[31mred\x1b[0m",
            "\x1b[1;4;48;5;22mstyled \x1b[0m", "\x1b[7m\x1b[38;2;9;8;7mx\x1b[0m", "/path/to/file.rs:12",
            // Of the row the cursor is in, what is after it or all of it.
            "\x1b[5D\x1b[K<", "\x1b[2K<", "\x1b[45m界界\x1b[0m",
        ];
        let mut output = String::new();
        for _ in 0..lines {
            match self.below(12) {
                0 => output += "",
                1 => output += &"x".repeat(usize::from(columns)),
                2 => output += &"界".repeat(usize::from(columns)),
                3 => output += "\x1b[44m\x1b[K\x1b[0m",
                4 => output += "\x1b]133;A\x07PS> \x1b]133;B\x07git",
                5 => output += "        ",
                _ => {}
            }
            let most = [2, 8, 60][self.below(3) as usize];
            for _ in 0..self.below(most) {
                output += PIECES[self.below(PIECES.len() as u64) as usize];
            }
            output += "\x1b]133;C\x07\r\n";
        }
        output
    }

    fn cell(&mut self, columns: u32, rows: u64) -> CellPosition {
        at(self.below(columns.into()) as u32, self.below(rows))
    }
}

/// Each cell of row `y`, as it is drawn, and whether the row is a prompt's.
pub(super) fn drawn(page: &lines::Page, y: usize) -> (Vec<(String, lines::Style)>, bool) {
    let line = page.lines.get(y).cloned().unwrap_or_default();
    let mut cells = Vec::new();
    for span in &line.spans {
        let style = page.style(span).copied().unwrap_or_default();
        let mut push = |text: &str, rest: usize| {
            cells.push((text.to_owned(), style));
            cells.extend(repeat_n(("…".to_owned(), style), rest));
        };
        match &span.text {
            Text::Narrow(text) => text.chars().for_each(|char| push(&char.to_string(), 0)),
            Text::Wide(text) => text.chars().for_each(|char| push(&char.to_string(), 1)),
            Text::Cluster { text, cells } => push(text, usize::from(*cells) - 1),
            Text::Blank(cells) => (0..*cells).for_each(|_| push("", 0)),
            Text::Filler => push("", 0),
        }
    }
    assert!(cells.len() <= usize::from(page.columns));
    cells.resize(page.columns.into(), (String::new(), lines::Style::default()));
    (cells, line.prompt != Prompt::None)
}

/// Every row, some selections and what is searched are the same.
#[track_caller]
fn same(twin: &Twin, rows: &HeldRows, rewrapped: bool, numbers: &mut Numbers, case: &str) {
    assert_eq!(rows.len(), twin.total(), "{case}");
    let columns = rows.columns();
    let first = numbers.below(rows.len());
    let height = numbers.below(20).min(rows.len() - first - 1) as u16 + 1;
    let (ours, theirs) = (rows.page(first, height.into()), twin.page(first, height));
    assert_eq!((ours.columns, ours.rows, &ours.colors), (theirs.columns, theirs.rows, &theirs.colors), "{case}");
    // The cell left free before a wide character that did not fit has the
    // color it was printed with, and Ghostty's no longer has once it has been
    // wrapped anew.
    let free = |y: u64, x: usize| rewrapped && x == columns as usize - 1 && twin.row(y).free(x as u32);
    for y in 0..usize::from(height) {
        let (mut ours, theirs) = (drawn(&ours, y), drawn(&theirs, y));
        if free(first + y as u64, columns as usize - 1) {
            ours.0[columns as usize - 1] = theirs.0[columns as usize - 1].clone();
        }
        assert_eq!(ours, theirs, "{case}, row {}", first + y as u64);
    }
    let read: Vec<_> = (0..rows.len()).map(|y| twin.row(y)).collect();
    let patterns = Patterns::compile(&[r"^word ".into()]).unwrap();
    let (mut searched, mut commands) = (Vec::new(), Vec::new());
    let mut texts = Vec::new();
    let visit = &mut |text: &[u8], cells: &[CellPosition], _| {
        searched.extend(text.iter().copied().zip(cells.iter().copied()));
        texts.push(String::from_utf8(text.to_vec()).unwrap());
        Ok(())
    };
    rows.visit_text(visit, &|| false).unwrap();
    let mut searched = searched.into_iter().peekable();
    let mut first = 0;
    for (line, text) in read.split_inclusive(|row| !row.text.wraps_to_next).zip(texts) {
        if line.iter().any(|row| row.primary) || patterns.prefix_end(&text).is_some() {
            commands.push(first);
        }
        let input = (first..).zip(line).find_map(|(y, row)| Some(at(row.input?, y)));
        for y in (first..).take(line.len()) {
            let prompt = rows.prompt(y);
            assert_eq!((prompt.marked, prompt.input), (line.iter().any(|row| row.marked), input), "{case}, row {y}");
        }
        first += line.len() as u64;
    }
    assert_eq!(rows.commands(&patterns), commands, "{case}");
    for (y, theirs) in (0..).zip(&read) {
        let ours = rows.row(y).unwrap();
        // A space is searched for a blank cell that the line goes on after.
        let found: Vec<_> = std::iter::from_fn(|| searched.next_if(|(_, cell)| cell.y == y)).collect();
        let (bytes, cells): (Vec<_>, Vec<_>) = found.into_iter().map(|(byte, cell)| (byte, cell.x)).unzip();
        let blank = bytes.strip_prefix(ours.text.as_bytes()).unwrap_or_else(|| panic!("{case}, row {y}: {bytes:?}"));
        assert!(blank.iter().all(|byte| *byte == b' ') && cells.starts_with(&ours.columns), "{case}, row {y}");
        assert_eq!((&ours.text, &ours.columns), (&theirs.text.text, &theirs.text.columns), "{case}, row {y}");
        assert_eq!(ours.wraps_to_next, theirs.text.wraps_to_next, "{case}, row {y}");
        let styles: Vec<_> = rows.styles(y).iter().flat_map(|run| run.columns.clone().map(|_| run.style)).collect();
        assert_eq!(styles.len(), theirs.cells.len());
        for (x, (ours, (text, style))) in (0..).zip(styles.iter().zip(&theirs.cells)) {
            assert!(*ours == resolved(style, &rows.lines.colors) || free(y, x as usize), "{case}, row {y}, cell {x}");
            let moved = |right| match (text.as_str(), right) {
                ("…", true) if x + 1 < columns => x + 1,
                ("…", _) => x - 1,
                _ => x,
            };
            assert_eq!([false, true].map(|right| rows.resolve(at(x, y), right).unwrap().x), [false, true].map(moved));
        }
    }
    for selection in 0..60 {
        let (start, mut end) = (numbers.cell(columns, rows.len()), numbers.cell(columns, rows.len()));
        if selection % 2 == 0 {
            end.y = (start.y + numbers.below(9)).min(rows.len() - 1);
        }
        let ordered = (start.y, start.x) <= (end.y, end.x);
        let (start, end) = if ordered { (start, end) } else { (end, start) };
        let (left, right) = (start.x.min(end.x), start.x.max(end.x));
        for (trim, rectangle) in [(false, false), (true, false), (false, true), (true, true)] {
            let range = if rectangle {
                CellRange { start: at(left, start.y), end: at(right, end.y) }
            } else {
                CellRange { start, end }
            };
            let (ours, theirs) = (rows.text(range, trim, rectangle).unwrap(), twin.text(range, trim, rectangle));
            let same = ours.bytes().zip(theirs.bytes()).take_while(|(ours, theirs)| ours == theirs).count();
            let from = |text: &str| String::from_utf8_lossy(&text.as_bytes()[same..text.len().min(same + 40)]).into_owned();
            let next = (from(&ours), from(&theirs));
            assert_eq!(next.0, next.1, "{case}, {range:?} {trim} {rectangle} after {same} bytes");
        }
    }
}

#[test]
fn rows_are_wrapped_and_read_as_ghostty_does() {
    on_app_thread(|_| {
        for seed in 0..6 {
            let mut numbers = Numbers(seed);
            let columns = [80, 13, 40, 7][seed as usize % 4];
            // Half of them have blank rows at the end of the screen.
            let end = if seed % 2 == 0 { "" } else { "\x1b[7A\x1b[J" };
            let twin = Twin::new(columns, 11, &(numbers.output(150, columns) + end));
            let mut rows = twin.held(columns);
            same(&twin, &rows, false, &mut numbers, &format!("{seed}: as it came"));
            let mut was = 11;
            for step in 0..8 {
                let (columns, height) = (2 + numbers.below(120) as u16, 2 + numbers.below(40) as u16);
                let texts: Vec<_> = (0..40)
                    .map(|_| numbers.cell(rows.columns(), rows.len()))
                    .filter(|cell| rows.row(cell.y).unwrap().columns.contains(&cell.x))
                    .collect();
                let mut theirs = texts.clone();
                twin.resize(columns, height, &mut theirs);
                let now = rows.resized(columns.into(), was.into(), height.into());
                was = height;
                for (cell, theirs) in texts.iter().zip(theirs) {
                    let ours = now.carried(&rows, *cell).unwrap();
                    assert!(twin.agrees(ours, theirs), "{seed}: {step}, {columns} columns: {cell:?}, {ours:?}, {theirs:?}");
                }
                same(&twin, &now, true, &mut numbers, &format!("{seed}: {step}, {columns} columns, {height} rows"));
                rows = now;
            }
        }
    });
}

/// The rows a terminal has after `output`.
fn rows_of(columns: u16, output: &str) -> HeldRows {
    Twin::new(columns, 3, output).held(columns)
}

#[test]
fn a_cell_is_marked_by_the_first_layer_that_covers_it() {
    on_app_thread(|_| {
        let rows = rows_of(8, "a界b\x1b[31;44mc\x1b[7md\x1b[0m\r\n");
        let color = |level| egui::Color32::from_rgb(level, 0, 0);
        let rgb = |level| Color::Rgb([level, 0, 0]);
        let layer = |foreground: Option<u8>, background, inverts, ranges: &[(u32, u32)]| Layer {
            ranges: ranges.iter().map(|(start, end)| CellRange { start: at(*start, 0), end: at(*end, 0) }).collect(),
            paint: Paint { foreground: foreground.map(color), background: color(background), inverts },
        };
        let look = |layers, labels| {
            let mut page = rows.page(0, 3);
            Marks { layers, labels }.put_on(&mut page, 0);
            let (cells, _) = drawn(&page, 0);
            assert!(drawn(&page, 1).0.iter().all(|cell| *cell == (String::new(), lines::Style::default())));
            let texts: Vec<_> = cells.iter().map(|(text, _)| text.clone()).collect();
            (texts, cells.into_iter().map(|(_, style)| (style.foreground, style.background)).collect::<Vec<_>>())
        };
        let (none, red, blue) = (Color::Default, Color::Palette(1), Color::Palette(4));
        // The second half of a wide character goes with its first, and blank
        // cells are marked as others are.
        let (texts, colors) = look(vec![layer(Some(1), 2, false, &[(2, 3), (7, 7)]), layer(None, 3, false, &[(0, 1), (6, 7)])], vec![]);
        assert_eq!(texts, ["a", "界", "…", "b", "c", "d", "", ""]);
        let (first, second) = ((rgb(1), rgb(2)), (none, rgb(3)));
        assert_eq!(colors, [second, second, second, first, (red, blue), (red, blue), second, first]);
        // An inverse cell is marked as it is seen. One with a background of its
        // own has its colors the other way around.
        let colors_of = |layer| look(vec![layer], vec![]).1[3..6].to_vec();
        assert_eq!(colors_of(layer(None, 3, false, &[(0, 7)])), [(none, rgb(3)), (red, rgb(3)), (blue, rgb(3))]);
        let palette = |index: u8| Color::Rgb(rows.lines.colors.palette[usize::from(index)]);
        assert_eq!(colors_of(layer(None, 3, true, &[(0, 7)])), [(none, rgb(3)), (palette(4), red), (palette(1), blue)]);
        // Labels have their own colors over any layer, and leave the other
        // half of a wide character blank.
        let label = |x, letter| Label { cell: at(x, 0), letter, paint: Paint { foreground: Some(color(8)), background: color(9), inverts: false } };
        let (texts, colors) = look(vec![layer(None, 3, false, &[(0, 2)])], vec![label(0, 'x'), label(1, 'y')]);
        assert_eq!(texts, ["x", "y", "", "b", "c", "d", "", ""]);
        assert_eq!(colors[..4], [(rgb(8), rgb(9)), (rgb(8), rgb(9)), second, (none, none)]);
        // Unless a label is on that too.
        let (texts, _) = look(vec![], vec![label(1, 'y'), label(2, 'z')]);
        assert_eq!(texts, ["a", "y", "z", "b", "c", "d", "", ""]);
        // One is wider than the page here, and marked all the same.
        let mut narrow = rows_of(2, "界").rewrapped(1).page(0, 2);
        Marks { layers: vec![layer(None, 3, false, &[(0, 0)])], labels: vec![] }.put_on(&mut narrow, 0);
        Marks { layers: vec![], labels: vec![label(0, 'x')] }.put_on(&mut narrow, 0);
    });
}

#[test]
fn a_row_left_short_keeps_the_color_of_the_cell_it_is_short_by() {
    on_app_thread(|_| {
        let rows = rows_of(4, "\x1b[41mabc界\x1b[0m");
        let last = |rows: &HeldRows| drawn(&rows.page(0, 2), 0).0.pop().unwrap();
        assert_eq!(last(&rows), (String::new(), lines::Style { background: Color::Palette(1), ..Default::default() }));
        let wide = rows.rewrapped(5).ending(0, 3);
        assert_eq!(last(&wide).0, "…");
        // Elsewhere it is as Ghostty leaves it.
        assert_eq!(last(&wide.rewrapped(2).ending(0, 3)).0, "b");
    });
}

#[test]
fn blank_rows_at_the_end_are_those_after_the_cursor() {
    on_app_thread(|_| {
        let rows = rows_of(4, "one\r\ntwo\r\n\r\n\r\n\x1b[H\x1b[J\r\n");
        // Two rows have gone into the history, and the cursor is in the second
        // of the screen's.
        assert_eq!((rows.len(), rows.blank(), rows.cursor()), (5, 1, at(0, 3)));
        assert_eq!(rows.rewrapped(4).ending(1, 0).len(), 5);
        assert_eq!(rows.rewrapped(4).ending(0, 0).len(), 4);
        assert_eq!(rows.rewrapped(2).ending(0, 9).len(), 9);
        assert_eq!(rows.rewrapped(2).ending(1, 0).cursor(), at(0, 5));
    });
}

/// Each stays at the cell where it is, wherever that goes.
#[test]
fn pictures_are_in_the_rows_that_show_them() {
    use lines::pictures::{Layer, Pictures, Placed};
    let one = |pixels, cell| Placed { image: 1, pixels, cell, offset: [0, 4], size: [30, 36], source: [[0; 2], [1; 2]], layer: Layer::OverText };
    let mut rows = HeldRows::of(10, &["0123456789abcdef", "", "end"]);
    let placed = vec![one(1, [3, 1]), one(2, [12, 3]), one(3, [-1, -1])];
    let pictures = Pictures { cell: [10, 20], placed };
    let (colors, page) = (rows.lines.colors.clone(), lines::Page { colors: None, ..rows.page(0, 4) });
    rows = HeldRows::new(&colors, pictures, std::iter::once(Ok(page))).unwrap();
    let seen = |rows: &HeldRows, top, height| -> Vec<(u64, [i32; 2])> {
        rows.pictures_from(top, height).placed.iter().map(|placed| (placed.pixels, placed.cell)).collect()
    };
    assert_eq!(seen(&rows, 0, 4), [(1, [3, 1]), (2, [12, 3]), (3, [-1, -1])]);
    // Each is two rows high.
    assert_eq!(seen(&rows, 2, 1), [(1, [3, -1])]);
    assert_eq!(seen(&rows, 1, 1), [(1, [3, 0])]);
    assert_eq!(seen(&rows, 3, 1), [(2, [12, 0])]);
}

impl HeldRows {
    /// Lines of narrow characters, wrapped at `columns`.
    pub(crate) fn of(columns: u16, lines: &[&str]) -> Self {
        let colors = Colors { foreground: [255; 3], background: [0; 3], palette: [[0; 3]; 256] };
        let page = lines::Page {
            columns: u16::MAX,
            rows: lines.len() as u16,
            lines: (lines.iter())
                .map(|line| lines::Line {
                    spans: vec![lines::Span { style: 0, link: 0, text: Text::Narrow((*line).into()) }],
                    ..lines::Line::default()
                })
                .collect(),
            styles: Vec::new(),
            links: Vec::new(),
            colors: None,
            cursor: lines::Cursor {
                at: None,
                shape: lines::CursorShape::Block,
                visible: true,
                blinking: false,
                password_input: false,
                color: None,
            },
        };
        let cells: usize = lines.iter().map(|line| line.len().div_ceil(usize::from(columns)).max(1)).sum();
        Self::new(&colors, Default::default(), std::iter::once(Ok(page))).unwrap().rewrapped(columns.into()).ending(0, cells)
    }
}

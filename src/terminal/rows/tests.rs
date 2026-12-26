//! What these rows say is compared with what Ghostty says of a terminal it
//! froze and rewrapped, the way a surface does.
use super::*;
use nfm_egui::search_service::SearchDocument;
use crate::ghostty_ffi::SnapshotSelectionText;
use crate::grid::tests::on_app_thread;
use nterm_session::lines::native;

enum Raw {}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawRun {
    start: u32,
    end: u32,
    colors: [u32; 3],
    flags: u8,
    underline: u8,
    reserved: u16,
}

#[repr(C)]
struct RawRow {
    text: *const u8,
    columns: *const u32,
    len: usize,
    widths: *const u8,
    cell_count: u32,
    runs: *const RawRun,
    run_count: usize,
    wraps: bool,
    prompt: u8,
    input: u32,
}

unsafe extern "C" {
    fn ghostty_snapshot_twin_new(columns: u16, rows: u16) -> *mut Raw;
    fn ghostty_snapshot_twin_free(twin: *mut Raw);
    fn ghostty_snapshot_twin_write(twin: *mut Raw, bytes: *const u8, len: usize);
    fn ghostty_snapshot_twin_total_rows(twin: *const Raw) -> u64;
    fn ghostty_snapshot_twin_rows(twin: *mut Raw, first: u64, count: u16) -> *const native::Rows;
    fn ghostty_snapshot_twin_row(twin: *const Raw, y: u64, row: *mut RawRow) -> bool;
    fn ghostty_snapshot_twin_text(
        twin: *mut Raw,
        range: SnapshotCellRange,
        trim: bool,
        rectangle: bool,
        text: *mut SnapshotSelectionText,
    ) -> bool;
    fn ghostty_snapshot_twin_resize(twin: *mut Raw, columns: u16, rows: u16, cells: *mut SnapshotCell, count: usize) -> bool;
    fn ghostty_surface_snapshot_row_free(row: *mut RawRow);
    fn ghostty_surface_snapshot_selection_text_free(text: *mut SnapshotSelectionText);
    fn ghostty_rows_free(rows: *const native::Rows);
}

/// Ghostty's terminal.
struct Twin(*mut Raw);

/// One of its rows.
struct TwinRow {
    text: TextRow,
    /// 0 for the second half of a wide character.
    widths: Vec<u8>,
    styles: Vec<ColumnStyleRun>,
    primary: bool,
    marked: bool,
    input: Option<u32>,
}

unsafe fn copied<T: Clone>(ptr: *const T, len: usize) -> Vec<T> {
    if len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec() }
}

impl Twin {
    fn new(columns: u16, rows: u16, output: &str) -> Self {
        let twin = Self(unsafe { ghostty_snapshot_twin_new(columns, rows) });
        assert!(!twin.0.is_null());
        // A surface's has colors of its own, which are set here.
        let output = format!("\x1b]10;#dddddd\x07\x1b]11;#111111\x07{output}");
        unsafe { ghostty_snapshot_twin_write(twin.0, output.as_ptr(), output.len()) };
        twin
    }

    fn total(&self) -> u64 {
        unsafe { ghostty_snapshot_twin_total_rows(self.0) }
    }

    /// Read as the session daemon reads its own.
    fn held(&self, columns: u16) -> HeldRows {
        let read = |first| {
            let rows = unsafe { ghostty_snapshot_twin_rows(self.0, first, lines::history_step(columns)) };
            let rows = unsafe { native::Taken::new(rows, ghostty_rows_free) }?;
            Some((rows.count(), rows))
        };
        HeldRows::unpack(&lines::encode_history(read, native::Taken::page).unwrap()).unwrap()
    }

    fn row(&self, y: u64) -> TwinRow {
        let mut raw = unsafe { std::mem::zeroed::<RawRow>() };
        assert!(unsafe { ghostty_snapshot_twin_row(self.0, y, &mut raw) });
        let runs = unsafe { copied(raw.runs, raw.run_count) };
        let color = |rgb: u32| {
            (rgb != u32::MAX).then(|| egui::Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
        };
        let row = TwinRow {
            text: TextRow {
                text: String::from_utf8(unsafe { copied(raw.text, raw.len) }).unwrap(),
                columns: unsafe { copied(raw.columns, raw.len) },
                wraps_to_next: raw.wraps,
            },
            widths: unsafe { copied(raw.widths, raw.cell_count as usize) },
            styles: runs
                .iter()
                .map(|run| ColumnStyleRun {
                    columns: run.start..run.end,
                    style: Style {
                        foreground: color(run.colors[0]),
                        background: color(run.colors[1]),
                        underline_color: color(run.colors[2]),
                        flags: run.flags,
                        underline: run.underline != 0,
                    },
                })
                .collect(),
            primary: raw.prompt == 1,
            marked: raw.prompt != 0,
            input: (raw.input != u32::MAX).then_some(raw.input),
        };
        unsafe { ghostty_surface_snapshot_row_free(&mut raw) };
        row
    }

    /// Whether `ours` is its position `theirs`. It may leave one of a wide
    /// character at the end of the row that the character did not fit in.
    fn agrees(&self, ours: SnapshotCell, theirs: SnapshotCell) -> bool {
        let row = self.row(theirs.y);
        let free = theirs.x as usize == row.widths.len() - 1 && !row.text.columns.contains(&theirs.x);
        ours == theirs || free && ours == at(0, theirs.y + 1)
    }

    fn text(&self, range: SnapshotCellRange, trim: bool, rectangle: bool) -> String {
        let mut raw = SnapshotSelectionText::default();
        assert!(unsafe { ghostty_snapshot_twin_text(self.0, range, trim, rectangle, &mut raw) }, "{range:?}");
        let text = String::from_utf8(unsafe { copied(raw.text, raw.len) }).unwrap();
        unsafe { ghostty_surface_snapshot_selection_text_free(&mut raw) };
        text
    }

    fn resize(&self, columns: u16, rows: u16, cells: &mut [SnapshotCell]) {
        assert!(unsafe { ghostty_snapshot_twin_resize(self.0, columns, rows, cells.as_mut_ptr(), cells.len()) });
    }
}

impl Drop for Twin {
    fn drop(&mut self) {
        unsafe { ghostty_snapshot_twin_free(self.0) };
    }
}

fn at(x: u32, y: u64) -> SnapshotCell {
    SnapshotCell { x, y }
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
        const PIECES: [&str; 14] = [
            "word ", "a", "界", "語文", "e\u{301}", "👩\u{200d}🚀", "   ", "\x1b[3C", "\x1b[31mred\x1b[0m",
            "\x1b[1;4;48;5;22mstyled \x1b[0m", "\x1b[7m\x1b[38;2;9;8;7mx\x1b[0m", "/path/to/file.rs:12",
            // Of the row the cursor is in, what is after it or all of it.
            "\x1b[5D\x1b[K<", "\x1b[2K<",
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

    fn cell(&mut self, columns: u32, rows: u64) -> SnapshotCell {
        at(self.below(columns.into()) as u32, self.below(rows))
    }
}

/// Every row, some selections and what is searched are the same.
#[track_caller]
fn same(twin: &Twin, rows: &HeldRows, numbers: &mut Numbers, case: &str) {
    assert_eq!(rows.len(), twin.total(), "{case}");
    let columns = rows.columns();
    let read: Vec<_> = (0..rows.len()).map(|y| twin.row(y)).collect();
    let patterns = Patterns::compile(&[r"^word ".into()]).unwrap();
    let (mut searched, mut commands) = (Vec::new(), Vec::new());
    let mut texts = Vec::new();
    let visit = &mut |text: &[u8], cells: &[SnapshotCell], _| {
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
        let each = |runs: &[ColumnStyleRun]| -> Vec<Style> {
            runs.iter().flat_map(|run| run.columns.clone().map(|_| run.style)).collect()
        };
        let differs = each(&rows.styles(y)).into_iter().zip(each(&theirs.styles)).enumerate().find(|(_, (a, b))| a != b);
        assert_eq!(differs, None, "{case}, row {y}");
        for (x, width) in (0..).zip(&theirs.widths) {
            let moved = |right| match (*width, right) {
                (0, true) if x + 1 < columns => x + 1,
                (0, _) => x - 1,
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
                SnapshotCellRange { start: at(left, start.y), end: at(right, end.y) }
            } else {
                SnapshotCellRange { start, end }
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
            let twin = Twin::new(columns, 11, &numbers.output(150, columns));
            let mut rows = twin.held(columns);
            same(&twin, &rows, &mut numbers, &format!("{seed}: as it came"));
            for step in 0..8 {
                let (columns, height) = (2 + numbers.below(120) as u16, 2 + numbers.below(40) as u16);
                let texts: Vec<_> = (0..40)
                    .map(|_| numbers.cell(rows.columns(), rows.len()))
                    .filter(|cell| rows.row(cell.y).unwrap().columns.contains(&cell.x))
                    .collect();
                let mut theirs = texts.clone();
                twin.resize(columns, height, &mut theirs);
                let now = rows.rewrapped(u32::from(columns), twin.total() as usize);
                for (was, theirs) in texts.iter().zip(theirs) {
                    let ours = now.carried(&rows, *was).unwrap();
                    assert!(twin.agrees(ours, theirs), "{seed}: {step}, {columns} columns: {was:?}, {ours:?}, {theirs:?}");
                }
                same(&twin, &now, &mut numbers, &format!("{seed}: {step}, {columns} columns, {height} rows"));
                rows = now;
            }
        }
    });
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
        Self::new(&colors, std::iter::once(Ok(page))).unwrap().rewrapped(columns.into(), cells)
    }
}

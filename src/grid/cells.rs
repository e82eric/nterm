//! A page of npicker's cells as the rows a grid draws. Its colors are already
//! resolved, and what is marked in it, the cursor and the selection among
//! it, is in the cells' own colors.
use super::lines::{Color, Colors, Cursor, CursorShape, Line, Page, Prompt, Span, Style, Text, Underline};
use egui::Color32;
use nfm_egui::{GridPage, PreviewCell};
use std::collections::HashMap;

/// The rows of `page`, whose own cursor is none.
///
/// Every row is at the text size: a grid has one size of cell.
pub(crate) fn rows(page: &GridPage) -> Page {
    let columns = page.columns.clamp(1, usize::from(u16::MAX));
    let rows = page.rows.min(usize::from(u16::MAX));
    let mut styles = Styles::default();
    let lines: Vec<Line> = page
        .cells
        .chunks(page.columns.max(1))
        .take(rows)
        .map(|cells| line(&cells[..columns.min(cells.len())], page.background, &mut styles))
        .collect();
    if page.cells.iter().skip(page.leading).step_by(page.columns.max(1)).take(rows).any(|first| first.scale > 1.0) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| crate::error_log::warning("page", "Larger text is drawn at the usual size", "A page has rows larger than its text"));
    }
    Page {
        columns: columns as u16,
        rows: rows as u16,
        lines,
        styles: styles.list,
        links: Vec::new(),
        // No cell has a color of the palette.
        colors: Colors { foreground: rgb(page.foreground), background: rgb(page.background), palette: [[0; 3]; 256] },
        cursor: Cursor { at: None, shape: CursorShape::Block, visible: false, blinking: false, password_input: false, color: None },
    }
}

/// The styles of a page, each of them once.
#[derive(Default)]
struct Styles {
    list: Vec<Style>,
    places: HashMap<Style, u16>,
}

impl Styles {
    /// What a span has for `style`: one more than its place in the list.
    fn place(&mut self, style: Style) -> u16 {
        if style == Style::default() {
            return 0;
        }
        // One past the most there can be is drawn as none.
        let next = u16::try_from(self.list.len() + 1).unwrap_or(0);
        if next == 0 {
            return self.places.get(&style).copied().unwrap_or(0);
        }
        *self.places.entry(style).or_insert_with(|| {
            self.list.push(style);
            next
        })
    }
}

fn line(cells: &[PreviewCell], background: Color32, styles: &mut Styles) -> Line {
    // Cells at the end that nothing shows in are left out.
    let end = cells.iter().rposition(|cell| !is_empty(cell, background)).map_or(0, |last| last + 1);
    let mut spans: Vec<Span> = Vec::new();
    let mut x = 0;
    while x < end {
        let cell = &cells[x];
        let style = styles.place(style(cell, background));
        x += 1;
        if cell.text.is_empty() {
            // The rest of a character that is not on the page, or that a
            // label was written over.
            push(&mut spans, style, Text::Blank(1));
            continue;
        }
        // How many cells it takes is npicker's to say, and is never worked
        // out from the text. But a label is written over the first cell of a
        // wide character and leaves the second as it was: one byte is
        // never wide.
        let rest = match cell.text.len() {
            1 => 0,
            _ => cells[x..].iter().take_while(|cell| cell.text.is_empty()).count(),
        };
        x += rest;
        let wide = rest > 0;
        let text = cell.text.clone();
        let text = match (text.chars().count(), wide) {
            (1, false) => Text::Narrow(text),
            (1, true) => Text::Wide(text),
            _ => Text::Cluster { text, cells: if wide { 2 } else { 1 } },
        };
        push(&mut spans, style, text);
        // Ghostty has no character of more than two cells.
        if rest > 1 {
            push(&mut spans, style, Text::Blank(rest as u16 - 1));
        }
    }
    Line { spans, wraps: false, prompt: Prompt::None, input_column: None }
}

/// Add `text` to the last span if it is of the same kind and style.
fn push(spans: &mut Vec<Span>, style: u16, text: Text) {
    if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
        match (&mut last.text, &text) {
            (Text::Narrow(last), Text::Narrow(more)) | (Text::Wide(last), Text::Wide(more)) => return last.push_str(more),
            (Text::Blank(cells), Text::Blank(more)) => return *cells += more,
            _ => {}
        }
    }
    spans.push(Span { style, link: 0, text });
}

/// Whether a cell looks as one that nothing was printed in.
fn is_empty(cell: &PreviewCell, background: Color32) -> bool {
    matches!(cell.text.as_str(), "" | " ")
        && !cell.inverse
        && (cell.invisible || !(cell.underline || cell.strikethrough))
        && behind(cell, background) == Color::Default
}

fn style(cell: &PreviewCell, background: Color32) -> Style {
    let flags = [
        (cell.bold, Style::BOLD),
        (cell.italic, Style::ITALIC),
        (cell.faint, Style::FAINT),
        (cell.inverse, Style::INVERSE),
        (cell.invisible, Style::INVISIBLE),
        (cell.strikethrough, Style::STRIKETHROUGH),
    ];
    let under = background.blend(cell.background);
    let over = |color: Color32| Color::Rgb(rgb(under.blend(color)));
    Style {
        foreground: over(cell.foreground),
        background: behind(cell, background),
        underline_color: if cell.underline { over(cell.underline_color) } else { Color::Default },
        underline: if cell.underline { Underline::Single } else { Underline::None },
        flags: flags.iter().filter(|(on, _)| *on).fold(0, |flags, (_, flag)| flags | flag),
    }
}

/// What is behind a cell, or the default where that is the page itself.
fn behind(cell: &PreviewCell, background: Color32) -> Color {
    match background.blend(cell.background) {
        color if color == background => Color::Default,
        color => Color::Rgb(rgb(color)),
    }
}

fn rgb(color: Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const PAGE: Color32 = Color32::from_rgb(10, 20, 30);
    const INK: Color32 = Color32::from_rgb(200, 210, 220);
    const RED: Color32 = Color32::from_rgb(255, 0, 0);

    /// The cells of `text`, each character of which takes one, and those in
    /// `wide` two. `~` is the rest of a character that is not there.
    fn cells(text: &str, wide: &str) -> Vec<PreviewCell> {
        let cell = |text: &str| PreviewCell { text: text.into(), foreground: INK, ..Default::default() };
        text.chars()
            .flat_map(|c| match c {
                '~' => vec![cell("")],
                c if wide.contains(c) => vec![cell(&c.to_string()), cell("")],
                c => vec![cell(&c.to_string())],
            })
            .collect()
    }

    fn page(columns: usize, cells: Vec<PreviewCell>) -> GridPage {
        GridPage { columns, rows: cells.len().div_ceil(columns), cells, background: PAGE, foreground: INK, ..Default::default() }
    }

    /// The row that `cells` alone make, and the page's styles.
    fn row(cells: Vec<PreviewCell>) -> (Vec<Text>, Vec<Style>) {
        let page = rows(&page(cells.len(), cells));
        let [line] = &page.lines[..] else { panic!("{:?}", page.lines) };
        let styles = line.spans.iter().map(|span| page.style(span).copied().unwrap_or_default());
        (line.spans.iter().map(|span| span.text.clone()).collect(), styles.collect())
    }

    fn texts(cells: Vec<PreviewCell>) -> Vec<Text> {
        row(cells).0
    }

    /// How the only span of a row of `cell` alone is drawn.
    fn drawn(cell: PreviewCell) -> Style {
        let (_, styles) = row(vec![cell]);
        assert_eq!(styles.len(), 1);
        styles[0]
    }

    fn narrow(text: &str) -> Text {
        Text::Narrow(text.into())
    }

    fn wide(text: &str) -> Text {
        Text::Wide(text.into())
    }

    fn cluster(text: &str, cells: u8) -> Text {
        Text::Cluster { text: text.into(), cells }
    }

    #[test]
    fn text_keeps_its_cells_and_loses_the_blanks_after_it() {
        assert_eq!(texts(cells("a b   ", "")), [narrow("a b")]);
        assert_eq!(texts(cells("  - a", "")), [narrow("  - a")]);
        assert_eq!(texts(cells("a猫b犬狐 ", "猫犬狐")), [narrow("a"), wide("猫"), narrow("b"), wide("犬狐")]);
        // The last character of a row is as wide as any.
        assert_eq!(texts(cells("a猫", "猫")), [narrow("a"), wide("猫")]);
        let page = rows(&page(4, cells("ab          cd  ", "")));
        assert_eq!((page.columns, page.rows, page.cursor.at), (4, 4, None));
        let spans: Vec<usize> = page.lines.iter().map(|line| line.spans.len()).collect();
        assert_eq!(spans, [1, 0, 0, 1]);
        assert_eq!(page.styles.len(), 1);
    }

    #[test]
    fn a_character_of_several_codepoints_is_one() {
        let mut row = cells("xe y", "");
        row[1].text = "e\u{301}".into();
        assert_eq!(texts(row), [narrow("x"), cluster("e\u{301}", 1), narrow(" y")]);
        let family = "👨\u{200d}👩\u{200d}👧";
        let mut row = cells("👨y", "👨");
        row[0].text = family.into();
        assert_eq!(texts(row), [cluster(family, 2), narrow("y")]);
    }

    #[test]
    fn a_character_of_more_than_two_cells_goes_as_two_and_blanks() {
        // Unicode gives a three-em dash three cells, and npicker adds up
        // those of what is one character to a reader.
        assert_eq!(texts(cells("a⸻~~b", "")), [narrow("a"), wide("⸻"), Text::Blank(1), narrow("b")]);
        let mut row = cells("क~~~b", "");
        row[0].text = "क्षक".into();
        assert_eq!(texts(row), [cluster("क्षक", 2), Text::Blank(2), narrow("b")]);
    }

    #[test]
    fn part_of_a_wide_character_leaves_the_rest_of_the_row_where_it_is() {
        // Its first cell is left of the page, which was moved sideways.
        assert_eq!(texts(cells("~ab", "")), [Text::Blank(1), narrow("ab")]);
        // Its second is right of it: what fits is drawn, as npicker does.
        let mut row = cells("a猫", "猫");
        row.pop();
        assert_eq!(texts(row), [narrow("a猫")]);
        // A label is written over its first, or over both.
        let mut row = cells("猫a", "猫");
        row[0].text = "S".into();
        assert_eq!(texts(row.clone()), [narrow("S"), Text::Blank(1), narrow("a")]);
        row[1].text = "D".into();
        assert_eq!(texts(row), [narrow("SDa")]);
    }

    #[test]
    fn colors_are_the_cells_own_and_the_pages_own_is_the_default() {
        let cell = |background| PreviewCell { text: "a".into(), foreground: INK, background, ..Default::default() };
        let ink = Color::Rgb([200, 210, 220]);
        for background in [Color32::TRANSPARENT, PAGE] {
            let style = drawn(cell(background));
            assert_eq!((style.foreground, style.background), (ink, Color::Default));
        }
        assert_eq!(drawn(cell(RED)).background, Color::Rgb([255, 0, 0]));
        // One that lets some of the page through is mixed with it, as egui
        // mixes them.
        let half = RED.gamma_multiply(0.5);
        let mixed = PAGE.blend(half);
        assert_eq!(drawn(cell(half)).background, Color::Rgb([mixed.r(), mixed.g(), mixed.b()]));
        assert!((130..=136).contains(&mixed.r()) && (9..=11).contains(&mixed.g()));
        let faded = PreviewCell { foreground: Color32::WHITE.gamma_multiply(0.5), ..cell(Color32::BLACK) };
        let Color::Rgb([r, ..]) = drawn(faded).foreground else { panic!() };
        assert!((126..=129).contains(&r));
    }

    #[test]
    fn a_cell_keeps_how_it_is_drawn() {
        let plain = PreviewCell { text: "a".into(), foreground: INK, underline_color: RED, ..Default::default() };
        // The color of a line that is not there makes no other style.
        assert_eq!(drawn(plain.clone()).underline_color, Color::Default);
        let underlined = drawn(PreviewCell { underline: true, ..plain.clone() });
        assert_eq!((underlined.underline, underlined.underline_color), (Underline::Single, Color::Rgb([255, 0, 0])));
        for (cell, flag) in [
            (PreviewCell { bold: true, ..plain.clone() }, Style::BOLD),
            (PreviewCell { italic: true, ..plain.clone() }, Style::ITALIC),
            (PreviewCell { faint: true, ..plain.clone() }, Style::FAINT),
            (PreviewCell { inverse: true, ..plain.clone() }, Style::INVERSE),
            (PreviewCell { invisible: true, ..plain.clone() }, Style::INVISIBLE),
            (PreviewCell { strikethrough: true, ..plain.clone() }, Style::STRIKETHROUGH),
        ] {
            assert_eq!(drawn(cell), Style { flags: flag, ..drawn(plain.clone()) });
        }
    }

    #[test]
    fn blanks_that_something_shows_in_are_kept() {
        let blank = PreviewCell { text: " ".into(), foreground: INK, ..Default::default() };
        let kept = |cell: PreviewCell| !row(vec![cell]).0.is_empty();
        assert!(!kept(blank.clone()) && !kept(PreviewCell { background: PAGE, ..blank.clone() }));
        assert!(!kept(PreviewCell { underline: true, invisible: true, ..blank.clone() }));
        assert!(kept(PreviewCell { background: RED, ..blank.clone() }));
        assert!(kept(PreviewCell { inverse: true, ..blank.clone() }));
        assert!(kept(PreviewCell { underline: true, ..blank.clone() }));
        assert!(kept(PreviewCell { strikethrough: true, ..blank.clone() }));
        // Such as the cursor past the end of a line.
        let mut line = cells("ab    ", "");
        line[4].background = RED;
        let (texts, styles) = row(line);
        assert_eq!(texts, [narrow("ab  "), narrow(" ")]);
        assert_eq!(styles[1].background, Color::Rgb([255, 0, 0]));
    }

    #[test]
    fn a_page_has_the_rows_of_its_pane_and_no_more() {
        let mut short = page(3, cells("abcdef", ""));
        short.rows = 5;
        let shown = rows(&short);
        assert_eq!((shown.rows, shown.lines.len()), (5, 2));
        short.rows = 1;
        assert_eq!(rows(&short).lines.len(), 1);
        // Larger rows are rows like any others.
        short.rows = 2;
        short.cells[3].scale = 2.0;
        assert_eq!(rows(&short).lines[1].spans[0].text, narrow("def"));
        assert!(rows(&GridPage::default()).lines.is_empty());
    }

    /// Keeps the page it is given, and draws none of it.
    #[derive(Default)]
    struct Kept(std::cell::RefCell<Option<Arc<GridPage>>>);
    impl nfm_egui::PagePainter for Kept {
        fn paint(&self, _: &egui::Context, _: egui::Rect, page: Arc<GridPage>) -> Option<nfm_egui::PaintedPage> {
            *self.0.borrow_mut() = Some(page.clone());
            Some(nfm_egui::PaintedPage { shape: egui::Shape::Noop, page })
        }
    }

    /// The rows of a markdown page, as npicker gives them to its host.
    #[test]
    fn a_document_has_its_text_where_npicker_puts_it() {
        let mut writer = nfm_markdown::DocumentWriter::default();
        let theme = nfm_markdown::Theme { heading_scales: Vec::new(), heading_space: 0.0, ..Default::default() };
        writer.markdown("# 標題 one\n\n- a list item that goes on\n- **bold** 猫\n\n> quoted 犬 text that goes on\n", &theme);
        let output = nfm_egui::OutputWriter::new();
        output.publish(writer.finish());
        let config = nfm_egui::OutputConfig { from_start: true, ..Default::default() };
        let mut pane = nfm_egui::Output::new("cells", config, output);
        let kept = std::rc::Rc::new(Kept::default());
        pane.set_page_painter(Some(kept.clone()));
        let appearance = nfm_egui::Appearance::default();
        let width = 16.0 * appearance.typography.cell_width + 0.1;
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 300.0));
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let frame = ctx.run_ui(egui::RawInput::default(), |ui| pane.paint_in(ui, rect, &appearance, false, false));
            frame.drop_without_applying_deltas();
        }
        let page = kept.0.borrow().clone().unwrap();
        let shown = rows(&page);
        assert_eq!(shown.columns, 16);
        let text = |line: &Line| -> String {
            line.spans
                .iter()
                .map(|span| match &span.text {
                    Text::Narrow(text) | Text::Wide(text) => text.clone(),
                    Text::Cluster { text, .. } => text.clone(),
                    Text::Blank(cells) => " ".repeat(*cells as usize),
                    Text::Filler => panic!("npicker has none"),
                })
                .collect()
        };
        let lines: Vec<String> = shown.lines.iter().map(|line| text(line).trim_end().to_owned()).collect();
        assert_eq!(
            lines,
            ["標題 one", "• a list item", "  that goes on", "• bold 猫", "│", "│ quoted 犬", "│ text that", "│ goes on", ""],
        );
        // Every span starts in the column of the cells it was made of.
        for (line, cells) in shown.lines.iter().zip(page.cells.chunks(page.columns)) {
            let mut x = 0;
            for span in &line.spans {
                let (first, cells_taken) = match &span.text {
                    Text::Narrow(text) => (text.chars().next().unwrap().to_string(), text.chars().count()),
                    Text::Wide(text) => (text.chars().next().unwrap().to_string(), 2 * text.chars().count()),
                    Text::Cluster { text, cells } => (text.clone(), usize::from(*cells)),
                    Text::Blank(cells) => (String::new(), usize::from(*cells)),
                    Text::Filler => panic!("npicker has none"),
                };
                assert!(first.is_empty() || cells[x].text == first, "{x} {:?} {first:?}", cells[x].text);
                x += cells_taken;
            }
            assert!(x <= page.columns);
        }
        let bold = shown.lines[3].spans.iter().find(|span| text(&Line { spans: vec![(*span).clone()], ..Default::default() }) == "bold");
        assert!(shown.style(bold.unwrap()).unwrap().flags & Style::BOLD != 0);
    }
}

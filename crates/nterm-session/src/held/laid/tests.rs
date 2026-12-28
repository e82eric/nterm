use super::*;
use crate::lines::document::Paragraph;
use crate::lines::{Color, Line as Shown, Text};
use nfm_copy_mode::copy_mode::{CellPosition, CellRange, Top};

const COLORS: Colors = Colors { foreground: [255; 3], background: [0; 3], palette: [[0; 3]; 256] };
/// Half as wide as it is high.
const CELL_SIZE: [u32; 2] = [10, 20];

fn text(style: u16, text: &str) -> Span {
    Span { style, link: 0, text: Text::Narrow(text.into()) }
}

fn paragraph(said: &str) -> Paragraph {
    Paragraph { spans: vec![text(0, said)], words: true, ..Paragraph::default() }
}

fn laid(paragraphs: Vec<Paragraph>, columns: u16) -> HeldRows {
    let styles = vec![Style { foreground: Color::Palette(1), ..Style::default() }, Style { background: Color::Palette(2), ..Style::default() }];
    HeldRows::laid_out(&Document { paragraphs, styles }, &COLORS, columns, CELL_SIZE)
}

/// The rows as copy mode reads them.
fn rows(rows: &HeldRows) -> Vec<String> {
    (0..rows.len()).map(|y| rows.row(y).unwrap().text).collect()
}

/// A line as it is drawn.
fn drawn(line: &Shown) -> String {
    line.spans.iter().map(|span| match &span.text {
        Text::Narrow(text) | Text::Wide(text) | Text::Cluster { text, .. } => text.clone(),
        Text::Blank(cells) => ".".repeat((*cells).into()),
        Text::Filler => "_".into(),
    }).collect()
}

fn range(from: [u64; 2], to: [u64; 2]) -> CellRange {
    let cell = |[x, y]: [u64; 2]| CellPosition { x: x as u32, y };
    CellRange { start: cell(from), end: cell(to) }
}

#[test]
fn a_line_wraps_between_words_if_it_is_to() {
    let said = "one two  three fourfourfourfour";
    let of = |words, columns| rows(&laid(vec![Paragraph { words, ..paragraph(said) }], columns));
    assert_eq!(of(true, 9), ["one two  ", "three ", "fourfourf", "ourfour"]);
    // The spaces that a row ends with have no room in it.
    assert_eq!(of(true, 7), ["one two  ", "three ", "fourfou", "rfourfo", "ur"]);
    assert_eq!(of(false, 9), ["one two  ", "three fou", "rfourfour", "four"]);
    let laid = laid(vec![paragraph(said)], 7);
    assert_eq!(laid.row(0).unwrap().columns, [0, 1, 2, 3, 4, 5, 6, 6, 6]);
    assert!(laid.page(0, 5).check().is_ok());
    // It is one line, whatever is selected of it.
    assert_eq!(laid.text(range([0, 0], [6, 4]), false, false).unwrap(), said);
    assert_eq!(laid.text(range([4, 0], [6, 1]), false, false).unwrap(), "two  three ");
}

#[test]
fn what_a_line_hangs_under_is_drawn_and_not_read() {
    let quote = Paragraph { spans: vec![text(1, "| "), text(0, "a quote of some words")], hang: vec![text(1, "| ")], ..paragraph("") };
    let laid = laid(vec![quote], 12);
    assert_eq!(rows(&laid), ["| a quote of ", "some words"]);
    let page = laid.page(0, 2);
    assert_eq!(page.lines.iter().map(drawn).collect::<Vec<_>>(), ["| a quote of", "| some words"]);
    assert_eq!(laid.row(1).unwrap().columns[..3], [2, 3, 4]);
    assert_eq!(laid.text(range([0, 1], [5, 1]), false, false).unwrap(), "some");
    assert_eq!(laid.text(range([2, 0], [1, 1]), false, false).unwrap(), "a quote of ");
    assert_eq!(laid.styles(1), [(0..2, page.styles[0]), (2..12, Style::default())]);
    // A cell stays with its letter at another width.
    let narrow = laid.rewrapped(10);
    assert_eq!(rows(&narrow), ["| a quote ", "of some ", "words"]);
    assert_eq!(narrow.carried(&laid, CellPosition { x: 7, y: 1 }), Some(CellPosition { x: 2, y: 2 }));
    assert_eq!(laid.carried(&narrow, CellPosition { x: 9, y: 1 }), Some(CellPosition { x: 6, y: 1 }));
    // There is no room for both.
    assert_eq!(rows(&laid.rewrapped(9))[1..], ["of some ", "words"]);
    assert_eq!(laid.rewrapped(9).row(1).unwrap().columns[0], 0);
}

#[test]
fn a_heading_has_fewer_cells_and_room_under_it() {
    let title = Paragraph { size: 150, space: 50, rule: Some([1, 2, 3]), ..paragraph("a long title") };
    let page = laid(vec![title, paragraph("text")], 12);
    assert_eq!(rows(&page), ["a long ", "title", "text"]);
    let forms: Vec<_> = page.page(0, 6).lines.iter().map(|line| line.form).collect();
    let form = Form { height: 150, size: 150, ..Form::default() };
    assert_eq!(forms, [Some(form), Some(Form { height: 200, rule: Some([1, 2, 3]), ..form }), None]);
    // Its last cell is where its text can be.
    assert_eq!(page.resolve(CellPosition { x: 11, y: 0 }, false), Some(CellPosition { x: 7, y: 0 }));
    assert_eq!(page.resolve(CellPosition { x: 11, y: 2 }, false), Some(CellPosition { x: 11, y: 2 }));
}

#[test]
fn a_figure_is_a_line_as_high_as_it_is() {
    let figure = |size| Paragraph { figure: Some(Drawing { number: 7, size }), ..Paragraph::default() };
    let held = laid(vec![paragraph("above"), figure([200.0, 90.0]), paragraph("under")], 40);
    assert_eq!(rows(&held), ["above", "", "under"]);
    let page = held.page(0, 10);
    // It is 20 cells wide and four and a half high, and takes five.
    let form = Form { height: 500, figure: Some(Figure { number: 7, column: 0, size: [2000, 450], frame: None }), ..Form::default() };
    assert_eq!(page.lines[1].form, Some(form));
    assert_eq!(page.tops().take(3).collect::<Vec<_>>(), [0, 100, 600]);
    assert_eq!(held.text(range([0, 0], [4, 2]), false, false).unwrap(), "above\n\nunder");
    // With less room it is lower.
    assert_eq!(held.rewrapped(10).page(0, 10).lines[1].form.unwrap().height, 300);
    // The view starts in it, and has what is in it alone.
    let page = held.page(Top { row: 1, into: 3 }, 4);
    assert_eq!((page.above, page.lines.len(), page.rows), (3, 2, 4));
    assert!(page.check().is_ok());
}

#[test]
fn the_cells_after_a_line_are_filled() {
    let code = Paragraph { spans: vec![text(2, "let x;")], fill: 2, words: false, ..paragraph("") };
    let page = laid(vec![code], 10).page(0, 3);
    assert_eq!(drawn(&page.lines[0]), "let x;....");
    assert!(page.lines[0].spans.iter().all(|span| span.style == 1));
}

#[test]
fn a_part_has_the_rows_after_a_figure_too() {
    let figure = Paragraph { figure: Some(Drawing { number: 7, size: [200.0, 900.0] }), ..Paragraph::default() };
    let held = laid(vec![paragraph("one"), figure, paragraph("two"), paragraph("three")], 40);
    let part = held.around(2, 1).rows().unwrap();
    assert_eq!(rows(&part), ["", "two", "three"]);
}

#[test]
fn a_page_without_text_has_a_row() {
    for page in [laid(Vec::new(), 10), laid(vec![paragraph("")], 10)] {
        for page in [page.rewrapped(5), page.resized(7, 3, 4), page] {
            let view = page.view(Top::default(), 4);
            assert_eq!((page.len(), view.visible(), view.last_top()), (1, 0..1, Top::default()));
            assert_eq!(page.heights(), Some(&Heights::new([100])));
        }
    }
}

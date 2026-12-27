//! What is around the cells, and the pixels that are left over.
use super::{Screen, Stage};

/// Every row of a color of its own, to the last column.
const ROWS: &str = "\x1b[41mtop\x1b[K\r\n\x1b[42mmiddle\x1b[K\r\n\x1b[44mbottom\x1b[K\x1b[0m";

pub(super) fn screens() -> Vec<Screen> {
    let small = |text: &str| Stage::of(text).cells(12, 3);
    let mut screens = Vec::new();
    screens.extend([
        small(ROWS).named("rows"),
        small("\x1b[41mshort\x1b[0m\r\n\r\n\x1b[44mshort").named("rows that end before the edge"),
        small("\x1b[41mr\x1b[42m\x1b[K\r\n\x1b[43m \x1b[45m\x1b[K\x1b[1;12H\x1b[46m \r\n\r\x1b[47m \x1b[44m\x1b[K").named("other corners"),
        small("\x1b[7mtop         \x1b[0m\r\n\r\n\x1b[31m████████████\x1b[0m").named("swapped colors and blocks"),
        small(&format!("\x1b]133;A\x07{ROWS}")).named("a prompt at the top"),
    ]);
    screens.push(
        Stage { spare: [0, 0], ..small(ROWS) }
            .named("no pixels left over")
            .then("one", |stage| Stage { spare: [1, 1], ..stage })
            .then("almost a cell", |stage| Stage { spare: [6, 18], ..stage }),
    );
    let pane = |columns, rows| move |stage: Stage| Stage { pane: Some([columns, rows]), ..stage };
    let page = |columns, rows| move |stage: Stage| Stage { pane: None, ..stage.cells(columns, rows) };
    screens.push(
        small(ROWS)
            .named("a pane of another size than its page")
            .then("larger", pane(19, 6))
            .then("its page as well", page(19, 6))
            .then("smaller", pane(9, 2))
            .then("its page too", page(9, 2))
            .then("wider and lower", pane(14, 1)),
    );
    let new = Stage { blank: true, ..small(ROWS) }.settings("background = #203050");
    screens.push(new.named("a new pane").then("its shell's first page", |stage| Stage { blank: false, ..stage }));
    screens.extend([
        small("ÅW\x1b[3m//\x1b[0m\u{f115}\x1b[1;11H\x1b[3mfW\x1b[3;1H\u{1f600}j\x1b[4mg").named("text that reaches into the padding"),
        small(ROWS)
            .named("a top row that changes")
            .then("to a default background", |stage| stage.print("\x1b[1;5H\x1b[0m \x1b[2K"))
            .then("to a color", |stage| stage.print("\x1b[1;1H\x1b[45m\x1b[K"))
            .then("and the last as well", |stage| stage.print("\x1b[3;1H\x1b[0m\x1b[K")),
    ]);
    screens
}

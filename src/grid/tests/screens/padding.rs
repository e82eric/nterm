//! What is around the cells: whether the backgrounds at the edges go on into
//! it, and the pixels that are left over.
use super::{Screen, Stage};

const EXTEND: &str = "window-padding-color = extend";
const ALWAYS: &str = "window-padding-color = extend-always";
/// Every row of a color of its own, to the last column.
const ROWS: &str = "\x1b[41mtop\x1b[K\r\n\x1b[42mmiddle\x1b[K\r\n\x1b[44mbottom\x1b[K\x1b[0m";

pub(super) fn screens() -> Vec<Screen> {
    let small = |text: &str| Stage::of(text).cells(12, 3);
    let mut screens = Vec::new();
    for (name, settings) in [("not extended", ""), ("extended", EXTEND), ("always extended", ALWAYS)] {
        let of = |text: &str| small(text).settings(settings);
        screens.extend([
            of(ROWS).named(format!("{name}: rows")),
            of("\x1b[41mshort\x1b[0m\r\n\r\n\x1b[44mshort").named(format!("{name}: rows that end before the edge")),
            of("\x1b[41mr\x1b[42m\x1b[K\r\n\x1b[43m \x1b[45m\x1b[K\x1b[1;12H\x1b[46m \r\n\r\x1b[47m \x1b[44m\x1b[K").named(format!("{name}: other corners")),
            of("\x1b[7mtop         \x1b[0m\r\n\r\n\x1b[31m████████████\x1b[0m").named(format!("{name}: swapped colors and blocks")),
            of(&format!("\x1b]133;A\x07{ROWS}")).named(format!("{name}: a prompt at the top")),
            of(&ROWS.replace("\x1b[44m", "\x1b]133;A\x07\x1b[44m")).named(format!("{name}: a prompt at the bottom")),
            of("\x1b[41m\x1b[K a \u{e0b0}\r\n\r\n\x1b[44m\x1b[K b \u{e0b2}").named(format!("{name}: powerline")),
            of("\x1b[41mred \x1b[48;2;40;44;52mown\x1b[41m\x1b[K\r\n\x1b[42m\x1b[K\r\n\x1b[41m\x1b[K").named(format!("{name}: the screen's own background")),
            of("中中中中中中\r\n\r\n\x1b[41m中中中中中中\x1b[0m").named(format!("{name}: wide characters")),
        ]);
    }
    let sized = |settings: &str, spare: [u32; 2]| Stage { spare, ..small(ROWS).settings(settings) };
    for (name, settings) in [
        ("to the right and below", EXTEND.to_owned()),
        ("on both sides", format!("{EXTEND}\nwindow-padding-balance = true")),
        ("equal", format!("{EXTEND}\nwindow-padding-balance = equal")),
    ] {
        screens.push(
            sized(&settings, [0, 0])
                .named(format!("no pixels left over, {name}"))
                .then("one", |stage| Stage { spare: [1, 1], ..stage })
                .then("almost a cell", |stage| Stage { spare: [6, 18], ..stage }),
        );
    }
    let pane = |columns, rows| move |stage: Stage| Stage { pane: Some([columns, rows]), ..stage };
    let page = |columns, rows| move |stage: Stage| Stage { pane: None, ..stage.cells(columns, rows) };
    for (name, settings) in [
        ("not extended", String::new()),
        ("extended", EXTEND.to_owned()),
        ("always extended", ALWAYS.to_owned()),
        ("on both sides", format!("{EXTEND}\nwindow-padding-balance = true")),
    ] {
        screens.push(
            small(ROWS)
                .settings(&settings)
                .named(format!("a pane of another size than its page, {name}"))
                .then("larger", pane(19, 6))
                .then("its page as well", page(19, 6))
                .then("smaller", pane(9, 2))
                .then("its page too", page(9, 2))
                .then("wider and lower", pane(14, 1)),
        );
        let new = Stage { blank: true, ..small(ROWS) }.settings(&format!("{settings}\nbackground = #203050\nbackground-opacity = 0.8"));
        screens.push(new.named(format!("a new pane, {name}")).then("its shell's first page", |stage| Stage { blank: false, ..stage }));
    }
    screens.extend([
        small(ROWS).settings(&format!("{EXTEND}\nwindow-padding-x = 0\nwindow-padding-y = 0")).named("no padding"),
        small(ROWS).settings(&format!("{EXTEND}\nwindow-padding-x = 20,3\nwindow-padding-y = 1,17")).named("padding of four widths"),
        small("\x1b[41mtop\x1b[K\r\n\x1b[0mmiddle\r\n\x1b[44mbottom\x1b[K").settings(&format!("{ALWAYS}\nbackground-opacity = 0.5")).named("see-through and extended"),
        small("ÅW\x1b[3m//\x1b[0m\u{f115}\x1b[1;11H\x1b[3mfW\x1b[3;1H\u{1f600}j\x1b[4mg").named("text that reaches into the padding"),
        small(ROWS)
            .settings(EXTEND)
            .named("a top row that changes")
            .then("to a default background", |stage| stage.print("\x1b[1;5H\x1b[0m \x1b[2K"))
            .then("to a color", |stage| stage.print("\x1b[1;1H\x1b[45m\x1b[K"))
            .then("and the last as well", |stage| stage.print("\x1b[3;1H\x1b[0m\x1b[K")),
    ]);
    screens
}

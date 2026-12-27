//! One picture after the other, where a renderer that keeps something of the
//! last can go wrong.
use super::pictures::shot;
use super::sizes::MIXED;
use super::{Screen, Stage};
use std::fmt::Write as _;

/// Rows with a number and a color of their own.
fn numbered(rows: std::ops::Range<usize>) -> String {
    rows.map(|i| format!("\r\n\x1b[0;38;5;{};48;5;{}m{i} => row {i}\x1b[0m", 1 + i % 14, 232 + i % 24)).collect()
}

/// So many characters that no one has a glyph of before.
fn new_glyphs(from: u32, rows: u32, columns: u32) -> String {
    let mut out = String::from("\x1b[H");
    for y in 0..rows {
        out.extend((0..columns / 2).filter_map(|x| char::from_u32(from + y * columns / 2 + x)));
        write!(out, "\x1b[{};1H", y + 2).unwrap();
    }
    out
}

pub(super) fn screens() -> Vec<Screen> {
    let tall = || Stage::of(numbered(1..11)).cells(30, 10);
    vec![
        tall()
            .named("a row that changes")
            .then("a letter", |stage| stage.print("\x1b[4;3HX"))
            .then("its color", |stage| stage.print("\x1b[4;1H\x1b[31mred\x1b[0m"))
            .then("cleared", |stage| stage.print("\x1b[4;1H\x1b[2K"))
            .then("the last", |stage| stage.print("\x1b[10;1H\x1b[2Klast"))
            .then("two at once", |stage| stage.print("\x1b[1;1Hone\x1b[7;1Hseven")),
        tall()
            .named("rows that move")
            .then("up by one", |stage| stage.print("\x1b[10;1H\r\nnew"))
            .then("up by four", |stage| stage.print(numbered(20..24)))
            .then("down in the middle", |stage| stage.print("\x1b[3;8r\x1b[3;1H\x1bM\x1b[r"))
            .then("one is taken out", |stage| stage.print("\x1b[5;1H\x1b[M"))
            .then("one is put in", |stage| stage.print("\x1b[2;1H\x1b[L"))
            .then("all are gone", |stage| stage.print("\x1b[2J")),
        tall().named("the other screen").then("there", |stage| stage.print("\x1b[?1049h\x1b[Hother")).then_again("and back", |stage| stage.print("\x1b[?1049l")),
        Stage::of("same\r\nsame\r\nother\r\nsame").named("rows that are alike").then("moved", |stage| stage.print("\x1b[1;1H\x1b[M")),
        Stage::of(MIXED)
            .named("another size")
            .then("wider", |stage| stage.cells(60, 5))
            .then("higher", |stage| stage.cells(60, 9))
            .then("narrower", |stage| stage.cells(20, 9))
            .then("lower", |stage| stage.cells(20, 2))
            .then("a pixel more", |stage| Stage { spare: [4, 8], ..stage })
            .then_again("as before", |stage| Stage { spare: [3, 7], ..stage.cells(40, 5) }),
        Stage::of(MIXED)
            .settings("window-padding-color = extend\nwindow-padding-balance = true")
            .named("another size with the padding extended")
            .then("a pixel more", |stage| Stage { spare: [4, 8], ..stage })
            .then("a row more", |stage| stage.cells(40, 6)),
        Stage::of(MIXED)
            .named("another scale")
            .then("1.5", |stage| stage.scale(1.5))
            .then("2", |stage| stage.scale(2.0))
            .then_again("back", |stage| stage.scale(1.0)),
        Stage::of(MIXED)
            .named("another font")
            .then("larger", |stage| stage.settings("font-size = 20"))
            .then("of another family", |stage| stage.settings("font-family = Consolas"))
            .then_again("back", |stage| stage.settings("")),
        Stage::of(MIXED)
            .named("another theme")
            .then("light", |stage| stage.print("\x1b]10;#222222\x1b\\\x1b]11;#fafafa\x1b\\\x1b]4;1;#cc0000;4;#0000cc\x1b\\"))
            .then("a color that nothing has", |stage| stage.print("\x1b]4;1;#cc0001\x1b\\"))
            .then_again("back", |stage| stage.print("\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\")),
        Stage::of("a => b\r\nc => d\x1b[?25h\x1b[2 q")
            .named("a cursor that moves")
            .then("along its row", |stage| stage.print("\x1b[2;3H"))
            .then("to another", |stage| stage.print("\x1b[1;4H"))
            .then("away", |stage| stage.print("\x1b[?25l"))
            .then("where text is typed", |stage| stage.print("\x1b[1;7H\x1b[?25hmore")),
        Stage::of("few")
            .cells(80, 20)
            .named("more glyphs than the texture has room for")
            .then("400 more", |stage| stage.print(new_glyphs(0x4e00, 10, 80)))
            .then("800 others", |stage| stage.print(new_glyphs(0x5e00, 20, 80)))
            .then("800 at twice the size", |stage| stage.scale(2.0).print(new_glyphs(0x6e00, 20, 80)))
            .then("emoji", |stage| stage.print(new_glyphs(0x1f300, 19, 80)))
            .then("few again", |stage| stage.print("\x1b[2J\x1b[Hfew")),
        Stage { pictures: vec![shot(1, [80, 50], [2, 1])], ..tall() }
            .named("a picture that moves with its rows")
            .then("up", |stage| Stage { pictures: vec![shot(1, [80, 50], [2, 0])], ..stage.print("\x1b[10;1H\r\nnew") })
            .then("another size", |stage| stage.cells(20, 6)),
        tall()
            .print("\x1b[?25h\x1b[2 q")
            .named("everything at once")
            .then("size, colors and text", |stage| stage.cells(50, 7).print("\x1b]11;#303000\x1b\\\x1b[3;3H=>\x1b[H"))
            .then("scale and focus", |stage| Stage { focused: false, ..stage.scale(1.25) }),
    ]
}

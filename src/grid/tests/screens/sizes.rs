//! The same at every scale, and screens of unusual sizes.
use super::{Screen, Stage};

/// Something of everything.
pub(super) const MIXED: &str = concat!(
    "Text => 中文 \u{1f600} e\u{301} \x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m\r\n",
    "┌─┬─┐ ░▒▓█▌ ⣿⡇ \u{e0b0}\u{e0b2} \u{f115} \r\n",
    "└─┴─┘ \x1b[4mline\x1b[0m \x1b[4:3mcurl\x1b[0m \x1b[4:4mdots\x1b[0m \x1b[4:5mdash\x1b[0m \x1b[4:2mtwo\x1b[0m\r\n",
    "\x1b[41mred\x1b[0m \x1b[7mswap\x1b[0m \x1b[9mstruck\x1b[0m \x1b[53mover\x1b[0m\x1b[?25h\x1b[2 q"
);

pub(super) fn screens() -> Vec<Screen> {
    let mut screens = Vec::new();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
        screens.push(Stage::of(MIXED).scale(scale).named(format!("scale {scale}")));
    }
    for size in ["6", "9.5", "13", "18", "27", "40"] {
        screens.push(Stage::of(MIXED).settings(&format!("font-size = {size}")).named(format!("font of {size}")));
    }
    for (name, family) in [("Consolas", "Consolas"), ("Cascadia Code", "Cascadia Code"), ("Courier New", "Courier New")] {
        screens.push(Stage::of(MIXED).settings(&format!("font-family = {family}")).named(format!("font {name}")));
    }
    screens.extend([
        Stage::of(MIXED).settings("font-size = 11").scale(1.25).named("font of 11 at 1.25"),
        Stage::of(MIXED).settings("adjust-cell-height = 30%\nadjust-cell-width = 2").named("cells larger than the font's"),
        Stage::of("a\r\nb中c").cells(1, 5).named("one column"),
        Stage::of("one row => 中\x1b[4:3mg").cells(40, 1).named("one row"),
        Stage::of("x").cells(1, 1).named("one cell").then("in color", |stage| stage.print("\r\x1b[41mx")),
        Stage::of(format!("{}\x1b[2;1H\x1b[44m\x1b[K\x1b[2;390H=> end", "0123456789".repeat(40))).cells(400, 2).named("very wide"),
        Stage::of((0..100).map(|i| format!("\r\n\x1b[38;5;{i}m{i}")).collect::<String>()).cells(6, 100).named("very high"),
    ]);
    screens
}

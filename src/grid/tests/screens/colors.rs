//! Which color each cell and its text has.
use super::{Screen, Stage};
use std::fmt::Write as _;

pub(super) fn screens() -> Vec<Screen> {
    let mut sixteen = String::new();
    for color in 0..16 {
        write!(sixteen, "\x1b[38;5;{color}mW\x1b[0;48;5;{color}m \x1b[0m").unwrap();
    }
    let mut every = String::new();
    for color in 0..256 {
        write!(every, "\x1b[48;5;{color}m{}", if color % 64 == 63 { " \x1b[0m\r\n" } else { " " }).unwrap();
    }
    let mut shades = String::new();
    for i in 0..40 {
        write!(shades, "\x1b[38;2;{};{};255m\x1b[48;2;{};0;{}mX", i * 6, 255 - i * 6, 255 - i * 6, i * 6).unwrap();
    }
    let on = |settings: &str| {
        Stage::of("\x1b[1;31mbold \x1b[22mred\x1b[0m \x1b[90;100mgrey\x1b[0m \x1b[30mblack\x1b[0m\r\n\x1b[38;2;40;44;52mnearly\x1b[0m \x1b[1mbold\x1b[0m \x1b[44m─█\u{e0b0}中\x1b[0m\r\n\x1b[7minverse\x1b[0m \x1b[2mfaint\x1b[0m \u{1f600}")
            .settings(settings)
    };
    // The colors that a program gives the whole screen.
    let theme = "\x1b]10;#ffeecc\x1b\\\x1b]11;#204060\x1b\\\x1b]4;1;#00ff88;4;#880044\x1b\\";
    vec![
        Stage::of("plain text").named("default colors"),
        Stage::of(sixteen).named("the first sixteen"),
        Stage::of(every).cells(64, 5).named("the palette"),
        Stage::of(shades).named("rgb"),
        Stage::of("\x1b[41mred\x1b[K\r\n\x1b[0m\x1b[44m\x1b[2K\x1b[0mmiddle\r\n\x1b[42m\x1b[10X").named("backgrounds of blank cells"),
        Stage::of("\x1b[31;41mhidden\x1b[0m \x1b[38;5;1;48;2;204;102;102mnearly\x1b[0m").named("text on its own color"),
        Stage::of("\x1b[7m a \x1b[31m b \x1b[42m c \x1b[0m \x1b[7m   \x1b[0m").named("swapped colors"),
        Stage::of("a \x1b[31mred\x1b[0m \x1b[44mblue\x1b[0m \x1b[7mswapped\x1b[0m")
            .named("the whole screen swapped")
            .then("with ?5h", |stage| stage.print("\x1b[?5h"))
            .then_again("and back", |stage| stage.print("\x1b[?5l")),
        Stage::of("a \x1b[31mred\x1b[0m \x1b[44mblue\x1b[0m █ \x1b[7minverse")
            .named("other colors for the screen")
            .then("all of them", move |stage| stage.print(theme))
            .then("one more", |stage| stage.print("\x1b]4;1;#ffffff\x1b\\"))
            .then_again("none", |stage| stage.print("\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\")),
        Stage::of("\x1b[48;2;40;44;52mthe screen's own\x1b[0m\x1b[48;2;41;44;52m nearly").named("a background as the screen's"),
        Stage::of("\x1b[1;30mb\x1b[1;34mb\x1b[1;37mb\x1b[1;97mb\x1b[1;38;5;1mb\x1b[1;38;2;200;0;0mb\x1b[0;1mb").named("bold in colors"),
        on("").named("settings: none"),
        on("bold-color = bright").named("settings: bold as bright"),
        on("bold-color = #ff00ff").named("settings: a color for bold"),
        on("minimum-contrast = 3").named("settings: some contrast"),
        on("minimum-contrast = 21").named("settings: the most contrast"),
        on("faint-opacity = 0.2").named("settings: fainter"),
        on("background-opacity = 0.6").named("settings: see-through"),
        on("background-opacity = 0.6\nbackground-opacity-cells = true").named("settings: see-through cells"),
        on("alpha-blending = linear").named("settings: linear blending"),
        on("alpha-blending = native").named("settings: native blending"),
        on("alpha-blending = native\nminimum-contrast = 3\nbackground-opacity = 0.6").named("settings: all of these"),
        on("foreground = #222222\nbackground = #ffffff").named("settings: dark on light"),
        on("foreground = #ebdbb2\nbackground = #282828\npalette = 1=#cc241d\npalette = 4=#458588\npalette = 0=#282828").named("settings: other colors"),
    ]
}

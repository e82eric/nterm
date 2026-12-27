//! How text is written: weight, slant, lines and the rest.
use super::text::select;
use super::{Screen, Stage};

/// Every way to underline (SGR 4:n), but for none.
pub(super) const UNDERLINES: [(u8, &str); 5] = [(1, "single"), (2, "double"), (3, "curly"), (4, "dotted"), (5, "dashed")];

/// Long enough to have a pattern in it, with letters that go under the line.
const WORD: &str = "gypq Typography";

pub(super) fn screens() -> Vec<Screen> {
    let styled = |sgr: &str| Stage::of(format!("plain \x1b[{sgr}mgyp fox => 中\x1b[0m plain"));
    let mut screens: Vec<Screen> = [
        ("bold", "1"),
        ("italic", "3"),
        ("bold italic", "1;3"),
        ("faint", "2"),
        ("inverse", "7"),
        ("invisible", "8"),
        ("struck through", "9"),
        ("overlined", "53"),
        ("bold and faint", "1;2"),
        ("inverse and faint", "7;2"),
        ("inverse and invisible", "7;8"),
        ("struck through, overlined and underlined", "4;9;53"),
        ("everything but invisible", "1;2;3;7;9;53;4:3;58;5;1"),
    ]
    .into_iter()
    .map(|(name, sgr)| styled(sgr).named(name))
    .collect();
    // Which is not drawn, so that it looks as plain text does.
    screens.push(Stage::of("a word").named("blinking").then_again("said to", |stage| stage.print("\r\x1b[5ma word\x1b[0m")));
    screens.push(Stage::of("a \x1b[4;8munderlined\x1b[0m b").named("invisible with an underline"));
    for (kind, name) in UNDERLINES {
        screens.push(Stage::of(format!("\x1b[4:{kind}m{WORD}\x1b[0m")).named(format!("{name} underline")));
        screens.push(Stage::of(format!("\x1b[4:{kind};58;2;255;80;0m{WORD}\x1b[0m \x1b[4:{kind};58;5;4m{WORD}")).named(format!("{name} underline of its own color")));
        screens.push(Stage::of(format!("\x1b[4:{kind}m中文 a中 \u{1f600}\x1b[0m")).named(format!("{name} underline under wide characters")));
        screens.push(Stage::of(format!("\x1b[4:{kind};31mfaint \x1b[2mfaint\x1b[22;7m inverse \x1b[0m")).named(format!("{name} underline, faint and inverse")));
    }
    for settings in [
        "selection-background = #335577\nselection-foreground = #ffee00",
        "selection-background = cell-foreground\nselection-foreground = cell-background",
        "selection-background = cell-background\nselection-foreground = cell-foreground",
        "selection-foreground = #ff8800",
    ] {
        // With colors, without, and both swapped.
        let text = "a \x1b[31;44mred\x1b[7mred\x1b[0m \x1b[32mgreen\x1b[7mgreen\x1b[0m \x1b[7mswap\x1b[0m plain █ \x1b[43m  \x1b[0m";
        screens.push(Stage::of(text).settings(settings).by_hand(select(1, 34)).named(format!("selected, {}", settings.replace('\n', ", "))));
    }
    screens.extend([
        Stage::of("\x1b[4m   \x1b[0m \x1b[9m   \x1b[0m \x1b[53m   \x1b[0m").named("lines with no text"),
        Stage::of("\x1b[4m\x1b[K\x1b[0m\r\n\x1b[4m\x1b[5X\x1b[0m").named("cells cleared while underlined"),
        Stage::of("\x1b[9m中文 \u{1f600} => W\u{301}\x1b[0m\r\n\x1b[53m中文 \u{1f600} => W\u{301}").named("lines across wide characters"),
        Stage::of("\x1b[1m┌─┐\x1b[0;3m┌─┐\x1b[0;2m┌─┐\x1b[0;4m┌─┐").named("boxes that are bold, italic, faint and underlined"),
        Stage::of("\x1b[2;31;44mfaint on blue\x1b[0m \x1b[2;4:3mline\x1b[0m \x1b[2;9mline\x1b[0m \x1b[2m\u{1f600}").named("faint with colors"),
        Stage::of("\x1b[1m\u{1f600}中\u{e0b0}\x1b[0m\x1b[3m\u{1f600}中\u{e0b0}").named("bold and italic of other fonts"),
        Stage::of("a\x1b[3mfff\x1b[0ma\x1b[3mjjj\x1b[0m\r\n\x1b[3mW\x1b[0m│\x1b[1;3mf\x1b[0m│").named("italic that leans into its neighbors"),
        Stage::of("\x1b[1mb\x1b[3mb\x1b[22mb\x1b[4mb\x1b[23mb\x1b[24mb\x1b[9mb\x1b[29mb").named("a style for each letter"),
        Stage::of("\x1b[31mred\x1b[0m \x1b[7minverse\x1b[0m plain")
            .by_hand(select(1, 8))
            .named("selected")
            .then("a wide character by half", |stage| stage.print("\r中文").by_hand(select(1, 2)))
            .then("with an underline", |stage| stage.print("\r\x1b[4;58;5;2munderlined\x1b[0m").by_hand(select(3, 12))),
    ]);
    screens
}

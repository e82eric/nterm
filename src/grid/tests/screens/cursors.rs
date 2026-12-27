//! The cursor, and text that is composed at it.
use super::{Screen, Stage};

/// Every way to ask for one (DECSCUSR) that does not blink.
const SHAPES: [(u8, &str); 3] = [(2, "block"), (4, "underline"), (6, "bar")];

/// A cursor of this shape, at a column of the first row.
fn at(shape: u8, column: usize, text: &str) -> Stage {
    Stage::of(format!("{text}\x1b[?25h\x1b[{shape} q\x1b[1;{column}H"))
}

pub(super) fn screens() -> Vec<Screen> {
    let unfocused = |stage: Stage| Stage { focused: false, ..stage };
    let mut screens = Vec::new();
    for (shape, name) in SHAPES {
        screens.push(at(shape, 3, "word").named(format!("{name} on a letter")));
        screens.push(at(shape, 7, "word").named(format!("{name} on nothing")));
        screens.push(at(shape, 1, "中文").named(format!("{name} on a wide character")).then_again("on its second cell", |stage| stage.print("\x1b[1;2H")));
        screens.push(at(shape, 3, "a => b").named(format!("{name} on a ligature")).then("on its second cell", |stage| stage.print("\x1b[1;4H")));
        screens.push(at(shape, 1, "👩‍🚀e\u{301}").named(format!("{name} on an emoji")).then("on a letter with a mark", |stage| stage.print("\x1b[1;3H")));
        screens.push(
            at(shape, 1, "")
                .cells(6, 3)
                .named(format!("{name} at the edges"))
                .then("right", |stage| stage.print("\x1b[1;6H"))
                .then("bottom right", |stage| stage.print("\x1b[3;6H"))
                .then("bottom left", |stage| stage.print("\x1b[3;1H")),
        );
        screens.push(
            at(shape, 2, "\x1b[31mred\x1b[0m")
                .print("\x1b]12;#00ff00\x1b\\")
                .named(format!("{name} with a color of its own"))
                .then("none", |stage| stage.print("\x1b]112\x1b\\")),
        );
        screens.push(
            at(shape - 1, 2, "word")
                .named(format!("{name} that blinks"))
                .then("away", |stage| Stage { blink_visible: false, ..stage })
                .then_again("seen again", |stage| Stage { blink_visible: true, ..stage }),
        );
        screens.push(at(shape, 2, "\x1b[4;9;53mlines\x1b[0m").named(format!("{name} on lines")));
        screens.push(at(shape, 2, "┼┼┼ ███").named(format!("{name} on a box")).then("on a full block", |stage| stage.print("\x1b[1;6H")));
        screens.push(at(shape, 1, "\u{f115} a").named(format!("{name} on a symbol")).then("on its second cell", |stage| stage.print("\x1b[1;2H")));
    }
    let password = |stage: Stage| Stage { password_input: true, ..stage };
    screens.extend([
        unfocused(at(2, 3, "word"))
            .named("without focus")
            .then("hidden", |stage| stage.print("\x1b[?25l"))
            .then_again("hidden, with focus", |stage| Stage { focused: true, ..stage })
            .then_again("without focus, away in its blinking", |stage| Stage { focused: false, blink_visible: false, ..stage.print("\x1b[?25h\x1b[1 q") }),
        unfocused(at(2, 1, "中文")).named("without focus on a wide character"),
        unfocused(at(2, 2, "\x1b[31mred").print("\x1b]12;#00ff00\x1b\\")).named("without focus with a color of its own"),
        password(at(2, 3, "word")).named("password input").then_again("without focus", unfocused).then_again("hidden", |stage| stage.print("\x1b[?25l")),
        password(at(2, 1, "中")).named("password input on a wide character"),
        password(at(2, 2, "a").print("\x1b]12;#00ff00\x1b\\")).named("password input with a color"),
        at(2, 2, "\x1b[7minverse\x1b[0m").named("block on swapped colors"),
        at(2, 2, "\x1b[41mred\x1b[0m").named("block on a background"),
        at(2, 2, "\x1b[8minvisible\x1b[0m").named("block on invisible text"),
        at(2, 3, "word").by_hand(super::text::select(1, 3)).named("block on a selection"),
        at(2, 3, "word").by_hand(|page| page.cursor.shape = crate::grid::lines::CursorShape::HollowBlock).named("hollow block that was asked for"),
        at(2, 3, "word").by_hand(|page| page.cursor.at = None).named("out of view"),
    ]);
    for settings in [
        "cursor-color = cell-foreground\ncursor-text = cell-background",
        "cursor-color = #ff8800\ncursor-text = #0000ff",
        "cursor-opacity = 0.4",
        "minimum-contrast = 5\nalpha-blending = native",
    ] {
        let name = format!("settings: {}", settings.replace('\n', ", "));
        screens.push(at(2, 2, "\x1b[31;44mred\x1b[0m\x1b[7;32mgreen").settings(settings).named(name).then("on swapped colors", |stage| stage.print("\x1b[1;5H")));
    }
    // It cannot be seen on anything.
    screens.push(at(2, 2, "\x1b[31;44mred\x1b[0m\x1b[7;32mgreen").settings("cursor-color = cell-background").named("a cursor of the color it is on").then("elsewhere", |stage| stage.print("\x1b[1;5H")));
    let compose = |text: &'static str| move |stage: Stage| Stage { composed: text.into(), ..stage };
    screens.extend([
        at(2, 3, "a word => b")
            .named("composed text")
            .then("one letter", compose("k"))
            .then("wide", compose("中文"))
            .then("over a ligature", compose("にほんご"))
            .then_again("done", compose("")),
        compose("中")(at(2, 3, "a word"))
            .named("composed text while a program prints")
            .then("below", |stage| stage.print("\x1b7\r\nprinted\r\nmore\x1b8"))
            .then("in its row", |stage| stage.print("\x1b7\x1b[1;9H=>\x1b8"))
            .then("so that it moves", |stage| stage.print("\x1b[5;1H\r\n\x1b[2;5H")),
        compose("中文字")(at(2, 39, "word")).named("composed text at the last column"),
        compose("中文字符日本語")(at(2, 3, "")).cells(8, 2).named("composed text wider than the row"),
        compose("中")(at(2, 2, "中文")).named("composed text on half of a wide character"),
        compose("x")(at(2, 1, "\x1b[31;44mred")).named("composed text on colors"),
    ]);
    screens
}

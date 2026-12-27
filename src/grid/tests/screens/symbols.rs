//! What Ghostty draws itself, so that it joins, and symbols of its font for
//! them, which are fitted to their cells.
use super::{Screen, Stage};

/// These characters, 32 to a row with a space between them, or none so that
/// each has its neighbor.
fn table(ranges: &[std::ops::RangeInclusive<u32>], apart: bool) -> Stage {
    const ACROSS: usize = 32;
    let characters: Vec<char> = ranges.iter().cloned().flatten().filter_map(char::from_u32).collect();
    let rows: Vec<String> = characters
        .chunks(ACROSS)
        .map(|row| row.iter().map(|c| if apart { format!("{c} ") } else { c.to_string() }).collect())
        .collect();
    let columns = if apart { 2 * ACROSS } else { ACROSS };
    Stage::of(rows.join("\r\n")).cells(columns as u32, rows.len() as u32)
}

pub(super) fn screens() -> Vec<Screen> {
    let mut screens = vec![
        Stage::of("┌─┬─┐ ╭─╮\r\n│ │ │ │ │\r\n├─┼─┤ ╰─╯\r\n└─┴─┘").named("light boxes"),
        Stage::of("┏━┳━┓ ╔═╦═╗\r\n┃ ┃ ┃ ║ ║ ║\r\n┣━╋━┫ ╠═╬═╣\r\n┗━┻━┛ ╚═╩═╝").named("heavy and double boxes"),
        Stage::of("┍━┑┎─┒╒═╕╓─╖\r\n┝━┥┠─┨╞═╡╟─╢\r\n┕━┙┖─┚╘═╛╙─╜").named("boxes of two weights"),
        Stage::of("┄┅┆┇┈┉┊┋╌╍╎╏\r\n╱╲╳╱╲╳\r\n╲╱╲╱╳╳\r\n╴╵╶╷╸╹╺╻╼╽╾╿").named("dashes and diagonals"),
        Stage::of("█▉▊▋▌▍▎▏ ▁▂▃▄▅▆▇█\r\n▀▄▀▄▐▌▐▌ ▖▗▘▙▚▛▜▝▞▟\r\n▔▕████\r\n    ████").named("blocks"),
        Stage::of("░░▒▒▓▓██\r\n░░▒▒▓▓██\r\n\x1b[31;44m░▒▓█\x1b[0m").named("shades"),
        // Its color goes behind it, as it covers its cell.
        Stage::of("\x1b[31m██\x1b[32;44m██\x1b[7m██\x1b[0m").named("a block that covers"),
        Stage::of("⣿⣿⠿⠛⠉⠁⢸⡇ ⠀⡀⣀⣄⣤⣦⣶⣾\r\n⣿⣿⡇⢸⠒⠤⣉⠶").named("braille"),
        Stage::of("🬀🬁🬂🬃🬞🬭🬹🬻 🬼🬽🬾🬿🭀🭇🭈\r\n🭐🭑🭒🭦🭧🭨🭩🭪🭫🭬🭭🭮🭯\r\n🭰🭱🭲🭳🭴🭵🭶🭷🭸🭹🭺🭻").named("legacy computing"),
        Stage::of("\u{e0b0}\u{e0b1}\u{e0b2}\u{e0b3}\u{e0b4}\u{e0b5}\u{e0b6}\u{e0b7} \u{e0b8}\u{e0ba}\u{e0bc}\u{e0be} \u{e0c0}\u{e0d2}\u{e0d4}\r\n\u{e0a0} \u{e0a1} \u{e0a2} \u{e0a3}").named("powerline"),
        Stage::of("\x1b[30;44m a \x1b[34;42m\u{e0b0}\x1b[30m b \x1b[32;41m\u{e0b0}\x1b[0;31m\u{e0b0}\x1b[0m\r\n\x1b[34m\u{e0b6}\x1b[30;44mc\x1b[0;34m\u{e0b4}\x1b[0m").named("powerline prompt"),
        Stage::of("─中─│a│█x█\r\n━e\u{301}━┃é┃▐W▌").named("boxes beside text"),
        Stage::of("─\x1b[31m─\x1b[1m─\x1b[3m─\x1b[0m\x1b[4m─\x1b[0m\r\n│\x1b[7m│\x1b[0m\x1b[2m│\x1b[0m\x1b[9m│").named("boxes with styles"),
        Stage::of("▲△▴▶▷▼◀◆◇○●◉◯◢◣◤◥").named("geometric shapes"),
        Stage::of("← ↑ → ↓ ↔ ⇒ ⟶ ➜ ➤\r\n←↑→↓↔⇒⟶➜➤\r\n✓ ✔ ✗ ✘ ★ ☆ ☐ ☑ ☒\r\n①②③ Ⓐⓑ ⏎ ⌘ ⌥ ⎇").named("symbols"),
        // Such a symbol takes the next cell as well where that is empty.
        Stage::of("\u{f115} a\r\n\u{f115}a\r\n\u{f115}\u{f115} \u{f115}\r\n\u{f115}").named("symbols beyond their cell").then("a letter in it", |stage| {
            stage.print("\x1b[1;2Hx")
        }),
        Stage::of("\x1b[3C\u{f115}").cells(4, 1).named("a symbol at the last column"),
        Stage::of("\u{f015} \u{f07b} \u{f121} \u{f17c} \u{f1d3}\r\n\u{e702} \u{e70f} \u{e7a8} \u{e718}\r\n\u{f0219} \u{f0954} \u{f02a2}\r\n\u{ea60} \u{eb00} \u{ec00}").named("symbols of the font for them"),
        Stage::of("\x1b[31;44m\u{f115} \x1b[42m\u{f115}\x1b[1m\u{f115}\x1b[0m \x1b[7m\u{f115} \x1b[0m\x1b[4m\u{f115} ").named("symbols with styles"),
        Stage::of("\u{f115}\u{2002}a \u{2502}\u{f115} \u{e0b0}\u{f115} x").named("symbols after others"),
    ];
    // Each as it is alone, and joined to its neighbors in turn. Of the two
    // blocks for legacy computing those that Ghostty draws: a font is looked for
    // for each of the others, which takes long.
    let tables: [(&str, &[std::ops::RangeInclusive<u32>]); 7] = [
        ("every box", &[0x2500..=0x257f]),
        ("every block", &[0x2580..=0x259f]),
        ("every braille", &[0x2800..=0x28ff]),
        ("every legacy computing symbol", &[0x1fb00..=0x1fbaf, 0x1fbbd..=0x1fbbf, 0x1fbce..=0x1fbef]),
        ("every powerline symbol", &[0xe0b0..=0xe0d7]),
        ("every branch symbol", &[0xf5d0..=0xf60d]),
        (
            "every one of the supplement",
            &[0x1cc1b..=0x1cc1e, 0x1cc21..=0x1cc3f, 0x1cd00..=0x1cde5, 0x1ce00..=0x1ce01, 0x1ce0b..=0x1ce0c, 0x1ce16..=0x1ce19, 0x1ce51..=0x1ceaf],
        ),
    ];
    for (name, ranges) in tables {
        screens.push(table(ranges, true).named(format!("{name}, apart")));
        screens.push(table(ranges, false).named(format!("{name}, joined")));
    }
    screens
}

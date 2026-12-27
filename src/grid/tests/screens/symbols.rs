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

/// One icon for each way that Ghostty has to fit them, the first there is: see
/// nerd_font_tables.zig.
const ICONS: &[std::ops::RangeInclusive<u32>] = &[
    0x23fb..=0x23fb, 0x2630..=0x2630, 0x276c..=0x276c, 0x276e..=0x276e, 0x2770..=0x2770, 0xe0a0..=0xe0a0, 0xe0b0..=0xe0bb, 0xe0c0..=0xe0c7,
    0xe0cc..=0xe0ce, 0xe0d2..=0xe0d2, 0xe0d4..=0xe0d4, 0xe0d6..=0xe0d7, 0xe300..=0xe33c, 0xe33e..=0xe341, 0xe344..=0xe345, 0xe347..=0xe347,
    0xe349..=0xe349, 0xe34c..=0xe34d, 0xe34f..=0xe34f, 0xe351..=0xe354, 0xe357..=0xe357, 0xe35a..=0xe35b, 0xe360..=0xe360, 0xe362..=0xe364,
    0xe366..=0xe366, 0xe369..=0xe369, 0xe36b..=0xe37b, 0xe37d..=0xe380, 0xe38e..=0xe38e, 0xe392..=0xe392, 0xe395..=0xe3a2, 0xe3a4..=0xe3a4,
    0xe3aa..=0xe3b0, 0xe3c1..=0xe3c2, 0xea61..=0xea61, 0xea7d..=0xea7d, 0xea99..=0xea9e, 0xeaa2..=0xeaa2, 0xeab4..=0xeab7, 0xead4..=0xead4,
    0xead6..=0xead6, 0xeb43..=0xeb43, 0xeb6e..=0xeb70, 0xeb8a..=0xeb8a, 0xeb9a..=0xeb9a, 0xebd5..=0xebd6, 0xec07..=0xec07, 0xec0b..=0xec0c,
    0xee00..=0xee02, 0xee06..=0xee0b, 0xf005..=0xf005, 0xf026..=0xf026, 0xf02b..=0xf02b, 0xf031..=0xf031, 0xf035..=0xf035, 0xf044..=0xf044,
    0xf046..=0xf046, 0xf048..=0xf049, 0xf04b..=0xf04c, 0xf04f..=0xf04f, 0xf052..=0xf052, 0xf060..=0xf060, 0xf063..=0xf063, 0xf077..=0xf078,
    0xf07e..=0xf07e, 0xf089..=0xf089, 0xf0a4..=0xf0a4, 0xf0d7..=0xf0da, 0xf0dc..=0xf0de, 0xf100..=0xf100, 0xf102..=0xf103, 0xf106..=0xf106,
    0xf130..=0xf130, 0xf141..=0xf141, 0xf156..=0xf157, 0xf159..=0xf159, 0xf175..=0xf175, 0xf177..=0xf177, 0xf182..=0xf182, 0xf221..=0xf222,
    0xf229..=0xf229, 0xf22b..=0xf22b, 0xf255..=0xf255, 0xf257..=0xf258, 0xf25b..=0xf25b, 0xf416..=0xf416, 0xf424..=0xf424, 0xf431..=0xf434,
    0xf438..=0xf438, 0xf43e..=0xf43e, 0xf443..=0xf444, 0xf44a..=0xf44b, 0xf45c..=0xf45c, 0xf460..=0xf461, 0xf467..=0xf467, 0xf46c..=0xf46c,
    0xf470..=0xf470, 0xf476..=0xf476, 0xf47a..=0xf47b, 0xf47d..=0xf47e, 0xf48b..=0xf48b, 0xf493..=0xf493, 0xf49a..=0xf49a, 0xf4ef..=0xf4f1,
];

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
    let tables: [(&str, &[std::ops::RangeInclusive<u32>]); 9] = [
        ("every box", &[0x2500..=0x257f]),
        ("every block", &[0x2580..=0x259f]),
        ("every braille", &[0x2800..=0x28ff]),
        ("every legacy computing symbol", &[0x1fb00..=0x1fbaf, 0x1fbbd..=0x1fbbf, 0x1fbce..=0x1fbef]),
        ("every powerline symbol", &[0xe0b0..=0xe0d7]),
        ("every branch symbol", &[0xf5d0..=0xf60d]),
        ("an icon for each way to fit them", ICONS),
        ("icons for files and of programs", &[0xe5fa..=0xe6b7, 0xe700..=0xe71f, 0xf300..=0xf31f]),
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

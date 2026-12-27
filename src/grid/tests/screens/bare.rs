//! Pages of npicker's: they have no padding and nothing is seen through them,
//! whatever is configured, and past their last cell is the background.
use super::sizes::MIXED;
use super::{Screen, Stage};
use crate::grid::lines::{Page, Span, Text};

const CONFIGURED: &str = "window-padding-color = extend-always\nwindow-padding-balance = true\nbackground-opacity = 0.5";

/// The first row is of these alone, which no terminal has so.
fn row(texts: &'static [(u16, &str, u16)]) -> impl Fn(&mut Page) {
    move |page| {
        page.lines[0].spans = texts
            .iter()
            .map(|&(style, text, cells)| {
                let text = match (text, cells) {
                    ("", cells) => Text::Blank(cells),
                    (text, 1) => Text::Narrow(text.into()),
                    (text, _) => Text::Wide(text.into()),
                };
                Span { style, link: 0, text }
            })
            .collect();
    }
}

pub(super) fn screens() -> Vec<Screen> {
    let bare = |text: &str| Stage { bare: true, ..Stage::of(text) };
    // The second row gives the page its two styles: red behind, and swapped.
    let by_hand = |texts| bare("\r\n\x1b[41mred\x1b[0m\x1b[7mswap").cells(8, 2).by_hand(row(texts));
    vec![
        bare(MIXED).named("plain"),
        bare(MIXED).settings(CONFIGURED).named("with settings for panes"),
        bare(MIXED).scale(1.5).named("at a scale"),
        bare("\x1b[41mred\x1b[K\r\n\x1b[42mgreen\x1b[K\r\n\x1b[44mblue\x1b[K")
            .cells(12, 3)
            .settings(CONFIGURED)
            .named("colors at the edges")
            .then("almost a cell more", |stage| Stage { spare: [9, 20], ..stage })
            .then("none", |stage| Stage { spare: [0, 0], ..stage })
            .then("of another size", |stage| stage.cells(20, 4)),
        by_hand(&[(0, "abcdefg", 1), (0, "猫", 1)]).named("half of a wide character at the edge"),
        by_hand(&[(0, "ab", 1), (0, "猫", 1), (0, "cd", 1)]).named("half of a wide character before others"),
        by_hand(&[(0, "猫", 2), (1, "Q", 1), (1, "", 1), (0, "猫", 2)]).named("a label over half of a wide character"),
        by_hand(&[(1, "⸻", 2), (1, "", 1), (2, "", 2), (0, "a", 1)]).named("blanks after a character of three cells"),
    ]
}

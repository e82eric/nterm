//! Characters, and how the font puts them together.
use super::{Screen, Stage};
use crate::grid::lines::Page;

/// Select these cells of the first row.
fn select(first: u16, last: u16) -> impl Fn(&mut Page) {
    move |page| page.lines[0].selected = Some([first, last])
}

pub(super) fn screens() -> Vec<Screen> {
    vec![
        Stage::of("The quick brown fox jumps over the lazy\r\ndog 0123456789 !\"#$%&'()*+,-./:;<=>?@\r\n[\\]^_`{|}~").named("ascii"),
        Stage::of("a => b").named("ligature").then("the cursor in it", |stage| stage.print("\x1b[1;4H")),
        Stage::of("=> => =>").by_hand(select(1, 4)).named("ligatures with a selection"),
    ]
}

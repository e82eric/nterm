//! Links that are underlined as the mouse is on them.
use super::{Screen, Stage, native::LinkCells};

fn on(cells: &'static [(u16, u16, u16)]) -> impl FnOnce(Stage) -> Stage {
    move |stage| Stage { links: cells.iter().map(|&(y, first, last)| LinkCells { y, first, last }).collect(), ..stage }
}

pub(super) fn screens() -> Vec<Screen> {
    vec![
        on(&[(0, 4, 22)])(Stage::of("see https://example.org there")).named("a link").then("no longer", on(&[])).then("a part of it", on(&[(0, 4, 8)])),
        on(&[(0, 30, 39), (1, 0, 9)])(Stage::of(format!("{:30}https://example.org/", "see"))).named("a link of two rows"),
        // One that has a line has another then.
        on(&[(0, 0, 25)])(Stage::of("\x1b[4msingle\x1b[4:2m double\x1b[4:3m curly\x1b[0m none")).named("a link with underlines"),
        on(&[(0, 0, 14)])(Stage::of("\x1b[31mred \x1b[7mswap\x1b[0;2m faint \x1b[4:3;58;5;2mown")).named("a link of many colors"),
        on(&[(0, 0, 9)])(Stage::of("中文 \u{1f600} => a")).named("a link of wide characters"),
        on(&[(0, 0, 9)])(Stage::of("a \x1b[8mhid\x1b[0m den\x1b[?25h\x1b[2 q\x1b[1;2H")).named("a link under the cursor"),
        on(&[(0, 0, 39), (4, 39, 39)])(Stage::of("a")).named("a link of blank cells"),
        on(&[(0, 0, 3)])(Stage::of("link other")).named("from a link to another").then("the other", on(&[(0, 5, 9)])).then("both", on(&[(0, 0, 3), (0, 5, 9)])),
        on(&[(0, 0, 3)])(Stage::of("link\r\nmore")).named("a link while text changes").then("below", |stage| stage.print(" text")).then("in it", |stage| stage.print("\x1b[1;2HX")),
    ]
}

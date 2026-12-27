//! What Ghostty draws itself, and symbols of a font for symbols.
use super::{Screen, Stage};

pub(super) fn screens() -> Vec<Screen> {
    vec![Stage::of("┌─┬─┐ ╭─╮\r\n│ │ │ │ │\r\n├─┼─┤ ╰─╯\r\n└─┴─┘").named("light boxes")]
}

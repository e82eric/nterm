//! A held copy of a terminal as the window reads it.
use nfm_egui::styled_document::{ColumnStyleRun, Style};
pub(crate) use nterm_session::held::HeldRows;
use nterm_session::lines::{self, Color, Colors, Underline};
use std::sync::Arc;

/// A held copy, to read.
#[derive(Clone)]
pub(crate) struct Held {
    pub(crate) generation: u64,
    pub(crate) rows: Arc<HeldRows>,
}

/// The styles of all cells of row `y`, as a preview has them.
pub(crate) fn styles(rows: &HeldRows, y: u64) -> Vec<ColumnStyleRun> {
    let run = |(columns, style)| ColumnStyleRun { columns, style: resolved(&style, rows.colors()) };
    rows.styles(y).into_iter().map(run).collect()
}

/// `style` as a preview has it. Its background is only one of its own: the
/// default one is the preview's.
fn resolved(style: &lines::Style, colors: &Colors) -> Style {
    let color = |color| {
        let [r, g, b] = match color {
            Color::Default => return None,
            Color::Palette(index) => colors.palette[usize::from(index)],
            Color::Rgb(rgb) => rgb,
        };
        Some(egui::Color32::from_rgb(r, g, b))
    };
    let [r, g, b] = colors.foreground;
    let flags = [
        lines::Style::BOLD,
        lines::Style::ITALIC,
        lines::Style::STRIKETHROUGH,
        lines::Style::INVERSE,
        lines::Style::INVISIBLE,
        lines::Style::FAINT,
    ];
    Style {
        foreground: color(style.foreground).or(Some(egui::Color32::from_rgb(r, g, b))),
        background: color(style.background),
        underline_color: color(style.underline_color),
        flags: flags.iter().zip(0..).map(|(flag, bit)| u8::from(style.flags & flag != 0) << bit).sum(),
        underline: style.underline != Underline::None,
    }
}

#[cfg(test)]
pub(crate) mod tests;

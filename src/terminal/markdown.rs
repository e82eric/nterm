//! A markdown page in a web pane's place: laid out and drawn by nterm, in
//! the terminal's font and colors, and read with copy mode's keys. Its text
//! is drawn as a terminal's is, by a grid (`crate::grid`), and by npicker,
//! which draws what is not text, where that cannot be done. Nothing
//! of it runs, so it is shown whichever machine it is from, and on any
//! system. See `super::web` for the pane it is in.

use crate::colors::UiPalette;
use crate::grid::Painter;
use crate::picker::font::Typography;
use nfm_egui::{Appearance, Output, OutputConfig, OutputWriter};
use nterm_session::web::Bundle;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub(super) struct Markdown {
    bundle: Arc<Bundle>,
    /// What the document was last made in the colors of.
    colors: UiPalette,
    page: Output,
    /// What draws its text, which `page` has too.
    painter: Rc<Painter>,
    writer: OutputWriter,
    /// Counts the documents asked for. One made after another was asked
    /// for is not shown.
    asked: Arc<Mutex<u64>>,
    /// Where it is, and how its text is drawn, as last placed.
    rect: egui::Rect,
    typography: Typography,
    appearance: Appearance,
    /// Whether the keys go to it, and whether the mouse reaches it.
    active: bool,
    reached: bool,
}

impl Markdown {
    /// The page of `bundle`, which has one that is markdown. `painter` is
    /// its alone.
    pub(super) fn new(bundle: Bundle, painter: Painter) -> Self {
        let writer = OutputWriter::new();
        let config = OutputConfig { from_start: true, ..Default::default() };
        let painter = Rc::new(painter);
        let mut output = Output::new("markdown-pane", config, writer.clone());
        output.set_page_painter(Some(painter.clone()));
        let page = Self {
            bundle: Arc::new(bundle),
            colors: crate::colors::palette(),
            page: output,
            painter,
            writer,
            asked: Default::default(),
            rect: egui::Rect::NOTHING,
            typography: Typography::default(),
            appearance: Appearance::default(),
            active: false,
            reached: false,
        };
        page.make();
        page
    }

    /// Other files in the place of those it has. Its reader stays where
    /// they are, if there is as much to read.
    pub(super) fn load(&mut self, bundle: Bundle) {
        self.bundle = Arc::new(bundle);
        self.make();
    }

    /// Make the document, away from the thread that draws: its code is
    /// highlighted and its diagrams are read. The page shows it when it
    /// is made, and until then what it showed.
    fn make(&self) {
        let turn = {
            let mut asked = self.asked.lock().unwrap();
            *asked += 1;
            *asked
        };
        let (bundle, writer, asked, theme) = (self.bundle.clone(), self.writer.clone(), self.asked.clone(), theme(&self.colors));
        std::thread::spawn(move || {
            let text = bundle.as_markdown().unwrap_or_default();
            let mut document = nfm_markdown::DocumentWriter::default();
            document.markdown_with(&text, &theme, &|name| bundle.picture(name).map(<[u8]>::to_vec));
            let document = document.finish();
            let asked = asked.lock().unwrap();
            if *asked == turn {
                writer.publish(document);
            }
        });
    }

    /// Where it is this frame, and what reaches it there. `typography` is
    /// how the text of the terminals beside it is drawn, and its own; with
    /// none beside it, its own is as it was. Its cells are a terminal's
    /// either way, and on whole pixels, whoever draws them.
    pub(super) fn place(&mut self, ctx: &egui::Context, rect: egui::Rect, typography: Option<&Typography>, active: bool, reached: bool) {
        let colors = crate::colors::palette();
        if colors != self.colors {
            self.colors = colors;
            self.make();
        }
        if let Some(typography) = typography {
            self.typography = typography.clone();
        }
        self.appearance = crate::picker::appearance(&self.typography, ctx);
        self.appearance.palette.background = colors.background;
        let scale = ctx.pixels_per_point();
        if let Some(cell) = self.painter.cell(scale) {
            self.appearance.typography.cell_width = cell.x;
            self.appearance.typography.page_row_height = Some(cell.y);
        }
        // Text is read more easily with some room beside it.
        let typography = &self.appearance.typography;
        let cell = egui::vec2(typography.cell_width, typography.page_row(ctx));
        let room = egui::vec2(cell.x * 1.5, cell.y * 0.5);
        let rect = if rect.width() > cell.x * 20.0 && rect.height() > cell.y * 5.0 { rect.shrink2(room) } else { rect };
        let pixel = |at: egui::Pos2| ((at.to_vec2() * scale).round() / scale).to_pos2();
        self.rect = egui::Rect::from_min_max(pixel(rect.min), pixel(rect.max));
        (self.active, self.reached) = (active, reached);
    }

    /// The keys typed this frame, all of which are its own.
    pub(super) fn keys(&mut self, ctx: &egui::Context) {
        // Escape leaves a selection or a search, and never the pane.
        self.page.keys_in(ctx, self.rect, &self.appearance);
    }

    pub(super) fn paint(&mut self, ui: &mut egui::Ui) {
        self.page.paint_in(ui, self.rect, &self.appearance, self.active, self.reached);
    }
}

/// The colors of the terminal's theme, as a document's.
fn theme(colors: &UiPalette) -> nfm_markdown::Theme {
    let dark = crate::colors::contrast(egui::Color32::WHITE, colors.background) > crate::colors::contrast(egui::Color32::BLACK, colors.background);
    nfm_markdown::Theme {
        text: Some(colors.text),
        headings: vec![colors.accent, colors.link, colors.success],
        heading_line: Some(colors.border),
        // A grid has one size of cell.
        heading_scales: Vec::new(),
        heading_space: 0.0,
        code: colors.warning,
        code_background: Some(colors.panel_background),
        inline_code_background: Some(colors.panel_background),
        code_theme: Some(if dark { "gruvbox-dark" } else { "gruvbox-light" }.into()),
        link: colors.link,
        quote: colors.muted_text,
        marker: colors.muted_text,
        alerts: [colors.link, colors.success, colors.accent, colors.warning, colors.error],
        figures: nfm_figure::Colors {
            background: colors.background,
            panel: colors.panel_background,
            line: colors.border,
            text: colors.text,
            muted: colors.muted_text,
            a: colors.link,
            b: colors.success,
            c: colors.warning,
            warn: colors.error,
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;

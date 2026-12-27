//! Draws pages with wgpu, in a font that `fonts::Fonts` is asked for.
//!
//! `Drawer` keeps the rows of a page as what is drawn for them, and makes those
//! again that changed: see `row`. `gpu::cells` draws them. What all of one font
//! share is a `Sheet`.
mod fonts;
mod ghostty;
mod row;
mod sheet;
pub(crate) use ghostty::Ghostty;
pub(crate) use sheet::{Sheet, Sheets};

use super::Look;
use super::lines::{Colors, Line, Page};
use crate::ghostty_ffi::GpuFrame;
use crate::gpu::cells::{Canvas, Fill, Glyph, View};
use crate::graphics::Context;
use row::{Around, Builder, Row};
use std::sync::Arc;

/// The colors of a page that says none, and those that no page says.
pub(crate) struct Theme {
    pub(crate) colors: Colors,
    /// The colors that are swapped if there is none for what is selected.
    pub(crate) selection_foreground: Option<[u8; 3]>,
    pub(crate) selection_background: Option<[u8; 3]>,
}

/// What a picture is of.
pub(crate) struct Scene<'a> {
    pub(crate) page: &'a Page,
    /// The rows that are drawn otherwise than those of the page before. All are
    /// if there was none, or one of another size.
    pub(crate) changed: &'a [u16],
    pub(crate) look: &'a Look<'a>,
    /// In pixels.
    pub(crate) size: [u32; 2],
}

/// Draws one picture after the other. Any thread may use it.
pub(crate) struct Drawer {
    sheet: Arc<Sheet>,
    theme: Arc<Theme>,
    /// What is left of and above the first cell, in pixels.
    edge: [u32; 2],
    canvas: Canvas,
    builder: Builder,
    rows: Vec<Row>,
    /// Those of all rows, one after the other.
    fills: Vec<Fill>,
    glyphs: Vec<Glyph>,
}

impl Drawer {
    pub(crate) fn new(context: &Context, sheet: Arc<Sheet>, theme: Arc<Theme>, edge: [u32; 2]) -> Self {
        Self {
            sheet,
            theme,
            edge,
            canvas: Canvas::new(context),
            builder: Default::default(),
            rows: Default::default(),
            fills: Default::default(),
            glyphs: Default::default(),
        }
    }

    /// Draw a frame, which is the caller's to release.
    pub(crate) fn draw(&mut self, scene: &Scene<'_>) -> Result<GpuFrame, String> {
        let page = scene.page;
        let colors = page.colors.as_ref().unwrap_or(&self.theme.colors);
        self.rows.resize_with(page.rows.into(), Row::default);
        let empty = Line::default();
        for y in scene.changed {
            let line = page.lines.get(usize::from(*y)).unwrap_or(&empty);
            let around = Around { page, colors, theme: &self.theme, y: *y };
            self.builder.build(&mut self.rows[usize::from(*y)], line, &around, &mut self.sheet.read());
        }
        self.fills.clear();
        self.glyphs.clear();
        for row in &self.rows {
            self.fills.extend_from_slice(&row.fills);
            self.glyphs.extend_from_slice(&row.glyphs);
        }
        self.canvas.set(&self.fills, &self.glyphs);
        self.sheet.bind(&mut self.canvas.bound);
        Ok(self.canvas.draw(&View { size: scene.size, cell: self.sheet.cell, edge: self.edge, background: colors.background }))
    }

    /// Of what it has on the GPU, with what it shares.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.canvas.bytes() + self.sheet.bytes()
    }
}

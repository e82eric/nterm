//! Draws pages with wgpu, in a font that `fonts::Fonts` is asked for.
//!
//! `Drawer` keeps the rows of a page as what is drawn for them, and builds those
//! again that changed: see `row`. `cursor` and `pictures` are what is drawn with
//! them. `gpu::cells` draws it all. What all of one font share is a `Sheet`.
mod cursor;
mod fonts;
mod ghostty;
mod links;
mod pictures;
mod row;
mod sheet;
pub(crate) use ghostty::Ghostty;
pub(crate) use links::link_at;
pub(crate) use sheet::{Sheet, Sheets};

use super::lines::pictures::Pictures;
use super::lines::{Colors, Line, Page};
use super::native::LinkCells;
use super::{Album, Look};
use crate::ghostty_ffi::GpuFrame;
use crate::gpu::cells::{Canvas, Fill, Glyph, View};
use crate::graphics::Context;
use cursor::Composed;
use row::{Around, Builder, Row};
use std::sync::Arc;

/// The colors of a page that says none, and those that no page says.
pub(crate) struct Theme {
    pub(crate) colors: Colors,
    /// The foreground if there is none.
    pub(crate) cursor: Option<[u8; 3]>,
    /// Of the text that a block cursor is on: the background if there is none.
    pub(crate) cursor_text: Option<[u8; 3]>,
    /// The colors of a page are swapped if there is none for what is selected.
    pub(crate) selection_foreground: Option<[u8; 3]>,
    pub(crate) selection_background: Option<[u8; 3]>,
}

/// What a picture is of.
pub(crate) struct Scene<'a> {
    pub(crate) page: &'a Page,
    /// The rows whose text or selection is not that of the page before.
    pub(crate) changed: &'a [u16],
    pub(crate) pictures: &'a Pictures,
    pub(crate) album: &'a Album,
    pub(crate) look: &'a Look<'a>,
    /// In pixels.
    pub(crate) size: [u32; 2],
}

/// Draws one picture after the other. Any thread may use it.
pub(crate) struct Drawer {
    context: Context,
    sheet: Arc<Sheet>,
    theme: Arc<Theme>,
    /// What is left of and above the first cell, in pixels.
    edge: [u32; 2],
    canvas: Canvas,
    builder: Builder,
    rows: Vec<Row>,
    /// What else they were built from. None before there are any.
    built: Option<Built>,
    /// What all of them have, one after the other.
    fills: Vec<Fill>,
    glyphs: Vec<Glyph>,
}

/// What rows are built from other than their lines.
#[derive(PartialEq)]
struct Built {
    columns: u16,
    rows: u16,
    colors: Colors,
    /// Text is taken apart where it is.
    cursor: Option<[u16; 2]>,
    composed: String,
    links: Vec<LinkCells>,
}

impl Built {
    /// Whether row `y` is another than it was with `before`, though its line is
    /// the same.
    fn changes(&self, before: &Self, y: u16) -> bool {
        let at = |built: &Self| built.cursor.filter(|at| at[1] == y);
        let links = |built: &Self| built.links.iter().filter(|link| link.y == y).copied().collect::<Vec<_>>();
        at(self) != at(before)
            || (self.composed != before.composed && at(self).is_some())
            || (self.links != before.links && links(self) != links(before))
    }
}

impl Drawer {
    pub(crate) fn new(context: &Context, sheet: Arc<Sheet>, theme: Arc<Theme>, edge: [u32; 2]) -> Self {
        Self {
            context: context.clone(),
            sheet,
            theme,
            edge,
            canvas: Canvas::new(context),
            builder: Default::default(),
            rows: Default::default(),
            built: None,
            fills: Default::default(),
            glyphs: Default::default(),
        }
    }

    /// Draw a frame, which is the caller's to release.
    pub(crate) fn draw(&mut self, scene: &Scene<'_>) -> Result<GpuFrame, String> {
        let Scene { page, look, .. } = *scene;
        self.context.fits(scene.size)?;
        if page.columns == 0 || page.rows == 0 {
            return Err(format!("A page of {} columns and {} rows", page.columns, page.rows));
        }
        if let Some([x, y]) = page.cursor.at.filter(|[x, y]| *x >= page.columns || *y >= page.rows) {
            return Err(format!("A cursor at column {x} of {} and row {y} of {}", page.columns, page.rows));
        }
        let theme = self.theme.clone();
        let colors = page.colors.as_ref().unwrap_or(&theme.colors);
        let composed = Composed::new(look.composed, page, &self.sheet);
        self.build(scene, colors, composed.as_ref());
        let cursor = match composed {
            Some(_) => None,
            None => cursor::cursor(page, colors, &theme, look, &self.rows, &mut self.sheet.read()),
        };
        pictures::place(&mut self.canvas, &self.context, self.sheet.cell, scene.pictures, scene.album);
        self.sheet.bind(&mut self.canvas.bound);
        Ok(self.canvas.draw(&View { size: scene.size, cell: self.sheet.cell, edge: self.edge, background: colors.background, cursor }))
    }

    /// Build the rows that are not as they were.
    fn build(&mut self, scene: &Scene<'_>, colors: &Colors, composed: Option<&Composed>) {
        let Scene { page, changed, look, .. } = *scene;
        let now = Built {
            columns: page.columns,
            rows: page.rows,
            colors: colors.clone(),
            cursor: page.cursor.at,
            composed: look.composed.to_owned(),
            links: look.links.to_vec(),
        };
        let before = self.built.take().filter(|before| (before.columns, before.rows) == (now.columns, now.rows) && before.colors == now.colors);
        self.rows.resize_with(page.rows.into(), Row::default);
        let empty = Line::default();
        let mut any = false;
        let mut again = false;
        for (y, row) in (0..page.rows).zip(&mut self.rows) {
            if !changed.contains(&y) && before.as_ref().is_some_and(|before| !now.changes(before, y)) {
                continue;
            }
            any = true;
            let composed = composed.filter(|composed| composed.row == y);
            again |= composed.is_some();
            let around = Around { page, colors, theme: &self.theme, y, links: look.links, composed: composed.map(|composed| composed.columns.clone()) };
            let line = page.lines.get(usize::from(y)).unwrap_or(&empty);
            self.builder.build(row, line, &around, &mut self.sheet.read());
        }
        // After all rows: which fonts are found depends on what was asked before.
        if let Some(composed) = composed.filter(|_| again) {
            composed.draw(&mut self.rows[usize::from(composed.row)], page.columns, colors, &mut self.sheet.read());
        }
        self.built = Some(now);
        if any {
            self.fills.clear();
            self.glyphs.clear();
            for row in &self.rows {
                self.fills.extend_from_slice(&row.fills);
                self.glyphs.extend_from_slice(&row.glyphs);
            }
            self.canvas.set(&self.fills, &self.glyphs);
        }
    }

    /// Of what it has on the GPU, with what it shares.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.canvas.bytes() + self.sheet.bytes()
    }
}

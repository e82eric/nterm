//! How every terminal is drawn: its font, the space that is kept clear around its cells,
//! and its colors. There is one for all windows, with what those that draw by it share.
use super::fonts::Ghostty;
use super::{Drawer, Sheet, Theme};
use crate::config::{ReloadedConfig, StyleSettings, issue};
use crate::graphics::Context;
use ghostty_fonts::Fonts;
use nfm_page_renderer::{Host, Threads};
use nterm_session::{arrange::Cells, protocol::TerminalSettings};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Weak};

pub(crate) struct TerminalStyle {
    font: RefCell<Font>,
    /// How many points are kept clear at the left and the right, and at the top and
    /// the bottom.
    padding: [f32; 2],
    theme: RefCell<Arc<Theme>>,
    /// See `settings`.
    settings: Cell<u64>,
    /// What `fits` has found, by the scale it found it for: the same until the font is
    /// another. Windows are not all at one scale, and each asks every frame.
    fits: RefCell<Vec<(f32, Fits)>>,
    /// What draws in the font now, or still does in one from before.
    sheets: RefCell<Vec<(Of, Weak<Sheet>)>>,
    pub(crate) threads: Threads,
}

/// Its names, of which the first that has a character is what that is drawn with, and
/// its size in points. With no name it is the one that comes with Ghostty.
#[derive(Clone)]
pub(super) struct Font {
    families: Vec<String>,
    size: f32,
}

impl Font {
    pub(super) fn open(&self, scale: f32) -> Result<Fonts, String> {
        let families: Vec<&str> = self.families.iter().map(String::as_str).collect();
        Fonts::open(&families, self.size, scale.into()).map_err(|error| error.to_string())
    }
}

/// What a sheet has its font for: the `TerminalStyle::settings` and the scale.
type Of = (u64, f32);

/// What a terminal is laid out with at some scale, in pixels.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fits {
    pub(crate) cell: [u32; 2],
    /// Kept clear at the left and as much at the right, and at the top and the bottom.
    pub(crate) edge: [u32; 2],
}

/// How many scales `TerminalStyle::fits` remembers what it found for: more
/// than there are windows at scales of their own.
const SCALES_KEPT: usize = 16;

/// Of a font that no size was given for.
const SIZE: f32 = if cfg!(target_os = "macos") { 13.0 } else { 12.0 };

/// How many pixels an inch has at a scale of 1. A point is 1/72 of one.
const DPI: f32 = if cfg!(target_os = "macos") { 72.0 } else { 96.0 };

impl TerminalStyle {
    /// As the user has set it. `ctx` is the UI that all windows share, which is
    /// told the theme's colors now and whenever they change. What is wrong with the
    /// settings is added to `issues`, and what is right of them is taken.
    pub(crate) fn load(ctx: &egui::Context, settings: StyleSettings, issues: &mut Vec<String>) -> Self {
        crate::themes::shipped();
        let theme = settings.theme.map(|theme| crate::themes::load(&theme));
        if let Some(theme) = &theme {
            issues.extend(theme.wrong.iter().map(|wrong| issue(wrong)));
        }
        let (name, theme) = theme.map_or((None, crate::themes::NONE), |loaded| (Some(loaded.name), loaded.theme));
        crate::colors::COLORS.apply_theme(ctx, &theme, name.as_deref());
        Self::with(settings.families, settings.size, [2.0; 2], theme)
    }

    pub(super) fn with(families: Vec<String>, size: Option<f32>, padding: [f32; 2], theme: Theme) -> Self {
        Self {
            font: Font { families, size: size.unwrap_or(SIZE) }.into(),
            padding,
            theme: RefCell::new(theme.into()),
            settings: Default::default(),
            fits: Default::default(),
            sheets: Default::default(),
            threads: Default::default(),
        }
    }

    /// The font as it is now, for what draws in it at `scale` pixels to a point.
    pub(super) fn fonts(&self, scale: f32) -> Result<Ghostty, String> {
        Ghostty::open(self.font.borrow().clone(), scale)
    }

    /// The font as it is now, at `scale` pixels to a point.
    fn open(&self, scale: f32) -> Result<Fonts, String> {
        self.font.borrow().open(scale)
    }

    /// What draws as a pane is drawn, at `scale` pixels to a point.
    pub(super) fn drawer(&self, context: &Context, scale: f32) -> Result<Drawer, String> {
        let sheet = self.sheet(context, scale)?;
        // Asked now, the font is there and is not loaded for it alone.
        let edge = self.fits(scale).ok_or("the font has no cells")?.edge;
        Ok(Drawer::new(context, sheet, self.theme(), edge))
    }

    /// The font that there is now, for all that draw in it at `scale`.
    fn sheet(&self, context: &Context, scale: f32) -> Result<Arc<Sheet>, String> {
        let now = (self.settings(), scale);
        let mut sheets = self.sheets.borrow_mut();
        sheets.retain(|(_, sheet)| sheet.strong_count() > 0);
        if let Some(sheet) = sheets.iter().find(|(of, _)| *of == now).and_then(|(_, sheet)| sheet.upgrade()) {
            return Ok(sheet);
        }
        let sheet = Arc::new(Sheet::new(Box::new(self.fonts(scale)?), context));
        sheets.push((now, Arc::downgrade(&sheet)));
        Ok(sheet)
    }

    /// Have all that draw do so with `sheet`, for as long as it is there.
    #[cfg(test)]
    pub(super) fn put(&self, scale: f32, sheet: &Arc<Sheet>) {
        self.sheets.borrow_mut().push(((self.settings(), scale), Arc::downgrade(sheet)));
    }

    /// The font or its bold one, for text of egui's that is drawn to match it. None
    /// if it cannot be read, which is logged.
    pub(crate) fn font(&self, scale: f32, bold: bool) -> Option<egui::FontData> {
        let file = self.open(scale).and_then(|fonts| fonts.file(bold).map_err(|error| error.to_string()));
        match file {
            Ok(file) => Some(crate::picker::font::data(file)),
            Err(error) => {
                crate::error_log::warning("picker font", "The terminal's font cannot be read", &error);
                None
            }
        }
    }

    /// How a terminal fits cells into its space, at `scale` pixels to a
    /// point and with `padding` points of frame around it: for a daemon to
    /// go by. Every terminal fits them alike, one there is and one that is
    /// yet to be made: each has the configured font, at the size
    /// configured. A window's own zoom is of everything in it, and is its
    /// scale.
    pub(crate) fn cells(&self, scale: f32, padding: f32) -> Option<Cells> {
        let Fits { cell: [cell_width, cell_height], edge: [x, y] } = self.fits(scale)?;
        let cells = Cells { scale, cell_width, cell_height, edge_x: 2 * x, edge_y: 2 * y, padding };
        cells.sound().then_some(cells)
    }

    /// The font is opened once for a scale, and again when it is another.
    pub(crate) fn fits(&self, scale: f32) -> Option<Fits> {
        let known = self.fits.borrow().iter().find(|(of, _)| *of == scale).map(|(_, fits)| *fits);
        known.or_else(|| {
            let edge = self.padding.map(|points| (points * (scale * DPI) / 72.0).floor() as u32);
            let fits = Fits { cell: self.open(scale).ok()?.cell(), edge };
            let mut kept = self.fits.borrow_mut();
            if kept.len() == SCALES_KEPT {
                kept.remove(0);
            }
            kept.push((scale, fits));
            Some(fits)
        })
    }

    /// Another number once the font or the colors are others.
    pub(crate) fn settings(&self) -> u64 {
        self.settings.get()
    }

    /// The colors there are now.
    pub(super) fn theme(&self) -> Arc<Theme> {
        self.theme.borrow().clone()
    }

    /// How a daemon is to configure the terminals.
    pub(crate) fn terminal_settings(&self) -> TerminalSettings {
        crate::colors::terminal_settings(&self.theme.borrow())
    }

    pub(crate) fn apply_theme(&self, ctx: &egui::Context, name: &str) -> Result<(), String> {
        self.apply(ctx, Some(name), None, None)
    }

    pub(crate) fn apply_settings(&self, ctx: &egui::Context, config: &ReloadedConfig) -> Result<(), String> {
        self.apply(ctx, config.theme.as_deref(), config.font_family.as_deref(), config.font_size)
    }

    /// What is none stays as it is, and so does all if something is wrong.
    fn apply(&self, ctx: &egui::Context, theme: Option<&str>, family: Option<&str>, size: Option<f32>) -> Result<(), String> {
        let theme = theme.map(crate::themes::load);
        if let Some(wrong) = theme.as_ref().and_then(|theme| theme.wrong.first()) {
            return Err(wrong.clone());
        }
        if family.is_some() || size.is_some() {
            let mut font = self.font.borrow().clone();
            font.families = family.map_or(font.families, |family| vec![family.into()]);
            font.size = size.unwrap_or(font.size);
            self.set(Some(font), None);
        }
        if let Some(loaded) = theme {
            crate::colors::COLORS.apply_theme(ctx, &loaded.theme, Some(&loaded.name));
            self.set(None, Some(loaded.theme));
        }
        Ok(())
    }

    fn set(&self, font: Option<Font>, theme: Option<Theme>) {
        if let Some(font) = font {
            self.font.replace(font);
            self.fits.borrow_mut().clear();
        }
        if let Some(theme) = theme {
            self.theme.replace(theme.into());
        }
        self.settings.set(self.settings.get() + 1);
    }

    /// Be as `other` is, as after the configuration was loaded again.
    #[cfg(test)]
    pub(super) fn become_like(&self, other: &Self) {
        self.set(Some(other.font.borrow().clone()), Some(Theme::clone(&other.theme())));
    }
}

/// Pages are drawn as terminals are.
impl Host for TerminalStyle {
    fn cell(&self, scale: f32) -> Option<[u32; 2]> {
        self.cells(scale, 0.0).map(|cells| [cells.cell_width, cells.cell_height])
    }

    fn bare_drawer(&self, context: &Context, scale: f32) -> Result<Drawer, String> {
        Ok(Drawer::new(context, self.sheet(context, scale)?, self.theme(), [0, 0]))
    }

    fn settings(&self) -> u64 {
        self.settings()
    }

    fn threads(&self) -> &Threads {
        &self.threads
    }

    fn report(&self, error: &str) {
        crate::error_log::error("page", "A page's text is not drawn as a terminal's", error);
    }

    fn wake(&self) -> fn(&egui::Context) {
        crate::app::wake
    }
}

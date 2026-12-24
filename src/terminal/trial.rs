//! The renderer trial in the window (`NTERM_RENDERER_TRIAL`), which is off
//! unless that is set: the tiled panes without focus show the focused pane's
//! rows, drawn by a grid of their own (`crate::grid`), in place of their
//! terminals. Their terminals run on, at the size they had.
//!
//! When it names a folder, what the focused pane's terminal and a grid of its
//! size drew of the same rows are compared there too: see `Check`.
use super::ghostty_app::GhosttyApp;
use super::surface::Terminal;
use super::workspace::PaneAt;
use crate::graphics::Context;
use crate::grid::{Grid, lines::Page};
use crate::painter::PaintCallback;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// What `NTERM_RENDERER_TRIAL` said when it was first asked for.
fn asked() -> Option<&'static Path> {
    static ASKED: OnceLock<Option<PathBuf>> = OnceLock::new();
    ASKED
        .get_or_init(|| std::env::var_os("NTERM_RENDERER_TRIAL").filter(|value| !value.is_empty()).map(PathBuf::from))
        .as_deref()
}

/// The folder that pictures are compared in, for which frames have to be
/// readable.
pub(crate) fn compares_in() -> Option<&'static Path> {
    asked().filter(|path| path.is_dir())
}

pub(super) struct Trial {
    /// With the pane each is shown in.
    shown: Vec<(PaneAt, Shown)>,
    check: Option<Check>,
}

/// A grid, and what it was made and drawn for.
struct Shown {
    grid: Grid,
    size: [u32; 2],
    scale: f32,
    /// See `GhosttyApp::settings`.
    settings: u64,
    /// The rows of the last frame, and whether its cursor had focus.
    drawn: Option<(Page, bool)>,
}

impl Trial {
    /// None unless it was asked for.
    pub(super) fn new() -> Option<Self> {
        asked().map(|_| Self {
            shown: Vec::new(),
            check: compares_in().map(Check::new),
        })
    }

    /// What paints `page` in the pane at `at`, `size` pixels large.
    pub(super) fn show(
        &mut self,
        app: &GhosttyApp,
        context: &Context,
        at: PaneAt,
        size: [u32; 2],
        scale: f32,
        radius: f32,
        page: &Page,
        focused: bool,
    ) -> Result<PaintCallback, String> {
        let old = self.shown.iter().position(|(pane, _)| *pane == at).map(|i| self.shown.swap_remove(i).1);
        let mut shown = Shown::fitting(old, app, context, size, scale)?;
        // One that could not be drawn is let go, and made again.
        shown.draw(page, focused)?;
        shown.grid.set_corner_radius(radius);
        let callback = shown.grid.paint_callback();
        self.shown.push((at, shown));
        Ok(callback)
    }

    /// Let go of the grids of all other panes than `panes`.
    pub(super) fn keep(&mut self, panes: &[PaneAt]) {
        self.shown.retain(|(at, _)| panes.contains(at));
    }

    /// Compare what `terminal` drew last with a grid, once it has shown the
    /// same rows for a while.
    pub(super) fn check(&mut self, app: &GhosttyApp, context: &Context, terminal: &Terminal, page: &Page) {
        if let Some(check) = &mut self.check
            && let Err(error) = check.look(app, context, terminal, page)
        {
            check.say(&format!("not compared: {error}"));
        }
    }
}

impl Shown {
    /// `old` if it can still be used, or a new one: a grid has the font and
    /// the settings that there were when it was made.
    fn fitting(old: Option<Self>, app: &GhosttyApp, context: &Context, size: [u32; 2], scale: f32) -> Result<Self, String> {
        let settings = app.settings();
        if let Some(mut old) = old.filter(|old| old.scale == scale && old.settings == settings) {
            if old.size != size {
                old.grid.resize(size);
                old.size = size;
                old.drawn = None;
            }
            return Ok(old);
        }
        let grid = Grid::new(app.library(), context, scale.into(), None, size)?;
        Ok(Self { grid, size, scale, settings, drawn: None })
    }

    fn draw(&mut self, page: &Page, focused: bool) -> Result<(), String> {
        if self.drawn.as_ref().is_some_and(|(drawn, had)| drawn == page && *had == focused) {
            return Ok(());
        }
        self.grid.show(page.clone())?;
        self.grid.draw(focused, true)?;
        self.drawn = Some((page.clone(), focused));
        Ok(())
    }
}

/// How long a terminal has to have shown the same rows for its last frame to
/// be of them.
const SETTLED: Duration = Duration::from_millis(700);

/// Compares the frame a pane shows with a grid's, byte by byte as they are on
/// the GPU, and saves both as `N-terminal.png` and `N-grid.png`. The terminal
/// draws on a thread of its own, so its frame is only taken for one of the
/// rows when they have not changed for a while, no newer frame is waiting,
/// and they are still the same once both have been read. A blinking cursor
/// or a custom shader makes the two differ.
struct Check {
    folder: PathBuf,
    number: usize,
    shown: Option<Shown>,
    /// The rows last seen, with the pane's size and focus, since when, and
    /// whether they have been compared.
    seen: Option<(Page, [u32; 2], bool, Instant, bool)>,
}

impl Check {
    fn new(folder: &Path) -> Self {
        Self { folder: folder.to_owned(), number: 0, shown: None, seen: None }
    }

    fn look(&mut self, app: &GhosttyApp, context: &Context, terminal: &Terminal, page: &Page) -> Result<(), String> {
        let (size, scale, focused) = terminal.drawn_for();
        match &mut self.seen {
            Some((seen, at, had, since, compared)) if seen == page && *at == size && *had == focused => {
                if *compared {
                    return Ok(());
                }
                if let Some(left) = SETTLED.checked_sub(since.elapsed()) {
                    terminal.context().request_repaint_after(left);
                    return Ok(());
                }
                *compared = true;
            }
            seen => {
                *seen = Some((page.clone(), size, focused, Instant::now(), false));
                terminal.context().request_repaint_after(SETTLED);
                return Ok(());
            }
        }

        let mut shown = Shown::fitting(self.shown.take(), app, context, size, scale)?;
        shown.draw(page, focused)?;
        let theirs = terminal.read_frame().ok_or("the terminal has no frame, or a newer one is waiting")?;
        let ours = shown.grid.read_frame().ok_or("the grid has no frame")?;
        self.shown = Some(shown);
        if terminal.page().as_ref() != Some(page) {
            return Err("the terminal's rows changed meanwhile".into());
        }
        if theirs.0 != ours.0 {
            return Err(format!("the terminal's frame is {:?} pixels and the grid's {:?}", theirs.0, ours.0));
        }
        let pixels = theirs.1.chunks_exact(4).zip(ours.1.chunks_exact(4));
        let mut differing = pixels.enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i as u32);
        let first = differing.next().map(|i| [i % ours.0[0], i / ours.0[0]]);
        let count = differing.count() + usize::from(first.is_some());
        self.number += 1;
        for (name, (size, rgba)) in [("terminal", &theirs), ("grid", &ours)] {
            save(&self.folder.join(format!("{}-{name}.png", self.number)), *size, rgba).map_err(|error| error.to_string())?;
        }
        self.say(&format!(
            "{}: {count} of {} pixels differ, the first at {first:?}; {}x{} cells, {:?} pixels, scale {scale}, focused {focused}, title {:?}",
            self.number,
            ours.1.len() / 4,
            page.columns,
            page.rows,
            ours.0,
            terminal.title(),
        ));
        Ok(())
    }

    fn say(&self, line: &str) {
        use std::io::Write as _;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.folder.join("compared.txt"));
        let _ = log.and_then(|mut log| writeln!(log, "{line}"));
    }
}

fn save(path: &Path, size: [u32; 2], rgba: &[u8]) -> Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), size[0], size[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(rgba)
}

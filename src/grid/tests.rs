//! A grid compared with its twin: a terminal that Ghostty draws as it draws
//! a pane's, from the same bytes and in the same state. What goes to the grid
//! has gone from the terminal's cells to a `Page` and back. Every pixel must
//! be the same.
use super::draw::{Drawer, Scene};
use super::{LinkCells, Look, Picture, Renderer, Sheets, Theme, lines, native};
use crate::gpu::SharedGpu;
use crate::graphics::Context;
use crate::ghostty_ffi::{GpuFrame, native_error};
use lines::{Color, Colors, CursorShape, Page, Text};
use std::ffi::{CString, c_char, c_void};
use std::sync::{Mutex, OnceLock, mpsc};

mod drawer;
mod drawing_thread;
mod page_timing;
mod pictures;
pub(crate) mod pages;
mod rows;
mod screens;
mod themes;
mod timing;

#[repr(C)]
struct Twin(c_void);
type Config = *mut c_void;

/// `ghostty_runtime_config_s`.
#[repr(C)]
struct Runtime {
    userdata: *mut c_void,
    selection_clipboard: bool,
    wakeup: extern "C" fn(*mut c_void),
    /// Called when the settings are others. What else it is given is not read, and
    /// is the caller's.
    action: extern "C" fn(*mut c_void) -> bool,
    /// Never called: there is no surface.
    surface_callbacks: [Option<extern "C" fn()>; 4],
}

unsafe extern "C" {
    fn ghostty_init_utf8(argc: usize, argv: *mut *mut c_char) -> i32;
    fn ghostty_config_new() -> Config;
    fn ghostty_config_load_file(config: Config, path: *const c_char);
    fn ghostty_config_finalize(config: Config);
    fn ghostty_config_free(config: Config);
    fn ghostty_config_get(config: Config, result: *mut c_void, key: *const c_char, len: usize) -> bool;
    fn ghostty_config_diagnostics_count(config: Config) -> u32;
    fn ghostty_app_new(runtime: *const Runtime, config: Config) -> native::App;
    fn ghostty_app_free(app: native::App);
    fn ghostty_app_update_config(app: native::App, config: Config);
    fn ghostty_app_host_cells(app: native::App, x: f64, y: f64, result: *mut crate::ghostty_ffi::AppCells) -> bool;

    fn ghostty_grid_twin_new(app: native::App, options: *const native::Options) -> *mut Twin;
    fn ghostty_grid_twin_free(twin: *mut Twin);
    fn ghostty_grid_twin_write(twin: *mut Twin, bytes: *const u8, len: usize);
    fn ghostty_grid_twin_password_input(twin: *mut Twin, password_input: bool);
    fn ghostty_grid_twin_draw(twin: *mut Twin, focused: bool, blink_visible: bool) -> bool;
    fn ghostty_grid_twin_take_frame(twin: *mut Twin, frame: *mut GpuFrame) -> bool;
    fn ghostty_grid_twin_rows(twin: *mut Twin) -> *const lines::native::Rows;
    fn ghostty_twin_rows_free(rows: *const lines::native::Rows);
}

/// Draws one page at a time, and keeps the frame last drawn. Drop it before the
/// app.
struct Grid {
    renderer: Renderer,
    picture: Picture,
}

impl Grid {
    /// As `Renderer::new`.
    fn new(app: native::App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Result<Self, String> {
        Ok(Self { renderer: Renderer::new(app, context, scale, font_size, size)?, picture: Picture::new(context) })
    }

    fn resize(&mut self, size: [u32; 2]) {
        self.renderer.resize(size);
    }

    /// Show `page` from the next frame on.
    fn show(&mut self, page: Page) -> Result<(), String> {
        self.renderer.show(page)
    }

    /// As `Renderer::draw`.
    fn draw(&mut self, focused: bool, blink_visible: bool) -> Result<(), String> {
        self.picture.show(self.renderer.draw(&Look::plain(focused, blink_visible))?);
        Ok(())
    }
}

pub(crate) struct Fixture {
    pub(crate) gpu: SharedGpu,
    pub(crate) context: Context,
}

type Job = Box<dyn FnOnce(&Fixture) + Send>;

/// Run `test` on the one thread that Ghostty is used from.
pub(crate) fn on_app_thread(test: impl FnOnce(&Fixture) + Send + 'static) {
    static JOBS: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        // As large as the program's own: see build.rs.
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                let mut args = [c"nterm-test".as_ptr().cast_mut()];
                assert_eq!(unsafe { ghostty_init_utf8(1, args.as_mut_ptr()) }, 0);
                let gpu = SharedGpu::new().unwrap();
                let context = Context::readable(&gpu);
                let fixture = Fixture { gpu, context };
                for job in jobs {
                    job(&fixture);
                }
            })
            .unwrap();
        Mutex::new(sender)
    });
    let (done, result) = mpsc::channel();
    let job: Job = Box::new(move |fixture| {
        let _ = done.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(fixture))));
    });
    jobs.lock().unwrap_or_else(|error| error.into_inner()).send(job).unwrap();
    if let Err(panic) = result.recv().unwrap() {
        std::panic::resume_unwind(panic);
    }
}

/// An app with the settings a test gives, and Ghostty's own for the rest.
/// With what draws pages with it, and what `Library::settings` says.
pub(crate) struct App(native::App, pub(crate) super::Threads, pub(crate) std::cell::Cell<u64>, Port);

/// What `draw` has of an app.
struct Port {
    theme: std::cell::RefCell<std::sync::Arc<Theme>>,
    sheets: Sheets,
}

/// The colors that a configuration comes to.
unsafe fn theme_of(config: Config) -> Theme {
    fn read<T>(config: Config, key: &str, mut value: T) -> Option<T> {
        unsafe { ghostty_config_get(config, (&raw mut value).cast(), key.as_ptr().cast(), key.len()) }.then_some(value)
    }
    let color = |key| read(config, key, [0u8; 3]);
    Theme {
        colors: Colors {
            foreground: color("foreground").unwrap(),
            background: color("background").unwrap(),
            palette: read(config, "palette", [[0u8; 3]; 256]).unwrap(),
        },
        cursor: color("cursor-color"),
        cursor_text: color("cursor-text"),
        selection_foreground: color("selection-foreground"),
        selection_background: color("selection-background"),
    }
}

/// The configuration that a test's `settings` come to.
fn with_config<T>(settings: &str, with: impl FnOnce(Config) -> T) -> T {
    with_any_config(settings, |config| {
        assert_eq!(unsafe { ghostty_config_diagnostics_count(config) }, 0, "{settings}");
        with(config)
    })
}

/// As `with_config`, whatever is wrong with them.
fn with_any_config<T>(settings: &str, with: impl FnOnce(Config) -> T) -> T {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let name = format!("nterm-grid-{}-{}.conf", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, format!("window-padding-x = 5\nwindow-padding-y = 3\n{settings}")).unwrap();
    let c_path = CString::new(path.to_str().unwrap()).unwrap();
    let result = unsafe {
        let config = ghostty_config_new();
        ghostty_config_load_file(config, c_path.as_ptr());
        ghostty_config_finalize(config);
        let result = with(config);
        ghostty_config_free(config);
        result
    };
    std::fs::remove_file(path).unwrap();
    result
}

impl App {
    pub(crate) fn new(settings: &str) -> Self {
        extern "C" fn wakeup(_: *mut c_void) {}
        extern "C" fn action(_: *mut c_void) -> bool {
            false
        }
        let (app, theme) = with_config(settings, |config| unsafe {
            let runtime = Runtime {
                userdata: std::ptr::null_mut(),
                selection_clipboard: false,
                wakeup,
                action,
                surface_callbacks: [None; 4],
            };
            (ghostty_app_new(&runtime, config), theme_of(config))
        });
        assert!(!app.0.is_null());
        Self(app, Default::default(), Default::default(), Port { theme: std::cell::RefCell::new(theme.into()), sheets: Default::default() })
    }

    /// Have other settings, as the program does when its configuration is loaded
    /// again.
    fn configure(&self, settings: &str) {
        with_config(settings, |config| unsafe {
            ghostty_app_update_config(self.0, config);
            self.3.theme.replace(theme_of(config).into());
        });
        self.2.set(self.2.get() + 1);
    }

    /// The pixels that `columns` by `rows` cells take at `scale`, with a few
    /// left over as a pane has.
    fn size(&self, scale: f64, columns: u32, rows: u32) -> [u32; 2] {
        let cells = self.cells(scale);
        let edges = &cells.edges;
        [
            columns * cells.cell_width + edges.left + edges.right + 3,
            rows * cells.cell_height + edges.top + edges.bottom + 7,
        ]
    }
}

impl App {
    fn drawer(&self, context: &Context, scale: f64, bare: bool) -> Result<Drawer, String> {
        if bare { Drawer::bare(self, context, scale as f32) } else { Drawer::terminal(self, context, scale as f32) }
    }

    fn cells(&self, scale: f64) -> crate::ghostty_ffi::AppCells {
        let mut cells = crate::ghostty_ffi::AppCells::default();
        assert!(unsafe { ghostty_app_host_cells(self.0, scale, scale, &mut cells) });
        cells
    }
}

impl super::Library for App {
    fn app(&self) -> native::App {
        self.0
    }

    fn settings(&self) -> u64 {
        self.2.get()
    }

    fn cells(&self, scale: f32) -> Option<nterm_session::arrange::Cells> {
        let crate::ghostty_ffi::AppCells { cell_width, cell_height, edges } = self.cells(scale.into());
        let (edge_x, edge_y) = (edges.left + edges.right, edges.top + edges.bottom);
        Some(nterm_session::arrange::Cells { scale, cell_width, cell_height, edge_x, edge_y, padding: 0.0 })
    }

    fn edges(&self, scale: f32) -> Option<[u32; 2]> {
        let edges = self.cells(scale.into()).edges;
        Some([edges.left, edges.top])
    }

    fn theme(&self) -> std::sync::Arc<Theme> {
        self.3.theme.borrow().clone()
    }

    fn sheets(&self) -> &Sheets {
        &self.3.sheets
    }

    fn threads(&self) -> &super::Threads {
        &self.1
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.1.finish();
        unsafe { ghostty_app_free(self.0) };
    }
}

pub(crate) struct Terminal {
    raw: *mut Twin,
    context: Context,
}

impl Terminal {
    fn new(app: &App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2]) -> Self {
        Self::make(app, context, scale, font_size, size, false)
    }

    /// The twin of a grid of cells alone: see `Grid::bare`.
    pub(crate) fn bare(app: &App, context: &Context, scale: f64, size: [u32; 2]) -> Self {
        Self::make(app, context, scale, None, size, true)
    }

    fn make(app: &App, context: &Context, scale: f64, font_size: Option<f32>, size: [u32; 2], bare: bool) -> Self {
        let options = native::Options {
            driver: context.driver(),
            scale,
            font_size: font_size.unwrap_or(0.0),
            width: size[0],
            height: size[1],
            bare,
        };
        let raw = unsafe { ghostty_grid_twin_new(app.0, &options) };
        assert!(!raw.is_null(), "{}", native_error("create a twin"));
        Self { raw, context: context.clone() }
    }

    pub(crate) fn write(&self, bytes: &[u8]) {
        unsafe { ghostty_grid_twin_write(self.raw, bytes.as_ptr(), bytes.len()) };
    }

    pub(crate) fn page(&self) -> Page {
        unsafe { lines::native::take(ghostty_grid_twin_rows(self.raw), ghostty_twin_rows_free) }.expect("the rows of a twin")
    }

    pub(crate) fn draw(&self, focused: bool, blink_visible: bool) -> Image {
        let mut frame = GpuFrame::default();
        assert!(unsafe { ghostty_grid_twin_draw(self.raw, focused, blink_visible) }, "{}", native_error("draw a twin"));
        assert!(unsafe { ghostty_grid_twin_take_frame(self.raw, &mut frame) });
        Image::take(&self.context, frame)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe { ghostty_grid_twin_free(self.raw) };
    }
}

#[derive(PartialEq)]
pub(crate) struct Image {
    pub(crate) size: [u32; 2],
    pub(crate) rgba: Vec<u8>,
}

impl Image {
    fn take(context: &Context, frame: GpuFrame) -> Self {
        let rgba = unsafe { context.read(frame.texture) };
        unsafe { context.release(frame.texture) };
        Self { size: [frame.width, frame.height], rgba }
    }

    fn pixels(&self) -> impl Iterator<Item = &[u8]> {
        self.rgba.chunks_exact(4)
    }

    /// The pixels that differ, as their count and the first one's place.
    pub(crate) fn differing(&self, other: &Self) -> (usize, Option<[u32; 2]>) {
        assert_eq!(self.size, other.size);
        if self.rgba == other.rgba {
            return (0, None);
        }
        let mut differing = self.pixels().zip(other.pixels()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i as u32);
        let first = differing.next();
        (differing.count() + usize::from(first.is_some()), first.map(|i| [i % self.size[0], i / self.size[0]]))
    }

    pub(crate) fn colors(&self) -> usize {
        let mut last = None;
        self.pixels().filter(|pixel| last.replace(*pixel) != Some(*pixel)).collect::<std::collections::HashSet<_>>().len()
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.size[0], self.size[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&self.rgba).unwrap();
        bytes
    }

    fn decode(bytes: &[u8]) -> Self {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        Self { size: [info.width, info.height], rgba }
    }
}

/// A grid and its twin, of one app, font and size.
struct Pair {
    // Dropped in this order, the app last.
    grid: Grid,
    twin: Terminal,
    scale: f64,
    font_size: Option<f32>,
    size: [u32; 2],
    app: App,
}

impl Pair {
    fn new(fixture: &Fixture, settings: &str, scale: f64, font_size: Option<f32>) -> Self {
        let app = App::new(settings);
        let size = app.size(scale, 80, 24);
        Self {
            grid: Grid::new(app.0, &fixture.context, scale, font_size, size).unwrap(),
            twin: Terminal::new(&app, &fixture.context, scale, font_size, size),
            scale,
            font_size,
            size,
            app,
        }
    }

    /// Put a terminal that has drawn nothing yet in the twin's place.
    fn renew_twin(&mut self) {
        self.twin = Terminal::new(&self.app, &self.twin.context, self.scale, self.font_size, self.size);
    }

    /// Draw both as they are now, and give the grid's image once it is found
    /// to be the twin's.
    fn compare(&mut self, name: &str, focused: bool, blink_visible: bool) -> Image {
        let expected = self.twin.draw(focused, blink_visible);
        self.grid.show(self.twin.page()).unwrap();
        let frame = self.grid.renderer.frame(&Look::plain(focused, blink_visible)).unwrap();
        let drawn = Image::take(&self.twin.context, frame);
        let (count, first) = drawn.differing(&expected);
        println!("{name}: {count} of {} pixels differ, {} colors", drawn.pixels().count(), drawn.colors());
        if count > 0 {
            let folder = std::env::temp_dir();
            std::fs::write(folder.join(format!("nterm-grid-{}-drawn.png", std::process::id())), drawn.encode()).unwrap();
            std::fs::write(folder.join(format!("nterm-grid-{}-expected.png", std::process::id())), expected.encode()).unwrap();
            panic!("{name}: {count} pixels differ, the first at {first:?}; see nterm-grid-{}-*.png in {}", std::process::id(), folder.display());
        }
        drawn
    }
}

/// What programs printed, and the name of each.
const CASES: &[(&str, &[u8])] = &[
    ("text", include_bytes!("cases/text.vt")),
    ("colors", include_bytes!("cases/colors.vt")),
    ("changed_colors", include_bytes!("cases/changed_colors.vt")),
    ("reversed", include_bytes!("cases/reversed.vt")),
    ("attributes", include_bytes!("cases/attributes.vt")),
    ("symbols", include_bytes!("cases/symbols.vt")),
    ("wide", include_bytes!("cases/wide.vt")),
    ("blanks", include_bytes!("cases/blanks.vt")),
    ("prompt", include_bytes!("cases/prompt.vt")),
    ("git_log", include_bytes!("cases/git_log.vt")),
];

fn case(name: &str) -> &'static [u8] {
    CASES.iter().find(|(case, _)| *case == name).unwrap().1
}

fn compare_cases(settings: &'static str, scale: f64, font_size: Option<f32>) {
    on_app_thread(move |fixture| {
        for (name, bytes) in CASES {
            let mut pair = Pair::new(fixture, settings, scale, font_size);
            pair.twin.write(bytes);
            let drawn = pair.compare(&format!("{name} ({settings:?}, scale {scale}, font {font_size:?})"), true, true);
            assert!(drawn.colors() > 2, "{name} drew nothing");
        }
    });
}

#[test]
fn every_case_is_drawn_as_a_terminal_draws_it() {
    compare_cases("", 1.0, None);
}

#[test]
fn every_case_is_drawn_the_same_with_the_padding_extended() {
    compare_cases("window-padding-color = extend", 1.0, None);
    compare_cases("window-padding-color = extend-always\nwindow-padding-balance = true", 1.0, None);
}

#[test]
fn every_case_is_drawn_the_same_at_another_size() {
    compare_cases("", 1.0, Some(18.0));
    compare_cases("", 1.5, None);
}

#[test]
fn every_case_is_drawn_the_same_with_other_settings() {
    compare_cases("background-opacity = 0.7\nbold-color = bright\nminimum-contrast = 3\ncursor-color = cell-foreground\ncursor-text = cell-background\nalpha-blending = linear-corrected", 1.0, None);
}

/// The padding is only extended from some rows, and a test in which it never
/// is would show nothing.
#[test]
fn the_edge_rows_reach_into_the_padding_only_when_extended() {
    on_app_thread(|fixture| {
        let corner = |settings, name| {
            let mut pair = Pair::new(fixture, settings, 1.0, None);
            pair.twin.write(case(name));
            pair.compare(name, true, true).rgba[..4].to_vec()
        };
        let extend = "window-padding-color = extend";
        assert_ne!(corner("", "blanks"), corner(extend, "blanks"));
        assert_eq!(corner("", "prompt"), corner(extend, "prompt"));
    });
}

#[test]
fn the_cursor_is_drawn_as_a_terminal_draws_it() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        // On the ligature, both cells of the wide character, colored text
        // and a blank. The twin is new for each: see
        // `a_terminal_keeps_a_ligature_as_it_was_when_the_cursor_moves_along_its_row`.
        for column in [3, 4, 8, 9, 12, 40] {
            pair.renew_twin();
            pair.twin.write("a => b 中 \x1b[31mred\x1b[0m".as_bytes());
            for shape in 1..=6 {
                pair.twin.write(format!("\x1b[1;{column}H\x1b[{shape} q").as_bytes());
                for (focused, blink_visible) in [(true, true), (true, false), (false, true)] {
                    pair.compare(&format!("cursor {shape} at {column}, {focused} {blink_visible}"), focused, blink_visible);
                }
            }
        }
        let shown = pair.compare("cursor shown", true, true);
        pair.twin.write(b"\x1b[?25l");
        let hidden = pair.compare("cursor hidden", true, true);
        assert!(shown != hidden);
        pair.twin.write(b"\x1b[?25h\x1b]12;#00ff00\x1b\\");
        assert!(shown != pair.compare("cursor colored", true, true));
        unsafe { ghostty_grid_twin_password_input(pair.twin.raw, true) };
        assert!(shown != pair.compare("password", true, true));
    });
}

/// The one difference that is known. Ghostty shapes text apart around the
/// cursor, but does not draw a row again when the cursor only moves along it
/// (`Terminal.setCursorPos`), so that a terminal shows the two characters of
/// a ligature that the cursor left, and a whole one that it moved onto, until
/// something else changes the row. A grid draws the row.
#[test]
fn a_terminal_keeps_a_ligature_as_it_was_when_the_cursor_moves_along_its_row() {
    on_app_thread(|fixture| {
        for (what, from, to) in [("off a ligature", 3, 20), ("onto a ligature", 20, 4)] {
            let mut pair = Pair::new(fixture, "", 1.0, None);
            pair.twin.write(format!("a => b\x1b[1;{from}H").as_bytes());
            pair.compare("before the cursor moves", true, true);
            pair.twin.write(format!("\x1b[1;{to}H").as_bytes());
            let terminal = pair.twin.draw(true, true);
            pair.grid.show(pair.twin.page()).unwrap();
            let grid = Image::take(&fixture.context, pair.grid.renderer.frame(&Look::plain(true, true)).unwrap());
            let (count, first) = grid.differing(&terminal);
            println!("cursor moved {what} along the row: {count} pixels differ, the first at {first:?}");
            assert!(count > 0, "Ghostty now draws the row again: the cursor's test needs no new twins");

            // Drawn from nothing, the terminal is as the grid.
            pair.renew_twin();
            pair.twin.write(format!("a => b\x1b[1;{to}H").as_bytes());
            assert_eq!(grid.differing(&pair.twin.draw(true, true)), (0, None));
        }
    });
}

/// Only what changed is given to the grid, so what it had is part of what it
/// shows.
#[test]
fn changes_are_drawn_as_a_terminal_draws_them() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "window-padding-color = extend", 1.0, None);
        let steps: &[(&str, &[u8])] = &[
            ("text", case("text")),
            ("one more word", b"word"),
            ("the cursor on a ligature", b"\r\n=> ->\x1b[2D"),
            ("the cursor off it", b"\x1b[1;1H"),
            ("a colored top row", b"\x1b[44m\x1b[2K\x1b[0m"),
            ("a style before the others", b"\x1b[1;1H\x1b[35;4mfirst\x1b[0m"),
            ("a palette color", b"\x1b]4;4;#aa5500\x1b\\"),
            ("a default color", b"\x1b]11;#202060\x1b\\"),
            ("scrolled", b"\x1b[99;1H\r\n\r\n\r\n"),
            ("the other screen", b"\x1b[?1049h\x1b[2;2Hother"),
            ("and back", b"\x1b[?1049l"),
            ("cleared", b"\x1b[H\x1b[2J"),
        ];
        for (name, bytes) in steps {
            pair.twin.write(bytes);
            pair.compare(name, true, true);
        }
    });
}

#[test]
fn a_grid_takes_another_size() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let [small, large] = [app.size(1.0, 40, 10), app.size(1.0, 100, 30)];
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, small).unwrap();
        for size in [small, large, small] {
            let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
            twin.write(case("git_log"));
            grid.resize(size);
            grid.show(twin.page()).unwrap();
            let drawn = Image::take(&fixture.context, grid.renderer.frame(&Look::plain(true, true)).unwrap());
            assert_eq!(drawn.differing(&twin.draw(true, true)), (0, None));
        }
    });
}

/// A pane is seldom a whole number of cells, so most changes of its size are
/// of the pixels around them alone: no row changes, and all are drawn again.
#[test]
fn a_grid_takes_a_size_of_as_many_cells() {
    on_app_thread(|fixture| {
        for settings in ["", "window-padding-color = extend", "window-padding-color = extend\nwindow-padding-balance = true"] {
            let app = App::new(settings);
            let [width, height] = app.size(1.0, 40, 10);
            let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, [width, height]).unwrap();
            for name in ["blanks", "prompt", "text"] {
                let mut before: Option<Page> = None;
                for size in [[width, height], [width + 3, height + 5], [width - 2, height - 4], [width + 1, height]] {
                    let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
                    twin.write(case(name));
                    let page = twin.page();
                    // The premise: as many cells, and no row to give again.
                    assert_eq!((page.columns, page.rows), (40, 10));
                    if let Some(before) = before.replace(page.clone()) {
                        assert!((0..10).all(|y| page.draws_as(&before, y)));
                    }
                    grid.resize(size);
                    grid.show(page).unwrap();
                    let drawn = Image::take(&fixture.context, grid.renderer.frame(&Look::plain(true, true)).unwrap());
                    assert_eq!(drawn.size, size);
                    assert_eq!(drawn.differing(&twin.draw(true, true)), (0, None), "{name} at {size:?}, {settings:?}");
                }
            }
        }
    });
}

/// The comparison can fail: one character that is another is found, and so
/// is one style.
#[test]
fn one_different_cell_is_found() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let expected = pair.twin.draw(true, true);
        let page = pair.twin.page();
        let mut draw = |page| {
            pair.grid.show(page).unwrap();
            Image::take(&fixture.context, pair.grid.renderer.frame(&Look::plain(true, true)).unwrap()).differing(&expected)
        };
        assert_eq!(draw(page.clone()), (0, None));

        let mut other = page.clone();
        let Text::Narrow(text) = &mut other.lines[0].spans[0].text else { panic!("expected text") };
        text.replace_range(4..5, "Q");
        let (count, first) = draw(other);
        println!("another character: {count} pixels differ, the first at {first:?}");
        assert!(count > 0);

        let mut other = page.clone();
        other.styles.push(lines::Style { background: Color::Rgb([1, 2, 3]), ..Default::default() });
        other.lines[1].spans[0].style = other.styles.len() as u16;
        assert!(draw(other).0 > 0);
        assert_eq!(draw(page), (0, None));
    });
}

#[test]
fn a_page_keeps_what_was_printed() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, app.size(1.0, 8, 6));
        twin.write("a  \x1b[31mb\x1b[0m\r\n".as_bytes());
        twin.write("\x1b]8;;http://x.y\x1b\\link\x1b]8;;\x1b\\ 中\r\n".as_bytes());
        twin.write("1234567中\r\ne\u{301}\x1b[48;5;9m\x1b[K\x1b[0m\r\n".as_bytes());
        let page = twin.page();
        let texts = |y: usize| page.lines[y].spans.iter().map(|span| span.text.clone()).collect::<Vec<_>>();
        assert_eq!((page.columns, page.rows), (8, 6));
        assert_eq!(texts(0), [Text::Narrow("a  ".into()), Text::Narrow("b".into())]);
        assert_eq!(page.style(&page.lines[0].spans[1]).unwrap().foreground, Color::Palette(1));
        assert_eq!(texts(1), [Text::Narrow("link".into()), Text::Narrow(" ".into()), Text::Wide("中".into())]);
        assert_eq!(page.lines[1].spans[0].link, 1);
        assert_eq!(page.links, ["http://x.y"]);
        assert_eq!(texts(2), [Text::Narrow("1234567".into()), Text::Filler]);
        assert!(page.lines[2].wraps && !page.lines[3].wraps);
        assert_eq!(texts(3), [Text::Wide("中".into())]);
        assert_eq!(texts(4), [Text::Cluster { text: "e\u{301}".into(), cells: 1 }, Text::Blank(7)]);
        assert_eq!(page.style(&page.lines[4].spans[1]).unwrap().background, Color::Palette(9));
        assert!(page.lines[5].spans.is_empty());
        assert_eq!((page.cursor.at, page.cursor.shape), (Some([0, 5]), CursorShape::Block));
    });
}

#[test]
fn a_page_ghostty_cannot_take_is_an_error() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let page = pair.twin.page();
        let mut wrong = page.clone();
        wrong.lines[0].spans[0].text = Text::Narrow("x".repeat(81));
        assert!(pair.grid.show(wrong).unwrap_err().contains("RowTooLong"));
        let mut wrong = page.clone();
        wrong.lines[0].spans[0].style = 9;
        assert!(pair.grid.show(wrong).unwrap_err().contains("InvalidStyle"));
        let mut wrong = page;
        wrong.cursor.at = Some([80, 0]);
        assert!(pair.grid.show(wrong).unwrap_err().contains("InvalidCursor"));
        pair.compare("after errors", true, true);
    });
}

#[test]
fn a_grid_gives_back_all_it_had_on_the_gpu() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let size = app.size(1.0, 80, 24);
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        twin.write(case("wide"));
        let page = twin.page();
        let before = fixture.context.usage();
        for _ in 0..50 {
            let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
            grid.show(page.clone()).unwrap();
            grid.draw(true, true).unwrap();
            assert!(fixture.context.usage().0 > before.0);
        }
        assert_eq!(fixture.context.usage(), before);
        // Several at once, of which one draws after another is gone.
        let mut grids: Vec<Grid> = (0..3).map(|_| Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap()).collect();
        for grid in &mut grids {
            grid.show(page.clone()).unwrap();
            grid.draw(true, true).unwrap();
        }
        drop(grids.remove(0));
        grids[0].draw(true, false).unwrap();
        drop(grids);
        assert_eq!(fixture.context.usage(), before);
        // One that never drew, and one that is dropped with a frame taken.
        drop(Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap());
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
        grid.show(page).unwrap();
        let frame = grid.renderer.frame(&Look::plain(true, true)).unwrap();
        drop(grid);
        assert_eq!(fixture.context.usage().0, before.0 + 1);
        assert!(Image::take(&fixture.context, frame).colors() > 2);
        assert_eq!(fixture.context.usage(), before);
    });
}

/// The images saved for later changes of the renderer. They are made with
/// Ghostty's own font, and only compared on the adapter they were made on:
/// others round colors otherwise. `NTERM_SAVE_IMAGES` makes them again.
#[test]
fn saved_images_are_drawn_again() {
    on_app_thread(|fixture| {
        let info = fixture.gpu.adapter.get_info();
        if info.device_type != egui_wgpu::wgpu::DeviceType::Cpu || !cfg!(windows) {
            println!("skipped: the images are for the software adapter, not {}", info.name);
            return;
        }
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grid/cases");
        for name in ["text", "colors", "attributes", "symbols", "blanks", "prompt"] {
            let mut pair = Pair::new(fixture, "window-padding-color = extend", 1.0, None);
            pair.twin.write(case(name));
            let drawn = pair.compare(name, true, true);
            let path = folder.join(name).with_extension("png");
            if std::env::var_os("NTERM_SAVE_IMAGES").is_some() {
                std::fs::write(path, drawn.encode()).unwrap();
                continue;
            }
            let saved = Image::decode(&std::fs::read(path).unwrap());
            assert_eq!(drawn.differing(&saved), (0, None), "{name}");
        }
    });
}

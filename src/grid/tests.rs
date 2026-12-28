//! What draws pages, and the threads that it is on. `screens` has the pictures that are
//! saved. What else is compared is compared with a `Terminal`: the same rows, drawn from
//! nothing and at once.
use super::draw::{Drawer, Scene};
use super::{Album, LinkCells, Look, Picture, Sheets, Theme, lines};
use crate::gpu::SharedGpu;
use crate::graphics::{Context, Frame};
use lines::pictures::Pictures;
use lines::{Color, Colors, CursorShape, Page, Text};
use std::cell::RefCell;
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
    fn ghostty_app_new(runtime: *const Runtime, config: Config) -> super::App;
    fn ghostty_app_free(app: super::App);
    fn ghostty_app_update_config(app: super::App, config: Config);
    fn ghostty_app_host_cells(app: super::App, x: f64, y: f64, result: *mut crate::ghostty_ffi::AppCells) -> bool;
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
                let gpu = SharedGpu::software().unwrap();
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
pub(crate) struct App(super::App, pub(crate) super::Threads, pub(crate) std::cell::Cell<u64>, Port);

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

    /// One as the daemon makes for a pane.
    fn terminal(&self, scale: f64, [columns, rows]: [u32; 2]) -> nterm_daemon::vt::Terminal {
        let cells = self.cells(scale);
        let size = nterm_session::protocol::Size { cols: columns as u16, rows: rows as u16, cell_width: cells.cell_width, cell_height: cells.cell_height };
        nterm_daemon::vt::Terminal::new(size, &crate::colors::terminal_settings(&super::Library::theme(self))).unwrap()
    }

    fn cells(&self, scale: f64) -> crate::ghostty_ffi::AppCells {
        let mut cells = crate::ghostty_ffi::AppCells::default();
        assert!(unsafe { ghostty_app_host_cells(self.0, scale, scale, &mut cells) });
        cells
    }
}

impl super::Library for App {
    fn app(&self) -> super::App {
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

/// What a pane's terminal has once something was printed in it, and what draws all of
/// that anew each time.
pub(crate) struct Terminal {
    vt: RefCell<nterm_daemon::vt::Terminal>,
    drawer: RefCell<Drawer>,
    context: Context,
    size: [u32; 2],
}

impl Terminal {
    fn new(app: &App, context: &Context, scale: f64, size: [u32; 2]) -> Self {
        Self::make(app, context, scale, size, false)
    }

    /// One of cells alone, as a page of npicker's is.
    pub(crate) fn bare(app: &App, context: &Context, scale: f64, size: [u32; 2]) -> Self {
        Self::make(app, context, scale, size, true)
    }

    fn make(app: &App, context: &Context, scale: f64, size: [u32; 2], bare: bool) -> Self {
        let cells = app.cells(scale);
        let edges = if bare { Default::default() } else { cells.edges };
        let columns = (size[0] - edges.left - edges.right) / cells.cell_width;
        let rows = (size[1] - edges.top - edges.bottom) / cells.cell_height;
        Self {
            vt: RefCell::new(app.terminal(scale, [columns, rows])),
            drawer: RefCell::new(app.drawer(context, scale, bare).unwrap()),
            context: context.clone(),
            size,
        }
    }

    pub(crate) fn write(&self, bytes: &[u8]) {
        let _ = self.vt.borrow_mut().feed(bytes);
    }

    pub(crate) fn page(&self) -> Page {
        self.vt.borrow_mut().read().expect("what a terminal shows").screen().page
    }

    pub(crate) fn draw(&self, focused: bool, blink_visible: bool) -> Image {
        self.draw_with(focused, blink_visible, &Default::default(), &Default::default())
    }

    fn draw_with(&self, focused: bool, blink_visible: bool, pictures: &Pictures, album: &Album) -> Image {
        let page = self.page();
        let every: Vec<u16> = (0..page.rows).collect();
        let look = Look::plain(focused, blink_visible);
        let scene = Scene { page: &page, changed: &every, pictures, album, look: &look, size: self.size };
        Image::of(&self.context, self.drawer.borrow_mut().draw(&scene).unwrap())
    }
}

#[derive(PartialEq)]
pub(crate) struct Image {
    pub(crate) size: [u32; 2],
    pub(crate) rgba: Vec<u8>,
}

impl Image {
    fn of(context: &Context, frame: Frame) -> Self {
        Self { size: frame.size, rgba: context.read(&frame) }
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

#[test]
fn a_page_keeps_what_was_printed() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let terminal = Terminal::new(&app, &fixture.context, 1.0, app.size(1.0, 8, 6));
        terminal.write("a  \x1b[31mb\x1b[0m\r\n".as_bytes());
        terminal.write("\x1b]8;;http://x.y\x1b\\link\x1b]8;;\x1b\\ 中\r\n".as_bytes());
        terminal.write("1234567中\r\ne\u{301}\x1b[48;5;9m\x1b[K\x1b[0m\r\n".as_bytes());
        let page = terminal.page();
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
fn a_drawer_gives_back_all_it_had_on_the_gpu() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let size = app.size(1.0, 80, 24);
        let page = {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
            terminal.write(case("wide"));
            terminal.page()
        };
        let before = fixture.context.usage();
        let new = || app.drawer(&fixture.context, 1.0, false).unwrap();
        for _ in 0..50 {
            let mut drawer = new();
            drop(drawer.show(page.clone(), size).unwrap());
            assert!(fixture.context.usage().0 > before.0);
        }
        assert_eq!(fixture.context.usage(), before);
        // Several at once, of which one draws after another is gone.
        let mut drawers: Vec<Drawer> = (0..3).map(|_| new()).collect();
        for drawer in &mut drawers {
            drawer.show(page.clone(), size).unwrap();
        }
        drop(drawers.remove(0));
        drawers[0].show(page.clone(), size).unwrap();
        drop(drawers);
        assert_eq!(fixture.context.usage(), before);
        // One that never drew, and one that is dropped with a frame taken.
        drop(new());
        let mut drawer = new();
        let frame = drawer.show(page, size).unwrap();
        drop(drawer);
        assert_eq!(fixture.context.usage().0, before.0 + 1);
        assert!(Image::of(&fixture.context, frame).colors() > 2);
        assert_eq!(fixture.context.usage(), before);
    });
}

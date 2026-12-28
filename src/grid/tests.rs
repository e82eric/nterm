//! What draws pages, and the threads that it is on. `screens` has the pictures that are
//! saved. What else is compared is compared with a `Terminal`: the same rows, drawn from
//! nothing and at once.
use super::style::Fits;
use super::{Album, Drawer, LinkCells, Look, Picture, Scene, TerminalStyle, lines};
use crate::gpu::SharedGpu;
use crate::graphics::{Context, Frame};
use lines::pictures::Pictures;
use nfm_page_renderer::Host as _;
use lines::{Color, CursorShape, Page, Text};
use std::cell::RefCell;
use std::sync::{Mutex, OnceLock, mpsc};

mod drawer;
mod page_timing;
mod pictures;
pub(crate) mod pages;
mod rows;
mod screens;
mod timing;
mod uneven;

pub(crate) struct Fixture {
    pub(crate) gpu: SharedGpu,
    pub(crate) context: Context,
}

type Job = Box<dyn FnOnce(&Fixture) + Send>;

/// Run `test` on the one thread that has the GPU.
pub(crate) fn on_app_thread(test: impl FnOnce(&Fixture) + Send + 'static) {
    static JOBS: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        // As large as the program's own: see build.rs.
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                let gpu = SharedGpu::software().unwrap();
                let context = gpu.readable_context();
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

pub(crate) type App = TerminalStyle;

impl App {
    /// With the settings a test gives, as Ghostty has them in a file: those of colors
    /// are read as a theme.
    pub(crate) fn new(settings: &str) -> Self {
        let (mut families, mut size, mut colors) = (Vec::new(), None, String::new());
        for line in settings.lines() {
            match line.split_once(" = ").unwrap() {
                ("font-family", family) => families.push(family.into()),
                ("font-size", points) => size = Some(points.parse().unwrap()),
                _ => colors += &format!("{line}\n"),
            }
        }
        let (theme, wrong) = crate::themes::read(&colors);
        assert!(wrong.is_empty(), "{wrong:?}");
        Self::with(families, size, [5.0, 3.0], theme)
    }

    /// Have other settings, as the program does when its configuration is loaded
    /// again.
    fn configure(&self, settings: &str) {
        self.become_like(&Self::new(settings));
    }

    /// The pixels that `columns` by `rows` cells take at `scale`, with a few
    /// left over as a pane has.
    fn size(&self, scale: f64, columns: u32, rows: u32) -> [u32; 2] {
        let Fits { cell, edge } = self.fits(scale as f32).unwrap();
        [columns * cell[0] + 2 * edge[0] + 3, rows * cell[1] + 2 * edge[1] + 7]
    }

    fn drawer_of(&self, context: &Context, scale: f64, bare: bool) -> Result<Drawer, String> {
        if bare { self.bare_drawer(context, scale as f32) } else { self.drawer(context, scale as f32) }
    }

    /// One as the daemon makes for a pane.
    fn terminal(&self, scale: f64, [columns, rows]: [u32; 2]) -> nterm_daemon::vt::Terminal {
        let [cell_width, cell_height] = self.fits(scale as f32).unwrap().cell;
        let size = nterm_session::protocol::Size { cols: columns as u16, rows: rows as u16, cell_width, cell_height };
        nterm_daemon::vt::Terminal::new(size, &self.terminal_settings()).unwrap()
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
        let Fits { cell, edge } = app.fits(scale as f32).unwrap();
        let edge = if bare { [0, 0] } else { edge };
        let [columns, rows] = [0, 1].map(|axis| (size[axis] - 2 * edge[axis]) / cell[axis]);
        Self {
            vt: RefCell::new(app.terminal(scale, [columns, rows])),
            drawer: RefCell::new(app.drawer_of(context, scale, bare).unwrap()),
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
        let scene = Scene { page: &page, changed: &every, pictures, album, figures: &Default::default(), look: &look, size: self.size };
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
        let new = || app.drawer_of(&fixture.context, 1.0, false).unwrap();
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

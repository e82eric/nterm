//! How long a pane's picture takes. Run it in a release build
//! while nothing else is busy:
//!
//! ```text
//! cargo test --release --bin nterm grid::tests::screens::speed -- --ignored --nocapture
//! ```
use super::super::timing::{report, screen, settle, timed};
use super::*;
use std::time::Duration;

/// In pixels, with the padding.
const SIZES: [[u32; 2]; 2] = [[1500, 950], [3812, 1937]];

/// How long drawing takes until it returns, and until the GPU is done as well.
/// A software adapter does the GPU's work on the CPU.
#[derive(Default)]
struct Times {
    returned: Vec<Duration>,
    done: Vec<Duration>,
}

impl Times {
    fn add(&mut self, fixture: &Fixture, draw: impl FnOnce()) {
        settle(fixture);
        let mut returned = Default::default();
        self.done.push(timed(|| {
            returned = timed(draw);
            settle(fixture);
        }));
        self.returned.push(returned);
    }

    fn report(self, what: &str) {
        report(&format!("{what}, returned"), self.returned);
        report(&format!("{what}, drawn"), self.done);
    }
}

/// A terminal that is written to, each time with words that were never there:
/// what draws them has yet to shape them.
struct Written {
    terminal: Terminal,
    cells: [u32; 2],
    seed: u32,
}

impl Written {
    fn new(fixture: &Fixture, app: &App, size: [u32; 2]) -> Self {
        let cells = app.cells(1.0);
        let columns = (size[0] - cells.edges.left - cells.edges.right) / cells.cell_width;
        let rows = (size[1] - cells.edges.top - cells.edges.bottom) / cells.cell_height;
        let terminal = Terminal::new(app, &fixture.context, 1.0, size);
        assert_eq!([terminal.page().columns, terminal.page().rows].map(u32::from), [columns, rows]);
        Self { terminal, cells: [columns, rows], seed: 0 }
    }

    fn words(&mut self, rows: u32) -> String {
        self.seed += 1;
        screen(self.seed, [self.cells[0], rows])
    }

    fn page(&mut self) -> Page {
        let words = self.words(self.cells[1]);
        self.print(&words)
    }

    /// The same page with another row `y`.
    fn row(&mut self, y: u32) -> Page {
        let words = self.words(1).replace("\x1b[1;1H", &format!("\x1b[{};1H", y + 1));
        self.print(&words)
    }

    /// The same page further by a row, with another at the end.
    fn scrolled(&mut self) -> Page {
        self.print(&format!("\x1b[{};1H\n", self.cells[1]));
        self.row(self.cells[1] - 1)
    }

    fn print(&self, text: &str) -> Page {
        self.terminal.write(text.as_bytes());
        self.terminal.page()
    }
}

/// A drawer that has drawn nothing, for a pane.
fn new(fixture: &Fixture, app: &App) -> Drawer {
    app.drawer(&fixture.context, 1.0, false).unwrap()
}

fn show(drawer: &mut Drawer, page: &Page, changed: &[u16], size: [u32; 2]) {
    let (pictures, album) = Default::default();
    let look = Look::plain(true, true);
    drop(drawer.draw(&Scene { page, changed, pictures: &pictures, album: &album, look: &look, size }).unwrap());
}

#[test]
#[ignore = "measures"]
fn of_a_pane() {
    on_app_thread(|fixture| {
        println!("On {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        for size in SIZES {
            let app = App::new("");
            let mut written = Written::new(fixture, &app, size);
            let [columns, rows] = written.cells;
            let name = |what: &str| format!("{}x{} ({columns}x{rows} cells), {what}", size[0], size[1]);
            let every: Vec<u16> = (0..rows as u16).collect();

            // What a pane that opens waits for: its textures are made, and it
            // shapes its text and draws.
            let page = written.page();
            let mut first: [Times; 2] = Default::default();
            for _ in 0..11 {
                // With nothing in its font yet.
                let app = App::new("");
                // The font has its glyphs for as long as something draws with it.
                let mut drawers = Vec::new();
                for times in &mut first {
                    times.add(fixture, || {
                        let mut drawer = new(fixture, &app);
                        show(&mut drawer, &page, &every, size);
                        drawers.push(drawer);
                    });
                }
            }
            for (what, times) in ["made and drawn first, with glyphs to load", "made and drawn first, with the glyphs there"].into_iter().zip(first) {
                times.report(&name(what));
            }

            settle(fixture);
            let before = fixture.context.usage().1;
            let mut drawer = new(fixture, &app);
            show(&mut drawer, &page, &every, size);
            let memory = fixture.context.usage().1 - before;
            let mut time = |what: &str, changed: &[u16], next: &mut dyn FnMut() -> Page| {
                let mut times = Times::default();
                for _ in 0..30 {
                    let page = next();
                    times.add(fixture, || show(&mut drawer, &page, changed, size));
                }
                times.report(&name(what));
            };
            time("everything changed", &every, &mut || written.page());
            time("scrolled by a row", &every, &mut || written.scrolled());
            time("a changed row", &[20], &mut || written.row(20));
            time("nothing changed", &[], &mut || written.print(""));
            println!("{}, {:.1} MiB", name("the GPU's memory after its first picture"), memory as f64 / f64::from(1 << 20));
        }
    });
}

/// How long each of several takes that draw at once, all of them words that are
/// new.
#[test]
#[ignore = "measures"]
fn of_many_at_once() {
    const AT_ONCE: usize = 6;
    on_app_thread(|fixture| {
        for size in SIZES {
            let app = App::new("");
            let mut written = Written::new(fixture, &app, size);
            let pages: Vec<Vec<Page>> = (0..AT_ONCE).map(|_| (0..16).map(|_| written.page()).collect()).collect();
            let mut drawers: Vec<Drawer> = pages.iter().map(|_| new(fixture, &app)).collect();
            let start = std::sync::Barrier::new(AT_ONCE);
            let times: Vec<Duration> = std::thread::scope(|scope| {
                let threads: Vec<_> = drawers.iter_mut().zip(&pages).map(|(drawer, pages)| {
                    let start = &start;
                    scope.spawn(move || {
                        let every: Vec<u16> = (0..pages[0].rows).collect();
                        let mut times = Vec::new();
                        for page in pages {
                            start.wait();
                            times.push(timed(|| show(drawer, page, &every, size)));
                            // The GPU is not to be busy with one as another is timed.
                            start.wait();
                            settle(fixture);
                        }
                        times
                    })
                }).collect();
                // The first loads glyphs.
                threads.into_iter().flat_map(|thread| thread.join().unwrap().split_off(1)).collect()
            });
            report(&format!("{}x{}, {AT_ONCE} at once, everything changed, returned", size[0], size[1]), times);
        }
    });
}

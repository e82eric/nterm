//! How long a way to draw takes for a pane's picture. Run it in a release build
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
        let terminal = Terminal::new(app, &fixture.context, 1.0, None, size);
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

fn measure(kind: &'static Kind) {
    on_app_thread(move |fixture| {
        println!("{} on {}, debug build: {}", kind.name, fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        for size in SIZES {
            // With nothing in its font yet, for each time.
            let made = || Made { app: Rc::new(App::new("")), scale: 1.0, bare: false };
            let one = made();
            let mut written = Written::new(fixture, &one.app, size);
            let [columns, rows] = written.cells;
            let name = |what: &str| format!("{} {}x{} ({columns}x{rows} cells), {what}", kind.name, size[0], size[1]);
            let every: Vec<u16> = (0..rows as u16).collect();
            let none = Default::default();
            fn showing<'a>(page: &'a Page, changed: &'a [u16], (pictures, album): &'a (Pictures, Album), size: [u32; 2]) -> Shown<'a> {
                Shown { page, changed, pictures, album, look: Look::plain(true, true), size, terminal: None }
            }

            // What a pane that opens waits for: it is made, with its shaders
            // and textures, shapes its text and draws.
            let page = written.page();
            let (mut fresh, mut loaded) = (Times::default(), Times::default());
            for _ in 0..11 {
                let made = made();
                // The font has its glyphs for as long as something draws with it.
                let mut ways = Vec::new();
                for times in [&mut fresh, &mut loaded] {
                    times.add(fixture, || {
                        let mut way = (kind.make)(fixture, &made);
                        way.draw(&showing(&page, &every, &none, size)).unwrap();
                        ways.push(way);
                    });
                }
            }
            fresh.report(&name("made and drawn first, with glyphs to load"));
            loaded.report(&name("made and drawn first, with the glyphs there"));

            settle(fixture);
            let before = fixture.context.usage().2;
            let mut way = (kind.make)(fixture, &one);
            way.draw(&showing(&page, &every, &none, size)).unwrap();
            let memory = fixture.context.usage().2 - before;
            let mut time = |what: &str, changed: &[u16], next: &mut dyn FnMut() -> Page| {
                let mut times = Times::default();
                for _ in 0..30 {
                    let page = next();
                    times.add(fixture, || way.draw(&showing(&page, changed, &none, size)).unwrap());
                }
                times.report(&name(what));
            };
            time("everything changed", &every, &mut || written.page());
            time("scrolled by a row", &every, &mut || written.scrolled());
            time("a changed row", &[20], &mut || written.row(20));
            time("nothing changed", &[], &mut || written.print(""));
            println!("{}: {:.1} MiB", name("the GPU's memory after its first picture"), memory as f64 / f64::from(1 << 20));
        }
    });
}

#[test]
#[ignore = "measures"]
fn of_the_grid() {
    measure(&NOW);
}

/// What the grid's times can be told apart into, and those of a terminal that
/// Ghostty draws itself.
#[test]
#[ignore = "measures"]
fn of_the_rows_and_of_a_terminal() {
    on_app_thread(|fixture| {
        for size in SIZES {
            let made = Made { app: Rc::new(App::new("")), scale: 1.0, bare: false };
            let mut written = Written::new(fixture, &made.app, size);
            let mut grid = Kept::new(&fixture.context, &made);
            grid.renderer.resize(size);
            let every: Vec<u16> = (0..written.cells[1] as u16).collect();
            let mut given = Vec::new();
            let mut terminal = Times::default();
            for _ in 0..30 {
                let page = written.page();
                given.push(timed(|| grid.renderer.give(&page, &every).unwrap()));
                let mut frame = GpuFrame::default();
                terminal.add(fixture, || unsafe {
                    let raw = written.terminal.raw;
                    assert!(ghostty_grid_twin_draw(raw, true, true) && ghostty_grid_twin_take_frame(raw, &mut frame));
                });
                unsafe { fixture.context.release(frame.texture) };
            }
            report(&format!("{}x{}, giving a grid every row", size[0], size[1]), given);
            terminal.report(&format!("{}x{}, a terminal with everything changed", size[0], size[1]));
        }
    });
}

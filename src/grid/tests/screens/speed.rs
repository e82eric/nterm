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

/// Time the `kinds` in turn, so that what else is busy slows all of them.
fn measure(kinds: &'static [&'static Kind]) {
    on_app_thread(move |fixture| {
        println!("On {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        for size in SIZES {
            // With nothing in its font yet, for each time.
            let made = || Made { app: Rc::new(App::new("")), scale: 1.0, bare: false };
            let one: Vec<Made> = kinds.iter().map(|_| made()).collect();
            let mut written = Written::new(fixture, &one[0].app, size);
            let [columns, rows] = written.cells;
            let name = |kind: &Kind, what: &str| format!("{}x{} ({columns}x{rows} cells), {what}: {}", size[0], size[1], kind.name);
            let every: Vec<u16> = (0..rows as u16).collect();
            let none = Default::default();
            fn showing<'a>(page: &'a Page, changed: &'a [u16], (pictures, album): &'a (Pictures, Album), size: [u32; 2]) -> Shown<'a> {
                Shown { page, changed, pictures, album, look: Look::plain(true, true), size, terminal: None }
            }
            // Which goes first is another each time.
            let turns = |i: usize| (0..kinds.len()).map(move |k| (k + i) % kinds.len());

            // What a pane that opens waits for: it is made, with its shaders
            // and textures, shapes its text and draws.
            let page = written.page();
            let mut first: Vec<[Times; 2]> = kinds.iter().map(|_| Default::default()).collect();
            for i in 0..11 {
                for k in turns(i) {
                    let made = made();
                    // The font has its glyphs for as long as something draws with it.
                    let mut ways = Vec::new();
                    for times in &mut first[k] {
                        times.add(fixture, || {
                            let mut way = (kinds[k].make)(fixture, &made);
                            way.draw(&showing(&page, &every, &none, size)).unwrap();
                            ways.push(way);
                        });
                    }
                }
            }
            let mut all = [Vec::new(), Vec::new()];
            for of_kind in first {
                all.iter_mut().zip(of_kind).for_each(|(all, times)| all.push(times));
            }
            for (what, all) in ["made and drawn first, with glyphs to load", "made and drawn first, with the glyphs there"].into_iter().zip(all) {
                kinds.iter().zip(all).for_each(|(kind, times)| times.report(&name(kind, what)));
            }

            let mut memory = Vec::new();
            let mut ways: Vec<Box<dyn Way>> = Vec::new();
            for (kind, made) in kinds.iter().zip(&one) {
                settle(fixture);
                let before = fixture.context.usage().2;
                let mut way = (kind.make)(fixture, made);
                way.draw(&showing(&page, &every, &none, size)).unwrap();
                memory.push(fixture.context.usage().2 - before + way.memory());
                ways.push(way);
            }
            let mut time = |what: &str, changed: &[u16], next: &mut dyn FnMut() -> Page| {
                let mut times: Vec<Times> = kinds.iter().map(|_| Times::default()).collect();
                for i in 0..30 {
                    let page = next();
                    for k in turns(i) {
                        times[k].add(fixture, || ways[k].draw(&showing(&page, changed, &none, size)).unwrap());
                    }
                }
                kinds.iter().zip(times).for_each(|(kind, times)| times.report(&name(kind, what)));
            };
            time("everything changed", &every, &mut || written.page());
            time("scrolled by a row", &every, &mut || written.scrolled());
            time("a changed row", &[20], &mut || written.row(20));
            time("nothing changed", &[], &mut || written.print(""));
            for (kind, memory) in kinds.iter().zip(memory) {
                println!("{}, {:.1} MiB", name(kind, "the GPU's memory after its first picture"), memory as f64 / f64::from(1 << 20));
            }
        }
    });
}

#[test]
#[ignore = "measures"]
fn of_the_grid_and_of_the_other() {
    measure(&[&NOW, &OTHER]);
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

/// How long each of several takes that draw at once, all of them words that are
/// new.
#[test]
#[ignore = "measures"]
fn of_many_at_once() {
    const AT_ONCE: usize = 6;
    fn measure<W: Way + Send>(name: &str, fixture: &Fixture, make: fn(&Context, &Made) -> W, app: &Rc<App>, pages: &[Vec<Page>], size: [u32; 2]) {
        let made = Made { app: app.clone(), scale: 1.0, bare: false };
        let mut ways: Vec<W> = pages.iter().map(|_| make(&fixture.context, &made)).collect();
        let start = std::sync::Barrier::new(pages.len());
        let times: Vec<Duration> = std::thread::scope(|scope| {
            let threads: Vec<_> = ways.iter_mut().zip(pages).map(|(way, pages)| {
                let start = &start;
                scope.spawn(move || {
                    let every: Vec<u16> = (0..pages[0].rows).collect();
                    let (pictures, album) = Default::default();
                    let mut times = Vec::new();
                    for page in pages {
                        start.wait();
                        let shown = Shown { page, changed: &every, pictures: &pictures, album: &album, look: Look::plain(true, true), size, terminal: None };
                        times.push(timed(|| way.draw(&shown).unwrap()));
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
        report(&format!("{}x{}, {AT_ONCE} at once, everything changed: {name}, returned", size[0], size[1]), times);
    }
    on_app_thread(|fixture| {
        for size in SIZES {
            let app = Rc::new(App::new(""));
            let mut written = Written::new(fixture, &app, size);
            for _ in 0..2 {
                let pages: Vec<Vec<Page>> = (0..AT_ONCE).map(|_| (0..16).map(|_| written.page()).collect()).collect();
                measure("grid", fixture, Kept::new, &app, &pages, size);
                measure("port", fixture, Ported::new, &app, &pages, size);
            }
        }
    });
}

//! How long a way to draw takes for a pane's picture. Run it in a release build
//! while nothing else is busy:
//!
//! ```text
//! cargo test --release --bin nterm grid::tests::screens::speed -- --ignored --nocapture
//! ```
use super::super::timing::{report, screen, settle, timed};
use super::*;

/// In pixels, with the padding.
const SIZES: [[u32; 2]; 2] = [[1500, 950], [3812, 1937]];

/// How long drawing takes until it returns, and until the GPU is done as well.
/// A software adapter does the GPU's work on the CPU.
#[derive(Default)]
struct Times {
    returned: Vec<std::time::Duration>,
    done: Vec<std::time::Duration>,
}

impl Times {
    fn add(&mut self, fixture: &Fixture, way: &mut dyn Way, shown: &Shown<'_>) {
        settle(fixture);
        let mut returned = Default::default();
        self.done.push(timed(|| {
            returned = timed(|| way.draw(shown).unwrap());
            settle(fixture);
        }));
        self.returned.push(returned);
    }

    fn report(self, what: &str) {
        report(&format!("{what}, returned"), self.returned);
        report(&format!("{what}, drawn"), self.done);
    }
}

fn measure(kind: &'static Kind) {
    on_app_thread(move |fixture| {
        println!("{} on {}, debug build: {}", kind.name, fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        for size in SIZES {
            // With nothing in its font yet, for each time.
            let app = || Rc::new(App::new(""));
            let one = app();
            let cells = one.cells(1.0);
            let [columns, rows] = [
                (size[0] - cells.edges.left - cells.edges.right) / cells.cell_width,
                (size[1] - cells.edges.top - cells.edges.bottom) / cells.cell_height,
            ];
            let name = |what: &str| format!("{} {}x{} ({columns}x{rows} cells), {what}", kind.name, size[0], size[1]);
            let terminal = Terminal::new(&one, &fixture.context, 1.0, None, size);
            let print = |text: &str| {
                terminal.write(text.as_bytes());
                terminal.page()
            };
            let pages = [1, 2].map(|seed| print(&screen(seed, [columns, rows])));
            assert_eq!([pages[0].columns, pages[0].rows].map(u32::from), [columns, rows]);
            let every: Vec<u16> = (0..pages[0].rows).collect();
            let none = Default::default();
            fn showing<'a>(page: &'a Page, changed: &'a [u16], (pictures, album): &'a (Pictures, Album), size: [u32; 2]) -> Shown<'a> {
                Shown { page, changed, pictures, album, look: Look::plain(true, true), size, terminal: None }
            }

            let (mut fresh, mut loaded) = (Times::default(), Times::default());
            for _ in 0..11 {
                let app = app();
                // The font has its glyphs for as long as something draws with it.
                let mut first = (kind.make)(fixture, &app, 1.0);
                fresh.add(fixture, &mut *first, &showing(&pages[0], &every, &none, size));
                loaded.add(fixture, &mut *(kind.make)(fixture, &app, 1.0), &showing(&pages[0], &every, &none, size));
            }
            fresh.report(&name("the first, with glyphs to load"));
            loaded.report(&name("the first of another grid, with the glyphs there"));

            let mut way = (kind.make)(fixture, &one, 1.0);
            let (mut all, mut row, mut same) = (Times::default(), Times::default(), Times::default());
            for i in 0..=30 {
                way.draw(&showing(&pages[i % 2], &every, &none, size)).unwrap();
                all.add(fixture, &mut *way, &showing(&pages[(i + 1) % 2], &every, &none, size));
            }
            let mut page = pages[0].clone();
            way.draw(&showing(&page, &every, &none, size)).unwrap();
            for i in 0..30 {
                page.lines[20].spans.clone_from(&pages[0].lines[i % 20].spans);
                row.add(fixture, &mut *way, &showing(&page, &[20], &none, size));
                same.add(fixture, &mut *way, &showing(&page, &[], &none, size));
            }
            // By one row each time, with another at the end.
            let mut scrolled = Times::default();
            for i in 0..30 {
                page.lines.rotate_left(1);
                *page.lines.last_mut().unwrap() = pages[0].lines[i % 20].clone();
                scrolled.add(fixture, &mut *way, &showing(&page, &every, &none, size));
            }
            all.report(&name("everything changed"));
            scrolled.report(&name("scrolled by a row"));
            row.report(&name("a changed row"));
            same.report(&name("nothing changed"));
        }
    });
}

#[test]
#[ignore = "measures"]
fn of_the_grid() {
    measure(&NOW);
}

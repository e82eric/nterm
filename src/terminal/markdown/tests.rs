use super::*;
use crate::grid::tests::{App, Fixture, Terminal, on_app_thread};
use crate::grid::{cells, lines};
use egui::{Event, Key, Modifiers, Shape};
use nfm_egui::copy_document::CopyDocument;

mod drawing_thread;
mod timing;

const DIAGRAM: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"260\" height=\"110\"><rect width=\"260\" height=\"110\" fill=\"#335577\"/></svg>";

fn bundle(text: &str) -> Bundle {
    let files = [("index.md", text), ("one.svg", DIAGRAM)];
    Bundle::of(files.map(|(name, text)| (name.to_owned(), text.as_bytes().to_vec()))).unwrap()
}

/// The text its page has once the document last asked for is made.
fn text(page: &Markdown, holds: &str) -> bool {
    (0..500).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        page.writer.document().is_some_and(|document| {
            let layout = document.layout(80, &nfm_egui::Cancellation::never()).unwrap();
            let line = |row| layout.text_row(row as u64).unwrap().unwrap().text.text;
            (0..layout.total_rows()).any(|row| line(row).contains(holds))
        })
    })
}

/// An app whose terminals have the colors of the pages here.
fn app(settings: &str) -> Rc<App> {
    let hex = |color: egui::Color32| format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
    let colors = crate::colors::palette();
    Rc::new(App::new(&format!("background = {}\nforeground = {}\n{settings}", hex(colors.background), hex(colors.text))))
}

const DOCUMENT: &str = "# A page, as it is

Some **bold**, *leaning* and ~~struck~~ text with `code => in it`, a
[link](https://example.com/somewhere) and 猫犬 wide ones, e\u{301} and 👩‍🚀.

## Diagram

![one https://example.com/two three](one.svg)

- a list
  - in a list, which goes on for long enough to be wrapped at the edge of its pane
1. and numbers

> quoted text, and
> more of it

```rust
fn main() {
    let boxes = \"┌─┬─┐ │█│ └─┴─┘\"; // https://example.com/code
}
```

| one | two |
|-----|----:|
| 猫  |   2 |
| b   |  34 |

the end
";

/// Where a diagram's picture is, if `shape` is one.
fn picture(shape: &Shape) -> Option<egui::Rect> {
    match shape {
        Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => Some(mesh.calc_bounds()),
        _ => None,
    }
}

/// A markdown pane with no window around it.
struct Pane {
    page: Markdown,
    ctx: egui::Context,
    rect: egui::Rect,
    /// What was drawn last.
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Pane {
    /// `size` is in points.
    fn new(fixture: &Fixture, app: &Rc<App>, text: &str, scale: f32, size: [f32; 2]) -> Self {
        let page = Markdown::new(bundle(text), Rc::new(Painter::new(app.clone(), &fixture.context)));
        let last = text.lines().last().unwrap();
        assert!(self::text(&page, last));
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        // Where a pane may well be: on a whole pixel, at no whole point.
        let at = (egui::vec2(41.0, 33.0) / scale).to_pos2();
        let mut pane = Self { page, ctx, rect: egui::Rect::from_min_size(at, size.into()), shapes: Vec::new() };
        // The scale is that of the frame after it was set.
        pane.frame(&[]);
        pane.frame(&[]);
        pane
    }

    /// A pass of the window's with `keys`, and what it shows once the thread
    /// that draws the page is done with it.
    fn frame(&mut self, keys: &[(Key, bool, &str)]) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = self.pass(keys);
        while self.page.painter.settle() {
            shapes = self.pass(&[]);
        }
        shapes
    }

    /// One pass of the window's, which may show an earlier page.
    fn pass(&mut self, keys: &[(Key, bool, &str)]) -> Vec<egui::epaint::ClippedShape> {
        let mut events = Vec::new();
        for &(key, shift, text) in keys {
            let modifiers = Modifiers { shift, ..Default::default() };
            events.push(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
            if !text.is_empty() {
                events.push(Event::Text(text.into()));
            }
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(3000.0, 3000.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut output = self.ctx.run_ui(input, |ui| {
            self.page.place(ui.ctx(), self.rect, None, true, true);
            self.page.keys(ui.ctx());
            self.page.paint(ui);
        });
        output.textures_delta.clear();
        self.shapes.clone_from(&output.shapes);
        output.shapes
    }

    /// Type the keys that lead to `state`, a frame for each, and wait until
    /// it is there: a search is made on a thread of its own.
    fn reach(&mut self, state: &State) {
        for key in state.keys {
            self.frame(std::slice::from_ref(key));
        }
        for _ in 0..400 {
            self.frame(&[]);
            if (state.reached)(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("not reached: {}", state.name);
    }

    /// Wait until the diagram is drawn. Gives what is shown then.
    fn diagram_ready(&mut self) -> Vec<egui::epaint::ClippedShape> {
        for _ in 0..400 {
            let shapes = self.pass(&[]);
            if shapes.iter().any(|shape| picture(&shape.shape).is_some()) {
                return shapes;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no diagram");
    }

    /// Whether npicker says `text` over the page.
    fn says(&self, text: &str) -> bool {
        self.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(said) if said.galley.text().contains(text)))
    }

    fn callbacks(&self) -> usize {
        self.shapes.iter().filter(|shape| matches!(shape.shape, Shape::Callback(_))).count()
    }

    /// The cells of the page last asked for that have `color` behind them.
    fn marked(&self, color: egui::Color32) -> usize {
        self.page.painter.page().unwrap().cells.iter().filter(|cell| cell.background == color).count()
    }

    fn selected(&self) -> usize {
        self.marked(self.page.appearance.palette.preview_selection_background)
    }

    fn shows(&self, text: &str) -> bool {
        let page = self.page.painter.page().unwrap();
        page.cells.chunks(page.columns).any(|row| row.iter().map(|cell| cell.text.as_str()).collect::<String>().contains(text))
    }

    /// The rows it had drawn last.
    fn rows(&self) -> lines::Page {
        cells::rows(&self.page.painter.page().unwrap())
    }
}

/// What a pane is in the middle of, the keys that lead to it from the state
/// before, and what shows that they have.
struct State {
    name: &'static str,
    keys: &'static [(Key, bool, &'static str)],
    reached: fn(&Pane) -> bool,
}

const STATES: &[State] = &[
    State { name: "at the top", keys: &[], reached: |pane| pane.shows("A page, as it is") },
    State {
        name: "the cursor on a word",
        keys: &[(Key::J, false, "j"), (Key::J, false, "j"), (Key::W, false, "w")],
        reached: |pane| pane.marked(crate::colors::palette().copy_cursor_background.unwrap_or(crate::colors::palette().accent)) == 1,
    },
    State {
        name: "characters selected over lines",
        keys: &[(Key::V, false, "v"), (Key::J, false, "j"), (Key::W, false, "w")],
        reached: |pane| pane.selected() > 20,
    },
    State {
        name: "lines selected",
        keys: &[(Key::V, true, "V"), (Key::K, false, "k"), (Key::K, false, "k"), (Key::K, false, "k"), (Key::K, false, "k")],
        reached: |pane| pane.selected() > 200 && pane.shows("Some bold"),
    },
    State { name: "nothing selected", keys: &[(Key::Escape, false, "")], reached: |pane| pane.selected() == 0 },
    State {
        name: "matches of a search",
        keys: &[(Key::Slash, false, "/"), (Key::O, false, "on")],
        reached: |pane| pane.says("/on") && pane.marked(crate::colors::palette().search_match_background) >= 4,
    },
    State {
        name: "one of them",
        keys: &[(Key::Enter, false, ""), (Key::N, false, "n")],
        reached: |pane| !pane.says("/on") && pane.marked(crate::colors::palette().search_match_background) >= 4,
    },
    State {
        name: "quick select",
        keys: &[(Key::Escape, false, ""), (Key::G, false, "g"), (Key::G, false, "g"), (Key::Y, true, "Y")],
        reached: |pane| pane.says("QUICK SELECT") && pane.callbacks() > 1,
    },
    State { name: "the end", keys: &[(Key::Escape, false, ""), (Key::G, true, "G")], reached: |pane| pane.shows("the end") },
];

/// `page` as a program would print it.
fn printed(page: &lines::Page) -> Vec<u8> {
    use lines::{Color, Style, Text};
    use std::fmt::Write as _;
    let mut out = String::from("\x1b[?25l\x1b[?7l");
    for (y, line) in page.lines.iter().enumerate() {
        write!(out, "\x1b[{};1H", y + 1).unwrap();
        for span in &line.spans {
            let style = page.style(span).copied().unwrap_or_default();
            out += "\x1b[0";
            let flags = [
                (Style::BOLD, 1),
                (Style::FAINT, 2),
                (Style::ITALIC, 3),
                (Style::INVERSE, 7),
                (Style::INVISIBLE, 8),
                (Style::STRIKETHROUGH, 9),
            ];
            for (_, code) in flags.iter().filter(|(flag, _)| style.flags & flag != 0) {
                write!(out, ";{code}").unwrap();
            }
            if style.underline == lines::Underline::Single {
                out += ";4";
            }
            for (color, code) in [(style.foreground, 38), (style.background, 48), (style.underline_color, 58)] {
                match color {
                    Color::Rgb([r, g, b]) => write!(out, ";{code};2;{r};{g};{b}").unwrap(),
                    Color::Default => {}
                    Color::Palette(_) => panic!("npicker's colors are its own"),
                }
            }
            out += "m";
            match &span.text {
                Text::Narrow(text) | Text::Wide(text) | Text::Cluster { text, .. } => out += text,
                Text::Blank(cells) => write!(out, "\x1b[{cells}X\x1b[{cells}C").unwrap(),
                Text::Filler => panic!("npicker has none"),
            }
        }
    }
    out.into_bytes()
}

/// Every pixel of a page is as in a terminal that its rows were printed in,
/// whatever padding and opacity terminals have.
fn compare(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
        let app = app(&format!("{around}\n{settings}"));
        for &scale in scales {
            let mut pane = Pane::new(fixture, &app, DOCUMENT, scale, [620.0, 520.0]);
            for state in STATES {
                pane.reach(state);
                let name = state.name;
                let page = pane.rows();
                let (size, rgba) = pane.page.painter.read_frame().unwrap();
                let drawn = crate::grid::tests::Image { size, rgba };
                let twin = Terminal::bare(&app, &fixture.context, scale.into(), size);
                twin.write(&printed(&page));
                let has = twin.page();
                assert_eq!((has.columns, has.rows), (page.columns, page.rows), "as many whole cells, and no padding");
                let expected = twin.draw(true, true);
                let (count, first) = drawn.differing(&expected);
                println!("{name} at {scale}, {settings:?}: {count} of {} pixels differ, {} colors", size[0] * size[1], drawn.colors());
                if count > 0 {
                    let folder = std::env::temp_dir();
                    std::fs::write(folder.join("nterm-page-drawn.png"), drawn.encode()).unwrap();
                    std::fs::write(folder.join("nterm-page-expected.png"), expected.encode()).unwrap();
                }
                assert_eq!((count, first), (0, None), "{name} at {scale}, {settings:?}: see nterm-page-*.png in the folder of temporary files");
                assert!(drawn.colors() > 8);
                assert!(drawn.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255), "it is opaque");
            }
        }
    });
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_its_text() {
    compare("", &[1.0, 1.25, 1.5]);
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_its_text_with_native_blending() {
    compare("alpha-blending = native", &[1.0, 1.5]);
}

#[test]
fn a_page_shows_the_files_it_was_last_given_and_takes_the_keys() {
    on_app_thread(|fixture| {
        let ctx = egui::Context::default();
        let mut page = Markdown::new(bundle("# First\n\nText."), Rc::new(Painter::new(app(""), &fixture.context)));
        assert!(text(&page, "First"));
        page.load(bundle("# Second\n\nText."));
        page.load(bundle("# Third\n\nText."));
        assert!(text(&page, "Third"));
        let key = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let input = egui::RawInput { screen_rect: Some(screen), events: vec![key], ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            page.place(ui.ctx(), screen, None, true, true);
            page.keys(ui.ctx());
            assert!(ui.input(|input| input.events.is_empty()));
            page.paint(ui);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    });
}

/// The columns npicker laid the page out for, those of the page and those of
/// the frame are as many, and each cell is as many whole pixels as a
/// terminal's.
#[test]
fn a_page_has_a_terminals_cells_at_any_scale() {
    use crate::grid::Library as _;
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let [width, height] = app.cell(scale).unwrap();
            for columns in [60, 77, 83] {
                // Exactly so many cells, with the room beside the text.
                let size = [(columns + 3) as f32 * width as f32 / scale, 21.0 * height as f32 / scale];
                let pane = Pane::new(fixture, &app, DOCUMENT, scale, size);
                let page = pane.page.painter.page().unwrap();
                let what = format!("{columns} columns at {scale}");
                assert_eq!((page.columns, page.rows), (columns, 20), "{what}");
                let pixels = page.cell * scale;
                assert!((pixels - egui::vec2(width as f32, height as f32)).length() < 0.001, "{what}: {pixels:?}");
                let (frame, _) = pane.page.painter.read_frame().unwrap();
                assert_eq!(frame, [columns as u32 * width, 20 * height], "{what}");
                for side in [pane.page.rect.left(), pane.page.rect.top()].map(|side| side * scale) {
                    assert!((side - side.round()).abs() < 0.001, "{what}: {side}");
                }
            }
        }
    });
}

/// Until something of the page changes, nothing is made into rows, drawn or
/// presented, however often the window asks.
#[test]
fn a_page_that_did_not_change_is_neither_drawn_nor_presented_again() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, DOCUMENT, 1.0, [620.0, 520.0]);
        // The diagram is drawn on a thread of its own, and comes later: with no
        // text drawn again, which is not possible here.
        let holder = pane.page.painter.hold();
        let shapes = pane.diagram_ready();
        drop(holder);
        assert_eq!(pane.page.painter.drawn(), 1);
        assert_eq!(pane.callbacks(), 1);
        for _ in 0..50 {
            // What the window compares to know whether to present.
            assert!(pane.frame(&[]) == shapes);
        }
        assert_eq!(pane.page.painter.drawn(), 1);
        let moved = pane.frame(&[(Key::J, false, "j")]);
        assert_eq!(pane.page.painter.drawn(), 2);
        assert!(moved != shapes);
        for _ in 0..50 {
            assert!(pane.frame(&[]) == moved);
        }
        assert_eq!(pane.page.painter.drawn(), 2);
        // Labels on the diagram are the same frame once more, not another.
        pane.frame(&[(Key::Y, true, "Y")]);
        assert!(pane.says("QUICK SELECT") && pane.callbacks() > 1, "a label on the diagram");
        assert_eq!(pane.page.painter.drawn(), 3);
    });
}

/// Where a page's text cannot be drawn, npicker draws it in the same places.
#[test]
fn a_page_npicker_draws_has_the_same_cells() {
    on_app_thread(|fixture| {
        for scale in [1.0, 1.25, 1.5] {
            let app = app("");
            let mut panes = [false, true].map(|fails| {
                let mut pane = Pane::new(fixture, &app, DOCUMENT, scale, [620.0, 520.0]);
                pane.page.painter.fail(fails);
                pane.frame(&[(Key::J, false, "j")]);
                pane
            });
            for state in STATES {
                let [drawn, failed] = &mut panes;
                let name = state.name;
                drawn.reach(state);
                // It has no callback to draw labels with again.
                failed.reach(&State { reached: if name == "quick select" { |pane| pane.says("QUICK SELECT") } else { state.reached }, ..*state });
                assert!(drawn.callbacks() > 0 && failed.callbacks() == 0, "{name}");
                let (with, without) = (&drawn.shapes, &failed.shapes);
                let page = drawn.page.painter.page().unwrap();
                let other = failed.page.painter.page().unwrap();
                assert_eq!((page.columns, page.rows, page.cell), (other.columns, other.rows, other.cell), "{name}");
                assert!(page.cells == other.cells, "{name}");
                // The lines under headings, and what a selected diagram has
                // over it, are where they were.
                let palette = &drawn.page.appearance.palette;
                let (border, tint) = (crate::colors::palette().border, palette.preview_selection_background.gamma_multiply(0.4));
                let marks = |shapes: &[egui::epaint::ClippedShape]| -> Vec<egui::Rect> {
                    let mark = |shape: &egui::epaint::ClippedShape| match &shape.shape {
                        Shape::LineSegment { points, stroke } if stroke.color == border => Some(egui::Rect::from_two_pos(points[0], points[1])),
                        Shape::Rect(rect) if rect.fill == tint => Some(rect.rect.intersect(shape.clip_rect)),
                        _ => None,
                    };
                    shapes.iter().filter_map(mark).collect()
                };
                let (marks, others) = (marks(with), marks(without));
                assert!(marks.len() == others.len() && (name == "the end" || !marks.is_empty()), "{name}");
                for (mark, other) in marks.iter().zip(&others) {
                    assert!((mark.min - other.min).length() < 0.01 && (mark.max - other.max).length() < 0.01, "{name}: {mark:?} {other:?}");
                }
                // Its text is in the cells the grid would have it in.
                let callback = with.iter().find_map(|shape| match &shape.shape {
                    Shape::Callback(callback) => Some(callback.rect),
                    _ => None,
                });
                let origin = callback.unwrap().min;
                let texts = without.iter().filter_map(|shape| match &shape.shape {
                    Shape::Text(text) if text.galley.text().chars().count() == 1 => Some(text),
                    _ => None,
                });
                let mut count = 0;
                for text in texts {
                    let column = (text.pos.x - origin.x) / page.cell.x;
                    assert!((column - column.round()).abs() < 0.01, "{name}: column {column}");
                    let middle = text.pos.y + text.galley.size().y / 2.0 - origin.y;
                    let row = middle / page.cell.y - 0.5;
                    assert!((row - row.round()).abs() < 0.1, "{name}: row {row}");
                    let cell = &page.cells[row.round() as usize * page.columns + column.round() as usize];
                    assert_eq!(cell.text, text.galley.text(), "{name}");
                    count += 1;
                }
                assert!(count > 100, "{name}: {count}");
            }
        }
    });
}

/// A page is drawn again by the next grid that can, once the page changes.
#[test]
fn a_page_that_failed_is_tried_again_with_the_next_change() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, DOCUMENT, 1.0, [620.0, 520.0]);
        let drawn = pane.page.painter.drawn();
        pane.page.painter.fail(true);
        pane.frame(&[(Key::J, false, "j")]);
        pane.frame(&[]);
        // The same page is not tried twice.
        assert_eq!(pane.page.painter.drawn(), drawn + 1);
        pane.page.painter.fail(false);
        let shapes = pane.frame(&[(Key::J, false, "j")]);
        assert!(shapes.iter().any(|shape| matches!(shape.shape, Shape::Callback(_))));
    });
}

#[test]
fn a_page_that_is_closed_leaves_nothing_on_the_gpu() {
    on_app_thread(|fixture| {
        let app = app("");
        drop(Pane::new(fixture, &app, DOCUMENT, 1.0, [620.0, 520.0]));
        app.1.finish();
        let before = fixture.context.usage();
        for _ in 0..10 {
            let mut pane = Pane::new(fixture, &app, DOCUMENT, 1.0, [620.0, 520.0]);
            assert!(fixture.context.usage().0 > before.0);
            pane.rect = pane.rect.shrink(40.0);
            pane.frame(&[]);
        }
        app.1.finish();
        assert_eq!(fixture.context.usage(), before);
        drop(app);
    });
}

/// What a full page costs: made into rows and drawn, which is the drawing
/// thread's, and asked for again with nothing changed, which is that of the
/// thread that draws the window. See `timing`.
#[test]
#[ignore = "measures"]
fn a_full_page() {
    use nfm_egui::PagePainter as _;
    use std::time::Instant;
    on_app_thread(|fixture| {
        let app = app("");
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let long = DOCUMENT.repeat(12);
        for (scale, size) in [(1.0, [1000.0, 1000.0]), (1.5, [2560.0, 1440.0])] {
            let mut pane = Pane::new(fixture, &app, &long, scale, size);
            let first = pane.page.painter.page().unwrap();
            pane.frame(&[(Key::D, false, "")]);
            for _ in 0..30 {
                pane.frame(&[(Key::J, false, "j")]);
            }
            let pages = [first, pane.page.painter.page().unwrap()];
            assert!(pages[0].cells != pages[1].cells);
            let wait = || fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely()).unwrap();
            let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
            for turn in 0..120 {
                let page = &pages[turn % 2];
                wait();
                let start = Instant::now();
                std::hint::black_box(cells::rows(page));
                times[0].push(start.elapsed());
                let start = Instant::now();
                assert!(pane.page.painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
                pane.page.painter.settle();
                times[1].push(start.elapsed());
                assert!(pane.page.painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
                // npicker makes the page again every pass.
                let again = Arc::new(nfm_egui::GridPage::clone(page));
                let start = Instant::now();
                assert!(pane.page.painter.paint(&pane.ctx, pane.rect, again).is_some());
                times[2].push(start.elapsed());
            }
            pane.frame(&[]);
            for _ in 0..120 {
                wait();
                let start = Instant::now();
                pane.frame(&[]);
                times[3].push(start.elapsed());
            }
            let what = ["made into rows", "from asking to its frame", "asked for again, unchanged", "npicker's whole pass, unchanged"];
            for (what, mut times) in what.into_iter().zip(times) {
                times.sort();
                let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
                println!("{}x{} at {scale}, {what}: median {:.3} ms, 95th {:.3}, worst {:.3}, of {}", pages[0].columns, pages[0].rows, at(50), at(95), at(100), times.len());
            }
        }
    });
}

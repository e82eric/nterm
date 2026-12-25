use super::*;
use crate::grid::tests::{App, Fixture, Terminal, on_app_thread};
use crate::grid::{cells, lines};
use egui::{Event, Key, Modifiers, Shape};
use nfm_egui::copy_document::CopyDocument;

mod drawing_thread;
mod timing;

const DIAGRAM: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"260\" height=\"110\"><rect width=\"260\" height=\"110\" fill=\"#335577\"/></svg>";

fn bundle(text: &str) -> Bundle {
    bundle_of(text, "one.svg", DIAGRAM.as_bytes())
}

/// One with this picture beside the text.
fn bundle_of(text: &str, name: &str, picture: &[u8]) -> Bundle {
    let files = [("index.md", text.as_bytes()), (name, picture)];
    Bundle::of(files.map(|(name, bytes)| (name.to_owned(), bytes.to_vec()))).unwrap()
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

/// The diagrams that `page` has a picture of.
fn pictures(page: &nfm_egui::GridPage) -> impl Iterator<Item = &nfm_egui::Mark> {
    page.marks.iter().filter(|mark| matches!(mark.paint, nfm_egui::Paint::Picture(_)))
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
        Self::of(fixture, app, bundle(text), text, scale, size)
    }

    /// One of `bundle`, whose text is `text`.
    fn of(fixture: &Fixture, app: &Rc<App>, bundle: Bundle, text: &str, scale: f32, size: [f32; 2]) -> Self {
        let page = Markdown::new(bundle, Rc::new(Painter::new(app.clone(), &fixture.context)));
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

    /// Wait until the diagram is in the page and its frame. Gives what is shown
    /// then.
    fn diagram_ready(&mut self) -> Vec<egui::epaint::ClippedShape> {
        for _ in 0..400 {
            let shapes = self.frame(&[]);
            if self.page.painter.shown().is_some_and(|page| pictures(&page).next().is_some()) {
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

    /// How many runs of cells have their own background over a diagram, as
    /// labels have.
    fn labels(&self) -> usize {
        let page = self.page.painter.page().unwrap();
        let background = nfm_egui::Paint::Color(page.background);
        let over = page.marks.iter().skip_while(|mark| !matches!(mark.paint, nfm_egui::Paint::Picture(_)));
        over.filter(|mark| mark.paint == background).count()
    }

    /// Wait for the diagram that is in view, if there is one.
    fn settled(&mut self) {
        for _ in 0..400 {
            self.frame(&[]);
            let page = self.page.painter.page().unwrap();
            // Its text is on the page, and not seen.
            let hidden = |cell: &nfm_egui::PreviewCell| cell.invisible && !cell.text.trim().is_empty();
            if pictures(&page).next().is_some() || !page.cells.iter().any(hidden) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no diagram");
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
        reached: |pane| pane.says("QUICK SELECT") && pane.labels() > 0,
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

/// That the frame of `pane` has every pixel that a terminal has, in which the
/// same rows were printed and the same pictures are shown, and that its text
/// alone is that of one with the rows alone.
fn compare(fixture: &Fixture, app: &Rc<App>, pane: &Pane, name: &str) {
    let scale = pane.ctx.pixels_per_point();
    let page = pane.page.painter.shown().unwrap();
    let cell = [page.cell.x, page.cell.y].map(|points| (points * scale).round() as u32);
    let cells = [page.columns as u32, page.rows as u32];
    assert!(page.cells == pane.page.painter.page().unwrap().cells, "{name}: it is the page last asked for");
    let mut text = nfm_egui::GridPage::clone(&page);
    text.marks.clear();
    let alone = Painter::new(app.clone(), &fixture.context);
    {
        use nfm_egui::PagePainter as _;
        for _ in 0..2 {
            assert!(alone.paint(&pane.ctx, pane.rect, Arc::new(text.clone())).is_some());
            alone.settle();
        }
    }
    for (what, painter, marks) in [("whole", &*pane.page.painter, &page.marks[..]), ("the text alone", &alone, &[])] {
        let (size, rgba) = painter.read_frame().unwrap();
        let drawn = crate::grid::tests::Image { size, rgba };
        assert_eq!(size, page.size, "{name}");
        let twin = Terminal::bare(app, &fixture.context, scale.into(), size);
        let rows = cells::rows(&page);
        twin.write(&printed(&rows));
        let has = twin.page();
        assert_eq!((has.columns, has.rows), (rows.columns, rows.rows), "as many whole cells, and no padding");
        crate::grid::tests::images::print(&twin, marks, cells, cell);
        let mut expected = twin.draw(true, true);
        // A terminal has nothing past its last column.
        for y in 0..size[1] {
            for x in cells[0] * cell[0]..size[0] {
                let at = [x as i32, y as i32];
                let over = |mark: &&nfm_egui::Mark| (0..2).all(|i| (mark.at[i]..mark.at[i] + mark.size[i] as i32).contains(&at[i]));
                let color = match marks.iter().rev().find(over).map(|mark| &mark.paint) {
                    Some(nfm_egui::Paint::Color(color)) => *color,
                    Some(other) => panic!("{name}: {other:?} past the last column"),
                    None => page.background,
                };
                expected.rgba[((y * size[0] + x) * 4) as usize..][..4].copy_from_slice(&color.to_array());
            }
        }
        let (count, first) = drawn.differing(&expected);
        println!("{name} at {scale}, {what}: {count} of {} pixels differ, {} colors", size[0] * size[1], drawn.colors());
        if count > 0 {
            let folder = std::env::temp_dir();
            std::fs::write(folder.join("nterm-page-drawn.png"), drawn.encode()).unwrap();
            std::fs::write(folder.join("nterm-page-expected.png"), expected.encode()).unwrap();
        }
        assert_eq!((count, first), (0, None), "{name} at {scale}, {what}: see nterm-page-*.png in the folder of temporary files");
        assert!(drawn.colors() > 8);
        assert!(drawn.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255), "it is opaque");
    }
}

/// Every pixel of a page is as in a terminal that has the same in it, whatever
/// padding and opacity terminals have.
fn compare_states(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
        let app = app(&format!("{around}\n{settings}"));
        for &scale in scales {
            let mut pane = Pane::new(fixture, &app, DOCUMENT, scale, [623.0, 520.0]);
            for state in STATES {
                pane.settled();
                pane.reach(state);
                pane.settled();
                compare(fixture, &app, &pane, &format!("{}, {settings:?}", state.name));
            }
        }
    });
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it() {
    compare_states("", &[1.0, 1.25, 1.5, 2.0]);
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it_with_native_blending() {
    compare_states("alpha-blending = native", &[1.0, 1.5]);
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
        // The diagram is drawn on a thread of its own, and comes later, with a
        // frame of its own unless it was there for the first.
        let shapes = pane.diagram_ready();
        let first = pane.page.painter.drawn();
        assert!((1..=2).contains(&first), "{first}");
        assert!(pictures(&pane.page.painter.shown().unwrap()).count() == 1);
        assert_eq!(pane.callbacks(), 1);
        for _ in 0..50 {
            // What the window compares to know whether to present.
            assert!(pane.frame(&[]) == shapes);
        }
        assert_eq!(pane.page.painter.drawn(), first);
        let moved = pane.frame(&[(Key::J, false, "j")]);
        assert_eq!(pane.page.painter.drawn(), first + 1);
        assert!(moved != shapes);
        for _ in 0..50 {
            assert!(pane.frame(&[]) == moved);
        }
        assert_eq!(pane.page.painter.drawn(), first + 1);
        // Labels on the diagram are in the one frame there is.
        pane.frame(&[(Key::Y, true, "Y")]);
        assert!(pane.says("QUICK SELECT") && pane.labels() > 0, "a label on the diagram");
        assert_eq!((pane.callbacks(), pane.page.painter.drawn()), (1, first + 2));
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
                drawn.settled();
                failed.reach(state);
                failed.settled();
                assert!(drawn.callbacks() == 1 && failed.callbacks() == 0, "{name}");
                let (with, without) = (&drawn.shapes, &failed.shapes);
                let page = drawn.page.painter.page().unwrap();
                let other = failed.page.painter.page().unwrap();
                assert_eq!((page.columns, page.rows, page.cell), (other.columns, other.rows, other.cell), "{name}");
                assert!(page.cells == other.cells, "{name}");
                // The diagrams, the lines under headings and what a selected
                // diagram has over it are where npicker draws them.
                let palette = &drawn.page.appearance.palette;
                let (border, tint) = (crate::colors::palette().border, palette.preview_selection_background.gamma_multiply(0.4));
                let origin = drawn.page.rect.min;
                let mut marks: Vec<(&str, egui::Rect)> = Vec::new();
                for mark in &page.marks {
                    let what = match &mark.paint {
                        nfm_egui::Paint::Picture(_) => "diagram",
                        nfm_egui::Paint::Color(color) if *color == border => "line",
                        nfm_egui::Paint::Color(color) if *color == tint => "tint",
                        nfm_egui::Paint::Color(_) => continue,
                    };
                    let [at, size] = [mark.at.map(|at| at as f32), mark.size.map(|side| side as f32)].map(egui::Vec2::from);
                    marks.push((what, egui::Rect::from_min_size(origin + at / scale, size / scale)));
                }
                let mut others: Vec<(&str, egui::Rect)> = Vec::new();
                for shape in without {
                    let other = match &shape.shape {
                        Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => ("diagram", mesh.calc_bounds()),
                        Shape::Rect(rect) if rect.brush.is_some() => ("diagram", rect.rect),
                        // Its middle is where egui says it is.
                        Shape::LineSegment { points, stroke } if stroke.color == border => ("line", egui::Rect::from_two_pos(points[0], points[1]).expand2(egui::vec2(0.0, 0.5))),
                        Shape::Rect(rect) if rect.fill == tint => ("tint", rect.rect),
                        _ => continue,
                    };
                    // It has a diagram once for each of its rows.
                    if !others.contains(&other) {
                        others.push(other);
                    }
                }
                others.sort_by_key(|(what, _)| ["diagram", "line", "tint"].iter().position(|kind| kind == what));
                let kinds = |marks: &[(&str, egui::Rect)]| marks.iter().map(|(what, _)| (*what).to_owned()).collect::<Vec<_>>();
                assert_eq!(kinds(&marks), kinds(&others), "{name}");
                assert!(name == "the end" || !marks.is_empty(), "{name}");
                for ((what, mark), (_, other)) in marks.iter().zip(&others) {
                    // egui puts a line on whole pixels as it draws it.
                    let most = if *what == "line" { 1.01 / scale } else { 0.01 };
                    assert!((mark.min - other.min).length() < most && (mark.max - other.max).length() < most, "{name}: {what} {mark:?} {other:?}");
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

/// A diagram goes past the bottom edge and then the top one, with nothing on
/// it, selected and with labels.
#[test]
fn a_diagram_is_drawn_as_far_as_it_is_in_view() {
    on_app_thread(|fixture| {
        let app = app("");
        let lines: String = (0..40).map(|line| format!("line {line} https://example.com/{line}\n\n")).collect();
        let text = format!("{lines}![a diagram](one.svg)\n\n{lines}the end");
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut pane = Pane::new(fixture, &app, &text, scale, [623.0, 240.0]);
            let (mut below, mut above, mut within) = (0, 0, 0);
            for _ in 0..200 {
                pane.frame(&[(Key::J, false, "j")]);
                pane.settled();
                let page = pane.page.painter.page().unwrap();
                let Some(mark) = pictures(&page).next() else {
                    if above > 0 {
                        break;
                    }
                    continue;
                };
                let (top, bottom) = (mark.at[1], mark.at[1] + mark.size[1] as i32);
                let part = match (top < 0, bottom > page.size[1] as i32) {
                    (true, _) => &mut above,
                    (_, true) => &mut below,
                    _ => &mut within,
                };
                *part += 1;
                // Every other place there is.
                if *part % 2 == 1 {
                    compare(fixture, &app, &pane, &format!("a diagram from {top} to {bottom}"));
                    pane.frame(&[(Key::V, true, "V")]);
                    pane.frame(&[(Key::K, false, "k")]);
                    pane.frame(&[(Key::K, false, "k")]);
                    compare(fixture, &app, &pane, &format!("selected, from {top} to {bottom}"));
                    pane.frame(&[(Key::Escape, false, "")]);
                    pane.frame(&[(Key::Y, true, "Y")]);
                    assert!(pane.says("QUICK SELECT"));
                    compare(fixture, &app, &pane, &format!("with labels, from {top} to {bottom}"));
                    pane.frame(&[(Key::Escape, false, "")]);
                    (0..2).for_each(|_| drop(pane.frame(&[(Key::J, false, "j")])));
                }
            }
            assert!(below > 2 && above > 2 && within > 0, "{below} {within} {above}");
        }
    });
}

/// What egui drew is what is in the frame, without a terminal to say so.
#[test]
fn a_diagram_has_its_own_colors_and_a_line_is_under_its_heading() {
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut pane = Pane::new(fixture, &app, DOCUMENT, scale, [620.0, 520.0]);
            pane.diagram_ready();
            let page = pane.page.painter.shown().unwrap();
            let (size, rgba) = pane.page.painter.read_frame().unwrap();
            let at = |[x, y]: [i32; 2]| -> [u8; 4] { rgba[((y * size[0] as i32 + x) * 4) as usize..][..4].try_into().unwrap() };
            let mark = pictures(&page).next().unwrap();
            assert_eq!(mark.size, [260.0, 110.0].map(|side: f32| (side * scale).round() as u32));
            let [left, top] = mark.at;
            let [right, bottom] = [left + mark.size[0] as i32, top + mark.size[1] as i32];
            for y in top..bottom {
                for x in left..right {
                    assert_eq!(at([x, y]), [0x33, 0x55, 0x77, 255], "{x} {y} at {scale}");
                }
            }
            let ground = page.background.to_array();
            assert_eq!([at([right, top]), at([left, bottom]), at([left, top - 1])], [ground; 3]);
            // The heading above it is two rows further up.
            let height = (page.cell.y * scale).round() as i32;
            let border = crate::colors::palette().border.to_array();
            let lines: Vec<i32> = (0..size[1] as i32).filter(|y| at([size[0] as i32 / 2, *y]) == border).collect();
            let thick = scale.round() as usize;
            assert_eq!(lines.len(), 2 * thick, "{lines:?}");
            assert!(lines.chunks(thick).all(|line| (line[thick - 1] + 1) % height == 0), "{lines:?}");
        }
    });
}

/// The page is to be made again without a picture that was refused. The window
/// is woken for that also when it had the frame at once, and waits for nothing.
#[test]
fn the_window_is_woken_when_a_picture_is_refused() {
    use nfm_egui::PagePainter as _;
    on_app_thread(|fixture| {
        let app = app("");
        let limit = fixture.context.device().limits().max_texture_dimension_2d as usize;
        let painter = Painter::new(app.clone(), &fixture.context);
        let ctx = egui::Context::default();
        let cell = crate::grid::Library::cell(&*app, 1.0).unwrap();
        let pass = |page: Option<&Arc<nfm_egui::GridPage>>| {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                if let Some(page) = page {
                    drop(painter.paint(ui.ctx(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0)), page.clone()));
                }
            });
            output.textures_delta.clear();
        };
        // The thread wakes it right after it has handed the frame over.
        let woken = |limit: u64| {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(limit);
            while !ctx.has_requested_repaint() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            ctx.has_requested_repaint()
        };
        let mut on_time = [0; 2];
        for turn in 0..200 {
            let refused = turn % 2;
            let side = [10, limit + 1][refused];
            let picture = nfm_egui::figure::Picture::new([side, 1], vec![255; side * 4]);
            let page = Arc::new(nfm_egui::GridPage {
                size: [4 * cell[0], 2 * cell[1]],
                columns: 4,
                rows: 2,
                cell: egui::vec2(cell[0] as f32, cell[1] as f32),
                marks: vec![nfm_egui::Mark { at: [0, 0], size: [10, 10], paint: nfm_egui::Paint::Picture(picture) }],
                ..Default::default()
            });
            (0..100).take_while(|_| ctx.has_requested_repaint()).for_each(|_| pass(None));
            assert!(!ctx.has_requested_repaint());
            pass(Some(&page));
            if painter.is_shown() {
                on_time[refused] += 1;
                assert_eq!(woken([3, 5000][refused]), refused == 1);
            } else {
                painter.settle();
                assert!(woken(5000), "it was late");
            }
        }
        assert!(on_time.iter().all(|count| *count > 10), "{on_time:?}");
    });
}

/// The rows of a page that say `text`, as it is seen.
fn seen(page: &nfm_egui::GridPage, text: &str) -> usize {
    let cell = |cell: &nfm_egui::PreviewCell| if cell.invisible { " ".into() } else { cell.text.clone() };
    page.cells.chunks(page.columns).filter(|row| row.iter().map(cell).collect::<String>().contains(text)).count()
}

const WITH_A_PICTURE: &str = "# A page

Text before it.

![what it shows](one.svg)

Text after it.

the end
";

/// A picture that cannot be drawn is said in its rows, and the page is drawn
/// as any other.
#[test]
fn a_diagram_that_cannot_be_drawn_is_said_in_its_rows() {
    on_app_thread(|fixture| {
        let app = app("");
        // It has a size, and ends where its pixels should start.
        let mut png = crate::grid::tests::Image { size: [200, 90], rgba: vec![90; 200 * 90 * 4] }.encode();
        png.truncate(60);
        let text = WITH_A_PICTURE.replace("one.svg", "one.png");
        for scale in [1.0, 1.5] {
            let mut pane = Pane::of(fixture, &app, bundle_of(&text, "one.png", &png), &text, scale, [620.0, 520.0]);
            for _ in 0..400 {
                pane.frame(&[]);
                if seen(&pane.page.painter.shown().unwrap(), "what it shows") > 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let page = pane.page.painter.shown().unwrap();
            assert_eq!(["what it shows", "Text before it.", "Text after it."].map(|text| seen(&page, text)), [1; 3]);
            assert_eq!((pictures(&page).count(), pane.callbacks()), (0, 1));
            compare(fixture, &app, &pane, "a picture that is cut short");
            // It is asked for no more.
            let drawn = pane.page.painter.drawn();
            (0..20).for_each(|_| drop(pane.frame(&[])));
            assert_eq!(pane.page.painter.drawn(), drawn);
        }
    });
}

/// A diagram that the GPU never takes is left out, and said in its rows. The
/// page is a grid's all the time, and so is the diagram beside it.
#[test]
fn a_diagram_that_is_never_uploaded_is_said_in_its_rows() {
    on_app_thread(|fixture| {
        let app = app("");
        let other = DIAGRAM.replace("260", "261");
        let text = format!("{WITH_A_PICTURE}\n```svg\n{}\n```\n\nthe last line\n", DIAGRAM.replace("260", "150"));
        for scale in [1.0, 1.5] {
            // Its own, which no other test has.
            let picture = other.replace("#335577", if scale == 1.0 { "#335578" } else { "#335579" });
            fixture.context.fail_textures(Some([261.0, 110.0].map(|side: f32| (side * scale).round() as u32)));
            let mut pane = Pane::of(fixture, &app, bundle_of(&text, "one.svg", picture.as_bytes()), &text, scale, [620.0, 620.0]);
            for _ in 0..400 {
                // As the window does, and not more often.
                if pane.ctx.has_requested_repaint() {
                    pane.pass(&[]);
                }
                assert_eq!(pane.callbacks(), usize::from(pane.page.painter.shown().is_some()), "npicker never draws it");
                if pane.page.painter.shown().is_some_and(|page| seen(&page, "what it shows") > 0 && pictures(&page).count() == 1) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let page = pane.page.painter.shown().unwrap();
            assert_eq!(["what it shows", "the graphics card did", "Text after it.", "the last line"].map(|text| seen(&page, text)), [1; 4]);
            assert_eq!(pictures(&page).count(), 1, "the other diagram");
            compare(fixture, &app, &pane, "a diagram that is not uploaded");
            let drawn = pane.page.painter.drawn();
            (0..20).for_each(|_| drop(pane.frame(&[])));
            assert_eq!(pane.page.painter.drawn(), drawn);
            // The page goes on as any other.
            pane.frame(&[(Key::J, false, "j")]);
            assert_eq!((pane.page.painter.drawn(), pane.callbacks()), (drawn + 1, 1));
            // Another page that has it is told as well.
            fixture.context.fail_textures(None);
            let mut again = Pane::of(fixture, &app, bundle_of(&text, "one.svg", picture.as_bytes()), &text, scale, [620.0, 620.0]);
            again.frame(&[]);
            assert_eq!(seen(&again.page.painter.shown().unwrap(), "what it shows"), 1);
        }
    });
}

/// A page that could not be drawn for another reason keeps its new pictures: the
/// next grid draws them.
#[test]
fn a_picture_is_not_refused_for_a_draw_that_failed_before_it() {
    use nfm_egui::PagePainter as _;
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let mut pane = Pane::new(fixture, &app, DOCUMENT, scale, [620.0, 520.0]);
            pane.diagram_ready();
            let before = pane.page.painter.page().unwrap();
            // Two that nothing has uploaded yet.
            let new = |color: u8| {
                let size = [90, 40];
                nfm_egui::figure::Picture::new(size, [color, 80, 120, 255].repeat(size[0] * size[1]))
            };
            let pictures = [new(20), new(200)];
            let mut page = nfm_egui::GridPage::clone(&before);
            page.marks = pictures.iter().zip([0, 100]).map(|(picture, x)| nfm_egui::Mark { at: [x, 60], size: [90, 40], paint: nfm_egui::Paint::Picture(picture.clone()) }).collect();
            page.size[1] -= 1;
            let page = Arc::new(page);

            // What a frame of its size is drawn to cannot be made.
            fixture.context.fail_textures(Some(page.size));
            let painter = Painter::new(app.clone(), &fixture.context);
            for _ in 0..2 {
                drop(painter.paint(&pane.ctx, pane.rect, page.clone()));
                painter.settle();
            }
            assert!(painter.paint(&pane.ctx, pane.rect, page.clone()).is_none(), "npicker draws it");
            fixture.context.fail_textures(None);
            assert!(pictures.iter().all(|picture| picture.refused().is_none()));

            // Another page, and then this one, as a reader comes back to it.
            for page in [&before, &page] {
                for _ in 0..2 {
                    drop(painter.paint(&pane.ctx, pane.rect, page.clone()));
                    painter.settle();
                }
                assert!(painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
            }
            assert!(pictures.iter().all(|picture| picture.refused().is_none()));
            let (size, rgba) = painter.read_frame().unwrap();
            let at = |x: u32| -> [u8; 4] { rgba[((61 * size[0] + x) * 4) as usize..][..4].try_into().unwrap() };
            assert_eq!([at(89), at(189)], [[20, 80, 120, 255], [200, 80, 120, 255]], "both are shown");
        }
    });
}

/// One of a size that no texture has never comes to the GPU.
#[test]
fn a_picture_that_is_too_large_is_left_out() {
    use nfm_egui::PagePainter as _;
    on_app_thread(|fixture| {
        let app = app("");
        let pane = Pane::new(fixture, &app, DOCUMENT, 1.0, [620.0, 520.0]);
        let limit = fixture.context.device().limits().max_texture_dimension_2d as usize;
        let large = nfm_egui::figure::Picture::new([limit + 1, 1], vec![255; (limit + 1) * 4]);
        let mut page = nfm_egui::GridPage::clone(&pane.page.painter.page().unwrap());
        page.marks = vec![nfm_egui::Mark { at: [0, 0], size: [100, 100], paint: nfm_egui::Paint::Picture(large.clone()) }];
        let painter = Painter::new(app.clone(), &fixture.context);
        let page = Arc::new(page);
        for _ in 0..2 {
            assert!(painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
            painter.settle();
        }
        assert!(painter.read_frame().is_some());
        assert!(large.refused().unwrap().contains(&limit.to_string()));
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

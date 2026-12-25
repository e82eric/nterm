//! Previews and output pages whose text a grid draws, as in a window.
use super::*;
use crate::grid::tests::{App, Fixture, on_app_thread};
use egui::{Event, Key, Modifiers, Shape};
use nfm_egui::{Preview, PreviewRequest};
use std::time::{Duration, Instant};

mod timing;

const DOWN: (Key, Modifiers) = (Key::ArrowDown, Modifiers::NONE);
const UP: (Key, Modifiers) = (Key::ArrowUp, Modifiers::NONE);
const FOCUS: (Key, Modifiers) = (Key::W, Modifiers::CTRL);

/// A picker of `rows`, with `preview` for each of them by its place, over a
/// window that has nothing else.
struct Shown {
    picker: Picker,
    ctx: egui::Context,
    /// What was drawn last.
    shapes: Vec<egui::epaint::ClippedShape>,
}

type Previews = fn(usize) -> Preview;

impl Shown {
    fn new(painter_factory: Option<&PainterFactory>, rows: usize, scale: f32, preview: Previews) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        let values = (0..rows).map(|row| wire::Item { text: format!("row {row}"), value: row.to_string() }).collect();
        let source = config::Source::Items(config::ItemsOptions { values, provider: None });
        let mut picker = Picker::start(None, None, ctx.clone(), config::Options { source, ..Default::default() });
        let provider = move |request: PreviewRequest<source::Candidate>, _: nfm_egui::Cancellation| Ok(preview(request.selection.index));
        picker.shared.set_preview_provider(&ctx, Arc::new(provider));
        picker.shared.set_external_preview(false);
        // Drawn with the rows as tall as a terminal's of 20 pixels.
        picker.typography.row_height = 20.0;
        if let Some(painter_factory) = painter_factory {
            picker.draw_with(painter_factory);
        }
        let mut shown = Self { picker, ctx, shapes: Vec::new() };
        // The first one after a scale is set has another screen.
        shown.pass(&[]);
        shown.pass(&[]);
        shown
    }

    fn pass(&mut self, keys: &[(Key, Modifiers)]) {
        let events = keys.iter().map(|&(key, modifiers)| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        self.events(events.collect());
    }

    fn events(&mut self, events: Vec<Event>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut output = self.ctx.run_ui(input, |ui| {
            self.picker.show(ui.ctx(), 24.0);
        });
        output.textures_delta.clear();
        self.shapes = output.shapes;
    }

    fn painter(&self) -> &Painter {
        self.picker.painter.as_ref().unwrap()
    }

    /// Passes until `there`.
    fn until(&mut self, what: &str, there: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !there(self) {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(1));
            self.pass(&[]);
        }
    }

    /// Passes until the grid shows `text`, and it is the page of the picker.
    fn until_shows(&mut self, text: &str) {
        self.until(text, |shown| {
            let (page, last) = (shown.painter().shown(), shown.painter().page());
            says(page.as_deref(), text) && says(last.as_deref(), text)
        });
    }

    /// Where the grid is painted.
    fn grids(&self) -> Vec<egui::Rect> {
        let grids = self.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Callback(callback) => Some(callback.rect),
            _ => None,
        });
        grids.collect()
    }

    fn pictures(&self) -> usize {
        let picture = |shape: &Shape| match shape {
            Shape::Mesh(mesh) => mesh.texture_id != egui::TextureId::default(),
            Shape::Rect(rect) => rect.brush.as_ref().is_some_and(|brush| brush.fill_texture_id != egui::TextureId::default()),
            _ => false,
        };
        self.shapes.iter().filter(|shape| picture(&shape.shape)).count()
    }

    /// The text that egui draws, with where it is.
    fn texts(&self) -> Vec<(String, egui::Rect)> {
        let texts = self.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect())),
            _ => None,
        });
        texts.collect()
    }
}

fn says(page: Option<&nfm_egui::GridPage>, text: &str) -> bool {
    page.is_some_and(|page| {
        let mut rows = page.cells.chunks(page.columns.max(1));
        rows.any(|row| row.iter().map(|cell| cell.text.as_str()).collect::<String>().contains(text))
    })
}

fn lines(row: usize) -> Preview {
    Preview::Text((0..60).map(|line| format!("preview {row}, line {line} => {}\n", "wide ".repeat(60))).collect())
}

const PICTURE: [usize; 2] = [40, 30];
const RED: [u8; 4] = [255, 0, 0, 255];

/// Text, then a picture, then text, then nothing.
fn mixed(row: usize) -> Preview {
    match row % 4 {
        1 => Preview::Image(Arc::new(nfm_egui::preview::PreviewImage::new(PICTURE, RED.repeat(PICTURE[0] * PICTURE[1])))),
        3 => Preview::Empty,
        _ => lines(row),
    }
}

/// The pictures of a page.
fn marks(page: Option<Arc<nfm_egui::GridPage>>) -> usize {
    page.map_or(0, |page| page.marks.iter().filter(|mark| matches!(mark.paint, nfm_egui::Paint::Picture(_))).count())
}

fn painter_factory(fixture: &Fixture) -> (Rc<App>, PainterFactory) {
    painter_factory_with(fixture, "")
}

fn painter_factory_with(fixture: &Fixture, settings: &str) -> (Rc<App>, PainterFactory) {
    // Its terminals have the colors of a preview, to be compared with one.
    let hex = |color: egui::Color32| format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
    let colors = crate::colors::palette();
    let app = Rc::new(App::new(&format!("background = {}\nforeground = {}\n{settings}", hex(colors.panel_background), hex(colors.text))));
    (app.clone(), PainterFactory::new(app, &fixture.context))
}

#[test]
fn a_preview_is_drawn_by_a_grid_and_the_list_is_as_it_was() {
    on_app_thread(|fixture| {
        let (app, painter_factory) = painter_factory(fixture);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let mut egui = Shown::new(None, 5, scale, lines);
            // egui lays each of its cells out alone.
            egui.until("the preview", |shown| shown.texts().len() > 200);
            let mut grid = Shown::new(Some(&painter_factory), 5, scale, lines);
            // Not that laid out for the screen of the first pass, which is wider.
            let fits = |shown: &Shown| shown.painter().page().unwrap().size[0] as f32 <= 1000.0 * scale;
            grid.until("its page", |shown| says(shown.painter().shown().as_deref(), "preview 0, line 0") && shown.painter().is_shown() && fits(shown));
            let cell = grid.painter().cell(scale).unwrap();
            let [rect] = grid.grids()[..] else { panic!("{:?}", grid.grids()) };
            let page = grid.painter().page().unwrap();
            // As many rows, each as tall as a terminal's, on whole pixels.
            assert_eq!(page.rows, 12);
            assert_eq!(page.cell, cell);
            assert!((rect.height() - 12.0 * cell.y).abs() < 0.01);
            let [wide, tall] = crate::grid::Library::cell(&*app, scale).unwrap();
            assert!((cell * scale - egui::vec2(wide as f32, tall as f32)).length() < 0.001);
            let (frame, _) = grid.painter().read_frame().unwrap();
            // What is past the last column is no more than another, which it is
            // only if the pane's width was rounded up to that.
            assert_eq!(frame[1], 12 * tall);
            assert!((0..=wide).contains(&(frame[0] - page.columns as u32 * wide)), "{frame:?} {}", page.columns);
            for side in [rect.left(), rect.top()] {
                assert!((side * scale - (side * scale).round()).abs() < 0.01, "{scale} {side}");
            }
            assert_eq!(page.background, crate::colors::palette().panel_background);
            assert!(grid.texts().len() < 50);
            // The list's rows are as tall, and as far from each other.
            let list = |shown: &Shown| {
                let rows: Vec<_> = shown.texts().into_iter().filter(|(text, _)| text.starts_with("row ")).collect();
                rows.windows(2).map(|two| (two[1].1.top() - two[0].1.top(), two[0].1.height())).collect::<Vec<_>>()
            };
            assert_eq!(list(&egui).len(), 4);
            for (one, other) in list(&egui).into_iter().zip(list(&grid)) {
                assert!((one.0 - other.0).abs() < 0.01 && (one.1 - other.1).abs() < 0.01, "{one:?} {other:?}");
            }
        }
    });
}

/// A picture is in the middle of the pane, in its own colors, as it is when egui
/// draws it.
#[test]
fn a_picture_preview_is_drawn_by_a_grid() {
    fn picture(_: usize) -> Preview {
        mixed(1)
    }
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut egui = Shown::new(None, 1, scale, picture);
            egui.until("the picture", |shown| shown.pictures() == 1);
            let place = egui.shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => Some(mesh.calc_bounds()),
                Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
                _ => None,
            });
            let mut grid = Shown::new(Some(&painter_factory), 1, scale, picture);
            grid.until("the picture", |shown| marks(shown.painter().shown()) == 1 && shown.painter().is_shown());
            assert_eq!(grid.pictures(), 0);
            let [rect] = grid.grids()[..] else { panic!("{:?}", grid.grids()) };
            let page = grid.painter().shown().unwrap();
            let mark = &page.marks[0];
            assert_eq!(mark.size, PICTURE.map(|side| (side as f32 * scale).round() as u32));
            // The panes are as large but for the rounding of a row.
            let middle = |rect: egui::Rect| rect.center() - egui::Pos2::ZERO;
            let drawn = egui::Rect::from_min_size(rect.min + egui::vec2(mark.at[0] as f32, mark.at[1] as f32) / scale, egui::vec2(mark.size[0] as f32, mark.size[1] as f32) / scale);
            let apart = middle(drawn) - middle(place.unwrap());
            assert!(apart.x.abs() < 1.5 && apart.y.abs() < 12.0, "{apart:?} at {scale}");

            let (size, rgba) = grid.painter().read_frame().unwrap();
            assert_eq!(size, page.size);
            let background = page.background.to_array();
            for y in 0..size[1] as i32 {
                for x in 0..size[0] as i32 {
                    let within = [x, y].iter().zip(mark.at).zip(mark.size).all(|((at, from), side)| (from..from + side as i32).contains(at));
                    let pixel = &rgba[((y * size[0] as i32 + x) * 4) as usize..][..4];
                    assert_eq!(pixel, if within { RED } else { background }, "{x} {y} at {scale}");
                }
            }
        }
    });
}

/// While the next preview is made or drawn the last one stands, as in npicker
/// without a grid, a picture as well as text. But one that came before something
/// that no grid draws is not seen after it.
#[test]
fn the_last_preview_stands_until_the_next_is_drawn() {
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        let mut shown = Shown::new(Some(&painter_factory), 6, 1.0, mixed);
        shown.until_shows("preview 0,");
        shown.pass(&[UP]);
        shown.pass(&[DOWN]);
        // From one text to another: the last stands until the next is drawn.
        let mut texts = Shown::new(Some(&painter_factory), 6, 1.0, lines);
        texts.until_shows("preview 0,");
        let holder = texts.painter().hold();
        let other = |shown: &Shown| !says(shown.painter().page().as_deref(), "preview 0,");
        texts.pass(&[UP]);
        texts.until("the next text", other);
        assert!(says(texts.painter().shown().as_deref(), "preview 0,"));
        drop(holder);
        texts.until("its frame", |shown| !says(shown.painter().shown().as_deref(), "preview 0,"));

        // To a picture, which stands in its turn until the text after it is
        // drawn. The text before it is not seen again.
        let at = |shown: &Shown| shown.picker.shared.selection().map(|selected| selected.index);
        shown.until_shows("preview 0,");
        let step = if at(&shown) == Some(0) { UP } else { DOWN };
        let holder = shown.painter().hold();
        shown.pass(&[step]);
        shown.until("the picture", |shown| marks(shown.painter().page()) == 1);
        assert_eq!(at(&shown), Some(1));
        assert!(says(shown.painter().shown().as_deref(), "preview 0,"));
        drop(holder);
        shown.until("its frame", |shown| marks(shown.painter().shown()) == 1);
        assert_eq!((shown.grids().len(), shown.pictures()), (1, 0), "egui draws none");
        let holder = shown.painter().hold();
        shown.pass(&[step]);
        shown.until("the text after it", |shown| says(shown.painter().page().as_deref(), "preview 2,"));
        assert_eq!((marks(shown.painter().shown()), shown.grids().len()), (1, 1));
        drop(holder);
        shown.until_shows("preview 2,");

        // A preview with nothing in it is no page. What was there before that is
        // not seen while the next is drawn.
        shown.pass(&[step]);
        shown.until("nothing", |shown| shown.grids().is_empty());
        let holder = shown.painter().hold();
        shown.pass(&[step]);
        shown.until("the text after it", |shown| says(shown.painter().page().as_deref(), "preview 4,"));
        assert!(shown.painter().shown().is_none() && shown.painter().read_frame().is_none());
        assert_eq!(shown.grids(), []);
        drop(holder);
        shown.until_shows("preview 4,");
        assert_eq!(shown.grids().len(), 1);
    });
}

/// A held arrow key goes through a list faster than its previews are drawn.
#[test]
fn a_list_gone_through_fast_has_one_thread_and_the_last_preview() {
    on_app_thread(|fixture| {
        let (app, painter_factory) = painter_factory(fixture);
        let mut shown = Shown::new(Some(&painter_factory), 300, 1.0, lines);
        shown.until_shows("preview 0,");
        let (used, _, bytes) = fixture.context.usage();
        for _ in 0..200 {
            shown.pass(&[UP]);
            assert_eq!(app.1.running(), 1);
        }
        let row = shown.picker.shared.selection().unwrap().index;
        assert!(row > 50, "{row}");
        shown.until_shows(&format!("preview {row},"));
        shown.until("as much is used as before", |_| fixture.context.usage().0 <= used + 2);
        assert!(fixture.context.usage().2 <= bytes * 2);
    });
}

#[test]
fn pickers_opened_and_closed_fast_leave_nothing() {
    on_app_thread(|fixture| {
        let (app, painter_factory) = painter_factory(fixture);
        let before = fixture.context.usage().0;
        let mut most = (0, 0);
        for round in 0..40 {
            let mut shown = Shown::new(Some(&painter_factory), 5, 1.0, lines);
            if round % 2 == 0 {
                shown.until("asked for", |shown| shown.painter().page().is_some());
            }
            drop(shown);
            most = (most.0.max(app.1.running()), most.1.max(fixture.context.usage().0));
        }
        println!("at the most {} threads, and {} resources over the {before} there were", most.0, most.1 - before);
        assert!(most.0 <= 4, "{} threads", most.0);
        let end = Instant::now() + Duration::from_secs(20);
        while app.1.running() > 0 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(fixture.context.usage().0, before);
    });
}

/// A callback's picker takes the place of the one that ran it, with its list
/// still seen: it draws with what that one did.
#[test]
fn a_picker_in_the_place_of_another_has_its_grid() {
    on_app_thread(|fixture| {
        let (app, painter_factory) = painter_factory(fixture);
        let mut shown = Shown::new(Some(&painter_factory), 5, 1.0, lines);
        shown.until_shows("preview 0,");
        let before = shown.picker.painter.clone().unwrap();
        let options = config::Options {
            source: config::Source::Items(config::ItemsOptions { values: vec![wire::Item { text: "other".into(), value: "a new preview".into() }], provider: None }),
            preview: Some(config::Preview::Text { text: "{item}".into(), wrap: false, line_numbers: None }),
            ..Default::default()
        };
        let none = crate::config::prompts::Patterns::none();
        let ctx = shown.ctx.clone();
        let mut picker = Picker::start_replacing(None, None, ctx, options, &none, Some(shown.picker));
        picker.draw_with(&painter_factory);
        let mut shown = Shown { picker, ctx: shown.ctx, shapes: Vec::new() };
        assert!(Rc::ptr_eq(shown.picker.painter.as_ref().unwrap(), &before));
        shown.until_shows("a new preview");
        assert_eq!(app.1.running(), 1);
    });
}

/// Line numbers, a page wider than its pane, a selection and a search, each
/// seen in the cells that the grid is given.
#[test]
fn a_preview_is_read_as_before() {
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        for numbers in [nfm_egui::PreviewLineNumbers::Off, nfm_egui::PreviewLineNumbers::Absolute] {
            let mut shown = Shown::new(Some(&painter_factory), 3, 1.0, lines);
            shown.picker.shared.set_preview_line_numbers(numbers);
            shown.picker.shared.set_preview_wrap(&shown.ctx, false);
            let leading = if numbers == nfm_egui::PreviewLineNumbers::Off { 0 } else { 4 };
            shown.until_shows("preview 0, line 3");
            let page = |shown: &Shown| shown.painter().page().unwrap();
            let row = |shown: &Shown, y: usize| {
                let page = page(shown);
                page.cells[y * page.columns..][..page.columns].iter().map(|cell| cell.text.as_str()).collect::<String>()
            };
            shown.until("the numbers", |shown| page(shown).leading == leading);
            if leading > 0 {
                assert!(row(&shown, 2).starts_with("  3 preview 0, line 2"), "{:?}", row(&shown, 2));
            }
            let key = |key, text: &str| {
                let modifiers = Modifiers { shift: matches!(text, "$" | "V"), ..Default::default() };
                [Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }, Event::Text(text.into())]
            };
            let press = |shown: &mut Shown, events: &[Event]| {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
                let input = egui::RawInput { screen_rect: Some(screen), events: events.to_vec(), ..Default::default() };
                let picker = &mut shown.picker;
                let mut output = shown.ctx.run_ui(input, |ui| drop(picker.show(ui.ctx(), 24.0)));
                output.textures_delta.clear();
                output.platform_output.commands
            };
            shown.pass(&[FOCUS]);
            assert!(shown.picker.shared.preview_focused());
            // To the end of the line, which is far past the pane's edge.
            press(&mut shown, &key(Key::Num4, "$"));
            shown.pass(&[]);
            assert!(!row(&shown, 0).contains("preview 0"), "{:?}", row(&shown, 0));
            assert!(leading == 0 || row(&shown, 0).starts_with("  1 "), "{:?}", row(&shown, 0));
            press(&mut shown, &key(Key::Num0, "0"));
            // Two lines, selected and copied, without their numbers.
            press(&mut shown, &key(Key::V, "V"));
            press(&mut shown, &key(Key::J, "j"));
            shown.pass(&[]);
            let selected = nfm_egui::Palette::default().preview_selection_background;
            let marked = |shown: &Shown, color: egui::Color32| {
                let page = page(shown);
                page.cells.iter().enumerate().filter(|(at, cell)| at % page.columns >= leading && cell.background == color).count()
            };
            assert!(marked(&shown, selected) > 20, "{}", marked(&shown, selected));
            assert!(page(&shown).cells.chunks(page(&shown).columns).all(|row| row[..leading].iter().all(|cell| cell.background != selected)));
            let copied = press(&mut shown, &key(Key::Y, "y"));
            let Some(egui::OutputCommand::CopyText(copied)) = copied.first() else { panic!("{copied:?}") };
            assert!(copied.starts_with("preview 0, line 0 => wide"), "{copied:?}");
            assert_eq!((copied.lines().count(), copied.contains("line 1 =>")), (2, true));
            // The match the search is at has a color of its own.
            press(&mut shown, &key(Key::Slash, "/"));
            press(&mut shown, &[Event::Text("line 4".into())]);
            shown.pass(&[(Key::Enter, Modifiers::NONE)]);
            let found = crate::colors::palette().search_match_background;
            let active = crate::colors::palette().match_highlight;
            shown.until("a match", |shown| marked(shown, found) + marked(shown, active) > 0);
        }
    });
}

/// What a preview is in the middle of, the keys that lead to it from the state
/// before, and what shows that they have.
struct State {
    name: &'static str,
    keys: &'static [(Key, bool, &'static str)],
    reached: fn(&Shown) -> bool,
}

/// The cells of the page last asked for that have `color` behind them.
fn marked(shown: &Shown, color: egui::Color32) -> usize {
    shown.painter().page().unwrap().cells.iter().filter(|cell| cell.background == color).count()
}

fn selected(shown: &Shown) -> usize {
    marked(shown, nfm_egui::Palette::default().preview_selection_background)
}

fn egui_says(shown: &Shown, text: &str) -> bool {
    shown.texts().iter().any(|(said, _)| said.contains(text))
}

const STATES: &[State] = &[
    State { name: "not read", keys: &[], reached: |shown| says(shown.painter().page().as_deref(), "preview 0, line 0") },
    State {
        name: "characters selected over lines",
        keys: &[(Key::J, false, "j"), (Key::W, false, "w"), (Key::V, false, "v"), (Key::J, false, "j"), (Key::W, false, "w")],
        reached: |shown| selected(shown) > 20,
    },
    State {
        name: "lines selected",
        keys: &[(Key::V, true, "V"), (Key::J, false, "j"), (Key::J, false, "j")],
        reached: |shown| selected(shown) > 200,
    },
    State {
        name: "matches of a search",
        keys: &[(Key::Escape, false, ""), (Key::Slash, false, "/"), (Key::I, false, "ine")],
        reached: |shown| egui_says(shown, "/ine") && marked(shown, crate::colors::palette().search_match_background) >= 4,
    },
    State {
        name: "one of them",
        keys: &[(Key::Enter, false, ""), (Key::N, false, "n")],
        reached: |shown| !egui_says(shown, "/ine") && marked(shown, crate::colors::palette().search_match_background) >= 4,
    },
    State {
        name: "quick select",
        keys: &[(Key::Escape, false, ""), (Key::G, false, "g"), (Key::G, false, "g"), (Key::Y, true, "Y")],
        reached: |shown| egui_says(shown, "QUICK SELECT") && shown.painter().page().unwrap().cells.iter().any(|cell| cell.underline && cell.bold),
    },
];

/// Go to `state`: a search is made on a thread of its own.
fn reach(shown: &mut Shown, state: &State) {
    for &(key, shift, text) in state.keys {
        let modifiers = Modifiers { shift, ..Default::default() };
        let mut events = vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }];
        if !text.is_empty() {
            events.push(Event::Text(text.into()));
        }
        shown.events(events);
    }
    shown.until(state.name, |shown| (state.reached)(shown) && shown.painter().is_shown());
}

/// A preview with line numbers, over a picker of one row, with its keys taken.
fn read(painter_factory: &PainterFactory, scale: f32) -> Shown {
    fn text(_: usize) -> Preview {
        Preview::Text((0..60).map(|line| format!("preview 0, line {line} => 猫犬 e\u{301} https://example.com/{line} {}\n", "more ".repeat(line % 40))).collect())
    }
    let mut shown = Shown::new(Some(painter_factory), 1, scale, text);
    shown.picker.shared.set_preview_line_numbers(nfm_egui::PreviewLineNumbers::Absolute);
    shown.until("the numbers", |shown| shown.painter().shown().is_some_and(|page| page.leading > 0) && shown.painter().is_shown());
    // Not while it is laid out anew, for the columns that are left.
    let end = Instant::now() + Duration::from_secs(20);
    while !shown.picker.shared.focus_preview(&shown.ctx) {
        assert!(Instant::now() < end, "never focused");
        std::thread::sleep(Duration::from_millis(1));
        shown.pass(&[]);
    }
    shown
}

/// Whatever npicker marks in a page, every pixel is as in a terminal that has
/// the same in it, its line numbers too.
fn compare_states(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let (app, painter_factory) = painter_factory_with(fixture, settings);
        for &scale in scales {
            let mut shown = read(&painter_factory, scale);
            for state in STATES {
                reach(&mut shown, state);
                crate::grid::tests::pages::compare(fixture, &app, shown.painter(), &shown.ctx, &format!("{}, {settings:?}", state.name));
            }
        }
    });
}

#[test]
fn a_preview_is_drawn_as_a_terminal_draws_it() {
    compare_states("", &[1.0, 1.25, 1.5, 2.0]);
}

#[test]
fn a_preview_is_drawn_as_a_terminal_draws_it_with_native_blending() {
    compare_states("alpha-blending = native", &[1.0, 1.5]);
}

/// Until something of the page changes, nothing is made into rows, drawn or
/// presented, however often the window asks.
#[test]
fn a_preview_that_did_not_change_is_neither_drawn_nor_presented_again() {
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        let mut shown = read(&painter_factory, 1.0);
        shown.pass(&[]);
        shown.until("its frame", |shown| shown.painter().is_shown());
        let mut last = shown.painter().drawn();
        for _ in 0..2 {
            shown.pass(&[]);
            let shapes = shown.shapes.clone();
            for _ in 0..50 {
                shown.pass(&[]);
                // What the window compares to know whether to present.
                assert!(shown.shapes == shapes);
            }
            assert_eq!(shown.painter().drawn(), last);
            shown.pass(&[DOWN]);
            shown.until("its frame", |shown| shown.painter().is_shown());
            last += 1;
            assert_eq!(shown.painter().drawn(), last);
            shown.pass(&[]);
            assert!(shown.shapes != shapes);
        }
    });
}

/// Where a page cannot be drawn by a grid, npicker draws it in the same places.
#[test]
fn a_preview_npicker_draws_has_the_same_cells() {
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        for scale in [1.0, 1.25, 1.5] {
            let mut drawn = read(&painter_factory, scale);
            let mut failed = read(&painter_factory, scale);
            failed.painter().fail(true);
            for state in STATES {
                if !state.keys.is_empty() {
                    reach(&mut drawn, state);
                    for &(key, shift, text) in state.keys {
                        let modifiers = Modifiers { shift, ..Default::default() };
                        let mut events = vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }];
                        if !text.is_empty() {
                            events.push(Event::Text(text.into()));
                        }
                        failed.events(events);
                    }
                    failed.until(state.name, state.reached);
                    failed.until("its failure", |shown| shown.grids().is_empty());
                    let name = state.name;
                    let [rect] = drawn.grids()[..] else { panic!("{name}") };
                    let page = drawn.painter().page().unwrap();
                    let other = failed.painter().page().unwrap();
                    assert_eq!((page.columns, page.rows, page.cell, page.leading), (other.columns, other.rows, other.cell, other.leading), "{name}");
                    assert!(page.cells == other.cells, "{name}");
                    // Its text is in the cells the grid would have it in. The
                    // numbers are no cells of npicker's own.
                    let text = rect.min.x + (page.leading as f32 - 0.5) * page.cell.x;
                    let mut count = 0;
                    for shape in &failed.shapes {
                        let Shape::Text(shape) = &shape.shape else { continue };
                        let middle = egui::pos2(shape.pos.x, shape.pos.y + shape.galley.size().y / 2.0);
                        if shape.galley.text().chars().count() != 1 || middle.x < text || !rect.contains(middle) {
                            continue;
                        }
                        let column = (middle.x - rect.min.x) / page.cell.x;
                        assert!((column - column.round()).abs() < 0.01, "{name}: column {column}");
                        let row = (middle.y - rect.min.y) / page.cell.y - 0.5;
                        assert!((row - row.round()).abs() < 0.1, "{name}: row {row}");
                        let cell = &page.cells[row.round() as usize * page.columns + column.round() as usize];
                        assert_eq!(cell.text, shape.galley.text(), "{name}");
                        count += 1;
                    }
                    assert!(count > 100, "{name}: {count}");
                }
            }
        }
    });
}

/// A picture that the GPU never takes says so in the preview's rows. The page is
/// a grid's all the time.
#[test]
fn a_picture_preview_that_is_never_uploaded_says_so() {
    /// Its own, which no other test has.
    const SIZE: [usize; 2] = [47, 31];
    fn picture(_: usize) -> Preview {
        Preview::Image(Arc::new(nfm_egui::preview::PreviewImage::new(SIZE, RED.repeat(SIZE[0] * SIZE[1]))))
    }
    on_app_thread(|fixture| {
        let (app, painter_factory) = painter_factory(fixture);
        for scale in [1.0, 1.5] {
            fixture.context.fail_textures(Some(SIZE.map(|side| side as u32)));
            let mut shown = Shown::new(Some(&painter_factory), 1, scale, picture);
            shown.until("why", |shown| {
                assert_eq!(shown.pictures(), 0, "egui never draws it");
                says(shown.painter().shown().as_deref(), "the graphics card did not take it") && shown.painter().is_shown()
            });
            fixture.context.fail_textures(None);
            assert_eq!((marks(shown.painter().shown()), shown.grids().len()), (0, 1));
            crate::grid::tests::pages::compare(fixture, &app, shown.painter(), &shown.ctx, "a picture that is not uploaded");
            // It is asked for no more.
            let drawn = shown.painter().drawn();
            (0..20).for_each(|_| shown.pass(&[]));
            assert_eq!(shown.painter().drawn(), drawn);
        }
    });
}

/// By row, by character and by block, with wide characters. Not wrapped: a
/// grid's cell is not quite as wide as egui's, and wraps at another column.
#[test]
fn what_is_copied_is_what_egui_showed() {
    fn text(_: usize) -> Preview {
        Preview::Text((0..20).map(|line| format!("line {line} 猫犬 {}é end\n", "wrapped ".repeat(20))).collect())
    }
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        let copied = |painter_factory: Option<&PainterFactory>, select: (Key, Modifiers)| {
            let mut shown = Shown::new(painter_factory, 1, 1.0, text);
            shown.picker.shared.set_preview_wrap(&shown.ctx, false);
            // Until each line has a row. egui lays each cell out alone.
            let row = |shown: &Shown| {
                let mut texts = shown.shapes.iter().filter_map(|shape| match &shape.shape {
                    Shape::Text(text) => Some((text.pos.y as i32, text.pos.x as i32, text.galley.text())),
                    _ => None,
                }).collect::<Vec<_>>();
                texts.sort();
                texts.into_iter().map(|(_, _, text)| text).collect::<String>()
            };
            shown.until("the preview", |shown| match &shown.picker.painter {
                Some(painter) => says(painter.shown().as_deref(), "line 11"),
                None => row(shown).contains("line11") || row(shown).contains("line 11"),
            });
            let plain = |key| (key, Modifiers::NONE);
            for key in [FOCUS, plain(Key::L), plain(Key::L), select, plain(Key::J), plain(Key::J), plain(Key::J), plain(Key::L), plain(Key::L), plain(Key::L)] {
                shown.pass(&[key]);
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
            let yank = Event::Key { key: Key::Y, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
            let input = egui::RawInput { screen_rect: Some(screen), events: vec![yank], ..Default::default() };
            let mut output = shown.ctx.run_ui(input, |ui| drop(shown.picker.show(ui.ctx(), 24.0)));
            output.textures_delta.clear();
            match output.platform_output.commands.first() {
                Some(egui::OutputCommand::CopyText(text)) => text.clone(),
                other => panic!("{select:?}: {other:?}"),
            }
        };
        let mut all = Vec::new();
        for select in [(Key::V, Modifiers::SHIFT), (Key::V, Modifiers::NONE), (Key::Q, Modifiers::CTRL)] {
            let (egui, grid) = (copied(None, select), copied(Some(&painter_factory), select));
            assert_eq!(egui, grid);
            assert!(grid.len() > 3, "{grid:?}");
            all.push(grid);
        }
        assert!(all[0] != all[1] && all[1] != all[2] && all[0] != all[2], "{all:?}");
    });
}

#[test]
fn an_output_page_is_drawn_by_a_grid() {
    on_app_thread(|fixture| {
        let (_app, painter_factory) = painter_factory(fixture);
        let ctx = egui::Context::default();
        let args = if cfg!(windows) { ["cmd.exe", "/d", "/c", "echo what it prints"] } else { ["env", "echo", "what it", "prints"] };
        let options = config::OutputOptions {
            args: args.map(String::from).to_vec(),
            rows: 9,
            scope: config::Scope::Pane,
            position: config::Position::Center,
            cwd: None,
            format: nfm_output::Format::Text,
            line: None,
            params: Default::default(),
        };
        let mut page = Output::start(ctx.clone(), options).unwrap();
        page.draw_with(&painter_factory);
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                page.show_scoped(ui.ctx(), screen, None, true);
            });
            output.textures_delta.clear();
            let painter = page.painter.clone().unwrap();
            if says(painter.shown().as_deref(), "what it prints") {
                assert_eq!(painter.shown().unwrap().rows, 9);
                assert!(output.shapes.iter().any(|shape| matches!(shape.shape, Shape::Callback(_))));
                break;
            }
            assert!(Instant::now() < end, "never drawn");
            std::thread::sleep(Duration::from_millis(1));
        }
    });
}

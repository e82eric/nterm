//! Pages whose lines are not all a cell high, compared with what is drawn without that.
use super::*;
use nfm_line_renderer::{Figures, Image as Pixels};
use nterm_session::lines::{CELL, Figure, Form, Line, Span};
use std::sync::Arc;

/// `page` as `drawer` draws it, with each of its figures in `color`.
fn drawn(fixture: &Fixture, drawer: &mut Drawer, page: &Page, size: [u32; 2], color: [u8; 4]) -> Image {
    page.check().unwrap();
    let figures: Figures = (drawer.figures(page).into_iter())
        .map(|(number, size)| {
            let pixels = color.repeat((size[0] * size[1]) as usize);
            (number, Arc::new(Pixels::new(0, size, pixels).unwrap()))
        })
        .collect();
    let every: Vec<u16> = (0..page.rows).collect();
    let (pictures, album, look) = (Pictures::default(), Default::default(), Look::plain(true, true));
    let scene = Scene { page, changed: &every, pictures: &pictures, album: &album, figures: &figures, look: &look, size };
    Image::of(&fixture.context, drawer.draw(&scene).unwrap())
}

impl Image {
    fn at(&self, [x, y]: [u32; 2]) -> [u8; 3] {
        let at = 4 * (y * self.size[0] + x) as usize;
        self.rgba[at..at + 3].try_into().unwrap()
    }

    fn part(&self, [x, y]: [u32; 2], size: [u32; 2]) -> Self {
        let row = |row: u32| {
            let at = 4 * ((y + row) * self.size[0] + x) as usize;
            &self.rgba[at..at + 4 * size[0] as usize]
        };
        Self { size, rgba: (0..size[1]).flat_map(|y| row(y).to_vec()).collect() }
    }
}

fn line(text: &str, form: Option<Form>) -> Line {
    Line { spans: vec![Span { style: 0, link: 0, text: Text::Narrow(text.into()) }], form, ..Line::default() }
}

/// One without a cursor.
fn page(app: &App, fixture: &Fixture, [columns, rows]: [u32; 2], lines: Vec<Line>) -> Page {
    let mut page = Terminal::bare(app, &fixture.context, 1.0, cells(app, 1.0, [columns, rows])).page();
    page.cursor.at = None;
    page.lines = lines;
    page
}

/// The pixels that so many cells take, and no more.
fn cells(app: &App, scale: f32, cells: [u32; 2]) -> [u32; 2] {
    let cell = app.fits(scale).unwrap().cell;
    [0, 1].map(|axis| cells[axis] * cell[axis])
}

#[test]
fn lines_that_are_each_a_cell_high_look_as_those_of_a_terminal() {
    on_app_thread(|fixture| {
        let app = App::new("");
        for scale in [1.0, 1.25, 1.5] {
            for (name, bytes) in CASES {
                let size = app.size(scale, 80, 24);
                let terminal = Terminal::new(&app, &fixture.context, scale, size);
                terminal.write(bytes);
                // Only a terminal has a cursor.
                terminal.write(b"\x1b[?25l");
                let mut page = terminal.page();
                page.cursor.at = None;
                page.lines.iter_mut().for_each(|line| line.form = Some(Form::default()));
                assert!(!page.is_even());
                let mut drawer = app.drawer_of(&fixture.context, scale, false).unwrap();
                let drawn = drawn(fixture, &mut drawer, &page, size, [0; 4]);
                assert_eq!(drawn.differing(&terminal.draw(true, true)), (0, None), "{name} at {scale}");
            }
        }
    });
}

#[test]
fn larger_text_is_that_of_the_font_at_that_size() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let rule = [1, 200, 3];
        for size in [150, 120] {
            // Where a cell of the larger font is just as much larger. In others each letter
            // is at its place among cells that are.
            let of = |scale: f32| app.fits(scale).unwrap().cell;
            let larger = |scale: f32| scale * size as f32 / CELL as f32;
            let base = (20..80).map(|step| step as f32 / 20.0).find(|base| {
                let ([width, height], [wide, high]) = (of(*base), of(larger(*base)));
                (wide * CELL, high * CELL) == (width * size, height * size)
            });
            let base = base.expect("a scale with such cells");
            let scale = larger(base);
            println!("{size} at {base}: {:?} and {:?}", of(base), of(scale));
            let form = Form { height: size + 50, size: size as u16, rule: Some(rule), figure: None };
            let all = page(&app, fixture, [30, 6], vec![line("A Title, g", Some(form)), line("under it", None)]);
            let mut drawer = app.drawer_of(&fixture.context, base.into(), true).unwrap();
            let image = drawn(fixture, &mut drawer, &all, cells(&app, base, [30, 6]), [0; 4]);
            let large = page(&app, fixture, [10, 1], vec![line("A Title, g", None)]);
            let area = cells(&app, scale, [10, 1]);
            let wanted = drawn(fixture, &mut app.drawer_of(&fixture.context, scale.into(), true).unwrap(), &large, area, [0; 4]);
            // The rule is along the bottom of it.
            let seen = [area[0], area[1] - 3];
            assert_eq!(image.part([0, 0], seen).differing(&wanted.part([0, 0], seen)), (0, None), "{size}");
            let cell = of(base);
            let ruled: Vec<u32> = (0..image.size[1]).filter(|y| image.at([image.size[0] - 1, *y]) == rule).collect();
            assert!(!ruled.is_empty() && ruled.iter().all(|y| y.abs_diff(area[1]) <= 3), "{ruled:?} of {}", area[1]);
            // The next line is where this one ends.
            let top = (cell[1] * form.height + CELL / 2) / CELL;
            let small = page(&app, fixture, [30, 1], vec![line("under it", None)]);
            let area = cells(&app, base, [30, 1]);
            let wanted = drawn(fixture, &mut drawer, &small, area, [0; 4]);
            assert_eq!(image.part([0, top], area).differing(&wanted), (0, None), "{size}");
        }
    });
}

#[test]
fn a_page_that_starts_in_a_figure_is_the_rest_of_it() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let cell = app.fits(1.0).unwrap().cell;
        let figure = Figure { number: 7, column: 2, size: [1000, 450], frame: None };
        let form = Form { height: 500, figure: Some(figure), ..Form::default() };
        let mut page = page(&app, fixture, [20, 8], vec![line("> ", Some(form)), line("under it", None)]);
        let mut drawer = app.drawer_of(&fixture.context, 1.0, true).unwrap();
        let size = cells(&app, 1.0, [20, 8]);
        let whole = drawn(fixture, &mut drawer, &page, size, [250, 0, 0, 255]);
        let red = |x: u32, y: u32| whole.at([x, y]) == [250, 0, 0];
        assert!(red(2 * cell[0], 0) && red(12 * cell[0] - 1, cell[1] * 9 / 2 - 1));
        assert!(!red(2 * cell[0] - 1, 0) && !red(12 * cell[0], 0) && !red(2 * cell[0], cell[1] * 9 / 2 + 1));
        for above in 1..5 {
            page.above = above;
            let image = drawn(fixture, &mut drawer, &page, size, [250, 0, 0, 255]);
            let part = [size[0], size[1] - above * cell[1]];
            assert_eq!(image.part([0, 0], part).differing(&whole.part([0, above * cell[1]], part)), (0, None), "{above}");
        }
        // One that is selected has a frame in the color of that.
        page.above = 0;
        page.lines[0].form.as_mut().unwrap().figure.as_mut().unwrap().frame = Some([0, 0, 240]);
        let framed = drawn(fixture, &mut drawer, &page, size, [250, 0, 0, 255]);
        let blue = framed.pixels().filter(|pixel| pixel[..3] == [0, 0, 240]).count();
        assert!(blue > 0 && framed.at([7 * cell[0], 2 * cell[1]]) == [250, 0, 0], "{blue}");
    });
}

#[test]
fn headings_of_two_sizes_keep_their_letters_as_one_goes_out_of_view() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let heading = |size: u16| line(&format!("A Title of {size}, g"), Some(Form { height: size.into(), size, ..Form::default() }));
        let page = |lines| page(&app, fixture, [40, 6], lines);
        let pages = [
            page(vec![heading(150), heading(120), line("text", None)]),
            page(vec![heading(120), line("text", None)]),
            page(vec![heading(150), heading(120), line("text", None)]),
            page(vec![line("text", None), heading(120), heading(150)]),
        ];
        let size = cells(&app, 1.0, [40, 6]);
        let drawer = || app.drawer_of(&fixture.context, 1.0, true).unwrap();
        let mut one = drawer();
        for (turn, page) in pages.iter().enumerate() {
            let image = drawn(fixture, &mut one, page, size, [0; 4]);
            assert_eq!(image.differing(&drawn(fixture, &mut drawer(), page, size, [0; 4])), (0, None), "{turn}");
        }
    });
}

/// A figure comes beside the page, and its pixels are made for each size it is drawn at.
#[test]
fn a_live_page_shows_its_figures_at_the_size_they_have() {
    use crate::grid::live::{Fit, Live};
    use nterm_session::screen::Screen;
    use std::{rc::Rc, sync::mpsc, time::Duration};
    on_app_thread(|fixture| {
        let app = Rc::new(App::new(""));
        let (ready, frames) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut shown = crate::grid::Picture::new(&fixture.context);
        // What is there in the end. It is drawn once without a figure's pixels, and with them.
        let mut last = || {
            let mut any = false;
            while frames.recv_timeout(Duration::from_millis(if any { 500 } else { 20_000 })).is_ok() {
                live.take().into_iter().for_each(|frame| shown.show(frame));
                any = true;
            }
            let (size, rgba) = shown.read().expect("a picture");
            Image { size, rgba }
        };
        let cell = app.fits(1.0).unwrap().cell;
        live.fit(Fit::Size(app.size(1.0, 20, 8)), 1.0);
        let _ = last();
        let svg = r#"<svg viewBox="0 0 20 10"><rect width="10" height="10" fill="lime"/></svg>"#;
        let figure = nfm_figure::Figure::svg(svg, &Default::default()).unwrap();
        let page = |width: u32| {
            let form = Form { height: 400, figure: Some(Figure { number: 7, column: 0, size: [width, 400], frame: None }), ..Form::default() };
            page(&app, fixture, [20, 8], vec![line("", Some(form)), line("under it", None)])
        };
        let feeder = live.feeder();
        feeder.show(Arc::default(), Arc::new([(7, Arc::new(figure)), (8, Arc::new(nfm_figure::Figure::svg("<svg width='9' height='9'/>", &Default::default()).unwrap()))].into()));
        let mut screen = Screen::blank();
        for width in [1000, 1600] {
            let next = Screen { page: page(width), ..Screen::blank() };
            feeder.feed(next.since(Some(&screen)).unwrap().encode(), Box::new(|| {}));
            screen = next;
            let image = last();
            let lime = image.pixels().filter(|pixel| pixel[..3] == [0, 255, 0]).count() as u32;
            let half = width / 200 * cell[0] * 4 * cell[1];
            assert!(lime.abs_diff(half) <= 4 * cell[1], "{lime} of {half}");
        }
        // One that has gone is drawn no more.
        feeder.show(Arc::default(), Arc::default());
        let next = Screen { page: page(1200), ..Screen::blank() };
        feeder.feed(next.since(Some(&screen)).unwrap().encode(), Box::new(|| {}));
        assert_eq!(last().pixels().filter(|pixel| pixel[..3] == [0, 255, 0]).count(), 0);
        drop(live);
        app.threads.finish();
    });
}

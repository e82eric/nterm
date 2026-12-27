//! Pages of npicker's compared with a terminal that has the same in it, and one
//! that is made by hand.
use super::*;
use crate::grid::{Painter, cells};
use nfm_egui::{GridPage, PagePainter as _};
use std::rc::Rc;
use std::sync::Arc;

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

/// That the frame of `painter` has every pixel that a terminal has, in which the
/// same rows were printed. The colors of the page and its text have to be those
/// of `app`.
pub(crate) fn compare(fixture: &Fixture, app: &Rc<App>, painter: &Painter, ctx: &egui::Context, name: &str) {
    let scale = ctx.pixels_per_point();
    let page = painter.shown().unwrap();
    assert!(page.cells == painter.page().unwrap().cells, "{name}: it is the page last asked for");
    let (size, rgba) = painter.read_frame().unwrap();
    let drawn = Image { size, rgba };
    assert_eq!(size, page.size, "{name}");
    let twin = Terminal::bare(app, &fixture.context, scale.into(), size);
    let rows = cells::rows(&page);
    twin.write(&printed(&rows));
    let has = twin.page();
    assert_eq!((has.columns, has.rows), (rows.columns, rows.rows), "as many whole cells, and no padding");
    let mut expected = twin.draw(true, true);
    // A terminal has nothing past its last column, and nor does a page.
    let across = page.columns as u32 * (page.cell.x * scale).round() as u32;
    for y in 0..size[1] {
        for x in across..size[0] {
            expected.rgba[((y * size[0] + x) * 4) as usize..][..4].copy_from_slice(&page.background.to_array());
        }
    }
    let (count, first) = drawn.differing(&expected);
    println!("{name} at {scale}: {count} of {} pixels differ, {} colors", size[0] * size[1], drawn.colors());
    if count > 0 {
        let folder = std::env::temp_dir();
        std::fs::write(folder.join(format!("nterm-page-{}-drawn.png", std::process::id())), drawn.encode()).unwrap();
        std::fs::write(folder.join(format!("nterm-page-{}-expected.png", std::process::id())), expected.encode()).unwrap();
    }
    assert_eq!((count, first), (0, None), "{name} at {scale}: see nterm-page-{}-*.png in the folder of temporary files", std::process::id());
    assert!(drawn.colors() > 8);
    assert!(drawn.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255), "it is opaque");
}

/// An app whose terminals have the colors of the pages here.
pub(crate) fn app(settings: &str) -> Rc<App> {
    let hex = |color: egui::Color32| format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
    let colors = crate::colors::palette();
    Rc::new(App::new(&format!("background = {}\nforeground = {}\n{settings}", hex(colors.background), hex(colors.text))))
}

/// The lines that are selected.
const SELECTED: std::ops::Range<i32> = 16..18;

/// A page made by hand and what draws it, with no npicker and no window around
/// it. It has lines without end, which are scrolled, with numbers before them,
/// and two that are selected.
pub(crate) struct Pane {
    pub(crate) painter: Painter,
    pub(crate) app: Rc<App>,
    pub(crate) ctx: egui::Context,
    pub(crate) rect: egui::Rect,
    /// The line that its first row has.
    pub(crate) top: i32,
    /// The columns its numbers have.
    pub(crate) leading: usize,
}

impl Pane {
    /// `size` is in points.
    pub(crate) fn new(fixture: &Fixture, app: &Rc<App>, scale: f32, size: [f32; 2]) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        // Where a pane may well be: on a whole pixel, at no whole point.
        let at = (egui::vec2(41.0, 33.0) / scale).to_pos2();
        let painter = Painter::new(app.clone(), &fixture.context);
        let mut pane = Self { painter, app: app.clone(), ctx, rect: egui::Rect::from_min_size(at, size.into()), top: 0, leading: 5 };
        // The scale is that of the frame after it was set.
        pane.frame();
        pane.frame();
        pane
    }

    /// One pass of the window's, which may show an earlier page.
    pub(crate) fn pass(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let page = self.page(ui.ctx().pixels_per_point());
            let size = egui::vec2(page.size[0] as f32, page.size[1] as f32) / ui.ctx().pixels_per_point();
            if let Some(shape) = self.painter.paint(ui.ctx(), egui::Rect::from_min_size(self.rect.min, size), page) {
                ui.painter().with_clip_rect(self.rect).add(shape);
            }
        });
        output.textures_delta.clear();
        output.shapes
    }

    /// What a pass shows once the thread that draws the page is done with it.
    pub(crate) fn frame(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = self.pass();
        while self.painter.settle() {
            shapes = self.pass();
        }
        shapes
    }

    /// A pass of the page a line further.
    pub(crate) fn down(&mut self) -> Vec<egui::epaint::ClippedShape> {
        self.top += 1;
        self.pass()
    }

    /// The page as it is now, for `scale`.
    pub(crate) fn page(&self, scale: f32) -> Arc<GridPage> {
        let palette = crate::colors::palette();
        let cells = (&*self.app as &dyn crate::grid::Library).cells(scale).unwrap();
        let cell = [cells.cell_width, cells.cell_height];
        // As much as there is of the pane, in whole rows.
        let [width, height] = [self.rect.width(), self.rect.height()].map(|side| (side * scale).round() as u32);
        let (columns, rows) = ((width / cell[0]) as usize, (height / cell[1]) as usize);
        let plain = nfm_egui::PreviewCell { text: " ".into(), foreground: palette.text, background: palette.background, ..Default::default() };
        let mut cells = Vec::with_capacity(columns * rows);
        let selected = nfm_egui::Palette::default().preview_selection_background;
        for y in 0..rows as i32 {
            let line = self.top + y;
            let mut row = vec![plain.clone(); columns];
            for (cell, digit) in row.iter_mut().zip(format!("{line:>0$}", self.leading - 1).chars()) {
                cell.text = digit.into();
            }
            // Each is another, and has more than one kind of cell.
            let style = nfm_egui::PreviewCell {
                bold: line % 3 == 0,
                italic: line % 4 == 1,
                underline: line % 5 == 2,
                strikethrough: line % 7 == 3,
                inverse: line % 11 == 4,
                faint: line % 6 == 5,
                foreground: [palette.text, palette.accent, egui::Color32::from_rgb(200, 90, 40)][line as usize % 3],
                background: [palette.background, egui::Color32::from_rgb(30, 60, 50)][usize::from(line % 8 == 6)],
                ..plain.clone()
            };
            let mut x = self.leading;
            for character in format!("line {line} => 猫 e\u{301} └─┘ {}", "and more of it ".repeat(line as usize % 9)).chars() {
                match unicode_width::UnicodeWidthChar::width(character).unwrap_or(0) {
                    0 => row[x - 1].text.push(character),
                    // Slanted text reaches out of its cell, and `compare` has
                    // nothing past the last one.
                    wide if x + wide < columns => {
                        row[x] = nfm_egui::PreviewCell { text: character.into(), ..style.clone() };
                        if wide == 2 {
                            row[x + 1] = nfm_egui::PreviewCell { text: String::new(), ..style.clone() };
                        }
                        x += wide;
                    }
                    _ => break,
                }
            }
            if SELECTED.contains(&line) {
                row[self.leading..].iter_mut().for_each(|cell| cell.background = selected);
            }
            cells.append(&mut row);
        }
        Arc::new(GridPage {
            size: [width, rows as u32 * cell[1]],
            columns,
            leading: self.leading,
            rows,
            cells,
            cell: egui::vec2(cell[0] as f32, cell[1] as f32) / scale,
            background: palette.background,
            foreground: palette.text,
        })
    }

    pub(crate) fn compare(&self, fixture: &Fixture, name: &str) {
        compare(fixture, &self.app, &self.painter, &self.ctx, name);
    }
}

/// With room past the last column at any scale here.
pub(crate) const SIZE: [f32; 2] = [623.0, 520.0];

/// How many frames of grids are painted.
pub(crate) fn callbacks(shapes: &[egui::epaint::ClippedShape]) -> usize {
    shapes.iter().filter(|shape| matches!(shape.shape, egui::Shape::Callback(_))).count()
}

/// Every pixel of a page is as in a terminal that has the same in it, whatever
/// padding and opacity terminals have, from each of its first lines on.
fn compare_lines(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
        let app = app(&format!("{around}\n{settings}"));
        for &scale in scales {
            let mut pane = Pane::new(fixture, &app, scale, [623.0, 240.0]);
            for top in 0..SELECTED.end {
                pane.top = top;
                pane.frame();
                pane.compare(fixture, &format!("from line {top}, {settings:?}"));
            }
        }
    });
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it() {
    compare_lines("", &[1.0, 1.25, 1.5, 2.0]);
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it_with_native_blending() {
    compare_lines("alpha-blending = native", &[1.0, 1.5]);
}

/// A page is drawn again by the next grid that can, once the page changes.
#[test]
fn a_page_that_failed_is_tried_again_with_the_next_change() {
    on_app_thread(|fixture| {
        let mut pane = Pane::new(fixture, &app(""), 1.0, SIZE);
        let drawn = pane.painter.drawn();
        pane.painter.fail(true);
        pane.top += 1;
        assert_eq!(callbacks(&pane.frame()), 0);
        pane.frame();
        // The same page is not tried twice.
        assert_eq!(pane.painter.drawn(), drawn + 1);
        pane.painter.fail(false);
        pane.top += 1;
        assert_eq!(callbacks(&pane.frame()), 1);
    });
}

/// wgpu would only log it, and nothing in the window would be drawn.
#[test]
fn a_page_larger_than_a_frame_can_be_is_left_to_npicker() {
    on_app_thread(|fixture| {
        let limit = fixture.context.device().limits().max_texture_dimension_2d;
        let mut pane = Pane::new(fixture, &app(""), 1.0, [limit as f32, 60.0]);
        assert_eq!(callbacks(&pane.frame()), 1);
        pane.rect.set_width(limit as f32 + 1.0);
        assert_eq!(callbacks(&pane.frame()), 0);
        pane.rect.set_width(600.0);
        assert_eq!(callbacks(&pane.frame()), 1);
    });
}

#[test]
fn a_page_that_is_closed_leaves_nothing_on_the_gpu() {
    on_app_thread(|fixture| {
        let app = app("");
        drop(Pane::new(fixture, &app, 1.0, SIZE));
        app.1.finish();
        let before = fixture.context.usage();
        for _ in 0..10 {
            let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
            assert!(fixture.context.usage().0 > before.0);
            pane.rect = pane.rect.shrink(40.0);
            pane.frame();
        }
        app.1.finish();
        assert_eq!(fixture.context.usage(), before);
    });
}

/// The thread that draws wakes the window for a frame that is late, and not for
/// one that the window had at once.
#[test]
fn the_window_is_woken_for_a_frame_that_is_late() {
    on_app_thread(|fixture| {
        let app = app("");
        let painter = Painter::new(app.clone(), &fixture.context);
        let ctx = egui::Context::default();
        let cell = painter.cell(1.0).unwrap();
        let pass = |page: Option<&Arc<GridPage>>| {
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
        painter.start(&ctx);
        let mut on_time = 0;
        for turn in 0..100 {
            let text = nfm_egui::PreviewCell { text: (turn % 10).to_string(), ..Default::default() };
            let page = Arc::new(GridPage {
                size: [4 * cell.x as u32, 2 * cell.y as u32],
                columns: 4,
                rows: 2,
                cells: vec![text; 8],
                cell,
                ..Default::default()
            });
            (0..100).take_while(|_| ctx.has_requested_repaint()).for_each(|_| pass(None));
            assert!(!ctx.has_requested_repaint());
            let holder = (turn % 2 == 1).then(|| painter.hold());
            pass(Some(&page));
            if holder.is_none() && painter.is_shown() {
                on_time += 1;
                assert!(!woken(3), "it has the frame");
            } else {
                assert!(!painter.is_shown());
                drop(holder);
                assert!(woken(5000), "it was late");
            }
        }
        assert!(on_time > 10, "{on_time}");
    });
}

/// A page is as wide as its pane, which is seldom a whole number of cells: what
/// is there past them is its background, whatever is configured.
#[test]
fn a_page_has_its_background_past_the_last_column() {
    on_app_thread(|fixture| {
        for scale in [1.0, 1.5] {
            let mut drawn: Vec<Image> = Vec::new();
            for settings in ["", "window-padding-color = extend", "window-padding-color = extend-always", "window-padding-balance = true", "background-opacity = 0.3"] {
                let app = App::new(settings);
                let cells = app.cells(scale);
                let size = [40 * cells.cell_width + 7, 10 * cells.cell_height];
                let mut renderer = crate::grid::Renderer::bare(app.0, &fixture.context, scale, size).unwrap();
                let twin = Terminal::bare(&app, &fixture.context, scale, size);
                // A color in every cell of every row, up to the last.
                twin.write(b"\x1b[44m\x1b[2J\x1b[H\x1b[?25l");
                renderer.show(twin.page()).unwrap();
                let image = Image::take(&fixture.context, renderer.frame(&Look::plain(true, true)).unwrap());
                let at = |x: u32, y: u32| image.rgba[((y * size[0] + x) * 4) as usize..][..4].to_vec();
                let [red, green, blue] = twin.page().colors.unwrap().background;
                let background = [red, green, blue, 255];
                for y in 0..size[1] {
                    for x in size[0] - 7..size[0] {
                        assert_eq!(at(x, y), background, "{settings:?} at {x}, {y}");
                    }
                    assert_ne!(at(size[0] - 8, y), background);
                }
                drawn.push(image);
            }
            assert!(drawn.iter().all(|image| image.differing(&drawn[0]) == (0, None)));
        }
    });
}

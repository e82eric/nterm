//! Pages of npicker's compared with a terminal that has the same in it, and one
//! that is made by hand.
use super::*;
use crate::grid::{Painter, cells};
use nfm_egui::{GridPage, Mark, PagePainter as _, Paint, figure::Picture};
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
/// same rows were printed and the same pictures are shown, and that its text
/// alone is that of one with the rows alone. The colors of the page and its text
/// have to be those of `app`.
pub(crate) fn compare(fixture: &Fixture, app: &Rc<App>, painter: &Painter, ctx: &egui::Context, name: &str) {
    let scale = ctx.pixels_per_point();
    let page = painter.shown().unwrap();
    let cell = [page.cell.x, page.cell.y].map(|points| (points * scale).round() as u32);
    let cells = [page.columns as u32, page.rows as u32];
    assert!(page.cells == painter.page().unwrap().cells, "{name}: it is the page last asked for");
    let mut text = nfm_egui::GridPage::clone(&page);
    text.marks.clear();
    let alone = Painter::new(app.clone(), &fixture.context);
    for _ in 0..2 {
        assert!(alone.paint(ctx, egui::Rect::NOTHING, Arc::new(text.clone())).is_some());
        alone.settle();
    }
    for (what, painter, marks) in [("whole", painter, &page.marks[..]), ("the text alone", &alone, &[])] {
        let (size, rgba) = painter.read_frame().unwrap();
        let drawn = Image { size, rgba };
        assert_eq!(size, page.size, "{name}");
        let twin = Terminal::bare(app, &fixture.context, scale.into(), size);
        let rows = cells::rows(&page);
        twin.write(&printed(&rows));
        let has = twin.page();
        assert_eq!((has.columns, has.rows), (rows.columns, rows.rows), "as many whole cells, and no padding");
        images::print(&twin, marks, cells, cell);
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

/// An app whose terminals have the colors of the pages here.
pub(crate) fn app(settings: &str) -> Rc<App> {
    let hex = |color: egui::Color32| format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
    let colors = crate::colors::palette();
    Rc::new(App::new(&format!("background = {}\nforeground = {}\n{settings}", hex(colors.background), hex(colors.text))))
}

/// The points that a picture takes, and the line it starts at.
const PICTURE: [f32; 2] = [130.0, 55.0];
const PICTURE_AT: i32 = 12;
/// The lines that are selected.
const SELECTED: std::ops::Range<i32> = 16..18;

/// All of one color.
pub(crate) fn picture(size: [usize; 2], rgba: [u8; 4]) -> Arc<Picture> {
    Picture::new(size, rgba.repeat(size[0] * size[1]))
}

/// The pictures of a page.
pub(crate) fn pictures(page: &GridPage) -> impl Iterator<Item = &Arc<Picture>> {
    page.marks.iter().filter_map(|mark| match &mark.paint {
        Paint::Picture(picture) => Some(picture),
        Paint::Color(_) => None,
    })
}

/// A page made by hand and what draws it, with no npicker and no window around
/// it. It has lines without end, which are scrolled, with numbers before them, a
/// picture in the middle and two that are selected.
pub(crate) struct Pane {
    pub(crate) painter: Painter,
    pub(crate) app: Rc<App>,
    pub(crate) ctx: egui::Context,
    pub(crate) rect: egui::Rect,
    /// The line that its first row has.
    pub(crate) top: i32,
    /// The columns its numbers have.
    pub(crate) leading: usize,
    /// The one it has, for a scale.
    picture: Option<(f32, Arc<Picture>)>,
}

impl Pane {
    /// `size` is in points.
    pub(crate) fn new(fixture: &Fixture, app: &Rc<App>, scale: f32, size: [f32; 2]) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        // Where a pane may well be: on a whole pixel, at no whole point.
        let at = (egui::vec2(41.0, 33.0) / scale).to_pos2();
        let painter = Painter::new(app.clone(), &fixture.context);
        let mut pane = Self { painter, app: app.clone(), ctx, rect: egui::Rect::from_min_size(at, size.into()), top: 0, leading: 5, picture: None };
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
    pub(crate) fn page(&mut self, scale: f32) -> Arc<GridPage> {
        use crate::grid::Library as _;
        let palette = crate::colors::palette();
        let cell = self.app.cell(scale).unwrap();
        // As much as there is of the pane, in whole rows.
        let [width, height] = [self.rect.width(), self.rect.height()].map(|side| (side * scale).round() as u32);
        let (columns, rows) = ((width / cell[0]) as usize, (height / cell[1]) as usize);
        let plain = nfm_egui::PreviewCell { text: " ".into(), foreground: palette.text, background: palette.background, ..Default::default() };
        let mut cells = Vec::with_capacity(columns * rows);
        let selected = nfm_egui::Palette::default().preview_selection_background;
        let mut marks = Vec::new();
        let pixels = cell.map(|side| side as i32);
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
                let past = columns as i32 * pixels[0];
                if width as i32 > past {
                    marks.push(Mark { at: [past, y * pixels[1]], size: [width - past as u32, cell[1]], paint: Paint::Color(selected) });
                }
            }
            cells.append(&mut row);
        }
        let size = PICTURE.map(|side| (side * scale).round() as usize);
        let at = [(self.leading as i32 + 20) * pixels[0] + 3, (PICTURE_AT - self.top) * pixels[1] + 5];
        if at[1] < rows as i32 * pixels[1] && at[1] + size[1] as i32 > 0 {
            if self.picture.as_ref().is_none_or(|(of, _)| *of != scale) {
                self.picture = Some((scale, picture(size, [0x33, 0x55, 0x77, 255])));
            }
            let (_, picture) = self.picture.clone().unwrap();
            marks.push(Mark { at, size: size.map(|side| side as u32), paint: Paint::Picture(picture) });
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
            marks,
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

/// Paint `page` twice, and wait for it.
fn painted(painter: &Painter, page: &Arc<GridPage>) -> Option<egui::Shape> {
    let ctx = egui::Context::default();
    let paint = || painter.paint(&ctx, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0)), page.clone());
    drop(paint());
    painter.settle();
    paint()
}

/// Every pixel of a page is as in a terminal that has the same in it, whatever
/// padding and opacity terminals have, with its picture past the bottom edge, in
/// view and past the top one.
fn compare_places(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
        let app = app(&format!("{around}\n{settings}"));
        for &scale in scales {
            let mut pane = Pane::new(fixture, &app, scale, [623.0, 240.0]);
            let (mut below, mut within, mut above) = (0, 0, 0);
            for top in 0..PICTURE_AT + 5 {
                pane.top = top;
                pane.frame();
                let page = pane.painter.shown().unwrap();
                pane.compare(fixture, &format!("from line {top}, {settings:?}"));
                for mark in page.marks.iter().filter(|mark| matches!(mark.paint, Paint::Picture(_))) {
                    let part = match (mark.at[1] < 0, mark.at[1] + mark.size[1] as i32 > page.size[1] as i32) {
                        (true, _) => &mut above,
                        (_, true) => &mut below,
                        _ => &mut within,
                    };
                    *part += 1;
                }
            }
            assert!(below > 0 && within > 0 && above > 0, "{below} {within} {above} at {scale}");
        }
    });
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it() {
    compare_places("", &[1.0, 1.25, 1.5, 2.0]);
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it_with_native_blending() {
    compare_places("alpha-blending = native", &[1.0, 1.5]);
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

/// The page is to be made again without a picture that was refused. The window
/// is woken for that also when it had the frame at once, and waits for nothing.
#[test]
fn the_window_is_woken_when_a_picture_is_refused() {
    on_app_thread(|fixture| {
        let app = app("");
        let limit = fixture.context.device().limits().max_texture_dimension_2d as usize;
        let painter = Painter::new(app.clone(), &fixture.context);
        let ctx = egui::Context::default();
        let cell = crate::grid::Library::cell(&*app, 1.0).unwrap();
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
        let mut on_time = [0; 2];
        for turn in 0..200 {
            let refused = turn % 2;
            let page = Arc::new(GridPage {
                size: [4 * cell[0], 2 * cell[1]],
                columns: 4,
                rows: 2,
                cell: egui::vec2(cell[0] as f32, cell[1] as f32),
                marks: vec![Mark { at: [0, 0], size: [10, 10], paint: Paint::Picture(picture([[10, limit + 1][refused], 1], [255; 4])) }],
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

/// One of a size that no texture has never comes to the GPU.
#[test]
fn a_picture_that_is_too_large_is_left_out() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        let limit = fixture.context.device().limits().max_texture_dimension_2d as usize;
        let large = picture([limit + 1, 1], [255; 4]);
        let mut page = GridPage::clone(&pane.page(1.0));
        page.marks = vec![Mark { at: [0, 0], size: [100, 100], paint: Paint::Picture(large.clone()) }];
        let painter = Painter::new(app, &fixture.context);
        assert!(painted(&painter, &Arc::new(page)).is_some());
        assert!(painter.read_frame().is_some());
        assert!(large.refused().unwrap().contains(&limit.to_string()));
    });
}

/// A page that could not be drawn for another reason keeps its new pictures: the
/// next grid draws them.
#[test]
fn a_picture_is_not_refused_for_a_draw_that_failed_before_it() {
    on_app_thread(|fixture| {
        let app = app("");
        let before = Pane::new(fixture, &app, 1.0, SIZE).page(1.0);
        // Two that nothing has uploaded yet.
        let new = [20, 200].map(|color| picture([90, 40], [color, 80, 120, 255]));
        let mut page = GridPage::clone(&before);
        page.marks = new.iter().zip([0, 100]).map(|(picture, x)| Mark { at: [x, 60], size: [90, 40], paint: Paint::Picture(picture.clone()) }).collect();
        page.cells.iter_mut().for_each(|cell| cell.text = " ".into());
        page.size[1] -= 1;
        let page = Arc::new(page);

        // What a frame of its size is drawn to cannot be made.
        fixture.context.fail_textures(Some(page.size));
        let painter = Painter::new(app, &fixture.context);
        assert!(painted(&painter, &page).is_none(), "npicker draws it");
        fixture.context.fail_textures(None);
        assert!(new.iter().all(|picture| picture.refused().is_none()));

        // Another page, and then this one, as a reader comes back to it.
        for page in [&before, &page] {
            assert!(painted(&painter, page).is_some());
        }
        assert!(new.iter().all(|picture| picture.refused().is_none()));
        let (size, rgba) = painter.read_frame().unwrap();
        let at = |x: u32| -> [u8; 4] { rgba[((61 * size[0] + x) * 4) as usize..][..4].try_into().unwrap() };
        assert_eq!([at(89), at(189)], [[20, 80, 120, 255], [200, 80, 120, 255]], "both are shown");
    });
}

/// `page` with this picture alone.
fn with_picture(page: &GridPage, picture: &Arc<Picture>) -> Arc<GridPage> {
    let mark = Mark { at: [0, 0], size: [50, 50], paint: Paint::Picture(picture.clone()) };
    Arc::new(GridPage { marks: vec![mark], ..page.clone() })
}

/// One that comes back is still on the GPU, and its pixels are kept by nothing
/// here once no page has it.
#[test]
fn a_picture_that_is_back_is_not_uploaded_again() {
    on_app_thread(|fixture| {
        let app = app("");
        let page = Pane::new(fixture, &app, 1.0, SIZE).page(1.0);
        let painter = Painter::new(app, &fixture.context);
        let two = [30, 60].map(|color| picture([263, 111], [color, 80, 120, 255]));
        for picture in &two {
            assert!(painted(&painter, &with_picture(&page, picture)).is_some());
        }
        // From here on none of their size can be made.
        fixture.context.fail_textures(Some([263, 111]));
        for (picture, color) in two.iter().zip([30, 60]) {
            assert!(painted(&painter, &with_picture(&page, picture)).is_some());
            assert!(picture.refused().is_none());
            assert_eq!(painter.read_frame().unwrap().1[..4], [color, 80, 120, 255]);
        }
        let new = picture([263, 111], [90, 80, 120, 255]);
        painted(&painter, &with_picture(&page, &new));
        assert!(new.refused().is_some(), "one that was never there cannot be drawn");
        fixture.context.fail_textures(None);

        let held = two.each_ref().map(Arc::downgrade);
        drop(two);
        assert!(held.iter().all(|picture| picture.upgrade().is_none()));
    });
}

/// The GPU has what is in view, and of the rest as much as is kept.
#[test]
fn what_a_page_keeps_on_the_gpu_has_a_limit() {
    on_app_thread(|fixture| {
        let app = app("");
        let page = Pane::new(fixture, &app, 1.0, SIZE).page(1.0);
        let painter = Painter::new(app, &fixture.context);
        let usage = || {
            let _ = fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely());
            fixture.context.usage().2
        };
        painted(&painter, &page);
        let before = usage();
        let size = [1501, 1500];
        let one = (size[0] * size[1] * 4) as u64;
        // They are there all the time: it is not for them that any goes.
        let pictures: Vec<_> = (0..12).map(|color| picture(size, [color, 0, 0, 255])).collect();
        let mut most = 0;
        for (i, picture) in pictures.iter().enumerate() {
            painted(&painter, &with_picture(&page, picture));
            let used = usage().saturating_sub(before);
            most = most.max(used);
            assert!(used < (64 << 20) + one + (4 << 20), "{used} after {i}");
        }
        assert!(most > (64 << 20) - one, "it keeps some: {most}");
    });
}

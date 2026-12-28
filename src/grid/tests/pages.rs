//! Pages of npicker's compared with a terminal that has the same in it. What draws them
//! has the rest of its tests in its own crate, `nfm-page-renderer`.
use super::*;
use crate::grid::Painter;
use nfm_page_renderer::{cells, inspect::{Pane, SELECTED}};
use std::rc::Rc;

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
    let terminal = Terminal::bare(app, &fixture.context, scale.into(), size);
    let rows = cells::rows(&page);
    terminal.write(&printed(&rows));
    let has = terminal.page();
    assert_eq!((has.columns, has.rows), (rows.columns, rows.rows), "as many whole cells, and no padding");
    let mut expected = terminal.draw(true, true);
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

/// An app whose terminals have the colors that a `Pane` has.
pub(crate) fn app(settings: &str) -> Rc<App> {
    let hex = |color: egui::Color32| format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
    let colors = nfm_egui::Palette::default();
    Rc::new(App::new(&format!("background = {}\nforeground = {}\n{settings}", hex(colors.background), hex(colors.text))))
}

/// Every pixel of a page is as in a terminal that has the same in it, whatever
/// padding and opacity terminals have, from each of its first lines on.
fn compare_lines(settings: &'static str, scales: &'static [f32]) {
    on_app_thread(move |fixture| {
        let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
        let app = app(&format!("{around}\n{settings}"));
        for &scale in scales {
            let mut pane = Pane::new(app.clone(), &fixture.context, scale, [623.0, 240.0]);
            for top in 0..SELECTED.end {
                pane.top = top;
                pane.frame();
                compare(fixture, &app, &pane.painter, &pane.ctx, &format!("from line {top}, {settings:?}"));
            }
        }
    });
}

#[test]
fn a_page_is_drawn_as_a_terminal_draws_it() {
    compare_lines("", &[1.0, 1.25, 1.5, 2.0]);
}

/// A page is as wide as its pane, which is seldom a whole number of cells: what
/// is there past them is its background.
#[test]
fn a_page_has_its_background_past_the_last_column() {
    on_app_thread(|fixture| {
        let app = App::new("");
        for scale in [1.0, 1.5] {
            let [width, height] = app.fits(scale as f32).unwrap().cell;
            let size = [40 * width + 7, 10 * height];
            let terminal = Terminal::bare(&app, &fixture.context, scale, size);
            // A color in every cell of every row, up to the last.
            terminal.write(b"\x1b[44m\x1b[2J\x1b[H\x1b[?25l");
            let image = terminal.draw(true, true);
            let at = |x: u32, y: u32| image.rgba[((y * size[0] + x) * 4) as usize..][..4].to_vec();
            let [red, green, blue] = terminal.page().colors.unwrap().background;
            let background = [red, green, blue, 255];
            for y in 0..size[1] {
                for x in size[0] - 7..size[0] {
                    assert_eq!(at(x, y), background, "at {x}, {y}");
                }
                assert_ne!(at(size[0] - 8, y), background);
            }
        }
    });
}

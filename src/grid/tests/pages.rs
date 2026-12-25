//! Pages of npicker's compared with a terminal that has the same in it.
use super::*;
use crate::grid::{Painter, cells};
use nfm_egui::PagePainter as _;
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

//! What `Drawer` does that no picture of `screens` shows.
use super::screens::random::{Dice, addresses};
use super::*;
use crate::grid::draw::{Scene, link_at};
use crate::grid::lines::pictures::Pictures;

/// At every cell of texts made of what links are, and of what ends them.
#[test]
fn links_are_those_that_ghostty_finds() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let [columns, rows] = [40, 12];
        let size = app.size(1.0, columns, rows);
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
        let (mut found, mut cells) = (0, 0);
        for seed in 0..40 {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, None, size);
            terminal.write(addresses(&mut Dice::new(seed), 420).as_bytes());
            let page = terminal.page();
            grid.show(page.clone()).unwrap();
            grid.draw(true, true).unwrap();
            for at in (0..rows as u16).flat_map(|y| (0..columns as u16).map(move |x| [x, y])) {
                let theirs = grid.renderer.link_at(at);
                assert_eq!(link_at(&page, at), theirs, "at {at:?} of {seed}: {page:?}");
                found += usize::from(theirs.is_some());
                cells += 1;
            }
        }
        println!("{found} of {cells} cells are in a link");
        assert!(found > cells / 10 && found < cells * 9 / 10);
    });
}

/// A search that would take too long finds nothing, and what is before it is
/// found all the same.
#[test]
fn a_link_with_many_dots_after_it_ends_the_search() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let terminal = Terminal::new(&app, &fixture.context, 1.0, None, app.size(1.0, 80, 4));
        for dots in [".", ","] {
            terminal.write(format!("\x1b[2J\x1b[Hsee https://example.org there\r\nhttps://example.com/a{} x\r\nhttps://example.net", dots.repeat(40)).as_bytes());
            let page = terminal.page();
            assert_eq!(link_at(&page, [6, 0]), Some([[4, 0], [22, 0]]));
            let start = std::time::Instant::now();
            assert_eq!([[3, 1], [79, 1], [3, 2]].map(|at| link_at(&page, at)), [None; 3]);
            println!("{:?} for three searches that end", start.elapsed());
        }
        terminal.write(format!("\x1b[2J\x1b[Hhttps://example.com/a{} x", ".".repeat(8)).as_bytes());
        assert_eq!(link_at(&terminal.page(), [3, 0]), Some([[0, 0], [20, 0]]));
    });
}

/// What is made after the settings changed draws with the new ones, though what
/// was made before is still there and goes on with the old.
#[test]
fn another_font_size_is_seen_while_the_old_one_is_drawn() {
    on_app_thread(|fixture| {
        let [small, large] = ["font-size = 10\n", "font-size = 17\nforeground = #ff0000\n"];
        let draw = |drawer: &mut draw::Drawer, app: &App| {
            let size = app.size(1.0, 20, 3);
            let terminal = Terminal::new(app, &fixture.context, 1.0, None, size);
            terminal.write(b"some text");
            let (page, pictures, album) = (terminal.page(), Pictures::default(), Default::default());
            let scene = Scene { page: &page, changed: &[0, 1, 2], pictures: &pictures, album: &album, look: &Look::plain(true, true), size };
            Image::take(&fixture.context, drawer.draw(&scene).unwrap())
        };
        let new = |app: &App| app.drawer(&fixture.context, 1.0, false).unwrap();
        let app = App::new(small);
        let mut old = new(&app);
        let before = draw(&mut old, &app);
        app.configure(large);
        let after = draw(&mut new(&app), &app);
        let only = App::new(large);
        assert!(after == draw(&mut new(&only), &only));
        assert!(after != before);
        app.configure(small);
        assert!(draw(&mut old, &app) == before);
    });
}

#[test]
fn what_cannot_be_drawn_is_an_error() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let mut drawer = app.drawer(&fixture.context, 1.0, true).unwrap();
        let size = app.size(1.0, 10, 3);
        let page = Terminal::new(&app, &fixture.context, 1.0, None, size).page();
        let mut draws = |page: &Page, size| {
            let every: Vec<u16> = (0..page.rows).collect();
            let (pictures, album) = (Pictures::default(), Default::default());
            let scene = Scene { page, changed: &every, pictures: &pictures, album: &album, look: &Look::plain(true, true), size };
            drawer.draw(&scene).map(|frame| drop(Image::take(&fixture.context, frame))).is_ok()
        };
        assert!(draws(&page, size));
        assert!(!draws(&page, [size[0], 0]) && !draws(&page, [0, size[1]]) && !draws(&page, [size[0], u32::MAX]));
        let mut none = page.clone();
        (none.rows, none.lines, none.cursor.at) = (0, Vec::new(), None);
        assert!(!draws(&none, size));
        let mut outside = page.clone();
        outside.cursor.at = Some([page.columns, 0]);
        assert!(!draws(&outside, size));
        assert!(draws(&page, size));
    });
}

/// Several draw at once with one sheet, some of them the same glyphs for the
/// first time, and each has the pictures it has alone.
#[test]
fn many_threads_draw_with_one_sheet() {
    on_app_thread(|fixture| {
        let [columns, rows] = [60, 20];
        let app = App::new("");
        let size = app.size(1.0, columns, rows);
        let pages: Vec<Vec<Page>> = (0..6)
            .map(|thread| {
                let terminal = Terminal::new(&app, &fixture.context, 1.0, None, size);
                let pages = (0..12).map(|i| {
                    terminal.write(timing::screen(thread * 100 + i, [columns, rows]).as_bytes());
                    // A few more that all have, and some that only this one does. The
                    // font has them: which others are found for what it lacks depends
                    // on what was asked for first.
                    let own = char::from_u32(0x400 + thread * 12 + i).unwrap();
                    let shared = char::from_u32(0x3b1 + i).unwrap();
                    terminal.write(format!("\x1b[{};3H\x1b[1m{own}{shared}\u{2500}\u{e0b0}\x1b[4:3m{own}\x1b[0m", i + 1).as_bytes());
                    terminal.page()
                });
                pages.collect()
            })
            .collect();
        let draw = |drawer: &mut crate::grid::draw::Drawer, pages: &[Page]| -> Vec<Image> {
            let every: Vec<u16> = (0..rows as u16).collect();
            let look = Look::plain(true, true);
            pages
                .iter()
                .map(|page| {
                    let (pictures, album) = (Pictures::default(), Default::default());
                    let frame = drawer.draw(&Scene { page, changed: &every, pictures: &pictures, album: &album, look: &look, size }).unwrap();
                    Image::take(&fixture.context, frame)
                })
                .collect()
        };
        let alone: Vec<Vec<Image>> = pages.iter().map(|pages| draw(&mut App::new("").drawer(&fixture.context, 1.0, false).unwrap(), pages)).collect();
        for _ in 0..5 {
            let app = App::new("");
            let mut drawers: Vec<_> = pages.iter().map(|_| app.drawer(&fixture.context, 1.0, false).unwrap()).collect();
            let start = std::sync::Barrier::new(pages.len());
            let together: Vec<Vec<Image>> = std::thread::scope(|scope| {
                let threads: Vec<_> = drawers
                    .iter_mut()
                    .zip(&pages)
                    .map(|(drawer, pages)| {
                        let (start, draw) = (&start, &draw);
                        scope.spawn(move || {
                            start.wait();
                            draw(drawer, pages)
                        })
                    })
                    .collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            for (thread, (together, alone)) in together.iter().zip(&alone).enumerate() {
                for (i, (together, alone)) in together.iter().zip(alone).enumerate() {
                    assert_eq!(together.differing(alone), (0, None), "picture {i} of thread {thread}");
                }
            }
        }
    });
}

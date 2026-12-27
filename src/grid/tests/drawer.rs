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
                    let frame = drawer.draw(&Scene { page, changed: &every, pictures: &pictures, album: &album, look: &look, size });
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

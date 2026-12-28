//! What `Drawer` does that no picture of `screens` shows.
use super::screens::random::{Dice, addresses};
use super::*;
use crate::grid::fonts::Ghostty;
use crate::grid::links::link_at;
use crate::grid::live::text_of;
use crate::grid::lines::{Cursor, Line, Page, Span, Text};
use nfm_line_renderer as draw;

/// At every cell of texts made of what links are, and of what ends them. The number is
/// a checksum of what Ghostty found in them.
#[test]
fn links_are_those_that_ghostty_finds() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let [columns, rows] = [40, 12];
        let (mut found, mut cells, mut sum) = (0, 0, crc32fast::Hasher::new());
        for seed in 0..40 {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, app.size(1.0, columns, rows));
            terminal.write(addresses(&mut Dice::new(seed), 420).as_bytes());
            let page = terminal.page();
            for at in (0..rows as u16).flat_map(|y| (0..columns as u16).map(move |x| [x, y])) {
                let link = link_at(&page, at);
                sum.update(format!("{seed} {at:?} {link:?}\n").as_bytes());
                found += usize::from(link.is_some());
                cells += 1;
            }
        }
        println!("{found} of {cells} cells are in a link");
        assert_eq!((found, sum.finalize()), (6148, 4191253042));
    });
}

/// An address in a list goes on after the indent, which is no part of it, and where that is
/// there is no link.
#[test]
fn a_link_goes_on_after_what_its_rows_start_with() {
    let row = |text: &str, wraps, hang| Line { spans: vec![Span { style: 0, link: 0, text: Text::Narrow(text.into()) }], wraps, hang, ..Line::default() };
    let lines = vec![row("- https://exam", true, 0), row("| ple.org/a/bc", true, 2), row("| def and", false, 2)];
    let page = Page { columns: 14, rows: 3, lines, above: 0, styles: Vec::new(), links: Vec::new(), colors: None, cursor: Cursor::default() };
    let whole = Some([[2, 0], [4, 2]]);
    assert_eq!([[2, 0], [2, 1], [13, 1], [3, 2]].map(|at| link_at(&page, at)), [whole; 4]);
    assert_eq!([[0, 0], [0, 1], [1, 2], [6, 2]].map(|at| link_at(&page, at)), [None; 4]);
    assert_eq!(text_of(&page, whole.unwrap()), "https://example.org/a/bcdef");
}

/// A search that would take too long finds nothing, and what is before it is
/// found all the same.
#[test]
fn a_link_with_many_dots_after_it_ends_the_search() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let terminal = Terminal::new(&app, &fixture.context, 1.0, app.size(1.0, 80, 4));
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
        let draw = |drawer: &mut Drawer, app: &App| {
            let size = app.size(1.0, 20, 3);
            let terminal = Terminal::new(app, &fixture.context, 1.0, size);
            terminal.write(b"some text");
            let (page, pictures, album) = (terminal.page(), Pictures::default(), Default::default());
            let scene = Scene { page: &page, changed: &[0, 1, 2], pictures: &pictures, album: &album, figures: &Default::default(), look: &Look::plain(true, true), size };
            Image::of(&fixture.context, drawer.draw(&scene).unwrap())
        };
        let new = |app: &App| app.drawer_of(&fixture.context, 1.0, false).unwrap();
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
        let mut drawer = app.drawer_of(&fixture.context, 1.0, true).unwrap();
        let size = app.size(1.0, 10, 3);
        let page = Terminal::new(&app, &fixture.context, 1.0, size).page();
        let mut draws = |page: &Page, size| {
            let every: Vec<u16> = (0..page.rows).collect();
            let (pictures, album) = (Pictures::default(), Default::default());
            let scene = Scene { page, changed: &every, pictures: &pictures, album: &album, figures: &Default::default(), look: &Look::plain(true, true), size };
            drawer.draw(&scene).map(|frame| drop(Image::of(&fixture.context, frame))).is_ok()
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
                let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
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
        let draw = |drawer: &mut Drawer, pages: &[Page]| -> Vec<Image> {
            let every: Vec<u16> = (0..rows as u16).collect();
            let look = Look::plain(true, true);
            pages
                .iter()
                .map(|page| {
                    let (pictures, album) = (Pictures::default(), Default::default());
                    let frame = drawer.draw(&Scene { page, changed: &every, pictures: &pictures, album: &album, figures: &Default::default(), look: &look, size }).unwrap();
                    Image::of(&fixture.context, frame)
                })
                .collect()
        };
        let alone: Vec<Vec<Image>> = pages.iter().map(|pages| draw(&mut App::new("").drawer_of(&fixture.context, 1.0, false).unwrap(), pages)).collect();
        for _ in 0..5 {
            let app = App::new("");
            let mut drawers: Vec<_> = pages.iter().map(|_| app.drawer_of(&fixture.context, 1.0, false).unwrap()).collect();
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

/// Ghostty's, but it panics whenever it is asked for a `!` until it is told to
/// answer.
struct Panics(Ghostty, std::sync::Arc<std::sync::atomic::AtomicBool>);

impl draw::Fonts for Panics {
    fn sized(&self, size: u16) -> Result<Box<dyn draw::Fonts>, String> {
        draw::Fonts::sized(&self.0, size)
    }

    fn cell(&self) -> [u32; 2] {
        draw::Fonts::cell(&self.0)
    }

    fn shape(&self, text: &[draw::Char], face: draw::Face) -> Result<Vec<draw::Shaped>, String> {
        let answers = self.1.load(std::sync::atomic::Ordering::SeqCst);
        assert!(answers || text.iter().all(|char| char.codepoint != u32::from(b'!')), "a test has it panic");
        draw::Fonts::shape(&self.0, text, face)
    }

    fn width(&self, character: char) -> u8 {
        draw::Fonts::width(&self.0, character)
    }

    fn find(&self, character: char) -> Option<draw::Glyph> {
        draw::Fonts::find(&self.0, character)
    }

    fn place(&self, glyph: draw::Glyph, fit: draw::Fit) -> Result<draw::Placed, String> {
        draw::Fonts::place(&self.0, glyph, fit)
    }

    fn mark(&self, mark: draw::Mark, cells: u8) -> Result<draw::Placed, String> {
        draw::Fonts::mark(&self.0, mark, cells)
    }

    fn texture(&self, colored: bool, read: &mut dyn FnMut(u32, &[u8])) {
        draw::Fonts::texture(&self.0, colored, read);
    }
}

/// The panic is logged, and what the screen has by then is drawn with the next
/// change. Another pane with the same font goes on.
#[test]
fn a_pane_whose_drawing_panicked_is_drawn_again() {
    use crate::grid::live::{Fit, Live};
    use nterm_session::screen::Screen;
    use std::sync::{Arc, mpsc};
    on_app_thread(|fixture| {
        let app = std::rc::Rc::new(App::new(""));
        let answers = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fonts = Panics(app.fonts(1.0).unwrap(), answers.clone());
        let sheet = Arc::new(draw::Sheet::new(Box::new(fonts), &fixture.context));
        app.put(1.0, &sheet);
        let size = app.size(1.0, 40, 5);
        let pane = || {
            let (ready, pictures) = mpsc::channel();
            let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
            live.fit(Fit::Size(size), 1.0);
            pictures.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
            live.take().unwrap();
            (live, pictures)
        };
        let (panes, terminal) = ([pane(), pane()], Terminal::new(&app, &fixture.context, 1.0, size));
        let feeders = panes.each_ref().map(|(live, _)| live.feeder());
        let mut sent: [Option<Screen>; 2] = Default::default();
        let mut feed = |i: usize, bytes: &[u8]| {
            terminal.write(bytes);
            let screen = Screen { page: terminal.page(), ..Screen::blank() };
            feeders[i].feed(screen.since(sent[i].as_ref()).unwrap().encode(), Box::new(|| ()));
            sent[i] = Some(screen);
        };
        let mut picture = Picture::new(&fixture.context);
        let mut compare = |i: usize| {
            let (live, pictures) = &panes[i];
            pictures.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().unwrap());
            let (size, rgba) = picture.read().unwrap();
            assert_eq!(Image { size, rgba }.differing(&terminal.draw(false, true)), (0, None));
        };
        feed(0, b"\x1b[?25lone\r\ntwo\r\nthree");
        compare(0);
        feed(0, b"\x1b[1;1Hfirst\x1b[2;1Ha! b\x1b[3;1Hlast");
        let logged = || crate::error_log::snapshot().iter().any(|record| format!("{record:?}").contains("a test has it panic"));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !logged() {
            assert!(std::time::Instant::now() < end, "it is never logged");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(panes[0].0.take().is_none());
        terminal.write(b"\x1b[2;1Hxy z");
        feed(1, b"");
        compare(1);
        answers.store(true, std::sync::atomic::Ordering::SeqCst);
        feed(0, b"\x1b[2;1Ha! c");
        compare(0);
        drop((panes, sheet));
        app.threads.finish();
    });
}

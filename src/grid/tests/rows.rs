//! The rows of a terminal that is elsewhere, drawn small.
use super::*;
use std::rc::Rc;

/// By a copy of the terminal's screen that is sent what changes, with focus and
/// without; and no more often than what it was asked to draw is another.
#[test]
fn a_watched_pane_is_drawn_as_its_terminal_is() {
    use crate::grid::live::{Fit, Live, Took};
    use nterm_session::screen::Screen;
    use std::sync::mpsc;
    let colors = "background = #102030\nforeground = #ddeeff\npalette = 1=#ff8800\ncursor-color = #00ff88";
    on_app_thread(move |fixture| {
        let app = Rc::new(App::new(colors));
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut picture = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            pictures.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().expect("the picture"));
            let (size, rgba) = picture.read().unwrap();
            Image { size, rgba }
        };
        let none = || assert!(pictures.recv_timeout(std::time::Duration::from_millis(30)).is_err());
        let compare = |drawn: Image, terminal: Image, what: &str| {
            let (count, first) = drawn.differing(&terminal);
            assert_eq!(count, 0, "{what}: the first at {first:?}");
        };
        let mut sent: Option<Screen> = None;
        let (took, taken) = mpsc::channel();
        let feeder = live.feeder();
        let mut feed = |terminal: &Terminal| {
            let screen = Screen { page: terminal.page(), ..Screen::blank() };
            let took = took.clone();
            let took: Took = Box::new(move || took.send(()).unwrap());
            feeder.feed(screen.since(sent.as_ref()).expect("another screen").encode(), took);
            sent = Some(screen);
        };
        for scale in [1.0, 1.5] {
            let size = app.size(scale.into(), 80, 24);
            // It is a pane with nothing in it until the shell's screen is there.
            live.fit(Fit::Size(size), scale);
            let _ = next();
            for (name, bytes) in CASES {
                // Of a terminal without a blinking cursor: when that is seen is
                // the clock's to say.
                let terminal = Terminal::new(&app, &fixture.context, scale.into(), size);
                terminal.write(bytes);
                terminal.write(b"\x1b[2 q");
                feed(&terminal);
                compare(next(), terminal.draw(false, true), name);
                live.focus(true);
                compare(next(), terminal.draw(true, true), name);
                live.focus(false);
                compare(next(), terminal.draw(false, true), name);
                // Without focus it does not blink, nor is anything else new.
                terminal.write(b"\x1b[24;1H\r\n\x1b[5 qmore");
                feed(&terminal);
                compare(next(), terminal.draw(false, true), name);
                none();
            }
        }
        assert_eq!(taken.try_iter().count(), 2 * 2 * CASES.len());

        // As large as the shell is, and the second picture only once the first
        // is taken: what comes after waits with the daemon.
        let cells = app.cells(1.0, 0.0).unwrap();
        let terminal = Terminal::new(&app, &fixture.context, 1.0, cells.size(40, 10));
        // Its cursor blinks.
        terminal.write(b"\x1b[1 qone");
        live.fit(Fit::Cells(cells), 1.0);
        let _ = next();
        feed(&terminal);
        pictures.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        terminal.write(b" two");
        feed(&terminal);
        none();
        assert_eq!(taken.try_iter().count(), 1);
        assert!(live.take().is_some());
        compare(next(), terminal.draw(false, true), "its own size");
        assert_eq!(taken.try_iter().count(), 1);

        // With focus the cursor blinks.
        live.focus(true);
        compare(next(), terminal.draw(true, true), "a cursor that is seen");
        compare(next(), terminal.draw(true, false), "a cursor that is not");
        compare(next(), terminal.draw(true, true), "a cursor that is seen again");
        drop(live);
        app.threads.finish();
    });
}

/// What nobody looks at keeps the picture it was seen by and no other, and is drawn
/// again once it is seen.
#[test]
fn a_pane_that_rests_keeps_one_picture() {
    use crate::grid::live::{Fit, Live};
    use nterm_session::screen::Screen;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    on_app_thread(|fixture| {
        let app = Rc::new(App::new(""));
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut picture = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            pictures.recv_timeout(Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().expect("the picture"));
            picture.read().unwrap()
        };
        let size = app.size(1.0, 80, 24);
        let texture = u64::from(size[0] * size[1] * 4);
        let used = || fixture.context.usage().1;
        let rests = |less: u64| {
            live.rest();
            let end = Instant::now() + Duration::from_secs(20);
            while used() >= less {
                assert!(Instant::now() < end, "{} bytes, and not less than {less}", used());
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        live.fit(Fit::Size(size), 1.0);
        let _ = next();
        let one = used();
        for _ in 0..2 {
            // One is shown, and another is drawn that takes its place.
            let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
            terminal.write(b"\x1b[?25lone");
            live.feeder().feed(Screen { page: terminal.page(), ..Screen::blank() }.since(None).unwrap().encode(), Box::new(|| ()));
            let (_, shown) = next();
            assert_eq!(Image { size, rgba: shown }.differing(&terminal.draw(false, true)), (0, None));
            // It has a texture too.
            drop(terminal);
            assert!(used() >= one + texture);
            rests(one + texture);
            assert!(used() >= one);
        }
        // At a pace: each is drawn, and no sooner than that after the one before.
        let pace = Duration::from_millis(100);
        live.pace(pace);
        let (feeder, start) = (live.feeder(), Instant::now());
        for text in ["one", "two", "three"] {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
            terminal.write(b"\x1b[?25l");
            terminal.write(text.as_bytes());
            feeder.feed(Screen { page: terminal.page(), ..Screen::blank() }.since(None).unwrap().encode(), Box::new(|| ()));
            let (_, shown) = next();
            assert_eq!(Image { size, rgba: shown }.differing(&terminal.draw(false, true)), (0, None));
        }
        assert!(start.elapsed() >= pace * 2);
        drop(live);
        app.threads.finish();
    });
}

/// As the terminal itself draws them, but for its cursor.
#[test]
fn a_held_copy_is_drawn_as_its_terminal_is() {
    use crate::grid::live::{Fit, Live};
    use crate::terminal::HeldRows;
    use nterm_session::screen::Screen;
    use std::sync::mpsc;
    on_app_thread(move |fixture| {
        let app = Rc::new(App::new(""));
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut picture = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            pictures.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().expect("the picture"));
            let (size, rgba) = picture.read().unwrap();
            Image { size, rgba }
        };
        let size = app.size(1.0, 80, 24);
        live.fit(Fit::Size(size), 1.0);
        let _ = next();
        let feeder = live.feeder();
        let mut sent: Option<Screen> = None;
        for (name, bytes) in CASES {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
            terminal.write(bytes);
            // It is out of the way of the text, which is shaped apart around it.
            terminal.write(b"\x1b[?25l\x1b[24;80H");
            let mut page = terminal.page();
            let colors = page.colors.take().unwrap();
            let rows = HeldRows::new(&colors, Default::default(), std::iter::once(Ok(page))).unwrap();
            let screen = Screen { page: Page { colors: Some(colors), ..rows.page(0, 24) }, ..Screen::blank() };
            feeder.feed(screen.since(sent.as_ref()).expect("another screen").encode(), Box::new(|| {}));
            sent = Some(screen);
            let (count, first) = next().differing(&terminal.draw(false, true));
            assert_eq!(count, 0, "{name}: the first at {first:?}");
        }
        drop(live);
        app.threads.finish();
    });
}

/// The mouse over a link, and text that an input method composes.
#[test]
fn a_link_is_found_and_underlined_under_the_mouse_and_composed_text_is_at_the_cursor() {
    use crate::grid::live::{Fit, Link, Live, Pointed, To};
    use nterm_session::screen::Screen;
    use std::sync::mpsc;
    on_app_thread(|fixture| {
        let app = Rc::new(App::new(""));
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut picture = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            pictures.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().expect("the picture"));
            let (size, rgba) = picture.read().unwrap();
            Image { size, rgba }
        };
        let size = app.size(1.0, 20, 5);
        live.fit(Fit::Size(size), 1.0);
        let _ = next();
        let draw = |bytes: &str| {
            let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
            terminal.write(bytes.as_bytes());
            terminal
        };
        // One link in two spans, and one that is only text, over two rows.
        let feeder = live.feeder();
        assert!(!live.is_current());
        let said = "\x1b]8;;file:///srv\x07";
        let terminal = draw(&format!("{said}a \x1b[1mlink\x1b]8;;\x07\x1b[m\r\n--- see https://exa.org/one/two ---"));
        let screen = Screen { page: terminal.page(), ..Screen::blank() };
        feeder.feed(screen.since(None).unwrap().encode(), Box::new(|| {}));
        let plain = next();
        assert!(live.is_current());
        let changes = |a: &Image, b: &Image| a.differing(b).0 > 0;

        let to = |cell, opens| {
            let at = Pointed { cell, opens };
            live.point(Some(at));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            let link = loop {
                match live.link() {
                    None if std::time::Instant::now() < deadline => std::thread::yield_now(),
                    link => break link,
                }
            };
            link.map(|Link { at: of, to }| {
                assert_eq!(of, at);
                to
            })
        };
        let read = || Some(To::Read { text: "https://exa.org/one/two".into(), cells: [[8, 1], [10, 2]] });
        // It is found without being underlined, for a double click.
        assert_eq!(to([9, 1], false), read());
        assert_eq!(to([10, 2], true), read());
        let underlined = next();
        assert!(changes(&underlined, &plain));
        assert_eq!(to([1, 0], true), Some(To::Said("file:///srv".into())));
        assert!(changes(&next(), &underlined));
        // Where there is none, and with the mouse gone.
        live.point(Some(Pointed { cell: [7, 0], opens: true }));
        assert_eq!(next().differing(&plain), (0, None));
        assert_eq!(live.link(), None);
        assert_eq!(to([1, 0], true), Some(To::Said("file:///srv".into())));
        assert!(changes(&next(), &plain));
        live.point(None);
        assert_eq!(next().differing(&plain), (0, None));

        // What is composed is where the cursor is, and leaves nothing behind.
        live.compose("\u{4e2d}");
        assert!(changes(&next(), &plain));
        live.compose("");
        assert_eq!(next().differing(&plain), (0, None));

        // Another that watches begins with the whole screen, and the picture of
        // the one before is not of it.
        let again = live.feeder();
        feeder.feed(Vec::new(), Box::new(|| panic!("it was taken")));
        assert!(!live.is_current());
        again.feed(Screen { page: draw("other").page(), ..Screen::blank() }.since(None).unwrap().encode(), Box::new(|| {}));
        assert!(changes(&next(), &plain) && live.is_current());
        drop(live);
        app.threads.finish();
    });
}

/// Copy mode's cursor is as the terminal's own, whatever else its cell is marked with.
#[test]
fn copy_modes_cursor_is_hollow_without_focus() {
    use crate::grid::lines::{Figure, Form, Line};
    use crate::grid::live::{Fit, Live};
    use nfm_egui::copy_mode::{CellPosition, CellRange};
    use nterm_session::{copying::{Mark, Shown}, screen::Screen};
    use std::sync::mpsc;
    on_app_thread(|fixture| {
        let app = Rc::new(App::new(""));
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, move || ready.send(()).unwrap()).unwrap();
        let mut picture = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            pictures.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            picture.show(live.take().expect("the picture"));
            let (size, rgba) = picture.read().unwrap();
            Image { size, rgba }
        };
        let size = app.size(1.0, 20, 6);
        live.fit(Fit::Size(size), 1.0);
        let _ = next();
        let feeder = live.feeder();
        let mut sent: Option<Screen> = None;
        let mut feed = |page: &Page, marks: Vec<(Mark, Vec<CellRange>)>| {
            let copy = Some(Shown { number: 1, top: 40, marks, hints: None, mode: None });
            let screen = Screen { page: page.clone(), copy, ..Screen::blank() };
            feeder.feed(screen.since(sent.as_ref()).expect("another screen").encode(), Box::new(|| {}));
            sent = Some(screen);
        };
        let marked = |[x, y]: [u32; 2], last: u32| vec![CellRange { start: CellPosition { x, y: 40 + u64::from(y) }, end: CellPosition { x: last, y: 40 + u64::from(y) } }];
        let palette = crate::colors::palette();
        let cursor = palette.copy_cursor_background.unwrap_or(palette.accent);
        let code = |of: u8, color: egui::Color32| format!("\x1b[{of};2;{};{};{}m", color.r(), color.g(), color.b());
        let text = "a => word\r\n\u{4e2d}\u{6587} end";
        // Whose own cursor has copy mode's color on the text that it is on.
        let theme = App::new(&format!("cursor-text = {}", &palette.background.to_hex()[..7]));
        let terminal = |over: &str| {
            let terminal = Terminal::new(&theme, &fixture.context, 1.0, size);
            terminal.write(format!("{text}\x1b[?25l{over}\x1b[0m").as_bytes());
            terminal
        };
        let mut page = terminal("").page();
        page.cursor = Default::default();
        let selected = code(48, palette.selection_background);
        let found = code(38, palette.search_match_text) + &code(48, palette.search_match_background);
        // Where it is, what else is marked, and the terminal's text with that.
        for (name, at, others, over) in [
            ("on a letter", [6, 0], vec![], String::new()),
            ("on a ligature", [2, 0], vec![], String::new()),
            ("on a wide character", [0, 1], vec![], String::new()),
            ("past the end of a line", [15, 1], vec![], String::new()),
            ("on a blank row", [0, 3], vec![], String::new()),
            ("on a selection", [6, 0], vec![(Mark::Selected, marked([5, 0], 8))], format!("\x1b[1;6H{selected}word")),
            ("on a match", [5, 0], vec![(Mark::Found, marked([5, 0], 8))], format!("\x1b[1;6H{found}word")),
        ] {
            let marks: Vec<_> = [(Mark::Cursor, marked(at, at[0]))].into_iter().chain(others).collect();
            feed(&page, marks);
            let place = format!("\x1b[{};{}H", at[1] + 1, at[0] + 1);
            let own = format!("\x1b]12;#{:02x}{:02x}{:02x}\x1b\\\x1b[2 q\x1b[?25h", cursor.r(), cursor.g(), cursor.b());
            let own = terminal(&format!("{over}\x1b[0m{place}{own}"));
            let (hollow, filled) = (own.draw(false, true), own.draw(true, true));
            assert!(hollow.differing(&filled).0 > 0);
            assert_eq!(next().differing(&hollow), (0, None), "{name}, without focus");
            live.focus(true);
            assert_eq!(next().differing(&filled), (0, None), "{name}, with focus");
            live.focus(false);
            assert_eq!(next().differing(&hollow), (0, None), "{name}, without focus again");
        }
        // With focus and without, and how many pixels of each have its color.
        let mut both = |page: &Page, marks| {
            feed(page, marks);
            let without = next();
            live.focus(true);
            let with = next();
            live.focus(false);
            let _ = next();
            let colored = |image: &Image| image.pixels().filter(|pixel| pixel[..3] == [cursor.r(), cursor.g(), cursor.b()]).count();
            let colored = [&with, &without].map(colored);
            (with, without, colored)
        };
        // What was just yanked is seen, and not the cursor on it.
        let yanked = || (Mark::Yanked(1.0), marked([5, 0], 8));
        let (with, without, _) = both(&page, vec![yanked(), (Mark::Cursor, marked([6, 0], 6))]);
        assert_eq!(with.differing(&without), (0, None));
        assert_eq!(both(&page, vec![yanked()]).0.differing(&with), (0, None));
        // On a line of another height, and on one under it.
        page.lines[0].form = Some(Form { height: 200, size: 150, ..Form::default() });
        for at in [[2, 0], [2, 1]] {
            let (.., [with, without]) = both(&page, vec![(Mark::Cursor, marked(at, 2))]);
            assert!(with > without && without > 0, "{with} and {without} at {at:?}");
        }
        // A figure has a frame, which is no other without focus.
        let figure = Figure { number: 1, column: 0, size: [500, 200], frame: None };
        page.lines[0] = Line { form: Some(Form { height: 200, figure: Some(figure), ..Form::default() }), ..Line::default() };
        let (with, without, [colored, _]) = both(&page, vec![(Mark::Cursor, marked([0, 0], 0))]);
        assert!(colored > 0);
        assert_eq!(with.differing(&without), (0, None));
        drop(live);
        app.threads.finish();
    });
}

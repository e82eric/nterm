//! The rows of a terminal that is elsewhere, drawn small.
use super::*;
use crate::grid::Painter;
use std::rc::Rc;
use std::sync::Arc;

/// The rows of every case, which the daemon's own test compares its terminal's
/// with. `NTERM_SAVE_ROWS` makes them again.
#[test]
fn saved_rows_are_those_a_surface_gives() {
    on_app_thread(|fixture| {
        let app = App::new("");
        for (name, bytes) in CASES {
            let twin = Terminal::new(&app, &fixture.context, 1.0, None, app.size(1.0, 80, 24));
            twin.write(bytes);
            let mut page = twin.page();
            // As a daemon sends them.
            (page.colors, page.cursor.color) = (None, None);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grid/cases").join(name).with_extension("rows");
            if std::env::var_os("NTERM_SAVE_ROWS").is_some() {
                std::fs::write(&path, page.encode()).unwrap();
            }
            assert_eq!(Page::decode(&std::fs::read(path).unwrap()), Ok(page), "{name}");
        }
    });
}

/// By a copy of the terminal's screen that is sent what changes, with focus and
/// without; and no more often than what it was asked to draw is another.
#[test]
fn a_watched_pane_is_drawn_as_its_terminal_is() {
    use crate::grid::live::{Fit, Live, Took};
    use nterm_session::lines::screen::{Modes, Screen};
    use std::sync::mpsc;
    let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
    let colors = "background = #102030\nforeground = #ddeeff\npalette = 1=#ff8800\ncursor-color = #00ff88";
    on_app_thread(move |fixture| {
        let app = Rc::new(App::new(&format!("{around}\n{colors}")));
        let ctx = egui::Context::default();
        let (ready, pictures) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, &ctx, move || ready.send(()).unwrap()).unwrap();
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
        let mut feed = |twin: &Terminal| {
            let screen = Screen { page: twin.page(), modes: Modes::default() };
            let took = took.clone();
            let took: Took = Box::new(move || took.send(()).unwrap());
            live.feeder().feed(screen.since(sent.as_ref()).expect("another screen").encode(), took);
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
                let twin = Terminal::new(&app, &fixture.context, scale.into(), None, size);
                twin.write(bytes);
                twin.write(b"\x1b[2 q");
                feed(&twin);
                compare(next(), twin.draw(false, true), name);
                live.focus(true);
                compare(next(), twin.draw(true, true), name);
                live.focus(false);
                compare(next(), twin.draw(false, true), name);
                // Without focus it does not blink, nor is anything else new.
                twin.write(b"\x1b[24;1H\r\n\x1b[5 qmore");
                feed(&twin);
                compare(next(), twin.draw(false, true), name);
                none();
            }
        }
        assert_eq!(taken.try_iter().count(), 2 * 2 * CASES.len());

        // As large as the shell is, and the second picture only once the first
        // is taken: what comes after waits with the daemon.
        let cells = crate::grid::Library::cells(&*app, 1.0).unwrap();
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, cells.size(40, 10));
        twin.write(b"one");
        live.fit(Fit::Cells(cells), 1.0);
        let _ = next();
        feed(&twin);
        pictures.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        twin.write(b" two");
        feed(&twin);
        none();
        assert_eq!(taken.try_iter().count(), 1);
        assert!(live.take().is_some());
        compare(next(), twin.draw(false, true), "its own size");
        assert_eq!(taken.try_iter().count(), 1);

        // With focus the cursor blinks.
        live.focus(true);
        compare(next(), twin.draw(true, true), "a cursor that is seen");
        compare(next(), twin.draw(true, false), "a cursor that is not");
        compare(next(), twin.draw(true, true), "a cursor that is seen again");
        drop(live);
        crate::grid::Library::threads(&*app).finish();
    });
}

/// As the terminal itself draws them, but for its cursor; and in the pane
/// from when it is there until it is left.
#[test]
fn a_held_copy_is_drawn_as_its_terminal_is() {
    use crate::terminal::rows::{HeldRows, Marks};
    let settings = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
    on_app_thread(move |fixture| {
        let app = Rc::new(App::new(settings));
        let ctx = egui::Context::default();
        let painter = Painter::new(app.clone(), &fixture.context);
        let size = app.size(1.0, 80, 24);
        let ask = |twin: &Terminal| {
            let mut page = twin.page();
            let rows = HeldRows::new(&page.colors.take().unwrap(), std::iter::once(Ok(page))).unwrap();
            painter.ask_rows(&ctx, Arc::new(rows.page(0, 24, &Marks::default())), size, 1.0);
        };
        let mut last = None;
        for (name, bytes) in CASES {
            let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
            twin.write(bytes);
            // It is out of the way of the text, which is shaped apart around it.
            twin.write(b"\x1b[?25l\x1b[24;80H");
            // The one before stands until this one is there.
            ask(&twin);
            assert!(last.is_none() || painter.take_rows(&ctx), "{name}");
            painter.settle();
            assert!(painter.take_rows(&ctx), "{name}");
            let (size, rgba) = painter.read_frame().unwrap();
            let (count, first) = Image { size, rgba }.differing(&twin.draw(false, true));
            assert_eq!(count, 0, "{name}: the first at {first:?}");
            let callback = painter.callback();
            assert!(last.replace(callback.clone()).is_none_or(|last| !Arc::ptr_eq(&last, &callback)));
        }
        // One that is left is not shown again, nor what was being drawn. What
        // was in the window stays there until others are.
        painter.leave();
        assert!(!painter.take_rows(&ctx) && painter.read_frame().is_some());
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        twin.write(b"other");
        ask(&twin);
        painter.leave();
        assert!(!painter.take_rows(&ctx));
        // Of those asked for one after the other, the last is shown.
        for text in ["1", "2", "3"] {
            twin.write(text.as_bytes());
            ask(&twin);
        }
        painter.settle();
        assert!(painter.take_rows(&ctx) && painter.is_shown());
    });
}

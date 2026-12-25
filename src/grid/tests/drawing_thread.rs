//! What a page shows while the thread that draws it is behind, and what is
//! left of that thread once the page is closed.
use super::pages::{Pane, SIZE, app, callbacks, pictures};
use super::*;
use crate::grid::Painter;
use egui::{Shape, epaint::ClippedShape};
use nfm_egui::{GridPage, PagePainter as _, Paint};
use std::sync::Arc;

/// Where the frame is, which has all of the page.
fn around(shapes: &[ClippedShape]) -> Vec<(egui::Rect, egui::Rect)> {
    let of = |shape: &ClippedShape| match &shape.shape {
        Shape::Callback(callback) => Some(callback.rect),
        _ => None,
    };
    shapes.iter().filter_map(|shape| Some((of(shape)?, shape.clip_rect))).collect()
}

/// A page with a picture, a selection and line numbers, of which nothing moves
/// until all of it does.
#[test]
fn a_page_that_is_late_stands_as_it_was() {
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let mut pane = Pane::new(fixture, &app, scale, SIZE);
            let before = pane.frame();
            let shown = pane.painter.shown().unwrap();
            let image = pane.painter.read_frame();
            assert!(pictures(&shown).count() == 1 && shown.marks.len() > 1);

            let holder = pane.painter.hold();
            for _ in 0..3 {
                let shapes = pane.down();
                let page = pane.painter.page().unwrap();
                assert!(page.cells != shown.cells && page.marks != shown.marks, "the page is further on");
                assert!(shapes == before, "nothing at all is drawn otherwise");
                assert!(Arc::ptr_eq(&pane.painter.shown().unwrap(), &shown));
                assert!(pane.painter.read_frame() == image);
            }
            drop(holder);
            pane.frame();
            assert!(pane.painter.read_frame() != image);

            // As in a page that never waited.
            let mut other = Pane::new(fixture, &app, scale, SIZE);
            for _ in 0..3 {
                other.top += 1;
                other.frame();
            }
            assert!(pane.painter.read_frame() == other.painter.read_frame());
            pane.compare(fixture, "after it was late");
        }
    });
}

/// Pages asked for faster than they are drawn. Each frame that is seen is, to
/// the pixel, that of one page: its text, its numbers, its picture and what is
/// selected are of the same place.
#[test]
fn no_frame_is_of_two_pages() {
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let mut pane = Pane::new(fixture, &app, scale, SIZE);
            let mut pages = Vec::new();
            for turn in 0..12 {
                // Some have a column more for their numbers.
                (pane.top, pane.leading) = (turn, 5 + turn as usize % 2);
                pages.push(pane.page(scale));
            }
            let selected = Paint::Color(nfm_egui::Palette::default().preview_selection_background);
            assert!(pages.iter().all(|page| page.marks.iter().any(|mark| mark.paint == selected)));
            assert!(pages.iter().all(|page| pictures(page).next().is_some()));
            let read = |painter: &Painter| painter.read_frame();
            let alone: Vec<_> = pages
                .iter()
                .map(|page| {
                    let painter = Painter::new(app.clone(), &fixture.context);
                    for _ in 0..2 {
                        drop(painter.paint(&pane.ctx, pane.rect, page.clone()));
                        painter.settle();
                    }
                    read(&painter).unwrap()
                })
                .collect();
            assert!((1..alone.len()).all(|i| alone[..i].iter().all(|other| *other != alone[i])), "each is another");

            let painter = Painter::new(app.clone(), &fixture.context);
            painter.start(&pane.ctx);
            let (mut late, mut on_time, mut state) = (0, 0, 7_u32);
            let mut holder = None;
            for _ in 0..150 {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let asked = (state >> 16) as usize % pages.len();
                match (state >> 8) % 3 {
                    0 if holder.is_none() => holder = Some(painter.hold()),
                    1 => drop(holder.take()),
                    _ => {}
                }
                // This is all one pass to the painter, which waits only once in
                // it: as much time as some frames need, and others not.
                std::thread::sleep(std::time::Duration::from_millis(u64::from(state >> 12) % 12));
                drop(painter.paint(&pane.ctx, pane.rect, pages[asked].clone()));
                let Some(shown) = painter.shown() else { continue };
                let of = pages.iter().position(|page| Arc::ptr_eq(page, &shown)).unwrap();
                assert!(read(&painter).unwrap() == alone[of], "{of} was drawn, {asked} asked for");
                late += usize::from(of != asked);
                on_time += usize::from(of == asked);
            }
            drop(holder);
            println!("{late} of 150 were late at {scale}, and {on_time} on time");
            assert!(late > 20 && on_time > 5);
        }
    });
}

/// However many pages come while one is drawn, only the last is drawn after
/// it, and that is the one that shows.
#[test]
fn many_pages_end_on_the_last_one() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        let begun = pane.painter.drawn();
        let holder = pane.painter.hold();
        (0..40).for_each(|_| drop(pane.down()));
        drop(holder);
        pane.frame();
        let drawn = pane.painter.drawn() - begun;
        assert!((1..=2).contains(&drawn), "{drawn} were drawn");

        // And with nothing held, as fast as they come.
        (0..60).for_each(|_| drop(pane.down()));
        pane.frame();
        assert!(pane.painter.page().unwrap().cells == pane.painter.shown().unwrap().cells);
        let mut other = Pane::new(fixture, &app, 1.0, SIZE);
        other.top = 100;
        other.frame();
        assert!(pane.painter.read_frame() == other.painter.read_frame());
    });
}

/// A page that is again as the frame shown has it needs no other, and the one
/// that was on its way is not shown.
#[test]
fn a_page_that_is_back_as_it_was_drops_the_frame_it_waited_for() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        pane.top += 1;
        pane.frame();
        let before = pane.frame();
        let used = fixture.context.usage().0;
        let holder = pane.painter.hold();
        pane.down();
        pane.top -= 1;
        assert!(pane.pass() == before);
        drop(holder);
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            assert!(pane.pass() == before);
        }
        // Nor is it kept.
        assert_eq!(fixture.context.usage().0, used);
        assert!(!pane.painter.settle());
    });
}

#[test]
fn frames_that_are_never_shown_are_released() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        // As many textures as a grid ever has at once, and past the picture.
        for _ in 0..30 {
            pane.top += 1;
            pane.frame();
        }
        let used = fixture.context.usage();
        for _ in 0..20 {
            // Drawn, and in no pass taken before the next is.
            let holder = pane.painter.hold();
            pane.down();
            drop(holder);
            pane.painter.settle();
        }
        pane.frame();
        assert_eq!(fixture.context.usage(), used);
        // And one that nobody has taken when the page is closed.
        let holder = pane.painter.hold();
        pane.down();
        drop(holder);
        pane.painter.settle();
        drop((pane, app));
        assert_eq!(fixture.context.usage().0, 0);
    });
}

/// All the pages of a pass wait for as long as one would.
#[test]
fn a_pass_waits_once_for_all_its_pages() {
    use crate::grid::{WAIT, spent};
    on_app_thread(|fixture| {
        let app = app("");
        let panes: Vec<Pane> = (0..3).map(|_| Pane::new(fixture, &app, 1.0, SIZE)).collect();
        let holders: Vec<_> = panes.iter().map(|pane| pane.painter.hold()).collect();
        let ctx = egui::Context::default();
        let mut times = Vec::new();
        for turn in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                assert!(spent(ui.ctx()).is_zero(), "another pass waits anew");
                for pane in &panes {
                    let mut page = GridPage::clone(&pane.painter.page().unwrap());
                    page.cells[0].text = turn.to_string();
                    assert!(pane.painter.paint(ui.ctx(), pane.rect, Arc::new(page)).is_some());
                    times.push(spent(ui.ctx()));
                }
            });
            output.textures_delta.clear();
        }
        for times in times.chunks(3) {
            assert!(times[0] >= WAIT, "{times:?}");
            assert!(times.iter().all(|time| *time == times[0]), "{times:?}");
        }
        drop(holders);
    });
}

/// The window's size, its scale and the settings change while a page is drawn.
#[test]
fn what_a_page_is_drawn_for_changes_while_it_is_drawn() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        let whole = pane.rect;
        let (size, before) = pane.painter.read_frame().unwrap();
        let shown = pane.painter.shown().unwrap();
        let frame = around(&pane.frame());

        // Another size: what shows is as large as it was, from the top left.
        let holder = pane.painter.hold();
        for shrink in [30.0, 90.0, 60.0] {
            pane.rect.max = whole.max - egui::vec2(shrink, shrink);
            let shapes = around(&pane.pass());
            assert_eq!(shapes[0].0.min, frame[0].0.min);
            // It ends where the pane does.
            assert!(pane.rect.contains_rect(shapes[0].1) && shapes[0].1.height() < size[1] as f32, "{shapes:?} {:?}", pane.rect);
            assert!(pane.painter.read_frame() == Some((size, before.clone())));
        }
        drop(holder);
        pane.frame();
        let page = pane.painter.page().unwrap();
        assert_eq!(pane.painter.read_frame().unwrap().0, page.size);
        assert!(page.columns < shown.columns && page.rows < shown.rows);

        // Another scale: the old frame has the pixels it had, from the same
        // corner.
        pane.rect = whole;
        pane.frame();
        let (_, at_one) = pane.painter.read_frame().unwrap();
        let holder = pane.painter.hold();
        pane.ctx.set_pixels_per_point(1.5);
        for _ in 0..2 {
            let at_more = around(&pane.pass());
            assert_eq!(at_more.len(), 1);
            assert!(pane.painter.read_frame() == Some((size, at_one.clone())));
        }
        drop(holder);
        pane.frame();
        pane.compare(fixture, "at another scale");
        let large = pane.painter.read_frame().unwrap();
        assert!(large.0 != size);

        // Other settings: the last frame stays until there is another.
        let begun = pane.painter.drawn();
        let holder = pane.painter.hold();
        app.2.set(1);
        assert_eq!(callbacks(&pane.pass()), 1);
        assert!(pane.painter.read_frame() == Some(large.clone()));
        app.2.set(2);
        pane.pass();
        drop(holder);
        pane.frame();
        assert!(pane.painter.drawn() > begun);
        assert!(pane.painter.read_frame() == Some(large), "the settings are other ones in name only");
    });
}

/// Before the first frame there is what is behind the page, and not npicker's
/// drawing of it for a moment.
#[test]
fn a_page_with_no_frame_yet_shows_its_background() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        // A painter that has drawn nothing, with a thread that is held.
        let painter = Painter::new(app.clone(), &fixture.context);
        let page = pane.page(1.0);
        let paint = || painter.paint(&pane.ctx, pane.rect, page.clone()).unwrap();
        painter.start(&pane.ctx);
        let holder = painter.hold();
        assert!(matches!(paint(), Shape::Rect(rect) if rect.fill == page.background && rect.rect == pane.rect));
        drop(holder);
        painter.settle();
        assert!(matches!(paint(), Shape::Callback(_)) && Arc::ptr_eq(&painter.shown().unwrap(), &page));
    });
}

/// Closing waits for nothing: these threads are held until after it.
#[test]
fn pages_that_are_closed_while_they_are_drawn_leave_nothing() {
    on_app_thread(|fixture| {
        let app = app("");
        let before = fixture.context.usage();
        assert_eq!(app.1.running(), 0);
        let mut holders = Vec::new();
        for turn in 0..50 {
            let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
            match turn % 5 {
                0 => {}
                1 => {
                    pane.top += 1;
                    pane.frame();
                }
                // While it draws, with nothing else asked, with another page
                // asked, and with another grid.
                kind => {
                    holders.push(pane.painter.hold());
                    pane.down();
                    if kind == 3 {
                        pane.down();
                    }
                    if kind == 4 {
                        pane.ctx.set_pixels_per_point(1.5);
                        pane.pass();
                        pane.pass();
                    }
                }
            }
        }
        let held = app.1.running();
        assert!((30..=50).contains(&held), "{held} threads are held");
        assert!(fixture.context.usage().0 > before.0);
        drop(holders);
        app.1.finish();
        assert_eq!(app.1.running(), 0);
        assert_eq!(fixture.context.usage(), before);
    });
}

#[test]
fn an_error_is_logged_once_and_npicker_draws() {
    on_app_thread(|fixture| {
        let app = app("");
        let logged = || {
            let records = crate::error_log::snapshot();
            records.iter().filter(|record| record.details == "a test has it fail this way").map(|record| record.repeats).sum::<u64>()
        };
        let mut pane = Pane::new(fixture, &app, 1.0, SIZE);
        pane.painter.fail_with("a test has it fail this way");
        for _ in 0..5 {
            pane.top += 1;
            assert_eq!(callbacks(&pane.frame()), 0);
            assert!(pane.painter.read_frame().is_none());
        }
        assert_eq!(logged(), 1);
        assert_eq!(pane.painter.said(), "a test has it fail this way");
        // An error of a page that another has taken the place of since is no
        // reason not to draw that.
        pane.painter.fail(false);
        pane.top += 1;
        assert_eq!(callbacks(&pane.frame()), 1);
        let holder = pane.painter.hold();
        pane.painter.fail(true);
        pane.down();
        pane.down();
        drop(holder);
        while !pane.painter.has_failed() {
            std::thread::yield_now();
        }
        pane.painter.fail(false);
        assert_eq!(callbacks(&pane.frame()), 1);
        assert!(pane.painter.page().unwrap().cells == pane.painter.shown().unwrap().cells);
        drop(pane);
        app.1.finish();
    });
}

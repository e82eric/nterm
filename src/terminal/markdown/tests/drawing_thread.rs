//! What a page shows while the thread that draws it is behind, and what is
//! left of that thread once the page is closed.
use super::*;
use egui::epaint::ClippedShape;

const SIZE: [f32; 2] = [620.0, 520.0];
const DOWN: (Key, bool, &str) = (Key::J, false, "j");

/// A page with a heading and a diagram in the middle, which scrolls.
fn long() -> String {
    let lines: String = (0..60).map(|line| format!("line {line}\n\n")).collect();
    format!("{lines}{DOCUMENT}\n{lines}the last line")
}

fn cursor_down(pane: &mut Pane, lines: usize) {
    for _ in 0..lines {
        pane.pass(&[DOWN]);
    }
}

/// Everything that has to move with the text: the diagram, the lines under
/// headings, and where the frame is.
fn around(shapes: &[ClippedShape]) -> Vec<(egui::Rect, egui::Rect)> {
    let border = crate::colors::palette().border;
    let of = |shape: &ClippedShape| match &shape.shape {
        Shape::LineSegment { points, stroke } if stroke.color == border => Some(egui::Rect::from_two_pos(points[0], points[1])),
        Shape::Callback(callback) => Some(callback.rect),
        other => picture(other),
    };
    shapes.iter().filter_map(|shape| Some((of(shape)?, shape.clip_rect))).collect()
}

/// A long page at its diagram, with the diagram drawn.
fn at_the_diagram(fixture: &Fixture, app: &Rc<App>, scale: f32) -> Pane {
    let mut pane = Pane::new(fixture, app, &long(), scale, SIZE);
    for _ in 0..300 {
        if pane.page.painter.page().unwrap().figures.iter().any(|figure| figure.row > 2 && figure.row < 8) {
            pane.diagram_ready();
            return pane;
        }
        pane.frame(&[DOWN]);
    }
    panic!("the diagram is never reached");
}

#[test]
fn diagrams_and_lines_wait_for_the_text_they_go_with() {
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let mut pane = at_the_diagram(fixture, &app, scale);
            let before = around(&pane.frame(&[]));
            let shown = pane.page.painter.shown().unwrap();
            let image = pane.page.painter.read_frame();
            assert!(before.len() >= 3, "a frame, a line and a diagram: {before:?}");

            let holder = pane.page.painter.hold();
            for _ in 0..3 {
                let shapes = pane.pass(&[DOWN]);
                assert!(pane.page.painter.page().unwrap().cells != shown.cells, "npicker is further on");
                assert_eq!(around(&shapes), before);
                assert!(Arc::ptr_eq(&pane.page.painter.shown().unwrap(), &shown));
                assert!(pane.page.painter.read_frame() == image);
            }
            drop(holder);
            let after = around(&pane.frame(&[]));
            assert!(after != before);

            // As in a page that never waited.
            let mut other = at_the_diagram(fixture, &app, scale);
            (0..3).for_each(|_| drop(other.frame(&[DOWN])));
            assert_eq!(around(&other.shapes), after);
            assert!(pane.page.painter.read_frame() == other.page.painter.read_frame());
        }
    });
}

/// However many pages come while one is drawn, only the last is drawn after
/// it, and that is the one that shows.
#[test]
fn many_pages_end_on_the_last_one() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, &long(), 1.0, SIZE);
        let begun = pane.page.painter.drawn();
        let holder = pane.page.painter.hold();
        cursor_down(&mut pane, 40);
        drop(holder);
        pane.frame(&[]);
        let drawn = pane.page.painter.drawn() - begun;
        assert!((1..=2).contains(&drawn), "{drawn} were drawn");

        // And with nothing held, as fast as they come.
        for _ in 0..60 {
            pane.pass(&[DOWN]);
        }
        pane.frame(&[]);
        let page = pane.page.painter.page().unwrap();
        assert!(page.cells == pane.page.painter.shown().unwrap().cells);
        let mut other = Pane::new(fixture, &app, &long(), 1.0, SIZE);
        (0..100).for_each(|_| drop(other.frame(&[DOWN])));
        assert!(page.cells == other.page.painter.page().unwrap().cells);
        assert!(pane.page.painter.read_frame() == other.page.painter.read_frame());
    });
}

/// A page that is again as the frame shown has it needs no other, and the one
/// that was on its way is not shown.
#[test]
fn a_page_that_is_back_as_it_was_drops_the_frame_it_waited_for() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, &long(), 1.0, SIZE);
        pane.frame(&[DOWN]);
        let before = pane.frame(&[]);
        let used = fixture.context.usage().0;
        let holder = pane.page.painter.hold();
        pane.pass(&[DOWN]);
        assert!(pane.pass(&[(Key::K, false, "k")]) == before);
        drop(holder);
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            assert!(pane.pass(&[]) == before);
        }
        // Nor is it kept.
        assert_eq!(fixture.context.usage().0, used);
        assert!(!pane.page.painter.settle());
    });
}

#[test]
fn frames_that_are_never_shown_are_released() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, &long(), 1.0, SIZE);
        // As many textures as a grid ever has at once.
        (0..6).for_each(|_| drop(pane.frame(&[DOWN])));
        let used = fixture.context.usage();
        for _ in 0..20 {
            // Drawn, and in no pass taken before the next is.
            let holder = pane.page.painter.hold();
            pane.pass(&[DOWN]);
            drop(holder);
            pane.page.painter.settle();
        }
        pane.frame(&[]);
        assert_eq!(fixture.context.usage(), used);
        // And one that nobody has taken when the page is closed.
        let holder = pane.page.painter.hold();
        pane.pass(&[DOWN]);
        drop(holder);
        pane.page.painter.settle();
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
        let mut panes: Vec<Pane> = (0..3).map(|_| Pane::new(fixture, &app, &long(), 1.0, SIZE)).collect();
        let holders: Vec<_> = panes.iter().map(|pane| pane.page.painter.hold()).collect();
        let pages: Vec<_> = panes.iter_mut().map(|pane| { pane.pass(&[DOWN]); pane.page.painter.page().unwrap() }).collect();
        let ctx = egui::Context::default();
        let mut times = Vec::new();
        for turn in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                assert!(spent(ui.ctx()).is_zero(), "another pass waits anew");
                for (pane, page) in panes.iter().zip(&pages) {
                    use nfm_egui::PagePainter as _;
                    let mut page = nfm_egui::GridPage::clone(page);
                    page.cells[0].text = turn.to_string();
                    assert!(pane.page.painter.paint(ui.ctx(), pane.rect, Arc::new(page)).is_some());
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
        let mut pane = at_the_diagram(fixture, &app, 1.0);
        let whole = pane.rect;
        let (size, before) = pane.page.painter.read_frame().unwrap();
        let shown = pane.page.painter.shown().unwrap();
        let frame = around(&pane.frame(&[]));

        // Another size: what shows is as large as it was, from the top left.
        let holder = pane.page.painter.hold();
        for shrink in [30.0, 90.0, 60.0] {
            pane.rect.max = whole.max - egui::vec2(shrink, shrink);
            let shapes = around(&pane.pass(&[]));
            assert_eq!(shapes[0].0.min, frame[0].0.min);
            assert!(pane.page.painter.read_frame() == Some((size, before.clone())));
        }
        drop(holder);
        pane.frame(&[]);
        let page = pane.page.painter.page().unwrap();
        let [width, height] = [page.columns, page.rows].map(|cells| cells as u32);
        let cell = page.cell;
        assert_eq!(pane.page.painter.read_frame().unwrap().0, [width * cell.x as u32, height * cell.y as u32]);
        assert!(width < shown.columns as u32 && height < shown.rows as u32);

        // Another scale: the old frame has the pixels it had, and so has all
        // that goes with it.
        pane.rect = whole;
        pane.frame(&[]);
        let at_one = around(&pane.frame(&[]));
        let holder = pane.page.painter.hold();
        pane.ctx.set_pixels_per_point(1.5);
        pane.pass(&[]);
        let at_more = around(&pane.pass(&[]));
        assert_eq!(pane.page.painter.read_frame().unwrap().0, size);
        let from = |shapes: &[(egui::Rect, egui::Rect)], scale: f32| -> Vec<egui::Vec2> {
            shapes[1..].iter().map(|(rect, _)| (rect.min - shapes[0].0.min) * scale).collect()
        };
        let (old, new) = (from(&at_one, 1.0), from(&at_more, 1.5));
        assert_eq!(old.len(), new.len());
        // A diagram is as large as it is at the new scale, where its rows have
        // the room, and in the same rows.
        assert!((old[0] - new[0]).length() <= 1.0, "the line under a heading: {old:?} {new:?}");
        assert!(old.iter().zip(&new).all(|(old, new)| (*old - *new).length() < shown.cell.y), "{old:?} {new:?}");
        drop(holder);
        pane.frame(&[]);
        let large = pane.page.painter.read_frame().unwrap();
        let mut fresh = Pane::new(fixture, &app, &long(), 1.5, SIZE);
        fresh.frame(&[]);
        assert_eq!(pane.page.painter.shown().unwrap().cell, fresh.page.painter.shown().unwrap().cell);

        // Other settings: the last frame stays until there is another.
        let begun = pane.page.painter.drawn();
        let holder = pane.page.painter.hold();
        app.2.set(1);
        assert_eq!(around(&pane.pass(&[])).len(), around(&pane.pass(&[])).len());
        assert!(pane.page.painter.read_frame() == Some(large.clone()));
        app.2.set(2);
        pane.pass(&[]);
        drop(holder);
        pane.frame(&[]);
        assert!(pane.page.painter.drawn() > begun);
        assert!(pane.page.painter.read_frame() == Some(large), "the settings are other ones in name only");
    });
}

/// Before the first frame there is what is behind the page, and not npicker's
/// drawing of it for a moment.
#[test]
fn a_page_with_no_frame_yet_shows_its_background() {
    on_app_thread(|fixture| {
        let app = app("");
        let mut pane = Pane::new(fixture, &app, DOCUMENT, 1.0, SIZE);
        // A painter that has drawn nothing, with a thread that is held.
        let painter = Painter::new(app.clone(), &fixture.context);
        let page = pane.page.painter.page().unwrap();
        let ctx = pane.ctx.clone();
        let paint = |painter: &Painter, page: &Arc<nfm_egui::GridPage>| {
            use nfm_egui::PagePainter as _;
            painter.paint(&ctx, pane.rect, page.clone()).unwrap()
        };
        painter.start(&ctx);
        let holder = painter.hold();
        let painted = paint(&painter, &page);
        assert!(matches!(&painted.shape, Shape::Rect(rect) if rect.fill == page.background && rect.rect == pane.rect));
        assert!(painted.page.cells.is_empty() && painted.page.figures.is_empty());
        drop(holder);
        painter.settle();
        let painted = paint(&painter, &page);
        assert!(matches!(painted.shape, Shape::Callback(_)) && Arc::ptr_eq(&painted.page, &page));
        pane.frame(&[]);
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
            let mut pane = Pane::new(fixture, &app, DOCUMENT, 1.0, SIZE);
            match turn % 5 {
                0 => {}
                1 => drop(pane.frame(&[DOWN])),
                // While it draws, with nothing else asked, with another page
                // asked, and with another grid.
                kind => {
                    holders.push(pane.page.painter.hold());
                    pane.pass(&[DOWN]);
                    if kind == 3 {
                        pane.pass(&[DOWN]);
                    }
                    if kind == 4 {
                        pane.ctx.set_pixels_per_point(1.5);
                        pane.pass(&[]);
                        pane.pass(&[]);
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
        let mut pane = Pane::new(fixture, &app, &long(), 1.0, SIZE);
        pane.page.painter.fail_with("a test has it fail this way");
        for _ in 0..5 {
            pane.frame(&[DOWN]);
            assert_eq!(pane.callbacks(), 0);
            assert!(pane.page.painter.read_frame().is_none());
        }
        assert_eq!(logged(), 1);
        assert_eq!(pane.page.painter.said(), "a test has it fail this way");
        // An error of a page that another has taken the place of since is no
        // reason not to draw that.
        pane.page.painter.fail(false);
        pane.frame(&[DOWN]);
        assert_eq!(pane.callbacks(), 1);
        let holder = pane.page.painter.hold();
        pane.page.painter.fail(true);
        pane.pass(&[DOWN]);
        pane.pass(&[DOWN]);
        drop(holder);
        while !pane.page.painter.has_failed() {
            std::thread::yield_now();
        }
        pane.page.painter.fail(false);
        pane.frame(&[]);
        assert_eq!(pane.callbacks(), 1);
        assert!(pane.page.painter.page().unwrap().cells == pane.page.painter.shown().unwrap().cells);
        drop(pane);
        app.1.finish();
    });
}

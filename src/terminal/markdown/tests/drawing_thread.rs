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

/// Where the frame is, which has all of the page.
fn around(shapes: &[ClippedShape]) -> Vec<(egui::Rect, egui::Rect)> {
    let of = |shape: &ClippedShape| match &shape.shape {
        Shape::Callback(callback) => Some(callback.rect),
        _ => None,
    };
    shapes.iter().filter_map(|shape| Some((of(shape)?, shape.clip_rect))).collect()
}

/// A long page at its diagram, with the diagram drawn.
fn at_the_diagram(fixture: &Fixture, app: &Rc<App>, scale: f32) -> Pane {
    let mut pane = Pane::new(fixture, app, &long(), scale, SIZE);
    for _ in 0..300 {
        let page = pane.page.painter.page().unwrap();
        // Its text is in its first row, and not seen.
        let row = page.cells.iter().position(|cell| cell.invisible && !cell.text.trim().is_empty()).map(|at| at / page.columns);
        if row.is_some_and(|row| row > 2 && row < 8) {
            pane.diagram_ready();
            return pane;
        }
        pane.frame(&[DOWN]);
    }
    panic!("the diagram is never reached");
}

/// A page with a diagram, a heading and a selection, of which nothing moves
/// until all of it does.
#[test]
fn a_page_that_is_late_stands_as_it_was() {
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let lines = (Key::V, true, "V");
            let mut pane = at_the_diagram(fixture, &app, scale);
            pane.frame(&[lines]);
            let before = pane.frame(&[]);
            let shown = pane.page.painter.shown().unwrap();
            let image = pane.page.painter.read_frame();
            let border = nfm_egui::Paint::Color(crate::colors::palette().border);
            assert!(pictures(&shown).count() == 1 && shown.marks.iter().any(|mark| mark.paint == border));

            let holder = pane.page.painter.hold();
            for _ in 0..3 {
                let shapes = pane.pass(&[DOWN]);
                let page = pane.page.painter.page().unwrap();
                assert!(page.cells != shown.cells && page.marks != shown.marks, "npicker is further on");
                assert!(shapes == before, "nothing at all is drawn otherwise");
                assert!(Arc::ptr_eq(&pane.page.painter.shown().unwrap(), &shown));
                assert!(pane.page.painter.read_frame() == image);
            }
            drop(holder);
            assert!(pane.frame(&[]) != before);

            // As in a page that never waited.
            let mut other = at_the_diagram(fixture, &app, scale);
            other.frame(&[lines]);
            (0..3).for_each(|_| drop(other.frame(&[DOWN])));
            assert!(pane.page.painter.read_frame() == other.page.painter.read_frame());
            compare(fixture, &app, &pane, "after it was late");
        }
    });
}

/// `page` with a number before each of its rows, as a preview has it, in
/// `leading` columns.
fn numbered(page: &nfm_egui::GridPage, first: usize, leading: usize, scale: f32) -> nfm_egui::GridPage {
    let mut with = page.clone();
    let left = leading as i32 * (page.cell.x * scale).round() as i32;
    with.cells.clear();
    for (y, row) in page.cells.chunks(page.columns).enumerate() {
        let number = format!("{:>1$} ", first + y, leading - 1);
        with.cells.extend(number.chars().map(|digit| nfm_egui::PreviewCell { text: digit.into(), foreground: page.foreground, ..Default::default() }));
        with.cells.extend_from_slice(row);
    }
    with.marks.iter_mut().for_each(|mark| mark.at[0] += left);
    (with.columns, with.leading) = (page.columns + leading, leading);
    with.size[0] += left as u32;
    with
}

/// Pages asked for faster than they are drawn. Each frame that is seen is, to
/// the pixel, that of one page: its text, its numbers, its diagram and what is
/// selected are of the same place.
#[test]
fn no_frame_is_of_two_pages() {
    use nfm_egui::PagePainter as _;
    on_app_thread(|fixture| {
        let app = app("");
        for scale in [1.0, 1.5] {
            let mut pane = at_the_diagram(fixture, &app, scale);
            // With room past the last column, which a selection reaches into.
            pane.rect.max.x += 4.0;
            pane.frame(&[(Key::V, true, "V")]);
            let mut pages = Vec::new();
            for turn in 0..12 {
                pane.frame(&[DOWN]);
                let page = pane.page.painter.page().unwrap();
                // Some have a column more for their numbers.
                pages.push(Arc::new(numbered(&page, 100 + turn, 4 + turn % 2, scale)));
            }
            let selected = nfm_egui::Paint::Color(pane.page.appearance.palette.preview_selection_background);
            assert!(pages.iter().all(|page| page.marks.iter().any(|mark| mark.paint == selected)));
            assert!(pages.iter().filter(|page| pictures(page).next().is_some()).count() > 5);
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
            // It ends where the pane does.
            assert!(pane.rect.contains_rect(shapes[0].1) && shapes[0].1.height() < size[1] as f32, "{shapes:?} {:?}", pane.rect);
            assert!(pane.page.painter.read_frame() == Some((size, before.clone())));
        }
        drop(holder);
        pane.frame(&[]);
        let page = pane.page.painter.page().unwrap();
        let [width, height] = [page.columns, page.rows].map(|cells| cells as u32);
        let cell = page.cell;
        let size_then = pane.page.painter.read_frame().unwrap().0;
        assert_eq!((size_then, size_then[1]), (page.size, height * cell.y as u32));
        // As wide as its pane, which has no room for another column.
        assert!((width * cell.x as u32..(width + 1) * cell.x as u32).contains(&size_then[0]));
        assert!(width < shown.columns as u32 && height < shown.rows as u32);

        // Another scale: the old frame has the pixels it had, from the same
        // corner.
        pane.rect = whole;
        pane.frame(&[]);
        let (_, at_one) = pane.page.painter.read_frame().unwrap();
        let holder = pane.page.painter.hold();
        pane.ctx.set_pixels_per_point(1.5);
        for _ in 0..2 {
            let at_more = around(&pane.pass(&[]));
            assert_eq!(at_more.len(), 1);
            assert!(pane.page.painter.read_frame() == Some((size, at_one.clone())));
        }
        drop(holder);
        pane.frame(&[]);
        // The diagram is stretched until it is drawn at this scale.
        let sharp = |page: &nfm_egui::GridPage| pictures(page).all(|mark| matches!(&mark.paint, nfm_egui::Paint::Picture(picture) if picture.size().map(|side| side as u32) == mark.size));
        for _ in 0..400 {
            if sharp(&pane.page.painter.shown().unwrap()) {
                break;
            }
            pane.frame(&[]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(sharp(&pane.page.painter.shown().unwrap()));
        compare(fixture, &app, &pane, "at another scale");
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
        assert!(matches!(&painted, Shape::Rect(rect) if rect.fill == page.background && rect.rect == pane.rect));
        drop(holder);
        painter.settle();
        let painted = paint(&painter, &page);
        assert!(matches!(painted, Shape::Callback(_)) && Arc::ptr_eq(&painter.shown().unwrap(), &page));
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

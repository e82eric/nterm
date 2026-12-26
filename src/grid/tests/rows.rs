//! The rows of a terminal that is elsewhere, drawn small.
use super::*;
use crate::grid::Painter;
use crate::painter::Shrunk;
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

/// As the terminal's own pane would be without focus, in the colors that this
/// app gives a terminal; and once.
#[test]
fn rows_are_drawn_as_their_terminal_is_in_a_pane() {
    let around = "window-padding-color = extend\nwindow-padding-balance = true\nbackground-opacity = 0.7";
    let colors = "background = #102030\nforeground = #ddeeff\npalette = 1=#ff8800\ncursor-color = #00ff88";
    on_app_thread(move |fixture| {
        let app = Rc::new(App::new(&format!("{around}\n{colors}")));
        let ctx = egui::Context::default();
        for (name, scale) in [("text", 1.0), ("colors", 1.5), ("wide", 1.0), ("prompt", 1.0)] {
            ctx.set_zoom_factor(scale);
            let painter = Painter::new(app.clone(), &fixture.context);
            let pane = Shrunk { size: [800.0, 600.0], radius: 0.0 };
            let pass = |page: &Arc<Page>| {
                let mut drawn = false;
                let mut output = ctx.run_ui(Default::default(), |ui| drawn = painter.small(ui.ctx(), page.clone()));
                output.textures_delta.clear();
                drawn.then(|| painter.miniature(pane))
            };
            // The zoom is there from the second pass on.
            let _ = ctx.run_ui(Default::default(), |_| ()).textures_delta.clear();
            let cells = (&*app as &dyn crate::grid::Library).cells(scale).unwrap();
            let size = [80 * cells.cell_width + cells.edge_x, 24 * cells.cell_height + cells.edge_y];
            let twin = Terminal::new(&app, &fixture.context, scale.into(), None, size);
            twin.write(case(name));
            let rows = |twin: &Terminal| {
                let mut page = twin.page();
                (page.colors, page.cursor.color) = (None, None);
                Arc::new(page)
            };
            let compare = |twin: &Terminal| {
                let (size, rgba) = painter.read_frame().unwrap();
                let (count, first) = Image { size, rgba }.differing(&twin.draw(false, true));
                assert_eq!(count, 0, "{name}: the first at {first:?}");
            };

            // Nothing waits for the first frame.
            let page = rows(&twin);
            assert!(pass(&page).is_none());
            painter.settle();
            let first = pass(&page).unwrap();
            compare(&twin);
            // The same rows are not drawn again, nor painted as others.
            let again = pass(&page).unwrap();
            assert!(Arc::ptr_eq(&again, &first));
            assert_eq!(painter.drawn(), 1);

            // Others are, and the last frame stands until then.
            twin.write(b"\r\nmore");
            let page = rows(&twin);
            let stands = pass(&page).unwrap();
            painter.settle();
            let other = pass(&page).unwrap();
            assert!(!Arc::ptr_eq(&other, &first));
            assert!(Arc::ptr_eq(&stands, &first) || Arc::ptr_eq(&stands, &other));
            compare(&twin);
            // A pane with other corners shows them in another way.
            assert!(!Arc::ptr_eq(&painter.miniature(Shrunk { radius: 4.0, ..pane }), &other));
        }
    });
}

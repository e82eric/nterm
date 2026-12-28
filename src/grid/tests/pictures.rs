//! Pictures among the rows of a page, as they come.
use super::*;
use crate::grid::Image as Picture;
use crate::grid::lines::pictures::{Layer, Placed};
use std::rc::Rc;
use std::sync::Arc;

/// Every opacity, and colors that differ with `kind`.
pub(super) fn pixels(kind: u32, size: [u32; 2]) -> Image {
    let pixel = |x: u32, y: u32| {
        let color = [x * 255 / size[0], y * 255 / size[1], kind * 90 % 256, (x * 7 + y * 3) % 256];
        color.map(|part| part as u8)
    };
    Image { size, rgba: (0..size[1]).flat_map(|y| (0..size[0]).flat_map(move |x| pixel(x, y))).collect() }
}

/// They come as the file of picture `image`.
fn add(album: &mut Album, image: u32, number: u64, pixels: &Image) {
    album.insert(number, Arc::new(Picture::unpack(image, &pixels.encode()).unwrap()));
}

/// All of picture `image`, as large as it is.
fn at(image: u32, number: u64, pixels: &Image, cell: [i32; 2], layer: Layer) -> Placed {
    Placed { image, pixels: number, cell, offset: [0, 0], size: pixels.size, source: [[0, 0], pixels.size], layer }
}

/// A file can say any size, which there is not to be memory for.
#[test]
fn a_picture_larger_than_a_terminal_takes_is_not_unpacked() {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 65535, 65535);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().unwrap().write_chunk(png::chunk::IDAT, &[]).unwrap();
    assert_eq!(Picture::unpack(1, &file).err().as_deref(), Some("a picture of 65535x65535"));
}

/// wgpu draws nothing at all in a window that has such a texture.
#[test]
fn a_picture_larger_than_the_gpu_takes_is_left_out() {
    on_app_thread(|fixture| {
        let (app, limit) = (App::new(""), fixture.context.device().limits().max_texture_dimension_2d);
        let terminal = Terminal::new(&app, &fixture.context, 1.0, app.size(1.0, 40, 10));
        terminal.write(b"text");
        let (small, large) = (pixels(1, [80, 50]), pixels(2, [limit + 1, 1]));
        let mut album = Album::default();
        add(&mut album, 1, 1, &small);
        add(&mut album, 2, 2, &large);
        let one = at(1, 1, &small, [3, 2], Layer::OverText);
        let of = |placed| Pictures { placed, ..Default::default() };
        let both = of(vec![at(2, 2, &large, [0, 1], Layer::UnderText), one.clone()]);
        let errors = fixture.gpu.device.push_error_scope(egui_wgpu::wgpu::ErrorFilter::Validation);
        let drawn = terminal.draw_with(true, true, &both, &album);
        assert!(pollster::block_on(errors.pop()).is_none());
        assert_eq!(drawn.differing(&terminal.draw_with(true, true, &of(vec![one]), &album)), (0, None));
        assert!(drawn.differing(&terminal.draw(true, true)).0 > 1000);
    });
}

/// The pictures come beside the screen, sooner or later, and then the pane is
/// drawn again if they are on it.
#[test]
fn a_pane_and_a_copy_of_it_show_the_pictures_that_come() {
    use crate::grid::live::{Fit, Live};
    use crate::grid::lines::screen::Screen;
    use crate::terminal::HeldRows;
    use std::sync::mpsc;
    on_app_thread(|fixture| {
        let app = Rc::new(App::new(""));
        let ctx = egui::Context::default();
        let (ready, drawn) = mpsc::channel();
        let live = Live::new(app.clone(), &fixture.context, &ctx, move || ready.send(()).unwrap()).unwrap();
        let mut shown = crate::grid::Picture::new(&fixture.context);
        let mut next = || {
            drawn.recv_timeout(std::time::Duration::from_secs(20)).expect("a picture");
            shown.show(live.take().expect("the picture"));
            let (size, rgba) = shown.read().unwrap();
            Image { size, rgba }
        };
        let (size, cells) = (app.size(1.0, 80, 24), app.cells(1.0));
        live.fit(Fit::Size(size), 1.0);
        let _ = next();
        let terminal = Terminal::new(&app, &fixture.context, 1.0, size);
        terminal.write(case("text"));
        let page = terminal.page();
        let picture = pixels(1, [200, 120]);
        let pictures = Pictures { cell: [cells.cell_width, cells.cell_height], placed: vec![at(1, 9, &picture, [4, 3], Layer::UnderText)] };
        let feeder = live.feeder();
        let screen = Screen { page: page.clone(), pictures: pictures.clone(), ..Screen::blank() };
        feeder.feed(screen.since(None).unwrap().encode(), Box::new(|| {}));
        assert_eq!(next().differing(&terminal.draw(false, true)).0, 0);
        // One that is on it nowhere, and then its own.
        let mut album = Album::new();
        add(&mut album, 2, 8, &picture);
        feeder.show(Arc::new(album.clone()));
        assert!(drawn.recv_timeout(std::time::Duration::from_millis(50)).is_err());
        // Older pixels of its own stand for them until they are there.
        add(&mut album, 1, 7, &pixels(2, [200, 120]));
        feeder.show(Arc::new(album.clone()));
        let older = next();
        add(&mut album, 1, 9, &picture);
        feeder.show(Arc::new(album.clone()));
        let drawn_now = next();
        assert!(older.colors() > 1000 && older.differing(&drawn_now).0 > 1000);
        assert_eq!(drawn_now.differing(&terminal.draw_with(false, true, &pictures, &album)), (0, None));
        terminal.write(b"\x1b[?25l");
        let expected = terminal.draw_with(false, true, &pictures, &album);

        // The rows of a copy, which has no cursor.
        let mut page = page;
        let colors = page.colors.take().unwrap();
        let rows = HeldRows::new(&colors, pictures, std::iter::once(Ok(page))).unwrap();
        let page = lines::Page { colors: Some(colors), ..rows.page(0, 24) };
        let copy = Screen { page, pictures: rows.pictures_from(0, 24), ..Screen::blank() };
        let feeder = live.feeder();
        feeder.show(Arc::new(album));
        feeder.feed(copy.since(None).unwrap().encode(), Box::new(|| {}));
        assert_eq!(next().differing(&expected), (0, None));
        drop(live);
        crate::grid::Library::threads(&*app).finish();
    });
}

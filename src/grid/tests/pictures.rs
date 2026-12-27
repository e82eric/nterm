//! Pictures among the rows of a grid, compared with those that a program shows
//! in a terminal with the Kitty graphics protocol.
use super::*;
use crate::grid::lines::pictures::{Layer, Pictures, Placed};
use crate::grid::{Album, Image as Picture, Rows};
use std::rc::Rc;
use std::sync::Arc;

/// The Kitty `z` of the layer under the cells' backgrounds.
const UNDER_CELLS: i32 = i32::MIN / 2 - 1;

/// Every opacity, and colors that differ with `kind`.
fn pixels(kind: u32, size: [u32; 2]) -> Image {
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

/// For cells as they are.
fn all(placed: &[Placed]) -> Pictures {
    Pictures { cell: [1, 1], placed: placed.to_vec() }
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

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let group = |bytes: &[u8]| {
        let bits = (0..3).fold(0, |bits, i| bits << 8 | u32::from(bytes.get(i).copied().unwrap_or(0)));
        std::array::from_fn::<_, 4, _>(|i| if i <= bytes.len() { SET[(bits >> (18 - 6 * i) & 63) as usize].into() } else { '=' })
    };
    bytes.chunks(3).flat_map(group).collect()
}

/// Have a program show `pixels` at a cell, with more `keys` of the protocol.
fn send(twin: &Terminal, image: u32, pixels: &Image, [x, y]: [u32; 2], keys: &str) {
    let data = base64(&pixels.rgba);
    let chunks: Vec<&str> = data.as_bytes().chunks(4096).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect();
    twin.write(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let head = match i {
            0 => format!("a=T,f=32,q=2,C=1,i={image},s={},v={},{keys},m={more}", pixels.size[0], pixels.size[1]),
            _ => format!("m={more}"),
        };
        twin.write(format!("\x1b_G{head};{chunk}\x1b\\").as_bytes());
    }
}

#[test]
fn pictures_are_drawn_as_a_terminal_draws_them() {
    on_app_thread(|fixture| {
        for (settings, scale) in [("", 1.0), ("", 1.5), ("alpha-blending = linear-corrected", 1.25), ("background-opacity = 0.7", 2.0)] {
            let mut pair = Pair::new(fixture, settings, scale, None);
            // It has backgrounds of cells for a picture to be under.
            pair.twin.write(case("colors"));
            let name = |what: &str| format!("{what}, {settings:?} at {scale}");
            let plain = pair.compare(&name("no picture"), true, true);
            let [under, middle, over] = [pixels(1, [300, 170]), pixels(2, [280, 150]), pixels(3, [90, 61])];
            let mut album = Album::new();
            for (image, pixels) in (1..).zip([&under, &middle, &over]) {
                add(&mut album, image, u64::from(image) + 10, pixels);
            }
            send(&pair.twin, 1, &under, [2, 1], &format!("z={UNDER_CELLS}"));
            send(&pair.twin, 2, &middle, [10, 3], "z=-1,X=3,Y=5");
            send(&pair.twin, 3, &over, [12, 5], "z=1");
            let moved = |by: i32| {
                let mut placed = [
                    at(1, 11, &under, [2, 1 - by], Layer::UnderCells),
                    at(2, 12, &middle, [10, 3 - by], Layer::UnderText),
                    at(3, 13, &over, [12, 5 - by], Layer::OverText),
                ];
                placed[1].offset = [3, 5];
                all(&placed)
            };
            pair.grid.renderer.place(&moved(0), &album).unwrap();
            let shown = pair.compare(&name("pictures"), true, true);
            assert!(shown.differing(&plain).0 > 10_000);
            // Partly off the top, where a terminal has cells above.
            pair.twin.write(b"\x1b[24;1H\n\n\n\n\n");
            pair.grid.renderer.place(&moved(5), &album).unwrap();
            assert!(pair.compare(&name("scrolled"), true, true).differing(&shown).0 > 1000);
            pair.twin.write(b"\x1b_Ga=d,d=A\x1b\\");
            pair.grid.renderer.place(&all(&[]), &album).unwrap();
            pair.compare(&name("gone"), true, true);
        }
    });
}

/// A program can also have a picture stretched over cells, and have it where it
/// prints certain characters, which are not seen themselves.
#[test]
fn a_part_of_a_picture_is_drawn_at_any_size_and_in_place_of_characters() {
    on_app_thread(|fixture| {
        for scale in [1.0, 1.5] {
            let mut pair = Pair::new(fixture, "", scale, None);
            pair.twin.write(case("text"));
            let cells = pair.app.cells(scale);
            let picture = pixels(2, [120, 80]);
            let mut album = Album::new();
            add(&mut album, 2, 1, &picture);
            send(&pair.twin, 2, &picture, [8, 6], "z=-1,x=30,y=20,w=50,h=41,c=30,r=9");
            let part = Placed {
                size: [30 * cells.cell_width, 9 * cells.cell_height],
                source: [[30, 20], [50, 41]],
                ..at(2, 1, &picture, [8, 6], Layer::UnderText)
            };
            pair.grid.renderer.place(&all(std::slice::from_ref(&part)), &album).unwrap();
            pair.compare("stretched", true, true);
            // From a terminal whose cells are half as wide and a third as high.
            pair.grid.renderer.cell = [cells.cell_width * 2, cells.cell_height * 3];
            let theirs = Pictures { cell: [cells.cell_width, cells.cell_height], placed: vec![Placed { size: [15 * cells.cell_width, 3 * cells.cell_height], ..part }] };
            pair.grid.renderer.place(&theirs, &album).unwrap();
            pair.compare("scaled", true, true);
            pair.grid.renderer.cell = [1, 1];

            // One row of a picture as large as its two cells, which are square
            // together or not: then it is in the middle of them.
            pair.twin.write(b"\x1b_Ga=d,d=A\x1b\\\x1b[2J");
            let small = pixels(1, [2 * cells.cell_width, cells.cell_height]);
            add(&mut album, 3, 2, &small);
            send(&pair.twin, 3, &small, [5, 5], "U=1,c=2,r=1");
            pair.twin.write("\x1b[38;5;3m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\x1b[m".as_bytes());
            pair.grid.renderer.place(&all(&[at(3, 2, &small, [5, 5], Layer::UnderText)]), &album).unwrap();
            assert!(pair.compare("characters", true, true).colors() > 100);
        }
    });
}

#[test]
fn a_picture_is_drawn_once_it_has_come_and_as_it_was_until_then() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let plain = pair.compare("none", true, true);
        let (first, second, smaller) = (pixels(1, [200, 120]), pixels(2, [200, 120]), pixels(1, [100, 50]));
        let mut album = Album::new();
        let place = |pair: &mut Pair, album: &Album, number, pixels: &Image| {
            pair.grid.renderer.place(&all(&[at(1, number, pixels, [4, 3], Layer::UnderText)]), album).unwrap();
        };
        place(&mut pair, &album, 5, &first);
        assert_eq!(pair.compare("not there", true, true).differing(&plain).0, 0);
        add(&mut album, 1, 5, &first);
        place(&mut pair, &album, 5, &first);
        send(&pair.twin, 1, &first, [4, 3], "z=-1");
        pair.compare("the first", true, true);
        // Others of the same picture.
        place(&mut pair, &album, 6, &second);
        pair.compare("the first still", true, true);
        add(&mut album, 1, 6, &second);
        place(&mut pair, &album, 6, &second);
        send(&pair.twin, 1, &second, [4, 3], "z=-1");
        pair.compare("the second", true, true);
        // A smaller one comes, and what is asked of it is not in the one before.
        album.remove(&5);
        place(&mut pair, &album, 7, &pixels(1, [300, 50]));
        pair.twin.write(b"\x1b_Ga=d,d=A\x1b\\");
        pair.compare("more than there is", true, true);
        add(&mut album, 1, 7, &smaller);
        place(&mut pair, &album, 7, &smaller);
        send(&pair.twin, 1, &smaller, [4, 3], "z=-1");
        pair.compare("a smaller one", true, true);

        // One larger than any texture is left out, and the others are drawn.
        let limit = fixture.context.device().limits().max_texture_dimension_2d;
        let large = pixels(1, [limit + 1, 1]);
        add(&mut album, 2, 8, &large);
        let both = all(&[at(1, 7, &smaller, [4, 3], Layer::UnderText), at(2, 8, &large, [0, 0], Layer::UnderText)]);
        pair.grid.renderer.place(&both, &album).unwrap();
        pair.compare("one too large", true, true);
        // A terminal draws the others as well.
        send(&pair.twin, 2, &large, [0, 0], "z=-1");
        pair.compare("one too large in a terminal", true, true);
        assert!(Picture::unpack(1, &first.encode()[..200]).is_err());
    });
}

/// The pictures come beside the screen, sooner or later, and then the pane is
/// drawn again if they are on it.
#[test]
fn a_pane_and_a_copy_of_it_show_the_pictures_that_come() {
    use crate::grid::live::{Fit, Live};
    use crate::grid::lines::screen::Screen;
    use crate::terminal::HeldRows;
    use crate::terminal::rows::Marks;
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
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        twin.write(case("text"));
        let page = twin.page();
        let picture = pixels(1, [200, 120]);
        let pictures = Pictures { cell: [cells.cell_width, cells.cell_height], placed: vec![at(1, 9, &picture, [4, 3], Layer::UnderText)] };
        let feeder = live.feeder();
        let screen = Screen { page: page.clone(), pictures: pictures.clone(), ..Screen::blank() };
        feeder.feed(screen.since(None).unwrap().encode(), Box::new(|| {}));
        assert_eq!(next().differing(&twin.draw(false, true)).0, 0);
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
        send(&twin, 1, &picture, [4, 3], "z=-1");
        twin.write(b"\x1b[?25l");
        let expected = twin.draw(false, true);
        // The cursor of the screen that was sent is where it was.
        let drawn_now = next();
        assert!(older.colors() > 1000 && older.differing(&drawn_now).0 > 1000);
        assert!(drawn_now.differing(&expected).0 < 1000 && drawn_now.colors() > 1000);

        // A copy has no cursor.
        let mut page = page;
        let rows = HeldRows::new(&page.colors.take().unwrap(), pictures, std::iter::once(Ok(page))).unwrap();
        let painter = crate::grid::Painter::new(app.clone(), &fixture.context);
        let rows = Rows { page: rows.page(0, 24, &Marks::default()), pictures: rows.pictures_from(0, 24), album: Arc::new(album) };
        painter.ask_rows(&ctx, Arc::new(rows), size, 1.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !painter.take_rows(&ctx) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (size, rgba) = painter.read_frame().unwrap();
        assert_eq!(Image { size, rgba }.differing(&expected), (0, None));
        drop((live, painter));
        crate::grid::Library::threads(&*app).finish();
    });
}

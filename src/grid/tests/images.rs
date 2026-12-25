//! Images in a grid, compared with those that a program shows in a terminal
//! with the Kitty graphics protocol.
use super::*;
use crate::grid::images::{Images, Layer, Placement};

/// Pixels with an `id` and a generation.
#[derive(Clone)]
struct Picture {
    id: u64,
    generation: u64,
    size: [u32; 2],
    rgba: Vec<u8>,
}

impl Picture {
    /// Every opacity, and colors that differ with `id`.
    fn new(id: u64, size: [u32; 2]) -> Self {
        let pixel = |x: u32, y: u32| {
            let color = [x * 255 / size[0], y * 255 / size[1], id as u32 * 90 % 256, (x * 7 + y * 3) % 256];
            color.map(|part| part as u8)
        };
        let rgba = (0..size[1]).flat_map(|y| (0..size[0]).flat_map(move |x| pixel(x, y))).collect();
        Self { id, generation: 1, size, rgba }
    }

    /// One pixel, to be stretched.
    fn color(id: u64, rgba: [u8; 4]) -> Self {
        Self { id, generation: 1, size: [1, 1], rgba: rgba.to_vec() }
    }

    /// All of it, as large as it is.
    fn at(&self, cell: [i32; 2], layer: Layer) -> Placement {
        Placement { image: self.id, cell, offset: [0, 0], size: self.size, source: [[0, 0], self.size], layer }
    }
}

fn image(picture: &Picture) -> crate::grid::images::Image<'_> {
    crate::grid::images::Image { id: picture.id, generation: picture.generation, size: picture.size, rgba: &picture.rgba }
}

/// Give `renderer` these alone, through what a page goes through.
fn give(renderer: &mut crate::grid::Renderer, pictures: &[&Picture], placements: &[Placement]) -> Result<(), String> {
    let images: Vec<_> = pictures.iter().map(|picture| image(picture)).collect();
    renderer.set_images(&Images { images: &images, placements })
}

/// The same without what nterm looks at first.
fn give_ghostty(renderer: &mut crate::grid::Renderer, pictures: &[&Picture], placements: &[Placement]) -> bool {
    let images: Vec<_> = pictures.iter().map(|picture| image(picture)).collect();
    unsafe { native::set_images(renderer.raw, &Images { images: &images, placements }) }
}

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let group = |bytes: &[u8]| {
        let bits = (0..3).fold(0, |bits, i| bits << 8 | u32::from(bytes.get(i).copied().unwrap_or(0)));
        std::array::from_fn::<_, 4, _>(|i| if i <= bytes.len() { SET[(bits >> (18 - 6 * i) & 63) as usize].into() } else { '=' })
    };
    bytes.chunks(3).flat_map(group).collect()
}

/// Have a program show `picture` at a cell, with more `keys` of the protocol.
fn send(twin: &Terminal, picture: &Picture, [x, y]: [u32; 2], keys: &str) {
    let data = base64(&picture.rgba);
    let chunks: Vec<&str> = data.as_bytes().chunks(4096).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect();
    twin.write(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let head = match i {
            0 => format!("a=T,f=32,q=2,C=1,i={},s={},v={},{keys},m={more}", picture.id, picture.size[0], picture.size[1]),
            _ => format!("m={more}"),
        };
        twin.write(format!("\x1b_G{head};{chunk}\x1b\\").as_bytes());
    }
}

/// Have a program show the marks of a page of `cells`, each of `cell` pixels:
/// where they are, one over the other, and cut off at the edges of the cells,
/// as a program has nothing past those.
pub(crate) fn print(twin: &Terminal, marks: &[nfm_egui::Mark], cells: [u32; 2], cell: [u32; 2]) {
    for (i, mark) in marks.iter().enumerate() {
        let from = mark.at.map(|at| at.max(0) as u32);
        let to = [0, 1].map(|i| (mark.at[i] + mark.size[i] as i32).clamp(0, (cells[i] * cell[i]) as i32) as u32);
        if to[0] <= from[0] || to[1] <= from[1] {
            continue;
        }
        let pixel = |x: u32, y: u32| match &mark.paint {
            nfm_egui::Paint::Color(color) => color.to_srgba_unmultiplied(),
            nfm_egui::Paint::Picture(picture) => {
                assert_eq!(picture.size().map(|side| side as u32), mark.size, "a program cannot stretch it to any size");
                let [x, y] = [(x as i32 - mark.at[0]) as usize, (y as i32 - mark.at[1]) as usize];
                picture.rgba()[(y * picture.size()[0] + x) * 4..][..4].try_into().unwrap()
            }
        };
        let rgba = (from[1]..to[1]).flat_map(|y| (from[0]..to[0]).flat_map(move |x| pixel(x, y))).collect();
        let picture = Picture { id: i as u64 + 1, generation: 1, size: [to[0] - from[0], to[1] - from[1]], rgba };
        let keys = format!("z={},X={},Y={}", i as i32 - 1000, from[0] % cell[0], from[1] % cell[1]);
        send(twin, &picture, [from[0] / cell[0], from[1] / cell[1]], &keys);
    }
}

/// The Kitty `z` of the layer under the cells' backgrounds.
const UNDER_CELLS: i32 = i32::MIN / 2 - 1;

#[test]
fn images_are_drawn_as_a_terminal_draws_them() {
    on_app_thread(|fixture| {
        for settings in ["", "alpha-blending = native", "alpha-blending = linear", "alpha-blending = linear-corrected", "background-opacity = 0.7"] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let mut pair = Pair::new(fixture, settings, scale, None);
                // It has backgrounds of cells for an image to be under.
                pair.twin.write(case("colors"));
                let name = |what: &str| format!("{what}, {settings:?} at {scale}");
                let plain = pair.compare(&name("no image"), true, true);
                let [under, middle, over] = [Picture::new(1, [300, 170]), Picture::new(2, [280, 150]), Picture::new(3, [90, 61])];
                let pictures = [&under, &middle, &over];
                send(&pair.twin, &under, [2, 1], &format!("z={UNDER_CELLS}"));
                send(&pair.twin, &middle, [10, 3], "z=-1,X=3,Y=5");
                send(&pair.twin, &over, [12, 5], "z=1");
                let moved = |by: i32| {
                    let mut placements = [under.at([2, 1 - by], Layer::UnderCells), middle.at([10, 3 - by], Layer::UnderText), over.at([12, 5 - by], Layer::OverText)];
                    placements[1].offset = [3, 5];
                    placements
                };
                give(&mut pair.grid.renderer, &pictures, &moved(0)).unwrap();
                let shown = pair.compare(&name("images"), true, true);
                assert!(shown.differing(&plain).0 > 10_000);
                // Partly off the top, where a terminal has cells above.
                pair.twin.write(b"\x1b[24;1H\n\n\n\n\n");
                give(&mut pair.grid.renderer, &pictures, &moved(5)).unwrap();
                assert!(pair.compare(&name("scrolled"), true, true).differing(&shown).0 > 1000);
                pair.twin.write(b"\x1b_Ga=d,d=A\x1b\\");
                give(&mut pair.grid.renderer, &[], &[]).unwrap();
                pair.compare(&name("gone"), true, true);
            }
        }
    });
}

/// Rectangles, such as a line under a heading, are a pixel that is stretched.
#[test]
fn a_part_of_an_image_is_drawn_at_any_size() {
    on_app_thread(|fixture| {
        for scale in [1.0, 1.5] {
            let mut pair = Pair::new(fixture, "", scale, None);
            pair.twin.write(case("text"));
            let cells = pair.app.cells(scale);
            let cell = |columns: u32, rows: u32| [columns * cells.cell_width, rows * cells.cell_height];
            let (color, picture) = (Picture::color(1, [200, 40, 90, 160]), Picture::new(2, [120, 80]));
            send(&pair.twin, &color, [3, 2], "z=-2,c=40,r=2");
            send(&pair.twin, &picture, [8, 6], "z=-1,x=30,y=20,w=50,h=41,c=30,r=9");
            let placements = [
                Placement { size: cell(40, 2), ..color.at([3, 2], Layer::UnderText) },
                Placement { size: cell(30, 9), source: [[30, 20], [50, 41]], ..picture.at([8, 6], Layer::UnderText) },
            ];
            give(&mut pair.grid.renderer, &[&color, &picture], &placements).unwrap();
            let drawn = pair.compare("stretched", true, true);
            // Of one color to the edges, whatever is beside the pixel.
            let [left, top] = [cells.edges.left + 3 * cells.cell_width, cells.edges.top + 2 * cells.cell_height];
            let at = |x: u32, y: u32| &drawn.rgba[((y * drawn.size[0] + x) * 4) as usize..][..4];
            let [width, height] = cell(40, 2);
            assert_eq!(at(left, top), at(left + width - 1, top + height - 1));
            assert_ne!(at(left, top), at(left - 1, top));
        }
    });
}

#[test]
fn images_of_a_layer_are_drawn_in_the_order_given() {
    on_app_thread(|fixture| {
        let pictures = [1, 2, 3].map(|id| Picture::new(id, [200, 120]));
        let mut drawn: Vec<Image> = Vec::new();
        for (order, layer, z) in [([0, 1, 2], Layer::UnderText, -9), ([2, 0, 1], Layer::UnderText, -9), ([1, 2, 0], Layer::UnderText, -9), ([2, 1, 0], Layer::OverText, 1)] {
            let mut pair = Pair::new(fixture, "", 1.0, None);
            pair.twin.write(case("text"));
            let mut placements = Vec::new();
            for (place, i) in order.into_iter().enumerate() {
                // Where it is depends on which it is, and not on its turn.
                let cell = [4 + 3 * i as u32, 2 + i as u32];
                send(&pair.twin, &pictures[i], cell, &format!("z={}", z + place as i32));
                placements.push(pictures[i].at(cell.map(|at| at as i32), layer));
            }
            give(&mut pair.grid.renderer, &pictures.each_ref(), &placements).unwrap();
            let image = pair.compare(&format!("{order:?} {layer:?}"), true, true);
            assert!(drawn.iter().all(|other| image.differing(other).0 > 1000));
            drawn.push(image);
        }
    });
}

#[test]
fn an_image_can_be_in_several_places_and_in_none() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let picture = Picture::new(1, [60, 40]);
        let plain = pair.compare("none", true, true);
        give(&mut pair.grid.renderer, &[&picture], &[]).unwrap();
        pair.compare("given and not placed", true, true);
        send(&pair.twin, &picture, [2, 2], "z=-1,p=1");
        pair.twin.write(b"\x1b[9;31H\x1b_Ga=p,i=1,p=2,z=-1,C=1,q=2\x1b\\");
        let placements = [picture.at([2, 2], Layer::UnderText), picture.at([30, 8], Layer::UnderText)];
        give(&mut pair.grid.renderer, &[&picture], &placements).unwrap();
        assert!(pair.compare("twice", true, true).differing(&plain).0 > 3000);
    });
}

#[test]
fn an_image_is_replaced_when_its_generation_is_another() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let mut picture = Picture::new(1, [200, 120]);
        let places = [picture.at([4, 3], Layer::UnderText)];
        send(&pair.twin, &picture, [4, 3], "z=-1");
        give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
        let first = pair.compare("the first", true, true);

        // Other pixels are not looked at while the generation is the same.
        picture.rgba.reverse();
        give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
        pair.compare("the first still", true, true);

        picture.generation = 2;
        send(&pair.twin, &picture, [4, 3], "z=-1");
        give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
        assert!(pair.compare("another", true, true).differing(&first).0 > 10_000);

        // Of another size, and twice before a frame is drawn.
        let mut smaller = Picture::new(1, [100, 50]);
        smaller.generation = 3;
        give(&mut pair.grid.renderer, &[&smaller], &[smaller.at([4, 3], Layer::UnderText)]).unwrap();
        smaller = Picture::new(1, [130, 90]);
        smaller.generation = 4;
        give(&mut pair.grid.renderer, &[&smaller], &[smaller.at([4, 3], Layer::UnderText)]).unwrap();
        send(&pair.twin, &smaller, [4, 3], "z=-1");
        pair.compare("a smaller one", true, true);
    });
}

#[test]
fn an_image_that_is_back_before_a_frame_is_drawn_is_drawn() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let (picture, other) = (Picture::new(1, [200, 120]), Picture::new(2, [30, 30]));
        let places = [picture.at([4, 3], Layer::UnderText)];
        send(&pair.twin, &picture, [4, 3], "z=-1");
        // Before it was ever uploaded, and once it is.
        for name in ["not uploaded", "uploaded"] {
            give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
            give(&mut pair.grid.renderer, &[&other], &[]).unwrap();
            give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
            pair.compare(name, true, true);
        }
        // With other pixels to upload in place of those it had.
        let mut newer = picture.clone();
        newer.rgba.reverse();
        newer.generation = 2;
        give(&mut pair.grid.renderer, &[&newer], &places).unwrap();
        give(&mut pair.grid.renderer, &[], &[]).unwrap();
        give(&mut pair.grid.renderer, &[&newer], &places).unwrap();
        send(&pair.twin, &newer, [4, 3], "z=-1");
        let shown = pair.compare("to be replaced", true, true);

        // A draw that fails in between, before it comes to the images.
        pair.grid.resize([0, 0]);
        give(&mut pair.grid.renderer, &[], &[]).unwrap();
        assert!(pair.grid.renderer.frame(true, true).is_err());
        give(&mut pair.grid.renderer, &[&newer], &places).unwrap();
        pair.grid.resize(pair.size);
        assert_eq!(pair.compare("after a draw that failed", true, true).differing(&shown), (0, None));
    });
}

/// Only an image whose upload was tried and failed is said to be missing: not
/// one that is new to a draw that never came to it.
#[test]
fn a_draw_that_fails_before_the_images_blames_none() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let (picture, bad) = (Picture::new(1, [200, 120]), Picture::new(2, [31, 17]));
        let places = [picture.at([4, 3], Layer::UnderText)];
        send(&pair.twin, &picture, [4, 3], "z=-1");
        let fails = |size| fixture.context.fail_textures(size);
        // In the first draw a grid ever has, and in making what it draws to.
        for size in [[1, 1], pair.size] {
            give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
            fails(Some(size));
            let error = pair.grid.renderer.frame(true, true).err().unwrap();
            assert!(!error.contains("ImageNotUploaded"), "{error}");
            assert_eq!(pair.grid.renderer.missing_image(), None, "{size:?}");
        }
        // One that returns early, and has no frame.
        fails(None);
        pair.grid.resize([0, 0]);
        let error = pair.grid.renderer.frame(true, true).err().unwrap();
        assert!(!error.contains("ImageNotUploaded"), "{error}");
        assert_eq!(pair.grid.renderer.missing_image(), None);
        pair.grid.resize(pair.size);
        pair.compare("after they failed", true, true);

        // One that did fail is named until another draw starts, which may fail
        // before it comes to it again.
        give(&mut pair.grid.renderer, &[&picture, &bad], &places).unwrap();
        fails(Some(bad.size));
        assert!(pair.grid.renderer.frame(true, true).err().unwrap().contains("ImageNotUploaded"));
        assert_eq!(pair.grid.renderer.missing_image(), Some(2));
        let other = [pair.size[0] - 8, pair.size[1]];
        pair.grid.resize(other);
        fails(Some(other));
        assert!(!pair.grid.renderer.frame(true, true).err().unwrap().contains("ImageNotUploaded"));
        assert_eq!(pair.grid.renderer.missing_image(), None);
        fails(None);
        pair.grid.resize(pair.size);
        pair.compare("once it can be uploaded", true, true);
        assert_eq!(pair.grid.renderer.missing_image(), None);
    });
}

#[test]
fn an_image_that_is_too_large_is_an_error() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let picture = Picture::new(1, [200, 120]);
        let places = [picture.at([4, 3], Layer::UnderText)];
        send(&pair.twin, &picture, [4, 3], "z=-1");
        give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
        pair.compare("before", true, true);

        // The first round can add a frame to those that are kept. No other may
        // add anything.
        let mut used = Vec::new();
        let limit = fixture.context.device().limits().max_texture_dimension_2d;
        for size in [[limit + 1, 1], [1, limit + 1]].repeat(3) {
            let large = Picture::new(2, size);
            let error = give(&mut pair.grid.renderer, &[&picture, &large], &places).unwrap_err();
            assert!(error.contains(&limit.to_string()), "{error}");
            pair.compare("once it was refused", true, true);

            // One that only fails as it is uploaded fails every draw, placed
            // or not, until it is no longer given.
            assert!(give_ghostty(&mut pair.grid.renderer, &[&picture, &large], &places));
            for _ in 0..2 {
                assert!(pair.grid.renderer.frame(true, true).err().unwrap().contains("ImageNotUploaded"));
                assert_eq!(pair.grid.renderer.missing_image(), Some(2));
            }
            give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
            pair.compare("once it is gone", true, true);
            assert_eq!(pair.grid.renderer.missing_image(), None);
            used.push(fixture.context.usage());
        }
        // As large as can be is not too large.
        let most = Picture::new(3, [limit, 1]);
        give(&mut pair.grid.renderer, &[&picture, &most], &places).unwrap();
        pair.compare("the largest", true, true);
        give(&mut pair.grid.renderer, &[&picture], &places).unwrap();
        pair.compare("after", true, true);
        used.push(fixture.context.usage());
        assert!(used.iter().all(|usage| (usage.0, usage.2) == (used[0].0, used[0].2)), "{used:?}");
    });
}

#[test]
fn images_ghostty_cannot_take_are_an_error_and_change_nothing() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let picture = Picture::new(1, [200, 120]);
        let place = picture.at([4, 3], Layer::UnderText);
        send(&pair.twin, &picture, [4, 3], "z=-1");
        give(&mut pair.grid.renderer, &[&picture], &[place]).unwrap();
        let other = |change: fn(&mut Picture)| {
            let mut other = Picture::new(2, [20, 10]);
            change(&mut other);
            other
        };
        let fine = other(|_| ());
        let over = fine.at([0, 0], Layer::OverText);
        let cases: [(&str, Picture, Vec<Placement>); 7] = [
            ("InvalidGeneration", other(|image| image.generation = 0), vec![]),
            ("InvalidImage", other(|image| image.size = [0, 10]), vec![]),
            ("InvalidImage", other(|image| image.rgba.truncate(799)), vec![]),
            ("InvalidImage", other(|image| image.size = [1 << 16, 1 << 16]), vec![]),
            ("UnknownImage", fine.clone(), vec![Placement { image: 7, ..over }]),
            ("InvalidSource", fine.clone(), vec![Placement { source: [[1, 0], [20, 10]], ..over }]),
            ("InvalidOrder", fine.clone(), vec![over, fine.at([0, 0], Layer::UnderCells)]),
        ];
        for (wanted, image, placements) in &cases {
            assert!(!give_ghostty(&mut pair.grid.renderer, &[image], placements));
            let error = native_error("");
            assert!(error.contains(wanted), "{error}, not {wanted}");
            pair.compare(wanted, true, true);
        }
    });
}

/// A page is as wide as its pane, which is seldom a whole number of cells: a
/// selection reaches its edge, and what else is there is its background.
#[test]
fn a_page_has_its_background_past_the_last_column() {
    on_app_thread(|fixture| {
        for scale in [1.0, 1.5] {
            let mut drawn: Vec<Image> = Vec::new();
            for settings in ["", "window-padding-color = extend", "window-padding-color = extend-always", "window-padding-balance = true", "background-opacity = 0.3"] {
                let app = App::new(settings);
                let cells = app.cells(scale);
                let [columns, rows] = [40, 10];
                let size = [columns * cells.cell_width + 7, rows * cells.cell_height];
                let mut renderer = crate::grid::Renderer::bare(app.0, &fixture.context, scale, size).unwrap();
                let twin = Terminal::bare(&app, &fixture.context, scale, size);
                // A color in every cell of every row, up to the last.
                twin.write(b"\x1b[44m\x1b[2J\x1b[H\x1b[?25l");
                renderer.show(twin.page()).unwrap();
                // On one row, up to the edge of the pane.
                let fill = Picture::color(1, [250, 10, 10, 255]);
                let edge = Placement { size: [7, cells.cell_height], ..fill.at([columns as i32, 4], Layer::UnderText) };
                give(&mut renderer, &[&fill], &[edge]).unwrap();
                let image = Image::take(&fixture.context, renderer.frame(true, true).unwrap());
                let at = |x: u32, y: u32| image.rgba[((y * size[0] + x) * 4) as usize..][..4].to_vec();
                let background = app_background(&twin);
                for y in 0..size[1] {
                    let of_the_fill = y / cells.cell_height == 4;
                    for x in size[0] - 7..size[0] {
                        let wanted = if of_the_fill { [250, 10, 10, 255] } else { background };
                        assert_eq!(at(x, y), wanted, "{settings:?} at {x}, {y}");
                    }
                    assert_ne!(at(size[0] - 8, y), background);
                }
                drawn.push(image);
            }
            assert!(drawn.iter().all(|image| image.differing(&drawn[0]) == (0, None)));
        }
    });
}

fn app_background(twin: &Terminal) -> [u8; 4] {
    let [red, green, blue] = twin.page().colors.background;
    [red, green, blue, 255]
}

#[test]
fn a_grid_gives_back_its_images() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let size = app.size(1.0, 80, 24);
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        twin.write(case("text"));
        let page = twin.page();
        let none = fixture.context.usage();
        let pictures = [1, 2, 3].map(|id| Picture::new(id, [300, 200]));
        let places = pictures.each_ref().map(|picture| picture.at([picture.id as i32, 1], Layer::UnderText));
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
        grid.show(page.clone()).unwrap();
        // As many frames as are kept, for the count to stay from here on.
        (0..4).for_each(|_| grid.draw(true, true).unwrap());
        let before = fixture.context.usage();
        for round in 0..20 {
            give(&mut grid.renderer, &pictures.each_ref(), &places).unwrap();
            grid.draw(true, true).unwrap();
            let with = fixture.context.usage();
            assert_eq!(with.0, before.0 + 3, "round {round}");
            assert_eq!(with.2, before.2 + 3 * 300 * 200 * 4);
            // One is let go of, and the others as well.
            give(&mut grid.renderer, &[&pictures[1]], &[places[1]]).unwrap();
            grid.draw(true, true).unwrap();
            assert_eq!(fixture.context.usage().0, before.0 + 1);
            give(&mut grid.renderer, &[], &[]).unwrap();
            grid.draw(true, true).unwrap();
            assert_eq!((fixture.context.usage().0, fixture.context.usage().2), (before.0, before.2));
        }
        // It goes with images uploaded, to be uploaded and to be let go of.
        for given in 0..3 {
            let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
            grid.show(page.clone()).unwrap();
            give(&mut grid.renderer, &pictures.each_ref(), &places).unwrap();
            if given > 0 {
                grid.draw(true, true).unwrap();
            }
            if given > 1 {
                give(&mut grid.renderer, &[], &[]).unwrap();
            }
        }
        drop(grid);
        assert_eq!(fixture.context.usage(), none);
    });
}

/// As a page's is: made and freed on the app's thread, and used on another.
#[test]
fn another_thread_gives_and_draws_images() {
    on_app_thread(|fixture| {
        let mut pair = Pair::new(fixture, "", 1.0, None);
        pair.twin.write(case("text"));
        let picture = Picture::new(1, [300, 200]);
        send(&pair.twin, &picture, [4, 3], "z=-1");
        let expected = pair.twin.draw(true, true);
        pair.grid.show(pair.twin.page()).unwrap();
        let before = fixture.context.usage().0;
        for _ in 0..20 {
            let renderer = &mut pair.grid.renderer;
            let place = picture.at([4, 3], Layer::UnderText);
            let frame = std::thread::scope(|scope| {
                let draws = scope.spawn(|| {
                    give(renderer, &[&picture], &[place])?;
                    let frame = renderer.frame(true, true)?;
                    // An error is the thread's own.
                    assert!(!give_ghostty(renderer, &[], &[place]));
                    assert!(native_error("").contains("UnknownImage"));
                    Ok::<_, String>((frame.texture, frame.width, frame.height))
                });
                draws.join().unwrap().unwrap()
            });
            let frame = GpuFrame { texture: frame.0, width: frame.1, height: frame.2 };
            assert_eq!(Image::take(&fixture.context, frame).differing(&expected), (0, None));
            give(&mut pair.grid.renderer, &[], &[]).unwrap();
            pair.grid.draw(true, true).unwrap();
        }
        assert!(fixture.context.usage().0 <= before + 40);
    });
}

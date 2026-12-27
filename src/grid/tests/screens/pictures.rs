//! Pictures that programs show with the Kitty graphics protocol.
use super::super::pictures::pixels;
use super::{Layer, Screen, Shot, Size, Stage};
use std::rc::Rc;

/// Rows with backgrounds and without, for pictures to be over and under.
const ROWS: &str = "\x1b[41mred\x1b[K\x1b[0m\r\nplain text ██ under it all, or over\r\n\x1b[44mblue \x1b[0m => \x1b[42mgreen\x1b[0m \x1b[7mswapped\x1b[0m\r\nmore";

/// Picture `number`, of pixels with every opacity, on text.
pub(super) fn shot(number: u32, size: [u32; 2], cell: [i32; 2]) -> Shot {
    let image = Rc::new(pixels(number, size));
    Shot { number, pixels: number.into(), image, cell, offset: [0, 0], size: Size::Own, source: None, layer: Layer::UnderText, awaited: None }
}

fn opaque(mut shot: Shot) -> Shot {
    let mut image = pixels(shot.number, shot.image.size);
    image.rgba.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
    shot.image = Rc::new(image);
    shot
}

/// Picture 1 with other pixels than `shot` gives it, which have not come: there
/// are those it gives.
fn with_older(size: [u32; 2], source: Option<[[u32; 2]; 2]>) -> Shot {
    let before = shot(1, [80, 50], [2, 1]);
    let awaited = Some(Some((before.pixels, before.image.clone())));
    Shot { pixels: 99, image: Rc::new(pixels(4, size)), source, awaited, ..before }
}

fn with(pictures: Vec<Shot>) -> impl FnOnce(Stage) -> Stage {
    move |stage| Stage { pictures, ..stage }
}

fn on_rows(pictures: Vec<Shot>) -> Stage {
    with(pictures)(Stage::of(ROWS))
}

pub(super) fn screens() -> Vec<Screen> {
    let layers = [("under the backgrounds", Layer::UnderCells), ("under the text", Layer::UnderText), ("over the text", Layer::OverText)];
    let mut screens = Vec::new();
    for (name, layer) in layers {
        screens.push(on_rows(vec![Shot { layer, ..shot(1, [120, 60], [2, 0]) }]).named(name));
        screens.push(on_rows(vec![opaque(Shot { layer, ..shot(1, [120, 60], [2, 0]) })]).named(format!("{name}, opaque")));
    }
    let part = |source| Shot { source: Some(source), ..shot(2, [100, 60], [1, 1]) };
    let sized = |size| Shot { size, ..shot(1, [40, 30], [1, 1]) };
    screens.extend([
        on_rows(vec![Shot { offset: [3, 5], ..shot(1, [50, 30], [2, 1]) }]).named("beside its cell's corner"),
        on_rows(vec![part([[20, 10], [50, 40]])]).named("cropped").then("to one pixel", with(vec![part([[50, 30], [1, 1]])])),
        on_rows(vec![Shot { size: Size::Cells([20, 3]), ..part([[20, 10], [50, 40]]) }]).named("cropped and stretched"),
        on_rows(vec![sized(Size::Cells([20, 4]))]).named("larger than it is"),
        on_rows(vec![Shot { size: Size::Cells([4, 1]), ..shot(1, [300, 200], [1, 1]) }]).named("smaller than it is"),
        on_rows(vec![sized(Size::Pixels([77, 41]))]).named("of any size").then("of one pixel", with(vec![sized(Size::Pixels([1, 1]))])),
        on_rows(vec![Shot { cell: [36, 3], ..shot(1, [120, 90], [0, 0]) }]).named("outside at the right and below"),
        on_rows(vec![Shot { cell: [-3, -1], ..shot(1, [120, 60], [0, 0]) }]).named("outside at the left and above"),
        on_rows(vec![Shot { cell: [-40, -9], ..shot(1, [120, 60], [0, 0]) }, shot(2, [20, 20], [39, 0])]).named("one outside altogether"),
        on_rows(vec![shot(1, [80, 50], [2, 0]), shot(2, [80, 50], [5, 1]), shot(3, [80, 50], [8, 2])])
            .named("several on one place")
            .then("in another order", with(vec![shot(3, [80, 50], [8, 2]), shot(2, [80, 50], [5, 1]), shot(1, [80, 50], [2, 0])])),
        on_rows(vec![
            Shot { layer: Layer::UnderCells, ..shot(1, [100, 60], [1, 0]) },
            shot(2, [100, 60], [6, 0]),
            Shot { layer: Layer::OverText, ..shot(3, [100, 60], [11, 0]) },
        ])
        .named("one in each layer"),
        on_rows(vec![shot(1, [30, 20], [1, 0]), shot(1, [30, 20], [10, 2]), Shot { layer: Layer::OverText, ..shot(1, [30, 20], [20, 1]) }]).named("one at three places"),
        Stage { their_cell: Some([20, 40]), ..on_rows(vec![Shot { offset: [10, 20], ..shot(1, [200, 80], [1, 1]) }]) }.named("from a terminal with larger cells"),
        on_rows(vec![shot(1, [120, 60], [1, 0])]).settings("alpha-blending = native").named("native blending"),
        on_rows(vec![Shot { layer: Layer::UnderCells, ..shot(1, [120, 60], [1, 0]) }]).settings("background-opacity = 0.5").named("see-through"),
        on_rows(vec![Shot { size: Size::Cells([12, 3]), ..shot(1, [120, 60], [1, 0]) }]).scale(1.5).named("at a scale"),
        on_rows(vec![Shot { layer: Layer::OverText, ..shot(1, [60, 40], [1, 0]) }])
            .print("\x1b[?25h\x1b[2 q\x1b[2;3H")
            .named("over the cursor")
            .then("under it", with(vec![shot(1, [60, 40], [1, 0])])),
        on_rows(vec![shot(2, [40, 40], [20, 1])])
            .named("one whose pixels have not come")
            .then_again("another", with(vec![Shot { awaited: Some(None), ..shot(1, [80, 50], [2, 1]) }, shot(2, [40, 40], [20, 1])]))
            .then("there", with(vec![shot(1, [80, 50], [2, 1]), shot(2, [40, 40], [20, 1])])),
        on_rows(vec![shot(1, [80, 50], [2, 1])])
            .named("one with the pixels it had")
            .then_again("others are awaited", with(vec![with_older([80, 50], None)]))
            .then("a part that was there", with(vec![with_older([120, 70], Some([[10, 5], [60, 40]]))]))
            .then("more than was there", with(vec![with_older([120, 70], None)]))
            .then("the others", with(vec![Shot { awaited: None, ..with_older([120, 70], None) }])),
        // Where a picture is shown by characters, which are not seen themselves.
        Stage::of("a\x1b[38;5;3m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\x1b[0mb\r\n\x1b[44m\u{10EEEE}\x1b[0m \x1b[4m\u{10EEEE}\x1b[0m =>")
            .named("characters in place of a picture")
            .then("with one there", with(vec![shot(1, [20, 21], [1, 0])])),
        on_rows(vec![shot(1, [80, 50], [2, 1])])
            .named("one that changes")
            .then("moved", with(vec![shot(1, [80, 50], [9, 0])]))
            .then("with other pixels", with(vec![Shot { pixels: 9, image: Rc::new(pixels(7, [80, 50])), ..shot(1, [80, 50], [9, 0]) }]))
            .then("of another size", with(vec![Shot { pixels: 10, image: Rc::new(pixels(7, [50, 70])), ..shot(1, [80, 50], [9, 0]) }]))
            .then("gone", with(Vec::new()))
            .then_again("back", with(vec![shot(1, [80, 50], [2, 1])]))
            .then("while the text changes", |stage| stage.print("\x1b[2;3Hchanged"))
            .then("and another beside it", with(vec![shot(1, [80, 50], [2, 1]), shot(2, [40, 40], [20, 1])])),
    ]);
    screens
}

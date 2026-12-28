//! Screens whose pictures are compared pixel by pixel with those in `saved`. What
//! draws is given only what changes, as a pane's is. Each screen has an app of its
//! own, and with it a font that has loaded no more than its glyphs.
//!
//! A screen is one or more `Stage`s, drawn one after the other. Each says all
//! there is to its picture, so that it can also be drawn from nothing. No
//! screen has anything of another's, so that any of them can be drawn alone:
//!
//! ```text
//! NTERM_SCREENS=ligature     those with this in the name of the group or their own
//! NTERM_SCREEN_IMAGES=1      write every picture to target/screens, and not only
//!                            those that differ
//! NTERM_SAVE_IMAGES=1        save the pictures anew: see `saved`
//! ```
use super::*;
use crate::grid::lines::pictures::{Layer, Pictures, Placed};
use crate::grid::lines::screen::Screen as Shows;
use crate::grid::Image as Pixels;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

mod bare;
mod changes;
mod colors;
mod cursors;
mod links;
mod padding;
mod pictures;
mod programs;
pub(super) mod random;
mod saved;
mod sizes;
mod speed;
mod styles;
mod symbols;
mod text;

/// What the picture is of. It is made from what a program prints; what no
/// program can say, `by_hand` changes.
#[derive(Clone)]
struct Stage {
    cells: [u32; 2],
    /// The size of the pane in cells, where it is not that of its page: it
    /// takes another at once, and its shell some time later.
    pane: Option<[u32; 2]>,
    /// The pane is new, and nothing of its shell's has come.
    blank: bool,
    bare: bool,
    /// How many pixels there are past the last column and row.
    spare: [u32; 2],
    scale: f64,
    /// Lines of Ghostty's configuration.
    settings: String,
    printed: Vec<u8>,
    /// Those drawn first before the others.
    pictures: Vec<Shot>,
    /// The size of the cells that the sizes of the pictures are for, where it
    /// is not that of the picture's own.
    their_cell: Option<[u32; 2]>,
    by_hand: Option<Rc<dyn Fn(&mut Page)>>,
    focused: bool,
    blink_visible: bool,
    password_input: bool,
    composed: String,
    links: Vec<LinkCells>,
    /// The picture is as one before it, which is what it is there to show.
    again: bool,
}

/// A picture of a program's among the rows.
#[derive(Clone)]
struct Shot {
    number: u32,
    /// Another for other pixels of the same picture.
    pixels: u64,
    image: Rc<Image>,
    cell: [i32; 2],
    offset: [u32; 2],
    size: Size,
    source: Option<[[u32; 2]; 2]>,
    layer: Layer,
    /// Its pixels have not come. Those that it had before may be there.
    awaited: Option<Before>,
}

/// The pixels that a picture had before, if it had any.
type Before = Option<(u64, Rc<Image>)>;

impl Shot {
    /// The pixels that there are of it.
    fn there(&self) -> Before {
        self.awaited.clone().unwrap_or_else(|| Some((self.pixels, self.image.clone())))
    }

    fn source(&self) -> [[u32; 2]; 2] {
        self.source.unwrap_or([[0, 0], self.image.size])
    }
}

#[derive(Clone, Copy)]
enum Size {
    /// A pixel for each of its own.
    Own,
    Cells([u32; 2]),
    /// Which no program can say.
    Pixels([u32; 2]),
}

impl Stage {
    /// 40 by 5 cells, with no cursor to be seen.
    fn of(printed: impl AsRef<[u8]>) -> Self {
        Self {
            cells: [40, 5],
            pane: None,
            blank: false,
            bare: false,
            spare: [3, 7],
            scale: 1.0,
            settings: String::new(),
            printed: b"\x1b[?25l".to_vec(),
            pictures: Vec::new(),
            their_cell: None,
            by_hand: None,
            focused: true,
            blink_visible: true,
            password_input: false,
            composed: String::new(),
            links: Vec::new(),
            again: false,
        }
        .print(printed)
    }

    fn print(mut self, bytes: impl AsRef<[u8]>) -> Self {
        self.printed.extend(bytes.as_ref());
        self
    }

    fn cells(self, columns: u32, rows: u32) -> Self {
        Self { cells: [columns, rows], ..self }
    }

    fn scale(self, scale: f64) -> Self {
        Self { scale, ..self }
    }

    fn settings(self, settings: &str) -> Self {
        Self { settings: settings.into(), ..self }
    }

    fn by_hand(self, change: impl Fn(&mut Page) + 'static) -> Self {
        Self { by_hand: Some(Rc::new(change)), ..self }
    }

    /// The screen that begins with this.
    fn named(self, name: impl Into<String>) -> Screen {
        Screen { name: name.into(), stages: vec![(String::new(), self)] }
    }

    fn size(&self, app: &App) -> [u32; 2] {
        let cells = app.cells(self.scale);
        let edges = if self.bare { &Default::default() } else { &cells.edges };
        let [columns, rows] = self.pane.unwrap_or(self.cells);
        [
            columns * cells.cell_width + edges.left + edges.right + self.spare[0],
            rows * cells.cell_height + edges.top + edges.bottom + self.spare[1],
        ]
    }

    /// The page of a pane's terminal that shows it, but for the pictures and what is
    /// changed by hand.
    fn page(&self, app: &App) -> Page {
        let mut terminal = app.terminal(self.scale, self.cells);
        let _ = terminal.feed(&self.printed);
        let mut page = terminal.read().expect("what a terminal shows").screen().page;
        // Which it learns from its shell's terminal, and not from its output.
        page.cursor.password_input = self.password_input;
        page
    }

    fn placed(&self, app: &App) -> Pictures {
        let cells = app.cells(self.scale);
        let cell = [cells.cell_width, cells.cell_height];
        let placed = |shot: &Shot| {
            let source = shot.source();
            let size = match shot.size {
                Size::Own => source[1],
                Size::Cells([columns, rows]) => [columns * cell[0], rows * cell[1]],
                Size::Pixels(size) => size,
            };
            Placed { image: shot.number, pixels: shot.pixels, cell: shot.cell, offset: shot.offset, size, source, layer: shot.layer }
        };
        Pictures { cell: self.their_cell.unwrap_or(cell), placed: self.pictures.iter().map(placed).collect() }
    }
}

struct Screen {
    name: String,
    /// With what each is, but for the first.
    stages: Vec<(String, Stage)>,
}

impl Screen {
    /// After that, what `change` makes of the stage before.
    fn then(mut self, what: impl Into<String>, change: impl FnOnce(Stage) -> Stage) -> Self {
        let last = Stage { again: false, ..self.stages.last().unwrap().1.clone() };
        self.stages.push((what.into(), change(last)));
        self
    }

    /// As `then`, and it looks as one of those before.
    fn then_again(self, what: impl Into<String>, change: impl FnOnce(Stage) -> Stage) -> Self {
        self.then(what, |stage| Stage { again: true, ..change(stage) })
    }
}

/// In what two pictures of one size are not the same.
#[derive(Debug, PartialEq)]
struct Difference {
    /// How many pixels differ.
    pixels: usize,
    /// The most that a part of a color does.
    most: u8,
    /// The first of those pixels from the left and the top, and the last.
    first: [u32; 2],
    last: [u32; 2],
}

impl Difference {
    fn between(one: &Image, other: &Image) -> Option<Self> {
        let mut found: Option<Self> = None;
        for (i, (a, b)) in one.pixels().zip(other.pixels()).enumerate().filter(|(_, (a, b))| a != b) {
            let by = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            let at = [i as u32 % one.size[0], i as u32 / one.size[0]];
            let found = found.get_or_insert(Self { pixels: 0, most: 0, first: at, last: at });
            found.pixels += 1;
            found.most = found.most.max(by);
            for side in 0..2 {
                found.first[side] = found.first[side].min(at[side]);
                found.last[side] = found.last[side].max(at[side]);
            }
        }
        found
    }

    /// `cells` are those of the picture that it was found in.
    fn describe(&self, cells: &crate::ghostty_ffi::AppCells) -> String {
        let cell = |[x, y]: [u32; 2]| {
            let of = |at: u32, edge: u32, side: u32| (i64::from(at) - i64::from(edge)).div_euclid(side.into());
            [of(x, cells.edges.left, cells.cell_width), of(y, cells.edges.top, cells.cell_height)]
        };
        let Self { pixels, most, first, last } = self;
        format!("{pixels} pixels differ, by up to {most}, from {first:?} to {last:?}: the cells from {:?} to {:?}", cell(*first), cell(*last))
    }
}

/// What differs, bright on a dark copy of the first.
fn marked(one: &Image, other: &Image) -> Image {
    let pixel = |(a, b): (&[u8], &[u8])| match a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max() {
        Some(0) => [a[0] / 4, a[1] / 4, a[2] / 4, 255],
        most => [255, most.unwrap() / 2 + 127, 0, 255],
    };
    Image { size: one.size, rgba: one.pixels().zip(other.pixels()).flat_map(pixel).collect() }
}

fn write_image(name: &str, what: &str, image: &Image) {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/screens");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{}.{what}.png", in_a_path(name))), image.encode()).unwrap();
}

/// A name as that of a file.
fn in_a_path(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    name.split('-').filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

/// What is wrong with a picture, which is as the `wanted` one if nothing is. Both
/// are written if something is, or if every picture is to be.
fn wrong_with(name: &str, stage: &Stage, app: &App, [(of, wanted), (by, drawn)]: [(&str, &Image); 2]) -> Option<String> {
    let difference = (wanted.size == drawn.size).then(|| Difference::between(wanted, drawn));
    if difference != Some(None) || std::env::var_os("NTERM_SCREEN_IMAGES").is_some() {
        write_image(name, of, wanted);
        write_image(name, by, drawn);
        if difference.is_some() {
            write_image(name, "difference", &marked(wanted, drawn));
        }
    }
    match difference {
        None => Some(format!("{name}: of {:?} and {:?} pixels", wanted.size, drawn.size)),
        Some(difference) => difference.map(|difference| format!("{name}: {}", difference.describe(&app.cells(stage.scale)))),
    }
}

/// Draw `screen`. `each` is called with the name of every stage and its picture.
fn draw(fixture: &Fixture, screen: &Screen, mut each: impl FnMut(&str, &Stage, &App, Image)) {
    let mut held = Shows::blank();
    let mut shown: Option<Shows> = None;
    // The drawer is dropped before its app.
    let mut app: Option<(String, App)> = None;
    let mut drawing: Option<((f64, bool), Drawer)> = None;
    for (what, stage) in &screen.stages {
        let name = if what.is_empty() { screen.name.clone() } else { format!("{}, {what}", screen.name) };
        if app.as_ref().is_none_or(|(settings, _)| *settings != stage.settings) {
            drawing = None;
            app = Some((stage.settings.clone(), App::new(&stage.settings)));
        }
        let app = &app.as_ref().unwrap().1;
        let made = (stage.scale, stage.bare);
        if drawing.as_ref().is_none_or(|(before, _)| *before != made) {
            drawing = None;
        }

        // As a pane has it from its daemon.
        let mut page = stage.page(app);
        assert_eq!([page.columns, page.rows].map(u32::from), stage.cells, "{name}");
        if let Some(change) = &stage.by_hand {
            change(&mut page);
        }
        let mut changed = if stage.blank {
            (held, shown) = (Shows::blank(), None);
            vec![0]
        } else {
            let now = Shows { page, pictures: stage.placed(app), modes: Default::default(), copy: None };
            let change = now.since(shown.as_ref());
            shown = Some(now);
            change.map_or_else(Vec::new, |change| held.take(change).unwrap())
        };
        let (_, drawer) = drawing.get_or_insert_with(|| {
            changed = (0..held.page.rows).collect();
            (made, app.drawer(&fixture.context, stage.scale, stage.bare).unwrap())
        });
        let album: Album = stage
            .pictures
            .iter()
            .filter_map(|shot| shot.there().map(|there| (shot.number, there)))
            .map(|(number, (pixels, image))| (pixels, Arc::new(Pixels::unpack(number, &image.encode()).unwrap())))
            .collect();
        let look = Look { focused: stage.focused, blink_visible: stage.blink_visible, composed: &stage.composed, links: &stage.links };
        let scene = Scene { page: &held.page, changed: &changed, pictures: &held.pictures, album: &album, look: &look, size: stage.size(app) };
        let frame = drawer.draw(&scene).unwrap_or_else(|error| panic!("{name}: {error}"));
        each(&name, stage, app, Image::of(&fixture.context, frame));
    }
}

fn chosen(group: &str, screen: &Screen) -> bool {
    std::env::var("NTERM_SCREENS").map_or(true, |part| group.contains(&part) || screen.name.contains(&part))
}

/// Draw the screens of a group, and fail with all that differ from what is saved. Where
/// a stage of a screen looks as it should not that is wrong too, but for `random`: as
/// one before it, or as none if it is to be as one of them `again`.
fn check(group: &'static str, screens: fn() -> Vec<Screen>) {
    on_app_thread(move |fixture| {
        // With another adapter, no more is known than which of them are alike.
        let mut saved = saved::are_of(fixture).then(|| saved::Pictures::open(fixture, group));
        let mut wrong = Vec::new();
        let (mut count, mut stages) = (0, 0);
        for screen in screens().iter().filter(|screen| chosen(group, screen)) {
            let start = std::time::Instant::now();
            let mut alike = Vec::new();
            let mut seen: Vec<(String, Image)> = Vec::new();
            draw(fixture, screen, |name, stage, app, image| {
                wrong.extend(saved.as_mut().and_then(|saved| saved.take(screen, name, stage, app, &image)));
                let before = seen.iter().find(|(_, before)| *before == image).map(|(name, _)| name.clone());
                if before.is_some() != stage.again && group != "random" {
                    alike.push(format!("{name}: it looks as {before:?}"));
                }
                seen.push((name.to_owned(), image));
            });
            wrong.extend(alike);
            count += 1;
            stages += screen.stages.len();
            println!("{group}: {}, {} stages, {:.0} ms", screen.name, screen.stages.len(), start.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{group}: {count} screens, {stages} pictures{}", if saved.is_some() { "" } else { ", not compared: the saved ones are of another adapter" });
        let mut note = String::new();
        if let Some(saved) = saved {
            let saves = saved.saves;
            wrong.extend(saved.close(stages));
            // So that a variable that is still set does not make every run pass.
            assert!(!saves, "{stages} pictures of {group} are saved, and nothing was compared: take NTERM_SAVE_IMAGES away for that\n{}", wrong.join("\n"));
            note = saved::made_elsewhere(fixture).map_or(note, |why| format!("\n{why}"));
        }
        assert!(wrong.is_empty(), "{} wrong of {stages} pictures of {group}, see target/screens:\n{}{note}", wrong.len(), wrong.join("\n"));
    });
}

#[test]
fn bare() {
    check("bare", bare::screens);
}

#[test]
fn text() {
    check("text", text::screens);
}

#[test]
fn symbols() {
    check("symbols", symbols::screens);
}

#[test]
fn styles() {
    check("styles", styles::screens);
}

#[test]
fn colors() {
    check("colors", colors::screens);
}

#[test]
fn cursors() {
    check("cursors", cursors::screens);
}

#[test]
fn padding() {
    check("padding", padding::screens);
}

#[test]
fn links() {
    check("links", links::screens);
}

#[test]
fn pictures() {
    check("pictures", pictures::screens);
}

#[test]
fn programs() {
    check("programs", programs::screens);
}

#[test]
fn sizes() {
    check("sizes", sizes::screens);
}

#[test]
fn changes() {
    check("changes", changes::screens);
}

#[test]
fn random() {
    check("random", random::screens);
}

/// One part of one pixel's color, by one.
#[test]
fn a_difference_of_one_pixel_is_found() {
    on_app_thread(|fixture| {
        draw(fixture, &Stage::of("text").named("one pixel"), |name, stage, app, image| {
            let mut other = Image { size: image.size, rgba: image.rgba.clone() };
            assert_eq!(wrong_with(name, stage, app, [("wanted", &image), ("actual", &other)]), None);
            // In the third column of the second row.
            let [x, y] = [5 + 2 * 10 + 4, 3 + 21 + 9];
            other.rgba[(y * image.size[0] as usize + x) * 4 + 1] ^= 1;
            let found = wrong_with(name, stage, app, [("wanted", &image), ("actual", &other)]);
            assert_eq!(found.as_deref(), Some("one pixel: 1 pixels differ, by up to 1, from [29, 33] to [29, 33]: the cells from [2, 1] to [2, 1]"));
        });
    });
}

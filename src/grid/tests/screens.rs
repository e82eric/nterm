//! Screens to compare two ways of drawing with, pixel by pixel: `NOW`, the
//! grid, which is given only what changes, as a pane's is, and `OTHER`. Until
//! there is another renderer, that is a terminal that Ghostty draws, or for
//! what no program can bring about a grid that is made for that one picture.
//!
//! A screen is one or more `Stage`s, drawn one after the other. Each says all
//! there is to its picture, so that it can also be drawn from nothing. No
//! screen has anything of another's, so that any of them can be drawn alone:
//!
//! ```text
//! NTERM_SCREENS=ligature     those with this in the name of the group or their own
//! NTERM_SCREEN_IMAGES=1      also write both pictures, and what differs in them,
//!                            to target/screens
//! ```
use super::*;
use crate::grid::lines::pictures::{Layer, Pictures, Placed};
use crate::grid::lines::screen::Screen as Shows;
use crate::grid::{Album, Image as Pixels};
use native::LinkCells;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

mod changes;
mod colors;
mod cursors;
mod links;
mod padding;
mod pictures;
mod random;
mod sizes;
mod speed;
mod styles;
mod symbols;
mod text;

/// All that a picture is drawn from.
struct Shown<'a> {
    page: &'a Page,
    /// The rows of it that are not as they were in the picture before.
    changed: &'a [u16],
    pictures: &'a Pictures,
    album: &'a Album,
    look: Look<'a>,
    size: [u32; 2],
    /// A terminal that shows the same, if one can.
    terminal: Option<&'a Terminal>,
}

/// Something that draws pictures one after the other, of one app and scale.
trait Way {
    /// Draw a picture, which is kept until it is read or the next is drawn.
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String>;
    fn read(&mut self) -> Image;
}

struct Kind {
    name: &'static str,
    make: fn(&Fixture, &Rc<App>, f64) -> Box<dyn Way>,
}

const NOW: Kind = Kind { name: "grid", make: |fixture, app, scale| Box::new(Kept::new(fixture, app, scale)) };
const OTHER: Kind = Kind {
    name: "other",
    make: |fixture, app, scale| Box::new(Anew { context: fixture.context.clone(), app: app.clone(), scale, image: None }),
};

/// A grid, used as `live` does.
struct Kept {
    renderer: Renderer,
    frame: Option<GpuFrame>,
}

impl Kept {
    fn new(fixture: &Fixture, app: &App, scale: f64) -> Self {
        Self { renderer: Renderer::terminal(app, &fixture.context, scale as f32).unwrap(), frame: None }
    }

    fn release(&mut self) {
        if let Some(frame) = self.frame.take() {
            unsafe { self.renderer.context.release(frame.texture) };
        }
    }
}

impl Way for Kept {
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String> {
        self.release();
        self.renderer.resize(shown.size);
        self.renderer.give(shown.page, shown.changed)?;
        self.renderer.place(shown.pictures, shown.album)?;
        self.frame = Some(self.renderer.frame(&shown.look)?);
        Ok(())
    }

    fn read(&mut self) -> Image {
        Image::take(&self.renderer.context, self.frame.take().expect("a picture"))
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.release();
    }
}

/// Draws each picture with something that never drew another.
struct Anew {
    context: Context,
    app: Rc<App>,
    scale: f64,
    image: Option<Image>,
}

impl Way for Anew {
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String> {
        let Look { focused, blink_visible, .. } = shown.look;
        self.image = Some(match shown.terminal {
            Some(terminal) => terminal.draw(focused, blink_visible),
            None => {
                let mut grid = Kept { renderer: Renderer::terminal(&*self.app, &self.context, self.scale as f32)?, frame: None };
                let look = Look { links: shown.look.links, composed: shown.look.composed, focused, blink_visible };
                let every: Vec<u16> = (0..shown.page.rows).collect();
                grid.draw(&Shown { changed: &every, look, ..*shown })?;
                grid.read()
            }
        });
        Ok(())
    }

    fn read(&mut self) -> Image {
        self.image.take().expect("a picture")
    }
}

/// What the picture is of. It is made from what a program prints; what no
/// program can say, `by_hand` changes.
#[derive(Clone)]
struct Stage {
    cells: [u32; 2],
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
        Screen { name: name.into(), stages: vec![(String::new(), self)], allowed: Allowed::default() }
    }

    fn size(&self, app: &App) -> [u32; 2] {
        let cells = app.cells(self.scale);
        let edges = &cells.edges;
        [
            self.cells[0] * cells.cell_width + edges.left + edges.right + self.spare[0],
            self.cells[1] * cells.cell_height + edges.top + edges.bottom + self.spare[1],
        ]
    }

    /// Whether a terminal draws it too.
    fn is_said(&self) -> bool {
        self.by_hand.is_none()
            && self.their_cell.is_none()
            && self.composed.is_empty()
            && self.links.is_empty()
            && self.pictures.iter().all(|shot| {
                let inside = |i: usize| (0..self.cells[i] as i32).contains(&shot.cell[i]);
                inside(0) && inside(1) && !matches!(shot.size, Size::Pixels(_))
            })
    }

    /// A terminal that shows it, but for what `is_said` is about.
    fn terminal(&self, fixture: &Fixture, app: &App) -> Terminal {
        let terminal = Terminal::new(app, &fixture.context, self.scale, None, self.size(app));
        terminal.write(&self.printed);
        unsafe { ghostty_grid_twin_password_input(terminal.raw, self.password_input) };
        if self.is_said() && !self.pictures.is_empty() {
            self.send_pictures(&terminal);
        }
        terminal
    }

    /// Have a program show the pictures, with the Kitty graphics protocol.
    fn send_pictures(&self, terminal: &Terminal) {
        let mut out = String::from("\x1b7");
        for (i, shot) in self.pictures.iter().enumerate() {
            let [width, height] = shot.image.size;
            if self.pictures[..i].iter().all(|other| other.number != shot.number) {
                let data = super::pictures::base64(&shot.image.rgba);
                let chunks = data.as_bytes().chunks(4096).map(|chunk| std::str::from_utf8(chunk).unwrap());
                let last = chunks.len() - 1;
                for (at, chunk) in chunks.enumerate() {
                    let head = if at == 0 { format!("a=t,f=32,q=2,i={},s={width},v={height},", shot.number) } else { String::new() };
                    write!(out, "\x1b_G{head}m={};{chunk}\x1b\\", u8::from(at < last)).unwrap();
                }
            }
            let i = i as i32;
            let z = match shot.layer {
                Layer::UnderCells => i32::MIN / 2 - 1000 + i,
                Layer::UnderText => i - 1000,
                Layer::OverText => i + 1,
            };
            let [[x, y], [across, down]] = shot.source.unwrap_or([[0, 0], shot.image.size]);
            write!(out, "\x1b[{};{}H", shot.cell[1] + 1, shot.cell[0] + 1).unwrap();
            write!(out, "\x1b_Ga=p,q=2,C=1,i={},p={},z={z},x={x},y={y},w={across},h={down}", shot.number, i + 1).unwrap();
            write!(out, ",X={},Y={}", shot.offset[0], shot.offset[1]).unwrap();
            if let Size::Cells([columns, rows]) = shot.size {
                write!(out, ",c={columns},r={rows}").unwrap();
            }
            out += "\x1b\\";
        }
        terminal.write((out + "\x1b8").as_bytes());
    }

    fn placed(&self, app: &App) -> Pictures {
        let cells = app.cells(self.scale);
        let cell = [cells.cell_width, cells.cell_height];
        let placed = |shot: &Shot| {
            let source = shot.source.unwrap_or([[0, 0], shot.image.size]);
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
    allowed: Allowed,
}

/// What may differ, which is nothing unless a screen says so.
#[derive(Clone, Copy, Default)]
struct Allowed {
    /// By how much each part of a color may, in any pixel.
    by: u8,
    /// How many pixels may by more than that.
    pixels: usize,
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

    fn allowing(self, allowed: Allowed) -> Self {
        Self { allowed, ..self }
    }
}

/// In what two pictures of one size are not the same.
#[derive(Debug, PartialEq)]
struct Difference {
    /// How many pixels differ by more than is allowed.
    pixels: usize,
    /// The most that a part of a color does.
    most: u8,
    /// The first of those pixels from the left and the top, and the last.
    first: [u32; 2],
    last: [u32; 2],
}

impl Difference {
    fn between(one: &Image, other: &Image, allowed: Allowed) -> Option<Self> {
        let mut found: Option<Self> = None;
        for (i, (a, b)) in one.pixels().zip(other.pixels()).enumerate().filter(|(_, (a, b))| a != b) {
            let by = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            if by <= allowed.by {
                continue;
            }
            let at = [i as u32 % one.size[0], i as u32 / one.size[0]];
            let found = found.get_or_insert(Self { pixels: 0, most: 0, first: at, last: at });
            found.pixels += 1;
            found.most = found.most.max(by);
            for side in 0..2 {
                found.first[side] = found.first[side].min(at[side]);
                found.last[side] = found.last[side].max(at[side]);
            }
        }
        found.filter(|found| found.pixels > allowed.pixels)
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

fn write_images(name: &str, pictures: [(&str, &Image); 2]) {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/screens");
    std::fs::create_dir_all(&folder).unwrap();
    let name: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let write = |what: &str, image: &Image| std::fs::write(folder.join(format!("{name}.{what}.png")), image.encode()).unwrap();
    let [(_, one), (_, other)] = pictures;
    pictures.iter().for_each(|(what, image)| write(what, image));
    if one.size == other.size {
        write("difference", &marked(one, other));
    }
}

/// Draw `screen` both ways, and give what is wrong with each stage. `each` is
/// called with the name of every stage and its picture.
fn compare(fixture: &Fixture, screen: &Screen, ways: [&Kind; 2], mut each: impl FnMut(&str, &Stage, Image)) -> Vec<String> {
    let images = std::env::var_os("NTERM_SCREEN_IMAGES").is_some();
    let mut wrong = Vec::new();
    let mut held = Shows::blank();
    let mut shown: Option<Shows> = None;
    // The ways are dropped before the app.
    let mut app: Option<(String, Rc<App>)> = None;
    let mut drawing: Option<(f64, [Box<dyn Way>; 2])> = None;
    for (what, stage) in &screen.stages {
        let name = if what.is_empty() { screen.name.clone() } else { format!("{}, {what}", screen.name) };
        if app.as_ref().is_none_or(|(settings, _)| *settings != stage.settings) {
            drawing = None;
            app = Some((stage.settings.clone(), Rc::new(App::new(&stage.settings))));
        }
        let app = &app.as_ref().unwrap().1;
        if drawing.as_ref().is_none_or(|(scale, _)| *scale != stage.scale) {
            drawing = None;
        }

        // As a pane has it from its daemon.
        let terminal = stage.terminal(fixture, app);
        let mut page = terminal.page();
        assert_eq!([page.columns, page.rows].map(u32::from), stage.cells, "{name}");
        if let Some(change) = &stage.by_hand {
            change(&mut page);
        }
        let now = Shows { page, pictures: stage.placed(app), modes: Default::default() };
        let mut changed = match now.since(shown.as_ref()) {
            Some(change) => held.take(change).unwrap(),
            None => Vec::new(),
        };
        shown = Some(now);
        let (_, drawing) = drawing.get_or_insert_with(|| {
            changed = (0..held.page.rows).collect();
            (stage.scale, ways.map(|way| (way.make)(fixture, app, stage.scale)))
        });
        let album: Album = stage
            .pictures
            .iter()
            .map(|shot| (shot.pixels, Arc::new(Pixels::unpack(shot.number, &shot.image.encode()).unwrap())))
            .collect();
        let given = Shown {
            page: &held.page,
            changed: &changed,
            pictures: &held.pictures,
            album: &album,
            look: Look {
                focused: stage.focused,
                blink_visible: stage.blink_visible,
                composed: &stage.composed,
                links: &stage.links,
            },
            size: stage.size(app),
            terminal: stage.is_said().then_some(&terminal),
        };
        let drawn: Vec<Image> = drawing
            .iter_mut()
            .zip(ways)
            .map(|(way, kind)| {
                way.draw(&given).unwrap_or_else(|error| panic!("{name}, {}: {error}", kind.name));
                way.read()
            })
            .collect();
        let [one, other] = <[Image; 2]>::try_from(drawn).ok().unwrap();
        if images {
            write_images(&name, [(ways[0].name, &one), (ways[1].name, &other)]);
        }
        if one.size != other.size {
            wrong.push(format!("{name}: of {:?} and {:?} pixels", one.size, other.size));
        } else if let Some(difference) = Difference::between(&one, &other, screen.allowed) {
            wrong.push(format!("{name}: {}", difference.describe(&app.cells(stage.scale))));
        }
        each(&name, stage, one);
    }
    wrong
}

fn chosen(group: &str, screen: &Screen) -> bool {
    std::env::var("NTERM_SCREENS").map_or(true, |part| group.contains(&part) || screen.name.contains(&part))
}

/// Draw the screens of a group, and fail with all that differ. Where a stage of
/// a screen looks as it should not that is wrong too, but for `random`: as one
/// before it, or as none if it is to be as one of them `again`.
fn check(group: &'static str, screens: fn() -> Vec<Screen>) {
    on_app_thread(move |fixture| {
        let mut wrong = Vec::new();
        let (mut count, mut stages) = (0, 0);
        for screen in screens().iter().filter(|screen| chosen(group, screen)) {
            let start = std::time::Instant::now();
            let mut alike = Vec::new();
            let mut seen: Vec<(String, Image)> = Vec::new();
            wrong.extend(compare(fixture, screen, [&NOW, &OTHER], |name, stage, image| {
                let before = seen.iter().find(|(_, before)| *before == image).map(|(name, _)| name.clone());
                if before.is_some() != stage.again && group != "random" {
                    alike.push(format!("{name}: it looks as {before:?}"));
                }
                seen.push((name.to_owned(), image));
            }));
            wrong.extend(alike);
            count += 1;
            stages += screen.stages.len();
            println!("{group}: {}, {} stages, {:.0} ms", screen.name, screen.stages.len(), start.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{group}: {count} screens, {stages} pictures");
        assert!(wrong.is_empty(), "{} wrong of {stages} pictures of {group}:\n{}", wrong.len(), wrong.join("\n"));
    });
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

/// One part of one pixel's color, by one, on every picture but a screen's first.
#[test]
fn a_difference_of_one_pixel_is_found() {
    struct Off(Kept, bool);
    impl Way for Off {
        fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String> {
            self.0.draw(shown)
        }

        fn read(&mut self) -> Image {
            let mut image = self.0.read();
            if std::mem::replace(&mut self.1, true) {
                // In the third column of the second row.
                let [x, y] = [5 + 2 * 10 + 4, 3 + 21 + 9];
                image.rgba[(y * image.size[0] as usize + x) * 4 + 1] ^= 1;
            }
            image
        }
    }
    const WRONG: Kind = Kind { name: "off", make: |fixture, app, scale| Box::new(Off(Kept::new(fixture, app, scale), false)) };
    on_app_thread(|fixture| {
        let screen = || Stage::of("text").named("text").then("more", |stage| stage.print(" more"));
        let compare = |screen, ways| compare(fixture, &screen, ways, |_, _, _| {});
        assert_eq!(compare(screen(), [&NOW, &NOW]), [""; 0]);
        let found = compare(screen(), [&NOW, &WRONG]);
        assert_eq!(found, ["text, more: 1 pixels differ, by up to 1, from [29, 33] to [29, 33]: the cells from [2, 1] to [2, 1]"]);
        assert_eq!(compare(screen().allowing(Allowed { by: 1, pixels: 0 }), [&NOW, &WRONG]), [""; 0]);
        assert_eq!(compare(screen().allowing(Allowed { by: 0, pixels: 1 }), [&NOW, &WRONG]), [""; 0]);
    });
}

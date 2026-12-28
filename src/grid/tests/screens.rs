//! Screens that `draw` is compared with, pixel by pixel: with the pictures in
//! `saved`, or with those that Ghostty's grid draws now. What draws is given only
//! what changes, as a pane's is. Each way of drawing has an app of its own, and with
//! it a font whose glyphs it has loaded itself: neither draws with what the other
//! asked for.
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
//! NTERM_AGAINST=grid         compare with the grid, not with what is saved. On
//!                            another system or with a graphics card it is always so
//! NTERM_AGAINST=terminal     compare the grid with a terminal that Ghostty draws,
//!                            or for what no program can bring about with a grid
//!                            that is made for that one picture
//! NTERM_DRAWN_BY=grid        have the grid draw what is compared or saved
//! ```
use super::*;
use crate::grid::lines::pictures::{Layer, Pictures, Placed};
use crate::grid::lines::screen::Screen as Shows;
use crate::grid::{Album, Image as Pixels};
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

/// What something that draws is made for.
#[derive(Clone)]
struct Made {
    app: Rc<App>,
    scale: f64,
    /// A page of npicker's: see `Renderer::bare`.
    bare: bool,
}

/// Something that draws pictures one after the other.
trait Way {
    /// Draw a picture, which is kept until it is read or the next is drawn.
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String>;
    fn read(&mut self) -> Image;
}

struct Kind {
    name: &'static str,
    make: fn(&Fixture, &Made) -> Box<dyn Way>,
}

const NOW: Kind = Kind { name: "grid", make: |fixture, made| Box::new(Kept::new(&fixture.context, made)) };
const OTHER: Kind = Kind {
    name: "port",
    make: |fixture, made| Box::new(Ported::new(&fixture.context, made)),
};

const TERMINAL: Kind = Kind {
    name: "terminal",
    make: |fixture, made| Box::new(Anew { context: fixture.context.clone(), made: made.clone(), image: None }),
};

/// `Drawer`, given what a grid is.
struct Ported {
    drawer: Drawer,
    context: Context,
    frame: Option<GpuFrame>,
}

impl Ported {
    fn new(context: &Context, Made { app, scale, bare }: &Made) -> Self {
        Self { drawer: app.drawer(context, *scale, *bare).unwrap(), context: context.clone(), frame: None }
    }

    fn release(&mut self) {
        if let Some(frame) = self.frame.take() {
            unsafe { self.context.release(frame.texture) };
        }
    }
}

impl Way for Ported {
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String> {
        self.release();
        self.frame = Some(self.drawer.frame(&Scene {
            page: shown.page,
            changed: shown.changed,
            pictures: shown.pictures,
            album: shown.album,
            look: &shown.look,
            size: shown.size,
        })?);
        Ok(())
    }

    fn read(&mut self) -> Image {
        Image::take(&self.context, self.frame.take().expect("a picture"))
    }
}

impl Drop for Ported {
    fn drop(&mut self) {
        self.release();
    }
}

/// A grid, used as `live` does, or as `thread` does for a bare page.
struct Kept {
    renderer: Renderer,
    frame: Option<GpuFrame>,
}

impl Kept {
    fn new(context: &Context, Made { app, scale, bare }: &Made) -> Self {
        let renderer = if *bare { Renderer::bare(app.0, context, *scale, [1, 1]) } else { Renderer::terminal(&**app, context, *scale as f32) };
        Self { renderer: renderer.unwrap(), frame: None }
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
    made: Made,
    image: Option<Image>,
}

impl Way for Anew {
    fn draw(&mut self, shown: &Shown<'_>) -> Result<(), String> {
        let Look { focused, blink_visible, .. } = shown.look;
        self.image = Some(match shown.terminal {
            Some(terminal) => terminal.draw(focused, blink_visible),
            None => {
                let mut grid = Kept::new(&self.context, &self.made);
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

    /// Whether a terminal draws it too.
    fn is_said(&self) -> bool {
        self.by_hand.is_none()
            && self.pane.is_none()
            && !self.blank
            && self.their_cell.is_none()
            && self.composed.is_empty()
            && self.links.is_empty()
            && self.pictures.iter().all(|shot| {
                let inside = |i: usize| (0..self.cells[i] as i32).contains(&shot.cell[i]);
                inside(0) && inside(1) && !matches!(shot.size, Size::Pixels(_))
            })
    }

    /// The page of a pane's terminal that shows it, but for the pictures and what is
    /// changed by hand.
    fn page(&self, app: &App) -> Page {
        let cells = app.cells(self.scale);
        let [cols, rows] = self.cells.map(|cells| cells as u16);
        let size = nterm_session::protocol::Size { cols, rows, cell_width: cells.cell_width, cell_height: cells.cell_height };
        let settings = crate::colors::terminal_settings(&crate::grid::Library::theme(app));
        let mut terminal = nterm_daemon::vt::Terminal::new(size, &settings).unwrap();
        let _ = terminal.feed(&self.printed);
        let mut page = terminal.read().expect("what a terminal shows").screen().page;
        // Which it learns from its shell's terminal, and not from its output.
        page.cursor.password_input = self.password_input;
        page
    }

    /// A terminal that shows it and is drawn, but for what `is_said` is about.
    fn terminal(&self, fixture: &Fixture, app: &App) -> Terminal {
        // Its own size is that of its page.
        let size = Self { pane: None, ..self.clone() }.size(app);
        let terminal = Terminal::make(app, &fixture.context, self.scale, None, size, self.bare);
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
            let [[x, y], [across, down]] = shot.source();
            // One that lacks a part of what is asked of it is not drawn.
            let has = |image: &Image| x + across <= image.size[0] && y + down <= image.size[1];
            let Some((_, image)) = shot.there().filter(|(_, image)| has(image)) else { continue };
            let [width, height] = image.size;
            if self.pictures[..i].iter().all(|other| other.number != shot.number) {
                let data = super::pictures::base64(&image.rgba);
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

/// Draw `screen` in each of the `ways`. `each` is called with the name of every
/// stage and its pictures.
fn draw<const N: usize>(fixture: &Fixture, screen: &Screen, ways: [&Kind; N], mut each: impl FnMut(&str, &Stage, &App, [Image; N])) {
    let mut held = Shows::blank();
    let mut shown: Option<Shows> = None;
    let has_terminal = ways.iter().any(|way| way.name == TERMINAL.name);
    // The ways are dropped before their apps. A font has the glyphs and the
    // fonts that it looked for as long as something of its app and size is
    // there: the terminal is for that, as the way with one keeps nothing.
    let mut apps: Option<(String, [Rc<App>; N])> = None;
    let mut drawing: Option<((f64, bool), [Box<dyn Way>; N], Option<Terminal>)> = None;
    for (what, stage) in &screen.stages {
        let name = if what.is_empty() { screen.name.clone() } else { format!("{}, {what}", screen.name) };
        if apps.as_ref().is_none_or(|(settings, _)| *settings != stage.settings) {
            drawing = None;
            apps = Some((stage.settings.clone(), std::array::from_fn(|_| Rc::new(App::new(&stage.settings)))));
        }
        let apps = &apps.as_ref().unwrap().1;
        let app = &*apps[N - 1];
        let made = (stage.scale, stage.bare);
        if drawing.as_ref().is_none_or(|(before, ..)| *before != made) {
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
        let (_, drawing, _) = drawing.get_or_insert_with(|| {
            changed = (0..held.page.rows).collect();
            let way = |i: usize| (ways[i].make)(fixture, &Made { app: apps[i].clone(), scale: stage.scale, bare: stage.bare });
            (made, std::array::from_fn(way), has_terminal.then(|| stage.terminal(fixture, app)))
        });
        let terminal = (has_terminal && stage.is_said()).then(|| stage.terminal(fixture, app));
        let album: Album = stage
            .pictures
            .iter()
            .filter_map(|shot| shot.there().map(|there| (shot.number, there)))
            .map(|(number, (pixels, image))| (pixels, Arc::new(Pixels::unpack(number, &image.encode()).unwrap())))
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
            terminal: terminal.as_ref(),
        };
        let drawn = std::array::from_fn(|i| {
            drawing[i].draw(&given).unwrap_or_else(|error| panic!("{name}, {}: {error}", ways[i].name));
            drawing[i].read()
        });
        each(&name, stage, app, drawn);
    }
}

/// Draw `screen` both ways, and give what is wrong with each stage. `each` is
/// called with the name of every stage and its picture.
fn compare(fixture: &Fixture, screen: &Screen, ways: [&Kind; 2], mut each: impl FnMut(&str, &Stage, Image)) -> Vec<String> {
    let mut wrong = Vec::new();
    draw(fixture, screen, ways, |name, stage, app, [one, other]| {
        wrong.extend(wrong_with(name, stage, app, [(ways[0].name, &one), (ways[1].name, &other)]));
        each(name, stage, one);
    });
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
        let against = std::env::var("NTERM_AGAINST").unwrap_or_default();
        let drawn_by = if std::env::var("NTERM_DRAWN_BY").is_ok_and(|by| by == NOW.name) { &NOW } else { &OTHER };
        let live = match against.as_str() {
            "terminal" => Some([&NOW, &TERMINAL]),
            "grid" => Some([&NOW, &OTHER]),
            "" => (!saved::are_of(fixture)).then_some([&NOW, &OTHER]),
            other => panic!("NTERM_AGAINST is grid or terminal, not {other:?}"),
        };
        let mut saved = live.is_none().then(|| saved::Pictures::open(fixture, group));
        let mut wrong = Vec::new();
        let (mut count, mut stages) = (0, 0);
        for screen in screens().iter().filter(|screen| chosen(group, screen)) {
            let start = std::time::Instant::now();
            let mut alike = Vec::new();
            let mut seen: Vec<(String, Image)> = Vec::new();
            let mut look = |name: &str, stage: &Stage, image| {
                let before = seen.iter().find(|(_, before)| *before == image).map(|(name, _)| name.clone());
                if before.is_some() != stage.again && group != "random" {
                    alike.push(format!("{name}: it looks as {before:?}"));
                }
                seen.push((name.to_owned(), image));
            };
            match (live, &mut saved) {
                (Some(ways), _) => wrong.extend(compare(fixture, screen, ways, look)),
                (None, saved) => {
                    let saved = saved.as_mut().unwrap();
                    draw(fixture, screen, [drawn_by], |name, stage, app, [image]| {
                        wrong.extend(saved.take(screen, name, stage, app, &image));
                        look(name, stage, image);
                    });
                }
            }
            wrong.extend(alike);
            count += 1;
            stages += screen.stages.len();
            println!("{group}: {}, {} stages, {:.0} ms", screen.name, screen.stages.len(), start.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{group}: {count} screens, {stages} pictures");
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

/// One part of one pixel's color, by one, on every picture but a screen's first.
#[test]
fn a_difference_of_one_pixel_is_found() {
    struct Off(Ported, bool);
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
    const WRONG: Kind = Kind { name: "off", make: |fixture, made| Box::new(Off(Ported::new(&fixture.context, made), false)) };
    on_app_thread(|fixture| {
        let screen = || Stage::of("text").named("one pixel").then("more", |stage| stage.print(" more"));
        let compare = |screen, ways| compare(fixture, &screen, ways, |_, _, _| {});
        assert_eq!(compare(screen(), [&OTHER, &OTHER]), [""; 0]);
        let found = compare(screen(), [&OTHER, &WRONG]);
        assert_eq!(found, ["one pixel, more: 1 pixels differ, by up to 1, from [29, 33] to [29, 33]: the cells from [2, 1] to [2, 1]"]);
    });
}

//! Screens made up of what the others have, by numbers that are always the
//! same ones: the screen of a seed is that screen in every run.
//!
//! ```text
//! NTERM_RANDOM=17..18      draw the one of seed 17
//! NTERM_RANDOM=0..5000     draw more than usual
//! ```
//!
//! Those of `SAVED` have checksums of their pictures, and are all drawn to save them.
use super::pictures::shot;
use super::styles::UNDERLINES;
use super::{Layer, LinkCells, Screen, Shot, Size, Stage};
use std::fmt::Write as _;

const USUAL: std::ops::Range<u32> = 0..30;
const SAVED: std::ops::Range<u32> = 0..5000;

const PIECES: &[&str] = &[
    "word", "gypsy", "=> ", "-> x", "===", "!=", "fi", " ", "  ", "中文", "한", "あ゙", "e\u{301}", "Z\u{351}\u{36b}", "😀", "👋🏽", "👩‍🚀", "🇩🇪", "☁\u{fe0f}", "☁",
    "┌─┐", "│", "└┴┘", "╔═╗", "╱╲", "█", "▀▄", "░▒▓", "⣿⡇", "🬀🬞", "\u{e0b0}", "\u{e0b2}", "\u{f115}", "\u{f115} ", "→", "✔ ", "שלום", "ñü", "\u{378}", "\x1b[3C",
    "\x1b[4X", "\x1b[K",
];

const SETTINGS: &[&str] = &[
    "",
    "",
    "",
    "font-size = 10",
    "font-size = 17",
    "selection-background = #335577\nselection-foreground = #ffee00",
    "foreground = #222222\nbackground = #ffffff\ncursor-color = #ff8800\ncursor-text = #0000ff",
];

/// xorshift32.
pub(crate) struct Dice(u32);

impl Dice {
    pub(crate) fn new(seed: u32) -> Self {
        Self((seed + 1).wrapping_mul(2_654_435_761))
    }

    /// Any number below that.
    fn below(&mut self, end: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % end
    }

    fn between(&mut self, first: u32, last: u32) -> u32 {
        first + self.below(last - first + 1)
    }

    fn one_in(&mut self, of: u32) -> bool {
        self.below(of) == 0
    }

    fn of<'a, T>(&mut self, these: &'a [T]) -> &'a T {
        &these[self.below(these.len() as u32) as usize]
    }

    fn color(&mut self) -> String {
        match self.below(3) {
            0 => format!("5;{}", self.below(16)),
            1 => format!("5;{}", self.below(256)),
            _ => format!("2;{};{};{}", self.below(256), self.below(256), self.below(256)),
        }
    }

    fn style(&mut self) -> String {
        let mut out = String::from("\x1b[0");
        for flag in [1, 2, 3, 7, 8, 9, 53] {
            if self.one_in(8) {
                write!(out, ";{flag}").unwrap();
            }
        }
        if self.one_in(5) {
            write!(out, ";4:{}", self.of(&UNDERLINES).0).unwrap();
        }
        for (part, seldom) in [(38, 2), (48, 3), (58, 6)] {
            if self.one_in(seldom) {
                write!(out, ";{part};{}", self.color()).unwrap();
            }
        }
        out + "m"
    }

    fn row(&mut self, y: u32) -> String {
        let mut out = format!("\x1b[{};1H\x1b[0m\x1b[2K", y + 1);
        if self.one_in(12) {
            out += "\x1b]133;A\x07";
        }
        for _ in 0..self.below(14) {
            if self.one_in(2) {
                out += &self.style();
            }
            out += self.of(PIECES);
        }
        out + "\x1b[0m"
    }

    fn cursor(&mut self, [columns, rows]: [u32; 2]) -> String {
        let shape = self.between(1, 6);
        let shown = if self.one_in(4) { 'l' } else { 'h' };
        format!("\x1b[{shape} q\x1b[?25{shown}\x1b[{};{}H", self.between(1, rows), self.between(1, columns))
    }

    fn pictures(&mut self, [columns, rows]: [u32; 2]) -> Vec<Shot> {
        let mut shots: Vec<Shot> = (0..self.below(4))
            .map(|i| {
                let size = [self.between(1, 90), self.between(1, 70)];
                // One picture only ever has these pixels.
                let kind = self.below(5);
                let number = i + 1;
                let pixels = [size[0], size[1], kind, number].iter().fold(0, |all, part| all << 8 | u64::from(*part));
                let mut shot = Shot { number, pixels, ..shot(kind, size, [self.below(columns) as i32, self.below(rows) as i32]) };
                shot.layer = *self.of(&[Layer::UnderCells, Layer::UnderText, Layer::OverText]);
                shot.offset = [self.below(8), self.below(16)];
                if self.one_in(3) {
                    let at = size.map(|side| self.below(side));
                    shot.source = Some([at, [self.between(1, size[0] - at[0]), self.between(1, size[1] - at[1])]]);
                }
                match self.below(6) {
                    0 | 1 => {
                        shot.offset = [0, 0];
                        shot.size = Size::Cells([self.between(1, 12), self.between(1, 5)]);
                    }
                    2 => {
                        shot.cell = shot.cell.map(|at| at - 3);
                        shot.size = Size::Pixels([self.between(1, 200), self.between(1, 200)]);
                    }
                    _ => {}
                }
                shot
            })
            .collect();
        shots.sort_by_key(|shot| shot.layer);
        shots
    }

    fn first(&mut self) -> Stage {
        let cells = [self.between(1, 60), self.between(1, 12)];
        let mut text = String::from("\x1b[?7l");
        for y in 0..cells[1] {
            text += &self.row(y);
        }
        let mut stage = Stage::of(text + &self.cursor(cells)).cells(cells[0], cells[1]).scale(*self.of(&[1.0, 1.0, 1.25, 1.5, 2.0])).settings(self.of(SETTINGS));
        stage.spare = [self.below(7), self.below(14)];
        stage.focused = !self.one_in(4);
        stage.bare = self.one_in(8);
        // Pages of npicker's have no pictures.
        if self.one_in(3) && !stage.bare {
            stage.pictures = self.pictures(cells);
        }
        stage
    }

    /// What it was changed in, and that.
    fn change(&mut self, mut stage: Stage) -> (&'static str, Stage) {
        let cells = stage.cells;
        let what = match self.below(13) {
            0..=2 => {
                let row = self.below(cells[1]);
                stage = stage.print(self.row(row) + &self.cursor(cells));
                "a row"
            }
            3 => {
                let by = self.between(1, 3);
                stage = stage.print(format!("\x1b[{};1H{}", cells[1], "\n".repeat(by as usize)));
                "scrolled"
            }
            4 => {
                stage = stage.print(self.cursor(cells));
                "the cursor"
            }
            5 => {
                stage = stage.cells(self.between(1, 60), self.between(1, 12));
                stage.spare = [self.below(7), self.below(14)];
                stage.pane = None;
                "its size"
            }
            6 => {
                stage = stage.scale(*self.of(&[1.0, 1.25, 1.5, 2.0]));
                "its scale"
            }
            7 => {
                stage.focused ^= true;
                "its focus"
            }
            8 => {
                let [red, green, blue] = [self.below(256), self.below(256), self.below(256)];
                let number = self.between(10, 12);
                stage = stage.print(format!("\x1b]{number};rgb:{red:02x}/{green:02x}/{blue:02x}\x1b\\\x1b]4;{};rgb:{blue:02x}/{red:02x}/{green:02x}\x1b\\", self.below(16)));
                "its colors"
            }
            9 if !stage.bare => {
                stage.pictures = self.pictures(cells);
                "its pictures"
            }
            10 => {
                let [y, first] = [self.below(cells[1]) as u16, self.below(cells[0]) as u16];
                let last = self.between(first.into(), cells[0] - 1) as u16;
                if self.one_in(2) {
                    stage.links = vec![LinkCells { y, first, last }];
                    "a link"
                } else {
                    stage = stage.by_hand(move |page| {
                        // It can be smaller by now.
                        if let Some(line) = page.lines.get_mut(usize::from(y)).filter(|_| last < page.columns) {
                            line.selected = Some([first, last]);
                        }
                    });
                    "a selection"
                }
            }
            11 => {
                stage.pane = Some([self.between(1, 60), self.between(1, 12)]);
                "its pane"
            }
            _ => {
                stage.composed = if stage.composed.is_empty() { "にx".into() } else { String::new() };
                "composed text"
            }
        };
        // The mouse is on what is there.
        stage.links.retain(|link| u32::from(link.y) < stage.cells[1] && u32::from(link.last) < stage.cells[0]);
        (what, stage)
    }
}

fn screen(seed: u32) -> Screen {
    let mut dice = Dice::new(seed);
    let mut screen = dice.first().named(format!("random {seed}"));
    for i in 0..dice.below(6) {
        let (what, stage) = dice.change(screen.stages.last().unwrap().1.clone());
        screen.stages.push((format!("{}: {what}", i + 1), stage));
    }
    screen
}

pub(super) fn screens() -> Vec<Screen> {
    let usual = if std::env::var_os("NTERM_SAVE_IMAGES").is_some() { SAVED } else { USUAL };
    let seeds = std::env::var("NTERM_RANDOM").map_or(usual, |seeds| {
        let parts = seeds.split_once("..").and_then(|(first, end)| Some(first.parse().ok()?..end.parse().ok()?));
        parts.expect("NTERM_RANDOM is two numbers with .. between them")
    });
    seeds.map(screen).collect()
}

/// Rows of so many pieces of addresses and paths, and of what is around them.
pub(crate) fn addresses(dice: &mut Dice, pieces: u32) -> String {
    let some = [
        "https://", "http://", "mailto:", "file:", "ssh:", "news:", "example.org", "www", "src", "main.rs", "a", "B9", "_", "/", "/", "/", "/", ".", ".", "..", "./", "../",
        "~/", "$HOME/", "$1", "~", ":", ":80", "[::1]", "(", ")", "(x)", "[y]", "?q=1", "#", "&", "%20", ",", ";", "!", "=", "-", "'", "\"", "<", ">", " ", " ", " ", "  ", "\r\n", "\r\n",
        "\u{4e2d}", "\u{e9}", "e\u{301}", "\u{1f600}", "\t", "|", "\x1b[3C", "\x1b[1m", "\x1b[0m",
    ];
    (0..pieces).map(|_| *dice.of(&some)).collect()
}

//! The pictures of the screens as they are to look: in `saved`, one for each
//! picture of a group, and for `random` no more than a checksum of each. Ghostty's
//! own renderer drew them as nterm does, but for two of those: see `RANDOM`. The last
//! commit that has it to compare with is 4be06d9.
//!
//! When a look is changed on purpose, save those that nterm draws now, and look at
//! what git says has changed:
//!
//! ```text
//! $env:NTERM_SAVE_IMAGES = 1; .\test.ps1 grid::tests::screens; $env:NTERM_SAVE_IMAGES = $null
//! ```
//!
//! A run that saves fails, as it compares nothing.
//!
//! They depend on the software adapter of Windows, which draws them, and on the
//! fonts of the system, for the characters that nterm's own font lacks. `made-on.txt`
//! has the adapter's version and what fonts there were.
use super::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every line is a screen's number and the checksums of its pictures. The fourth and
/// the fifth change of screen 3066 are as nterm draws them. Text is composed there
/// that is wider than the two columns of the page. For the character that hangs over,
/// Ghostty looks up the color behind it past the end of its row, and has that of the
/// next row's first cell.
const RANDOM: &str = "random.txt";
const MADE_ON: &str = "made-on.txt";

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grid/tests/screens/saved")
}

/// Whether what is saved can be compared with what is drawn here at all.
pub(super) fn are_of(fixture: &Fixture) -> bool {
    cfg!(windows) && fixture.gpu.adapter.get_info().device_type == egui_wgpu::wgpu::DeviceType::Cpu
}

/// What the pictures depend on, as it is here.
fn made_on(fixture: &Fixture) -> String {
    let adapter = fixture.gpu.adapter.get_info();
    let own = std::env::var_os("LOCALAPPDATA").map(|local| Path::new(&local).join("Microsoft/Windows/Fonts"));
    let system = std::env::var_os("SystemRoot").map(|system| Path::new(&system).join("Fonts"));
    let mut fonts: Vec<String> = [system, own]
        .into_iter()
        .flatten()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| Some(format!("{} {}", entry.file_name().to_string_lossy(), entry.metadata().ok()?.len())))
        .collect();
    fonts.sort();
    let sum = crc32fast::hash(fonts.join("\n").as_bytes());
    format!("{} {}, {}\n{} fonts, checksum {sum:08x}\n", adapter.name, adapter.driver, std::env::consts::ARCH, fonts.len())
}

/// Why pictures may well differ with nothing wrong in how they are drawn.
pub(super) fn made_elsewhere(fixture: &Fixture) -> Option<String> {
    let [there, here] = [std::fs::read_to_string(folder().join(MADE_ON)).unwrap_or_default().replace('\r', ""), made_on(fixture)];
    let with = |made: &str| made.trim().replace('\n', "; ");
    (there != here).then(|| {
        format!(
            "The saved pictures were made with another adapter or other fonts, so where pictures differ it may be for that, and not for the drawing.\n\
             Saved with: {}\nHere: {}\n\
             To know, save the pictures with the code as it was, and compare with those.",
            with(&there),
            with(&here)
        )
    })
}

/// The saved pictures of a group, which are compared or saved anew.
pub(super) struct Pictures {
    group: &'static str,
    pub(super) saves: bool,
    folder: PathBuf,
    /// Of `random`, by the screen: those there are, or those to save.
    sums: BTreeMap<u32, Vec<u32>>,
    /// Of the screen that is drawn.
    drawn: Vec<u32>,
}

impl Pictures {
    pub(super) fn open(fixture: &Fixture, group: &'static str) -> Self {
        let folder = folder();
        let saves = std::env::var_os("NTERM_SAVE_IMAGES").is_some();
        if saves {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(MADE_ON), made_on(fixture)).unwrap();
            if group != "random" && std::env::var_os("NTERM_SCREENS").is_none() {
                // One that no screen has any more is not to stay.
                let _ = std::fs::remove_dir_all(folder.join(group));
            }
        }
        let sums = if group == "random" && !saves { read(&std::fs::read_to_string(folder.join(RANDOM)).unwrap_or_default()) } else { Default::default() };
        Self { group, saves, folder, sums, drawn: Vec::new() }
    }

    /// What is wrong with the next picture of `screen`.
    pub(super) fn take(&mut self, screen: &Screen, name: &str, stage: &Stage, app: &App, image: &Image) -> Option<String> {
        if self.group == "random" {
            return self.sum(screen, name, image);
        }
        let path = self.folder.join(self.group).join(in_a_path(name)).with_extension("png");
        if self.saves {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            assert!(std::env::var_os("NTERM_SCREENS").is_some() || !path.exists(), "two pictures are called {name}");
            std::fs::write(path, small(image)).unwrap();
            return None;
        }
        match std::fs::read(&path) {
            Ok(bytes) => wrong_with(name, stage, app, [("wanted", &Image::decode(&bytes)), ("actual", image)]),
            Err(_) => {
                write_image(name, "actual", image);
                Some(format!("{name}: there is no saved picture of it"))
            }
        }
    }

    fn sum(&mut self, screen: &Screen, name: &str, image: &Image) -> Option<String> {
        let number: u32 = screen.name.strip_prefix("random ").and_then(|number| number.parse().ok()).expect("the number of a random screen");
        let mut sum = crc32fast::Hasher::new();
        image.size.iter().for_each(|side| sum.update(&side.to_le_bytes()));
        sum.update(&image.rgba);
        let sum = sum.finalize();
        let at = self.drawn.len();
        self.drawn.push(sum);
        let last = self.drawn.len() == screen.stages.len();
        let drawn = if last { std::mem::take(&mut self.drawn) } else { Vec::new() };
        if self.saves {
            if last {
                self.sums.insert(number, drawn);
            }
            return None;
        }
        let saved = self.sums.get(&number);
        if saved.is_some_and(|saved| saved.len() == screen.stages.len() && saved[at] == sum) {
            return None;
        }
        write_image(name, "actual", image);
        Some(format!("{name}: {}", if saved.is_some() { "it is not as saved" } else { "nothing is saved of it" }))
    }

    /// What is wrong once `count` pictures were drawn.
    pub(super) fn close(self, count: usize) -> Option<String> {
        if self.group != "random" {
            let there = std::fs::read_dir(self.folder.join(self.group)).map_or(0, Iterator::count);
            let all = std::env::var_os("NTERM_SCREENS").is_none();
            return (all && there != count).then(|| format!("there are {there} saved pictures of {} for {count}", self.group));
        }
        if self.saves {
            let path = self.folder.join(RANDOM);
            // Others may be drawing other numbers.
            let file = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(&path).unwrap();
            file.lock().unwrap();
            let mut text = String::new();
            std::io::Read::read_to_string(&mut &file, &mut text).unwrap();
            let mut sums = read(&text);
            sums.extend(self.sums);
            let mut text = String::new();
            for (number, sums) in sums {
                write!(text, "{number}").unwrap();
                sums.iter().for_each(|sum| write!(text, " {sum:08x}").unwrap());
                text.push('\n');
            }
            file.set_len(0).unwrap();
            std::io::Seek::rewind(&mut &file).unwrap();
            std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
        }
        None
    }
}

fn read(text: &str) -> BTreeMap<u32, Vec<u32>> {
    let line = |line: &str| {
        let mut parts = line.split(' ');
        Some((parts.next()?.parse().ok()?, parts.map(|sum| u32::from_str_radix(sum, 16).ok()).collect::<Option<_>>()?))
    };
    text.lines().map(|text| line(text).unwrap_or_else(|| panic!("{RANDOM} has {text:?}"))).collect()
}

/// As few bytes as PNG has it in, which is by one filter or another.
fn small(image: &Image) -> Vec<u8> {
    let with = |filter| {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, image.size[0], image.size[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        encoder.set_filter(filter);
        encoder.write_header().unwrap().write_image_data(&image.rgba).unwrap();
        bytes
    };
    [png::Filter::NoFilter, png::Filter::Paeth, png::Filter::Adaptive].map(with).into_iter().min_by_key(Vec::len).unwrap()
}

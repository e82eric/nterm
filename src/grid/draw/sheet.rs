//! What all that draw with one font share: the glyphs of the text they had, and
//! the textures that those are in.
use super::ghostty::Ghostty;
use super::fonts::{Char, Face, Fit, Fonts, Glyph, Mark, Placed, Shaped};
use crate::gpu::cells::{Bound, Part, Textures};
use crate::graphics::Context;
use crate::grid::Library;
use std::cell::RefCell;
use ahash::HashMap;
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, Weak};

/// How many texts are remembered with their glyphs. All are forgotten at once.
const TEXTS: usize = 4096;

/// A font, with what was asked of it before. Drop the last of it on the app's
/// thread.
pub(crate) struct Sheet {
    fonts: Box<dyn Fonts>,
    pub(crate) cell: [u32; 2],
    context: Context,
    known: RwLock<Known>,
    textures: Mutex<Drawn>,
}

#[derive(Default)]
struct Known {
    /// By the face: see `face_of`.
    texts: [HashMap<Box<[Char]>, Arc<[Shaped]>>; 4],
    count: usize,
    /// As Ghostty has it, the first codepoint that a glyph is drawn for decides
    /// how it is fitted for all.
    glyphs: HashMap<(Glyph, u8, u8), Placed>,
    marks: HashMap<(Mark, u8), Placed>,
}

/// The textures on the GPU, and the parts of the font's own that they lack.
#[derive(Default)]
struct Drawn {
    textures: Textures,
    lacks: [Option<Part>; 2],
}

impl Sheet {
    pub(crate) fn new(fonts: Box<dyn Fonts>, context: &Context) -> Self {
        Self { cell: fonts.cell(), fonts, context: context.clone(), known: Default::default(), textures: Default::default() }
    }

    /// Look something up in it. Others can too, but nothing is added while this
    /// is there: keep it no longer than for a row.
    pub(super) fn read(&self) -> Reader<'_> {
        Reader { sheet: self, known: Some(self.known()) }
    }

    fn known(&self) -> RwLockReadGuard<'_, Known> {
        self.known.read().unwrap_or_else(|error| error.into_inner())
    }

    fn learn<T>(&self, add: impl FnOnce(&mut Known) -> T) -> T {
        add(&mut self.known.write().unwrap_or_else(|error| error.into_inner()))
    }

    /// See `Fonts::width`.
    pub(super) fn width(&self, character: char) -> u8 {
        self.fonts.width(character)
    }

    /// Have `bound` be the textures with every glyph that anyone was given.
    pub(crate) fn bind(&self, bound: &mut Bound) {
        let mut drawn = self.textures.lock().unwrap_or_else(|error| error.into_inner());
        let Drawn { textures, lacks } = &mut *drawn;
        for (colored, lacks) in [false, true].into_iter().zip(lacks) {
            if let Some(part) = lacks.take() {
                self.fonts.texture(colored, &mut |side, pixels| textures.put(&self.context, colored, side, pixels, part));
            }
        }
        textures.bound(&self.context, bound);
    }

    /// What the font says of a place, or that there is nothing to draw. It is
    /// asked once.
    fn placed(&self, placed: Result<Placed, String>) -> Placed {
        let placed = placed.unwrap_or_else(|error| {
            crate::error_log::error("pane", "A character cannot be drawn", &error);
            Placed::default()
        });
        if !placed.size.contains(&0) {
            let mut drawn = self.textures.lock().unwrap_or_else(|error| error.into_inner());
            let lacks = &mut drawn.lacks[usize::from(placed.colored)];
            let end = [placed.at[0] + placed.size[0], placed.at[1] + placed.size[1]];
            let [first, last] = lacks.unwrap_or([placed.at, end]);
            *lacks = Some([[0, 1].map(|i| first[i].min(placed.at[i])), [0, 1].map(|i| last[i].max(end[i]))]);
        }
        placed
    }
}

fn face_of(face: Face) -> usize {
    usize::from(face.bold) | usize::from(face.italic) << 1
}

/// See `Sheet::read`. What is not known yet it asks the font for, and lets go of
/// what it reads until it has it.
pub(super) struct Reader<'a> {
    sheet: &'a Sheet,
    known: Option<RwLockReadGuard<'a, Known>>,
}

impl Reader<'_> {
    fn get<T>(&mut self, find: impl Fn(&Known) -> Option<T>, learn: impl FnOnce(&Sheet) -> T) -> T {
        if let Some(found) = self.known.as_deref().and_then(find) {
            return found;
        }
        self.known = None;
        let new = learn(self.sheet);
        self.known = Some(self.sheet.known());
        new
    }

    pub(super) fn shape(&mut self, text: &[Char], face: Face) -> Arc<[Shaped]> {
        let of = face_of(face);
        self.get(
            |known| known.texts[of].get(text).cloned(),
            |sheet| {
                let shaped: Arc<[Shaped]> = match sheet.fonts.shape(text, face) {
                    Ok(shaped) => shaped.into(),
                    Err(error) => {
                        crate::error_log::error("pane", "Text cannot be drawn", &error);
                        Arc::new([])
                    }
                };
                sheet.learn(|known| {
                    if known.count == TEXTS {
                        known.texts.iter_mut().for_each(HashMap::clear);
                        known.count = 0;
                    }
                    known.count += 1;
                    known.texts[of].insert(text.into(), shaped.clone());
                });
                shaped
            },
        )
    }

    pub(super) fn place(&mut self, glyph: Glyph, fit: Fit) -> Placed {
        let key = (glyph, fit.cells, fit.room);
        self.get(
            |known| known.glyphs.get(&key).copied(),
            |sheet| {
                let placed = sheet.placed(sheet.fonts.place(glyph, fit));
                sheet.learn(|known| known.glyphs.insert(key, placed));
                placed
            },
        )
    }

    pub(super) fn mark(&mut self, mark: Mark, cells: u8) -> Placed {
        self.get(
            |known| known.marks.get(&(mark, cells)).copied(),
            |sheet| {
                let placed = sheet.placed(sheet.fonts.mark(mark, cells));
                sheet.learn(|known| known.marks.insert((mark, cells), placed));
                placed
            },
        )
    }

    pub(super) fn find(&mut self, character: char) -> Option<Glyph> {
        self.known = None;
        self.sheet.fonts.find(character)
    }
}

/// The sheets of an app that something draws with, one for each scale and each
/// `Library::settings` that its font is of. It is the app's thread's.
#[derive(Default)]
pub(crate) struct Sheets(RefCell<Vec<((u64, f32), Weak<Sheet>)>>);

impl Sheets {
    /// The one with the font that there is now, at `scale` pixels to a point.
    pub(super) fn at(&self, library: &dyn Library, context: &Context, scale: f32) -> Result<Arc<Sheet>, String> {
        let settings = library.settings();
        let mut sheets = self.0.borrow_mut();
        sheets.retain(|(_, sheet)| sheet.strong_count() > 0);
        if let Some(sheet) = sheets.iter().find(|(of, _)| *of == (settings, scale)).and_then(|(_, sheet)| sheet.upgrade()) {
            return Ok(sheet);
        }
        let sheet = Arc::new(Sheet::new(Box::new(Ghostty::open(library.app(), scale.into())?), context));
        sheets.push(((settings, scale), Arc::downgrade(&sheet)));
        Ok(sheet)
    }

    /// Have all that ask draw with `sheet`, for as long as it is there.
    #[cfg(test)]
    pub(crate) fn put(&self, library: &dyn Library, scale: f32, sheet: &Arc<Sheet>) {
        self.0.borrow_mut().push(((library.settings(), scale), Arc::downgrade(sheet)));
    }
}

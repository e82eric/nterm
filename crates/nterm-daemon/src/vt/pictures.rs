//! The pictures of a terminal: where it shows them, and their pixels.
use super::{DATA_KITTY_GRAPHICS, DATA_TOTAL_ROWS, Raw, Terminal, Text, ghostty_terminal_get};
use nterm_session::lines::pictures::{Layer, Pictures, Placed};
use std::ffi::c_void;
use std::time::{Duration, Instant};

const GRAPHICS_GENERATION: i32 = 2;

const IMAGE_WIDTH: i32 = 3;
const IMAGE_HEIGHT: i32 = 4;
const IMAGE_FORMAT: i32 = 5;
const IMAGE_PIXELS: i32 = 7;
const IMAGE_GENERATION: i32 = 9;

const STATE_IMAGE_ITERATOR: i32 = 22;
const STATE_OVERSCAN: i32 = 20;
const STATE_OPT_OVERSCAN: i32 = 2;

const PLACED_IMAGE: i32 = 2;
const PLACED_GENERATION: i32 = 3;
const PLACED_LAYER: i32 = 4;
const PLACED_Z: i32 = 5;
/// The column, the row, and after the size in cells the offset, the size and
/// the source, each across and then down.
const PLACED_COLUMN: i32 = 6;
const PLACED_ROW: i32 = 7;
const PLACED_OFFSET: i32 = 10;
const PLACED_SIZE: i32 = 12;
const PLACED_SOURCE: i32 = 14;
const PLACED_SOURCE_SIZE: i32 = 16;

const SCROLL_BOTTOM: i32 = 1;
const SCROLL_ROW: i32 = 3;

/// How many rows of a history are looked at at a time.
const STEP: u16 = 4096;

/// GhosttyRenderStateOverscan.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Overscan {
    above: u16,
    below: u16,
}

/// GhosttyTerminalScrollViewport.
#[repr(C)]
struct Scroll {
    tag: i32,
    value: [u64; 2],
}

unsafe extern "C" {
    fn ghostty_kitty_graphics_get(graphics: *mut c_void, data: i32, out: *mut c_void) -> i32;
    fn ghostty_kitty_graphics_image(graphics: *mut c_void, id: u32) -> *const c_void;
    fn ghostty_kitty_graphics_image_get(image: *const c_void, data: i32, out: *mut c_void) -> i32;
    fn ghostty_kitty_graphics_animation_tick(graphics: *mut c_void, now_ms: u64, next_ms: *mut u64) -> i32;
    fn ghostty_render_state_new(allocator: *const c_void, state: *mut *mut c_void) -> i32;
    fn ghostty_render_state_free(state: *mut c_void);
    fn ghostty_render_state_update(state: *mut c_void, terminal: Raw) -> i32;
    fn ghostty_render_state_get(state: *mut c_void, data: i32, out: *mut c_void) -> i32;
    fn ghostty_render_state_set(state: *mut c_void, option: i32, value: *const c_void) -> i32;
    fn ghostty_render_state_image_iterator_new(allocator: *const c_void, iterator: *mut *mut c_void) -> i32;
    fn ghostty_render_state_image_iterator_free(iterator: *mut c_void);
    fn ghostty_render_state_image_iterator_next(iterator: *mut c_void) -> bool;
    fn ghostty_render_state_image_get(iterator: *mut c_void, data: i32, out: *mut c_void) -> i32;
    fn ghostty_terminal_scroll_viewport(terminal: Raw, behavior: Scroll) -> i32;
}

/// The pixels of a picture as a program gave them, row by row from the top left,
/// eight bits a channel.
pub struct Pixels {
    pub size: [u32; 2],
    pub color: png::ColorType,
    pub bytes: Vec<u8>,
}

/// What finds the places of a terminal's pictures.
struct Finder {
    state: *mut c_void,
    iterator: *mut c_void,
}

impl Finder {
    /// None if the library has no memory for it.
    fn new() -> Option<Self> {
        let mut finder = Self { state: std::ptr::null_mut(), iterator: std::ptr::null_mut() };
        let made = unsafe {
            ghostty_render_state_new(std::ptr::null(), &mut finder.state) == 0
                && ghostty_render_state_image_iterator_new(std::ptr::null(), &mut finder.iterator) == 0
        };
        made.then_some(finder)
    }

    /// The pictures in the rows that are in view, and below them as far as was
    /// asked for, with the `z` that they are drawn by.
    fn find(&mut self, raw: Raw) -> Vec<(i32, Placed)> {
        let mut found = Vec::new();
        unsafe {
            if ghostty_render_state_update(self.state, raw) != 0
                || ghostty_render_state_get(self.state, STATE_IMAGE_ITERATOR, (&raw mut self.iterator).cast()) != 0
            {
                return found;
            }
            while ghostty_render_state_image_iterator_next(self.iterator) {
                let pair = |first: i32| [self.value::<u32>(first), self.value(first + 1)];
                let layer = match self.value::<i32>(PLACED_LAYER) {
                    0 => Layer::UnderCells,
                    1 => Layer::UnderText,
                    _ => Layer::OverText,
                };
                let placed = Placed {
                    image: self.value(PLACED_IMAGE),
                    pixels: self.value(PLACED_GENERATION),
                    cell: [self.value(PLACED_COLUMN), self.value(PLACED_ROW)],
                    offset: pair(PLACED_OFFSET),
                    size: pair(PLACED_SIZE),
                    source: [pair(PLACED_SOURCE), pair(PLACED_SOURCE_SIZE)],
                    layer,
                };
                found.push((self.value(PLACED_Z), placed));
            }
        }
        found
    }

    unsafe fn value<T: Default>(&self, data: i32) -> T {
        let mut value = T::default();
        let result = unsafe { ghostty_render_state_image_get(self.iterator, data, (&raw mut value).cast()) };
        assert_eq!(result, 0, "ghostty_render_state_image_get failed");
        value
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        unsafe {
            ghostty_render_state_image_iterator_free(self.iterator);
            ghostty_render_state_free(self.state);
        }
    }
}

/// In the order that a terminal draws them.
fn in_order(cell: [u32; 2], mut found: Vec<(i32, Placed)>) -> Pictures {
    found.sort_by_key(|(z, placed)| (placed.layer, *z, placed.image));
    Pictures { cell, placed: found.into_iter().map(|(_, placed)| placed).collect() }
}

/// Where its pictures are. None if a program never gave it one, since its screen
/// was last another.
fn graphics(raw: Raw) -> Option<*mut c_void> {
    let mut graphics: *mut c_void = std::ptr::null_mut();
    let mut generation = 0u64;
    let there = unsafe {
        ghostty_terminal_get(raw, DATA_KITTY_GRAPHICS, (&raw mut graphics).cast()) == 0
            && ghostty_kitty_graphics_get(graphics, GRAPHICS_GENERATION, (&raw mut generation).cast()) == 0
    };
    (there && generation != 0).then_some(graphics)
}

/// The pictures that it shows, whose cells are of `cell` pixels.
pub(super) fn shown(raw: Raw, cell: [u32; 2]) -> Pictures {
    let found = graphics(raw).and_then(|_| Finder::new()).map(|mut finder| finder.find(raw));
    in_order(cell, found.unwrap_or_default())
}

impl Terminal {
    /// The pictures of its history and its screen, whose rows are counted from
    /// the first of the history.
    pub(super) fn all_pictures(&mut self) -> Pictures {
        let raw = self.raw;
        let mut found: Vec<(i32, Placed)> = Vec::new();
        if let Some(mut finder) = graphics(raw).and_then(|_| Finder::new()) {
            let height = usize::from(self.grid().1);
            let mut total = 0usize;
            unsafe { ghostty_terminal_get(raw, DATA_TOTAL_ROWS, (&raw mut total).cast()) };
            let mut top = 0;
            loop {
                let last = total.saturating_sub(height);
                let scroll = Scroll { tag: SCROLL_ROW, value: [top.min(last) as u64, 0] };
                let overscan = Overscan { above: 0, below: STEP };
                let mut has = Overscan::default();
                let seen = unsafe {
                    ghostty_terminal_scroll_viewport(raw, scroll);
                    ghostty_render_state_set(finder.state, STATE_OPT_OVERSCAN, (&raw const overscan).cast());
                    let seen = finder.find(raw);
                    ghostty_render_state_get(finder.state, STATE_OVERSCAN, (&raw mut has).cast());
                    seen
                };
                for (z, mut placed) in seen {
                    placed.cell[1] += top.min(last) as i32;
                    // One that begins in the rows before was among those.
                    if !found.iter().any(|(of, other)| (*of, other) == (z, &placed)) {
                        found.push((z, placed));
                    }
                }
                top += height + usize::from(has.below);
                if top >= total {
                    break;
                }
            }
            unsafe { ghostty_terminal_scroll_viewport(raw, Scroll { tag: SCROLL_BOTTOM, value: [0; 2] }) };
        }
        in_order([self.hooks.size.cell_width, self.hooks.size.cell_height], found)
    }

    /// Which pixels picture `image` has now, if it is there.
    pub fn picture(&self, image: u32) -> Option<u64> {
        self.image(image).map(|image| image_value(image, IMAGE_GENERATION))
    }

    fn image(&self, image: u32) -> Option<*const c_void> {
        let image = unsafe { ghostty_kitty_graphics_image(graphics(self.raw)?, image) };
        (!image.is_null()).then_some(image)
    }

    /// The pixels that picture `image` has now. None if it has none yet.
    pub fn pixels(&self, image: u32) -> Option<Pixels> {
        let image = self.image(image)?;
        let mut pixels = Text { ptr: std::ptr::null(), len: 0 };
        if unsafe { ghostty_kitty_graphics_image_get(image, IMAGE_PIXELS, (&raw mut pixels).cast()) } != 0 {
            return None;
        }
        let color = match image_value::<i32>(image, IMAGE_FORMAT) {
            0 => png::ColorType::Rgb,
            1 => png::ColorType::Rgba,
            3 => png::ColorType::GrayscaleAlpha,
            _ => png::ColorType::Grayscale,
        };
        let bytes = unsafe { std::slice::from_raw_parts(pixels.ptr, pixels.len) }.to_vec();
        Some(Pixels { size: [image_value(image, IMAGE_WIDTH), image_value(image, IMAGE_HEIGHT)], color, bytes })
    }

    /// Have pictures that move show what is due by now. When there is more, if
    /// any moves.
    pub fn animate(&mut self) -> Option<Instant> {
        // Nothing of a screen that its program holds is to change.
        let graphics = graphics(self.raw).filter(|_| self.hooks.held.is_none())?;
        let generation = || {
            let mut generation = 0u64;
            unsafe { ghostty_kitty_graphics_get(graphics, GRAPHICS_GENERATION, (&raw mut generation).cast()) };
            generation
        };
        let (before, mut next) = (generation(), 0);
        let result = unsafe { ghostty_kitty_graphics_animation_tick(graphics, self.began.elapsed().as_millis() as u64, &mut next) };
        self.turn += u64::from(generation() != before);
        (result == 0).then(|| self.began + Duration::from_millis(next))
    }
}

fn image_value<T: Default>(image: *const c_void, data: i32) -> T {
    let mut value = T::default();
    let result = unsafe { ghostty_kitty_graphics_image_get(image, data, (&raw mut value).cast()) };
    assert_eq!(result, 0, "ghostty_kitty_graphics_image_get failed");
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::tests::{base64, size};
    use nterm_session::protocol::TerminalSettings;

    /// One that keeps pictures.
    fn terminal(cols: u16, rows: u16) -> Terminal {
        let settings = TerminalSettings { image_storage_limit: Some(1 << 24), scrollback_bytes: Some(1 << 26), ..Default::default() };
        Terminal::new(size(cols, rows), &settings).unwrap()
    }

    /// A program shows a picture of `width` by `height` RGB pixels.
    fn show(terminal: &mut Terminal, keys: &str, width: u32, height: u32, value: u8) {
        let data = base64(&vec![value; (width * height * 3) as usize]);
        let _ = terminal.feed(format!("\x1b_Ga=T,q=2,f=24,s={width},v={height},{keys};{data}\x1b\\").as_bytes());
    }

    #[test]
    fn a_terminal_says_where_its_pictures_are() {
        let mut terminal = terminal(80, 24);
        let pictures = |terminal: &mut Terminal| terminal.read().unwrap().screen().pictures;
        assert_eq!(pictures(&mut terminal), Pictures { cell: [9, 18], placed: Vec::new() });
        let _ = terminal.feed(b"\x1b[3;5H");
        show(&mut terminal, "i=7,z=2,C=1,X=3,Y=4", 30, 50, 9);
        show(&mut terminal, "i=9,z=-1,C=1,c=4,r=2,x=1,y=2,w=6,h=5", 10, 10, 8);
        let [under, over] = pictures(&mut terminal).placed.try_into().unwrap();
        // The lower one comes first, whichever was made first.
        assert_eq!((under.image, under.layer, under.size, under.source), (9, Layer::UnderText, [36, 36], [[1, 2], [6, 5]]));
        assert_eq!((over.image, over.layer, over.size, over.source), (7, Layer::OverText, [30, 50], [[0, 0], [30, 50]]));
        assert_eq!((over.cell, over.offset), ([4, 2], [3, 4]));
        assert_eq!(terminal.picture(7), Some(over.pixels));
        let pixels = terminal.pixels(7).unwrap();
        assert_eq!((pixels.size, pixels.color, pixels.bytes), ([30, 50], png::ColorType::Rgb, vec![9; 30 * 50 * 3]));

        // Partly off the top, and then in the history alone.
        let _ = terminal.feed(b"\x1b[24;1H\n\n\n\n");
        assert_eq!(pictures(&mut terminal).placed.iter().map(|placed| placed.cell[1]).collect::<Vec<_>>(), [-2]);
        let _ = terminal.feed(b"\n\n\n");
        assert!(pictures(&mut terminal).placed.is_empty());
        assert_eq!(terminal.picture(7), Some(over.pixels));
        // Others of the same number, and none.
        show(&mut terminal, "i=7,C=1", 1, 1, 0);
        assert!(terminal.picture(7).is_some_and(|now| now != over.pixels));
        let _ = terminal.feed(b"\x1b_Ga=d,d=A\x1b\\\x1b_Ga=d,d=I,i=7\x1b\\");
        assert_eq!(terminal.picture(7), None);
    }

    /// Not run with the rest: how long a pane waits while its history is asked
    /// for its pictures.
    #[test]
    #[ignore = "it measures"]
    fn time_of_all_the_pictures_of_a_history() {
        for (lines, pictures) in [(100_000, 0), (100_000, 1), (100_000, 100), (100_000, 2000)] {
            let settings = TerminalSettings { image_storage_limit: Some(1 << 28), scrollback_bytes: Some(1 << 30), ..Default::default() };
            let mut terminal = Terminal::new(size(160, 45), &settings).unwrap();
            for line in 0..lines {
                if pictures > 0 && line % (lines / pictures) == 0 {
                    show(&mut terminal, &format!("i={}", line * pictures / lines + 1), 20, 40, 1);
                }
                let _ = terminal.feed(b"some words of a line that is about as long as most of them are\r\n");
            }
            let began = Instant::now();
            let found = terminal.all_pictures().placed.len();
            let all = began.elapsed();
            let began = Instant::now();
            let bytes = terminal.history().1.len();
            println!("{lines} lines, {found} pictures: {all:?} of {:?} for all of the history, {bytes} bytes", began.elapsed());
        }
    }

    /// Also those far up, and those that a program shows with characters.
    #[test]
    fn a_history_has_all_its_pictures() {
        let mut terminal = terminal(20, 10);
        let _ = terminal.feed(b"\n\n\n");
        show(&mut terminal, "i=1,C=1", 10, 30, 1);
        let _ = terminal.feed(&b"line\r\n".repeat(5000));
        show(&mut terminal, "i=2,U=1,c=2,r=1", 20, 20, 2);
        let _ = terminal.feed("\x1b[38;5;2m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\x1b[m\r\n".as_bytes());
        let _ = terminal.feed(&b"line\r\n".repeat(5000));
        show(&mut terminal, "i=3,C=1", 10, 20, 3);
        let (all, bytes) = terminal.history();
        assert_eq!(nterm_session::lines::decode_history(&bytes).unwrap().1, all);
        let at: Vec<_> = all.placed.iter().map(|placed| (placed.image, placed.cell)).collect();
        assert_eq!(at, [(2, [0, 5003]), (1, [0, 3]), (3, [0, 10004])]);
        // It shows what it did.
        let shown = terminal.read().unwrap().screen().pictures.placed;
        assert_eq!(shown.iter().map(|placed| placed.image).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_picture_that_moves_has_other_pixels_once_it_is_time() {
        let mut terminal = terminal(20, 10);
        assert_eq!(terminal.animate(), None);
        show(&mut terminal, "i=1,C=1", 2, 2, 1);
        assert_eq!(terminal.animate(), None);
        let frame = base64(&[2; 12]);
        let _ = terminal.feed(format!("\x1b_Ga=f,q=2,i=1,f=24,s=2,v=2,z=20;{frame}\x1b\\\x1b_Ga=a,i=1,r=1,z=20\x1b\\\x1b_Ga=a,i=1,s=3\x1b\\").as_bytes());
        let mut seen = Vec::new();
        for _ in 0..6 {
            let turn = terminal.turn();
            let next = terminal.animate().expect("it moves");
            let pixels = terminal.read().unwrap().screen().pictures.placed[0].pixels;
            if seen.last().is_some_and(|(last, _)| *last != pixels) {
                assert_ne!(terminal.turn(), turn);
            }
            seen.push((pixels, terminal.pixels(1).unwrap().bytes[0]));
            std::thread::sleep(next.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        }
        assert!(seen.iter().any(|(_, value)| *value == 1) && seen.iter().any(|(_, value)| *value == 2), "{seen:?}");
        // None moves on a screen that its program holds.
        let _ = terminal.feed(b"\x1b[?2026h");
        assert_eq!(terminal.animate(), None);
    }
}

//! A headless ghostty terminal: libghostty-vt behind a safe face.
//!
//! This is the daemon's copy of a pane. It parses everything the shell
//! writes, holds the history, and is the terminal the program talks to: every
//! reply to a query comes from here, whether or not a UI is attached.

mod pictures;
mod pointer;
pub use pictures::Pixels;

use nterm_session::input::{Action, Input, Key, Mods};
use nterm_session::lines::{
    self, Page,
    native::Taken,
    pictures::Pictures,
    screen::{Modes, Screen},
};
use nterm_session::protocol::{AtCursor, CursorStyle, Identity, Size, TerminalSettings};
use std::ffi::c_void;
use std::time::Instant;

#[repr(C)]
struct Opaque(c_void);
type Raw = *mut Opaque;

#[repr(C)]
#[derive(Clone, Copy)]
struct Writer {
    write: extern "C" fn(*mut c_void, *const u8, usize) -> bool,
    userdata: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SizeReport {
    rows: u16,
    columns: u16,
    cell_width: u32,
    cell_height: u32,
}

#[repr(C)]
struct ModeConfig {
    mode: u16,
    value: bool,
}

/// Borrowed bytes the library reads before the callback's caller returns.
#[repr(C)]
struct Text {
    ptr: *const u8,
    len: usize,
}

#[repr(C)]
struct DeviceAttributes {
    conformance: u16,
    features: [u16; 64],
    features_len: usize,
    secondary: [u16; 3],
    unit_id: u32,
}

const OPT_USERDATA: i32 = 1;
const OPT_WRITE_PTY: i32 = 2;
const OPT_ENQUIRY: i32 = 4;
const OPT_TITLE_CHANGED: i32 = 6;
const OPT_XTVERSION: i32 = 5;
const OPT_SIZE: i32 = 7;
const OPT_COLOR_SCHEME: i32 = 8;
const OPT_DEVICE_ATTRIBUTES: i32 = 9;
const OPT_COLOR_FOREGROUND: i32 = 12;
const OPT_COLOR_BACKGROUND: i32 = 13;
const OPT_COLOR_CURSOR: i32 = 14;
const OPT_COLOR_PALETTE: i32 = 15;
const OPT_KITTY_IMAGE_STORAGE_LIMIT: i32 = 16;
const OPT_DEFAULT_CURSOR_STYLE: i32 = 23;
const OPT_DEFAULT_CURSOR_BLINK: i32 = 24;
const OPT_PWD_CHANGED: i32 = 26;
const OPT_CLIPBOARD_WRITE: i32 = 27;
const OPT_SCROLLBACK_MAX_BYTES: i32 = 28;
const OPT_SCROLLBACK_MAX_LINES: i32 = 29;
const OPT_CONTINUATION_MAX_BYTES: i32 = 32;
const OPT_MODE_DEFAULT: i32 = 34;
const OPT_MODE: i32 = 35;
const OPT_RESIZE_PULL_SCROLLBACK: i32 = 41;
const OPT_RENDER_HOLD: i32 = 42;

const DATA_COLS: i32 = 1;
const DATA_ROWS: i32 = 2;
const DATA_CURSOR_X: i32 = 3;
const DATA_CURSOR_Y: i32 = 4;
const DATA_CURSOR_PENDING_WRAP: i32 = 5;
const DATA_ACTIVE_SCREEN: i32 = 6;
const DATA_MOUSE_TRACKING: i32 = 11;
const DATA_TITLE: i32 = 12;
const DATA_PWD: i32 = 13;
const DATA_TOTAL_ROWS: i32 = 14;
const DATA_KITTY_GRAPHICS: i32 = 30;

const FORMATTER_OPT_UNWRAP: i32 = 2;
const FORMATTER_OPT_TRIM: i32 = 3;
const FORMATTER_OPT_SELECTION: i32 = 4;
const POINT_ACTIVE: i32 = 0;
const POINT_SCREEN: i32 = 2;
const CELL_DATA_WIDE: i32 = 3;
const CELL_DATA_HAS_TEXT: i32 = 4;
const CELL_WIDE_SPACER_TAIL: i32 = 2;

/// GhosttyPointCoordinate.
#[repr(C)]
#[derive(Clone, Copy)]
struct Coordinate {
    x: u16,
    y: u32,
}

/// GhosttyPointValue.
#[repr(C)]
#[derive(Clone, Copy)]
union PointValue {
    coordinate: Coordinate,
    padding: [u64; 2],
}

/// GhosttyPoint: a cell, counted from the top of the active area or of the
/// history.
#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    tag: i32,
    value: PointValue,
}

/// GhosttyGridRef: where the library keeps a cell, until the terminal next
/// changes.
#[repr(C)]
#[derive(Clone, Copy)]
struct GridRef {
    node: *mut c_void,
    x: u16,
    y: u16,
}

/// GhosttySelection: the cells from `start` to `end`, both included.
#[repr(C)]
struct Selection {
    start: GridRef,
    end: GridRef,
    rectangle: bool,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Point>() == 24);
    assert!(size_of::<GridRef>() == 16);
    assert!(size_of::<Selection>() == 40);
};

const DECODER_OPT_MAX_CONTINUATION_BYTES: i32 = 1;
const DECODER_OPT_RETAIN_CONTINUATION: i32 = 2;

/// GhosttyClipboardWrite.
#[repr(C)]
struct ClipboardWrite {
    location: i32,
    contents: *const [Text; 2],
    contents_len: usize,
    name: Text,
    granted: bool,
    can_remember: bool,
    ctx: *const c_void,
    reply: extern "C" fn(*const ClipboardWrite, *const ClipboardWriteReply),
}

/// GhosttyClipboardWriteReply.
#[repr(C)]
struct ClipboardWriteReply {
    size: usize,
    result: i32,
    remember: bool,
}

const CLIPBOARD_STANDARD: i32 = 0;
const CLIPBOARD_WRITE_SUCCESS: i32 = 0;
const CLIPBOARD_WRITE_UNSUPPORTED: i32 = 2;

/// DEC private mode 2027; DEC modes carry no flag bit.
const MODE_GRAPHEME_CLUSTER: u16 = 2027;
const MODE_FOCUS_EVENT: u16 = 1004;
const MODE_BRACKETED_PASTE: u16 = 2004;
const MODE_SYNCHRONIZED_OUTPUT: u16 = 2026;
const DATA_MODE: i32 = 37;

/// Unfinished escape sequences up to this size travel in a snapshot.
const CONTINUATION_MAX: usize = 1 << 20;

const ENVELOPE_LEN: usize = 10;
const RECORD_HEADER_LEN: usize = 10;
const RECORD_READY: u16 = 5;
const RECORD_KITTY_IMAGE_PAYLOAD: u16 = 9;

unsafe extern "C" {
    fn ghostty_terminal_new(
        allocator: *const c_void,
        terminal: *mut Raw,
        cols: u16,
        rows: u16,
    ) -> i32;
    fn ghostty_terminal_free(terminal: Raw);
    fn ghostty_terminal_set(terminal: Raw, option: i32, value: *const c_void) -> i32;
    fn ghostty_terminal_get(terminal: Raw, data: i32, out: *mut c_void) -> i32;
    fn ghostty_terminal_vt_write(terminal: Raw, data: *const u8, len: usize);
    fn ghostty_terminal_resize(
        terminal: Raw,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> i32;
    fn ghostty_terminal_rows(terminal: Raw) -> *const lines::native::Rows;
    fn ghostty_terminal_screen_rows(terminal: Raw, first: u64, count: u16) -> *const lines::native::Rows;
    fn ghostty_rows_free(rows: *const lines::native::Rows);
    fn ghostty_snapshot_encode(terminal: Raw, writer: Writer) -> i32;
    fn ghostty_snapshot_decoder_new_buf(
        allocator: *const c_void,
        decoder: *mut *mut c_void,
        ptr: *const u8,
        len: usize,
    ) -> i32;
    fn ghostty_snapshot_decoder_set(decoder: *mut c_void, option: i32, value: *const c_void)
    -> i32;
    fn ghostty_snapshot_decoder_ready(decoder: *mut c_void, terminal: *mut Raw) -> i32;
    fn ghostty_snapshot_decoder_free(decoder: *mut c_void);
    fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        formatter: *mut *mut c_void,
        terminal: Raw,
    ) -> i32;
    fn ghostty_formatter_set(formatter: *mut c_void, option: i32, value: *const c_void) -> i32;
    fn ghostty_formatter_format(formatter: *mut c_void, writer: Writer) -> i32;
    fn ghostty_terminal_grid_ref(terminal: Raw, point: Point, out: *mut GridRef) -> i32;
    fn ghostty_grid_ref_cell(grid_ref: *const GridRef, out: *mut u64) -> i32;
    fn ghostty_cell_get(cell: u64, data: i32, out: *mut c_void) -> i32;
    fn ghostty_formatter_free(formatter: *mut c_void);
    fn ghostty_sys_set(option: i32, value: *const c_void) -> i32;
    fn ghostty_build_info(data: i32, out: *mut c_void) -> i32;
    fn ghostty_alloc(allocator: *const c_void, len: usize) -> *mut u8;
    fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);
    fn ghostty_key_encoder_new(allocator: *const c_void, encoder: *mut *mut c_void) -> i32;
    fn ghostty_key_encoder_free(encoder: *mut c_void);
    fn ghostty_key_encoder_set_from_terminal(encoder: *mut c_void, terminal: Raw) -> i32;
    fn ghostty_key_encoder_encode(
        encoder: *mut c_void,
        event: *mut c_void,
        buf: *mut u8,
        len: usize,
        written: *mut usize,
    ) -> i32;
    fn ghostty_key_event_new(allocator: *const c_void, event: *mut *mut c_void) -> i32;
    fn ghostty_key_event_free(event: *mut c_void);
    fn ghostty_key_event_set_action(event: *mut c_void, action: i32) -> i32;
    fn ghostty_key_event_set_key(event: *mut c_void, key: i32) -> i32;
    fn ghostty_key_event_set_mods(event: *mut c_void, mods: u16) -> i32;
    fn ghostty_key_event_set_consumed_mods(event: *mut c_void, mods: u16) -> i32;
    fn ghostty_key_event_set_unshifted_codepoint(event: *mut c_void, codepoint: u32) -> i32;
    fn ghostty_key_event_set_utf8(event: *mut c_void, utf8: Text) -> i32;
    fn ghostty_paste_encode(
        data: *mut u8,
        len: usize,
        bracketed: bool,
        buf: *mut u8,
        buf_len: usize,
        written: *mut usize,
    ) -> i32;
    fn ghostty_focus_encode(event: i32, buf: *mut u8, len: usize, written: *mut usize) -> i32;
    fn ghostty_terminal_focus(terminal: Raw, focused: bool);
}

const OUT_OF_SPACE: i32 = -3;

const KEY_BACKSPACE: i32 = 53;
const KEY_ENTER: i32 = 58;
const KEY_DELETE: i32 = 68;
const KEY_ESCAPE: i32 = 120;
const MODS_SHIFT: u16 = 1 << 0;
const MODS_CTRL: u16 = 1 << 1;
const MODS_ALT: u16 = 1 << 2;

fn bits(mods: Mods) -> u16 {
    [(mods.shift, MODS_SHIFT), (mods.ctrl, MODS_CTRL), (mods.alt, MODS_ALT)]
        .iter()
        .fold(0, |bits, (held, bit)| if *held { bits | bit } else { bits })
}

const SYS_OPT_DECODE_PNG: i32 = 2;
const BUILD_INFO_SNAPSHOT_VERSION: i32 = 20;

/// The version of the snapshot format this build's library writes: the
/// number after the magic at the start of every snapshot. A UI can use the
/// daemon's snapshots when its own library's is the same.
pub fn snapshot_version() -> u16 {
    let mut version = 0u16;
    let result =
        unsafe { ghostty_build_info(BUILD_INFO_SNAPSHOT_VERSION, (&raw mut version).cast()) };
    assert_eq!(result, 0, "ghostty_build_info failed");
    version
}

/// GhosttySysImage: 8-bit RGBA, row by row from the top left.
#[repr(C)]
struct Image {
    width: u32,
    height: u32,
    data: *mut u8,
    data_len: usize,
}

/// Give the library what it leaves to its host, before it is first used:
/// it decodes no PNG itself, and refuses the pictures a program sends as
/// one. The UI's terminal takes them, so without this a picture would be on
/// the UI's screen and not on this one, and would go when the UI is sent
/// this screen, as it is after a resize.
fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // Whoever is first sets it while the others wait: the library is not
    // to be given it while a thread is using it.
    ONCE.call_once(|| unsafe {
        ghostty_sys_set(SYS_OPT_DECODE_PNG, decode_png as *const c_void);
    });
}

extern "C" fn decode_png(
    _: *mut c_void,
    allocator: *const c_void,
    data: *const u8,
    len: usize,
    out: *mut Image,
) -> bool {
    let png = unsafe { std::slice::from_raw_parts(data, len) };
    // A PNG is whatever a program wrote. One that makes the decoder panic
    // is refused; it does not end the daemon and every shell with it.
    match std::panic::catch_unwind(|| pixels(png, allocator)) {
        Ok(Some(image)) => {
            unsafe { *out = image };
            true
        }
        _ => false,
    }
}

/// `png` as the pixels the library keeps, in memory of its `allocator`.
fn pixels(png: &[u8], allocator: *const c_void) -> Option<Image> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    // Eight bits a channel, with a palette or a transparent colour made
    // into channels.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    let count = (width as usize).checked_mul(height as usize)?;
    let len = count.checked_mul(4)?;
    // Before anything is decoded: the allocator is what limits how much one
    // picture may take, and it refuses one that is too large.
    let data = unsafe { ghostty_alloc(allocator, len) };
    if data.is_null() {
        return None;
    }
    let filled = (|| {
        let size = reader.output_buffer_size()?;
        let mut decoded = Vec::new();
        decoded.try_reserve_exact(size).ok()?;
        decoded.resize(size, 0);
        let frame = reader.next_frame(&mut decoded).ok()?;
        let channels = match frame.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return None,
        };
        let decoded = decoded.get(..count.checked_mul(channels)?)?;
        for (index, pixel) in decoded.chunks_exact(channels).enumerate() {
            let rgba = match *pixel {
                [grey] => [grey, grey, grey, 255],
                [grey, alpha] => [grey, grey, grey, alpha],
                [red, green, blue] => [red, green, blue, 255],
                [red, green, blue, alpha] => [red, green, blue, alpha],
                _ => return None,
            };
            // The memory is not yet anything, so it is written, not read.
            unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr(), data.add(index * 4), 4) };
        }
        Some(())
    })();
    if filled.is_none() {
        unsafe { ghostty_free(allocator, data, len) };
        return None;
    }
    Some(Image { width, height, data, data_len: len })
}

/// What the library's callbacks read and write. Boxed so its address holds
/// while the terminal moves.
#[derive(Default)]
struct Hooks {
    /// Bytes the terminal wants written to the shell.
    replies: Vec<u8>,
    size: SizeReport,
    dark: Option<bool>,
    /// Unset, the library answers as itself.
    identity: Option<Identity>,
    /// The program holds its screen: since when, and what it left on it.
    held: Option<(Instant, Option<Shown>)>,
    /// How often it began to.
    holds: u64,
    /// Whether what it leaves is to be read.
    watched: bool,
    /// The shell has given another title or folder.
    renamed: bool,
    /// What its program last wrote to the clipboard.
    clipboard: Option<String>,
}

/// What a terminal shows, read and not yet made into a screen.
pub struct Shown {
    rows: Taken,
    pictures: Pictures,
    modes: Modes,
}

impl Shown {
    fn read(raw: Raw, size: &SizeReport) -> Option<Self> {
        let rows = unsafe { Taken::new(ghostty_terminal_rows(raw), ghostty_rows_free) }?;
        let mut mouse = false;
        unsafe { ghostty_terminal_get(raw, DATA_MOUSE_TRACKING, (&raw mut mouse).cast()) };
        Some(Self {
            rows,
            pictures: pictures::shown(raw, [size.cell_width, size.cell_height]),
            modes: Modes { alternate: is_alternate(raw), mouse, selected: Terminal::is_selected(raw) },
        })
    }

    pub fn screen(self) -> Screen {
        Screen { page: self.rows.page(), pictures: self.pictures, modes: self.modes }
    }
}

fn is_alternate(raw: Raw) -> bool {
    let mut screen = 0i32;
    unsafe { ghostty_terminal_get(raw, DATA_ACTIVE_SCREEN, (&raw mut screen).cast()) };
    screen != 0
}

/// The screen is as the program wants it seen as this is called, and what
/// follows in the same output is not on it yet.
extern "C" fn render_hold(raw: Raw, userdata: *mut c_void, held: bool) {
    let hooks = unsafe { &mut *userdata.cast::<Hooks>() };
    hooks.held = held.then(|| (Instant::now(), hooks.watched.then(|| Shown::read(raw, &hooks.size)).flatten()));
    hooks.holds += u64::from(held);
}

extern "C" fn renamed(_: Raw, userdata: *mut c_void) {
    unsafe { &mut *userdata.cast::<Hooks>() }.renamed = true;
}

/// Its text goes to whoever shows the pane, who says whether it is written.
/// There is nobody to ask while the program waits.
extern "C" fn write_clipboard(_: Raw, userdata: *mut c_void, write: *const ClipboardWrite) {
    let write = unsafe { &*write };
    let bytes = |text: &Text| if text.len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(text.ptr, text.len) } };
    let contents = if write.contents_len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(write.contents, write.contents_len) } };
    let text = contents.iter().find(|[mime, _]| bytes(mime).starts_with(b"text/plain"));
    let taken = write.location == CLIPBOARD_STANDARD && text.is_some();
    if let Some([_, text]) = text.filter(|_| taken) {
        unsafe { &mut *userdata.cast::<Hooks>() }.clipboard = Some(String::from_utf8_lossy(bytes(text)).into_owned());
    }
    let result = if taken { CLIPBOARD_WRITE_SUCCESS } else { CLIPBOARD_WRITE_UNSUPPORTED };
    (write.reply)(write, &ClipboardWriteReply { size: size_of::<ClipboardWriteReply>(), result, remember: false });
}

extern "C" fn report_xtversion(_: Raw, userdata: *mut c_void) -> Text {
    let hooks = unsafe { &*userdata.cast::<Hooks>() };
    // An empty answer makes the library use its own name.
    borrow(hooks.identity.as_ref().map_or("", |identity| &identity.xtversion))
}

extern "C" fn report_enquiry(_: Raw, userdata: *mut c_void) -> Text {
    let hooks = unsafe { &*userdata.cast::<Hooks>() };
    borrow(hooks.identity.as_ref().map_or("", |identity| &identity.enquiry))
}

fn borrow(text: &str) -> Text {
    Text { ptr: text.as_ptr(), len: text.len() }
}

extern "C" fn report_device_attributes(
    _: Raw,
    userdata: *mut c_void,
    out: *mut DeviceAttributes,
) -> bool {
    let hooks = unsafe { &*userdata.cast::<Hooks>() };
    let Some(identity) = &hooks.identity else {
        return false;
    };
    let out = unsafe { &mut *out };
    out.conformance = identity.conformance;
    let count = identity.features.len().min(out.features.len());
    out.features[..count].copy_from_slice(&identity.features[..count]);
    out.features_len = count;
    out.secondary = identity.secondary;
    out.unit_id = 0;
    true
}

extern "C" fn write_pty(_: Raw, userdata: *mut c_void, data: *const u8, len: usize) {
    let hooks = unsafe { &mut *userdata.cast::<Hooks>() };
    hooks.replies.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
}

extern "C" fn report_size(_: Raw, userdata: *mut c_void, out: *mut SizeReport) -> bool {
    let hooks = unsafe { &*userdata.cast::<Hooks>() };
    unsafe { *out = hooks.size };
    true
}

extern "C" fn report_color_scheme(_: Raw, userdata: *mut c_void, out: *mut i32) -> bool {
    let hooks = unsafe { &*userdata.cast::<Hooks>() };
    match hooks.dark {
        Some(dark) => {
            unsafe { *out = dark as i32 };
            true
        }
        None => false,
    }
}

extern "C" fn collect(userdata: *mut c_void, data: *const u8, len: usize) -> bool {
    let out = unsafe { &mut *userdata.cast::<Vec<u8>>() };
    out.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    true
}

/// Collects a snapshot up to the end of its READY record, and the pixels of
/// the pictures on screen, which come right after it. Then it refuses more,
/// which stops the encoder before it walks the history.
struct ScreenOnly {
    out: Vec<u8>,
    /// Where the next record header starts.
    next: usize,
    /// READY has been collected; what follows is pixels or the end.
    ready: bool,
    done: bool,
}

extern "C" fn collect_screen(userdata: *mut c_void, data: *const u8, len: usize) -> bool {
    let state = unsafe { &mut *userdata.cast::<ScreenOnly>() };
    if state.done {
        return false;
    }
    state.out.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    while state.out.len() >= state.next + RECORD_HEADER_LEN {
        let header = &state.out[state.next..state.next + RECORD_HEADER_LEN];
        let tag = u16::from_le_bytes([header[0], header[1]]);
        let payload = u32::from_le_bytes([header[2], header[3], header[4], header[5]]) as usize;
        let end = state.next + RECORD_HEADER_LEN + payload;
        if state.ready && tag != RECORD_KITTY_IMAGE_PAYLOAD {
            // The history starts here.
            state.out.truncate(state.next);
            state.done = true;
            return false;
        }
        state.ready |= tag == RECORD_READY;
        state.next = end;
    }
    true
}

pub struct Terminal {
    raw: Raw,
    hooks: Box<Hooks>,
    /// See `turn`.
    turn: u64,
    /// What the time of its moving pictures is counted from.
    began: Instant,
    pointer: pointer::Pointer,
    focused: bool,
    /// The key that went to the program and is down.
    down: Option<Key>,
    /// The key that did something else instead, whose letting go the program is
    /// not told of either.
    consumed: Option<(i32, u32, Mods)>,
}

/// What follows from something done at a pane.
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    /// What the shell is written.
    pub bytes: Vec<u8>,
    /// What is put on the clipboard.
    pub copied: Option<String>,
}

impl From<Vec<u8>> for Done {
    fn from(bytes: Vec<u8>) -> Self {
        Self { bytes, copied: None }
    }
}

// The library keeps no thread affinity; the owner serializes access.
unsafe impl Send for Terminal {}

impl Terminal {
    /// A terminal with `settings` applied, ready for a shell's output.
    pub fn new(size: Size, settings: &TerminalSettings) -> Result<Self, String> {
        init();
        let mut raw: Raw = std::ptr::null_mut();
        let result =
            unsafe { ghostty_terminal_new(std::ptr::null(), &mut raw, size.cols, size.rows) };
        if result != 0 || raw.is_null() {
            return Err(format!("ghostty_terminal_new failed ({result})"));
        }
        let mut terminal = Self::adopt(raw);
        terminal.set(OPT_CONTINUATION_MAX_BYTES, &CONTINUATION_MAX);
        // What the UI's terminal does on Windows: ConPTY does not expect
        // history to come back when the screen grows.
        if cfg!(windows) {
            terminal.set(OPT_RESIZE_PULL_SCROLLBACK, &false);
        }
        terminal.hooks.size = report(size);
        // Cell size is not part of creation.
        if size.cell_width != 0 || size.cell_height != 0 {
            unsafe {
                ghostty_terminal_resize(
                    raw,
                    size.cols,
                    size.rows,
                    size.cell_width,
                    size.cell_height,
                );
            }
        }
        let refused = terminal.apply(settings);
        if !refused.is_empty() {
            return Err(format!("settings refused: {}", refused.join(", ")));
        }
        Ok(terminal)
    }

    /// Take ownership of a library terminal and point its callbacks here.
    fn adopt(raw: Raw) -> Self {
        let mut hooks = Box::<Hooks>::default();
        let userdata: *mut Hooks = &mut *hooks;
        unsafe {
            ghostty_terminal_set(raw, OPT_USERDATA, userdata.cast());
            ghostty_terminal_set(raw, OPT_WRITE_PTY, write_pty as *const c_void);
            ghostty_terminal_set(raw, OPT_SIZE, report_size as *const c_void);
            ghostty_terminal_set(raw, OPT_COLOR_SCHEME, report_color_scheme as *const c_void);
            ghostty_terminal_set(raw, OPT_XTVERSION, report_xtversion as *const c_void);
            ghostty_terminal_set(raw, OPT_ENQUIRY, report_enquiry as *const c_void);
            ghostty_terminal_set(
                raw,
                OPT_DEVICE_ATTRIBUTES,
                report_device_attributes as *const c_void,
            );
            ghostty_terminal_set(raw, OPT_RENDER_HOLD, render_hold as *const c_void);
            ghostty_terminal_set(raw, OPT_TITLE_CHANGED, renamed as *const c_void);
            ghostty_terminal_set(raw, OPT_PWD_CHANGED, renamed as *const c_void);
            ghostty_terminal_set(raw, OPT_CLIPBOARD_WRITE, write_clipboard as *const c_void);
            ghostty_terminal_focus(raw, false);
        }
        let mut terminal = Self {
            raw,
            hooks,
            turn: 0,
            began: Instant::now(),
            pointer: pointer::Pointer::new(),
            focused: false,
            down: None,
            consumed: None,
        };
        let (cols, rows) = terminal.grid();
        terminal.hooks.size.columns = cols;
        terminal.hooks.size.rows = rows;
        terminal
    }

    fn set<T>(&mut self, option: i32, value: &T) -> bool {
        unsafe { ghostty_terminal_set(self.raw, option, std::ptr::from_ref(value).cast()) == 0 }
    }

    /// Apply the UI's settings. Returns the names of any the library refused.
    /// A setting the UI left out is not touched.
    pub fn apply(&mut self, settings: &TerminalSettings) -> Vec<&'static str> {
        let mut refused = Vec::new();
        let mut check = |ok: bool, name: &'static str| {
            if !ok {
                refused.push(name);
            }
        };
        if let Some(bytes) = settings.scrollback_bytes {
            let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
            check(self.set(OPT_SCROLLBACK_MAX_BYTES, &bytes), "scrollback_bytes");
        }
        if let Some(lines) = settings.scrollback_lines {
            let lines = usize::try_from(lines).unwrap_or(usize::MAX);
            check(self.set(OPT_SCROLLBACK_MAX_LINES, &lines), "scrollback_lines");
        }
        if let Some(color) = settings.foreground {
            check(self.set(OPT_COLOR_FOREGROUND, &color), "foreground");
        }
        if let Some(color) = settings.background {
            check(self.set(OPT_COLOR_BACKGROUND, &color), "background");
        }
        if let Some(color) = settings.cursor {
            check(self.set(OPT_COLOR_CURSOR, &color), "cursor");
        }
        if !settings.palette.is_empty() {
            match <&[[u8; 3]; 256]>::try_from(settings.palette.as_slice()) {
                Ok(palette) => check(self.set(OPT_COLOR_PALETTE, palette), "palette"),
                Err(_) => check(false, "palette"),
            }
        }
        if let Some(style) = settings.cursor_style {
            let style: i32 = match style {
                CursorStyle::Bar => 0,
                CursorStyle::Block => 1,
                CursorStyle::Underline => 2,
                CursorStyle::BlockHollow => 3,
            };
            check(self.set(OPT_DEFAULT_CURSOR_STYLE, &style), "cursor_style");
        }
        if let Some(blink) = settings.cursor_blink {
            check(self.set(OPT_DEFAULT_CURSOR_BLINK, &blink), "cursor_blink");
        }
        if let Some(value) = settings.grapheme_cluster {
            let mode = ModeConfig { mode: MODE_GRAPHEME_CLUSTER, value };
            check(self.set(OPT_MODE_DEFAULT, &mode), "grapheme_cluster");
        }
        if let Some(limit) = settings.image_storage_limit {
            check(self.set(OPT_KITTY_IMAGE_STORAGE_LIMIT, &limit), "image_storage_limit");
        }
        if settings.dark.is_some() {
            self.hooks.dark = settings.dark;
        }
        if settings.identity.is_some() {
            self.hooks.identity.clone_from(&settings.identity);
        }
        if let Some(mouse) = &settings.mouse {
            self.pointer.settings.clone_from(mouse);
        }
        self.turn += 1;
        refused
    }

    /// Parse output from the shell. Returns what the terminal answers.
    #[must_use]
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let holds = self.hooks.holds;
        unsafe { ghostty_terminal_vt_write(self.raw, bytes.as_ptr(), bytes.len()) };
        if self.hooks.held.is_none() || self.hooks.holds != holds {
            self.turn += 1;
        }
        std::mem::take(&mut self.hooks.replies)
    }

    /// What its program wrote to the clipboard since the last time.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.hooks.clipboard.take()
    }

    /// Another number whenever what is to be seen of it may be another screen:
    /// that is what it shows, or what the program left there while it holds it.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// Whether `read` has that screen: not while a program holds it that was not
    /// watched as it began to, nor twice while it does.
    pub fn can_be_read(&self) -> bool {
        self.hooks.held.as_ref().is_none_or(|(_, left)| left.is_some())
    }

    /// What is to be seen of it. None, too, if the library has no memory for it.
    pub fn read(&mut self) -> Option<Shown> {
        match &mut self.hooks.held {
            Some((_, left)) => left.take(),
            None => Shown::read(self.raw, &self.hooks.size),
        }
    }

    /// Whether anyone reads it: what a program leaves as it holds its screen is
    /// kept then.
    pub fn watch(&mut self, watched: bool) {
        self.hooks.watched = watched;
    }

    pub fn held_since(&self) -> Option<Instant> {
        self.hooks.held.as_ref().map(|(since, _)| *since)
    }

    /// Hold the screen no longer, whatever the program asked.
    pub fn end_hold(&mut self) {
        self.set(OPT_MODE, &ModeConfig { mode: MODE_SYNCHRONIZED_OUTPUT, value: false });
        self.hooks.held = None;
        self.turn += 1;
    }

    /// Whether the shell has given another title or folder since they were
    /// `name`d.
    pub fn is_renamed(&self) -> bool {
        self.hooks.renamed
    }

    /// The title and the folder the shell last gave.
    pub fn name(&mut self) -> (Option<String>, Option<String>) {
        self.hooks.renamed = false;
        (self.title(), self.pwd())
    }

    /// Have them looked at whether or not there are others.
    pub fn rename(&mut self) {
        self.hooks.renamed = true;
    }

    /// Reflow to a new size. Returns any report the terminal sends for it.
    #[must_use]
    pub fn resize(&mut self, size: Size) -> Vec<u8> {
        self.hooks.size = report(size);
        unsafe {
            ghostty_terminal_resize(
                self.raw,
                size.cols,
                size.rows,
                size.cell_width,
                size.cell_height,
            );
        }
        self.turn += 1;
        std::mem::take(&mut self.hooks.replies)
    }

    /// The visible screen, modes and any unfinished escape sequence: a
    /// snapshot cut before its history. It carries the page the screen
    /// sits on, so some recent history comes along, but the cost does not
    /// grow with the history. The pixels of the pictures on screen are in it.
    pub fn screen(&mut self) -> Vec<u8> {
        let mut state = ScreenOnly {
            out: Vec::new(),
            next: ENVELOPE_LEN,
            ready: false,
            done: false,
        };
        let writer = Writer { write: collect_screen, userdata: (&raw mut state).cast() };
        // Refusing bytes after READY makes the encoder report a failed write.
        let result = unsafe { ghostty_snapshot_encode(self.raw, writer) };
        assert!(state.done, "snapshot had no READY record (encode result {result})");
        state.out
    }

    /// The rows it shows, in the colors they have here. None when the library
    /// has no memory for them.
    pub fn page(&mut self) -> Option<Page> {
        unsafe { lines::native::take(ghostty_terminal_rows(self.raw), ghostty_rows_free) }
    }

    /// Whether it shows the alternate screen.
    pub fn is_alternate(&self) -> bool {
        is_alternate(self.raw)
    }

    /// Every row, history included, packed to be sent, and the pictures in them,
    /// which are in that too.
    pub fn history(&mut self) -> (Pictures, Vec<u8>) {
        let pictures = self.all_pictures();
        let step = lines::history_step(self.grid().0);
        let read = |first| {
            let rows = unsafe { Taken::new(ghostty_terminal_screen_rows(self.raw, first, step), ghostty_rows_free) }?;
            Some((rows.count(), rows))
        };
        let bytes = lines::encode_history(&pictures, read, Taken::page).expect("ghostty_terminal_screen_rows failed");
        (pictures, bytes)
    }

    /// Rebuild a terminal from `screen` bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        init();
        let mut decoder = std::ptr::null_mut();
        let mut raw: Raw = std::ptr::null_mut();
        let result = unsafe {
            let result = ghostty_snapshot_decoder_new_buf(
                std::ptr::null(),
                &mut decoder,
                bytes.as_ptr(),
                bytes.len(),
            );
            if result != 0 {
                return Err(format!("snapshot decoder failed to start ({result})"));
            }
            let (retain, continuation) = (true, CONTINUATION_MAX);
            ghostty_snapshot_decoder_set(
                decoder,
                DECODER_OPT_MAX_CONTINUATION_BYTES,
                (&raw const continuation).cast(),
            );
            ghostty_snapshot_decoder_set(
                decoder,
                DECODER_OPT_RETAIN_CONTINUATION,
                (&raw const retain).cast(),
            );
            let result = ghostty_snapshot_decoder_ready(decoder, &mut raw);
            ghostty_snapshot_decoder_free(decoder);
            result
        };
        if result != 0 || raw.is_null() {
            return Err(format!("snapshot decode failed ({result})"));
        }
        let mut terminal = Self::adopt(raw);
        // A snapshot does not carry this; see `new`.
        if cfg!(windows) {
            terminal.set(OPT_RESIZE_PULL_SCROLLBACK, &false);
        }
        Ok(terminal)
    }

    /// The text of the screen and history, one line per row.
    pub fn text(&mut self) -> String {
        let mut out = Vec::new();
        unsafe {
            let mut formatter = std::ptr::null_mut();
            let result =
                ghostty_formatter_terminal_new(std::ptr::null(), &mut formatter, self.raw);
            assert_eq!(result, 0, "ghostty_formatter_terminal_new failed");
            let writer = Writer { write: collect, userdata: (&raw mut out).cast() };
            ghostty_formatter_format(formatter, writer);
            ghostty_formatter_free(formatter);
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Columns and rows.
    pub fn grid(&self) -> (u16, u16) {
        let (mut cols, mut rows) = (0u16, 0u16);
        unsafe {
            ghostty_terminal_get(self.raw, DATA_COLS, (&raw mut cols).cast());
            ghostty_terminal_get(self.raw, DATA_ROWS, (&raw mut rows).cast());
        }
        (cols, rows)
    }

    /// The title the shell last set, if it has set one.
    pub fn title(&mut self) -> Option<String> {
        self.string(DATA_TITLE)
    }

    /// The directory the shell last reported, as it reported it.
    pub fn pwd(&mut self) -> Option<String> {
        self.string(DATA_PWD)
    }

    fn string(&mut self, data: i32) -> Option<String> {
        let mut text = Text { ptr: std::ptr::null(), len: 0 };
        let ok = unsafe { ghostty_terminal_get(self.raw, data, (&raw mut text).cast()) } == 0;
        if !ok || text.ptr.is_null() || text.len == 0 {
            return None;
        }
        // Borrowed until the terminal next changes: copied before it can.
        let bytes = unsafe { std::slice::from_raw_parts(text.ptr, text.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Rows held, history included.
    pub fn total_rows(&mut self) -> usize {
        let mut rows = 0usize;
        unsafe { ghostty_terminal_get(self.raw, DATA_TOTAL_ROWS, (&raw mut rows).cast()) };
        rows
    }

    /// Where the shell's cursor is: its line, the part of the line before
    /// it, its column, and the last lines up to and including the cursor's
    /// that are not blank, the newest last. It is what a picker that is a
    /// function is told of the pane it opens over. A row is a line here: one
    /// that wrapped is given as the row the cursor is on.
    ///
    /// `line` has the spaces at its end left off; `before` keeps them. It is
    /// the cells before the cursor's column: spaces the shell wrote there,
    /// or moved the cursor over, are kept, and a wide character is one
    /// character over two columns. A cursor waiting to wrap at the last
    /// column has that column's cell before it too. A cursor on the second
    /// half of a wide character has that character before it.
    ///
    /// The recent lines are read from the cursor's row and the rows above
    /// it, never below: the last is the cursor's row when that is not blank.
    ///
    /// Only those rows are formatted; finding them walks the history's
    /// pages, not its rows.
    pub fn at_cursor(&mut self) -> AtCursor {
        const RECENT: usize = 10;
        const SEEN: usize = 256;
        let (mut column, mut row, mut wrapping) = (0u16, 0u16, false);
        unsafe {
            ghostty_terminal_get(self.raw, DATA_CURSOR_X, (&raw mut column).cast());
            ghostty_terminal_get(self.raw, DATA_CURSOR_Y, (&raw mut row).cast());
            ghostty_terminal_get(self.raw, DATA_CURSOR_PENDING_WRAP, (&raw mut wrapping).cast());
        }
        let (cols, rows) = self.grid();
        let last = cols.saturating_sub(1);
        let active = |x: u16| point(POINT_ACTIVE, x, row.into());
        let line = self.cells(active(0), active(last), true);
        let cells = column + u16::from(wrapping);
        let mut before = match cells {
            0 => String::new(),
            cells => self.cells(active(0), active(cells - 1), false),
        };
        // The formatter leaves off cells at the end that nothing was written
        // to, as when a program moves the cursor over a typed space rather
        // than writing it.
        let unwritten = (0..cells).rev().take_while(|&x| !self.written(active(x))).count();
        before.extend(std::iter::repeat_n(' ', unwritten));
        // The cursor's row, counted from the first row of the history.
        let at = self.total_rows().saturating_sub(rows.into()) + usize::from(row);
        let first = u32::try_from(at.saturating_sub(SEEN - 1)).expect("more rows than a point can name");
        let seen = self.cells(point(POINT_SCREEN, 0, first), active(last), true);
        let mut recent: Vec<String> = seen
            .lines()
            .rev()
            .filter(|line| !line.trim().is_empty())
            .take(RECENT)
            .map(str::to_owned)
            .collect();
        recent.reverse();
        AtCursor { line, before, column, recent }
    }

    /// Whether the cell at `at` has text, or is the second half of a wide
    /// character.
    fn written(&mut self, at: Point) -> bool {
        let empty = GridRef { node: std::ptr::null_mut(), x: 0, y: 0 };
        let (mut at_ref, mut cell, mut text, mut wide) = (empty, 0u64, false, 0i32);
        unsafe {
            // The point is the cursor's row, inside the grid.
            assert_eq!(ghostty_terminal_grid_ref(self.raw, at, &mut at_ref), 0, "ghostty_terminal_grid_ref failed");
            assert_eq!(ghostty_grid_ref_cell(&at_ref, &mut cell), 0, "ghostty_grid_ref_cell failed");
            assert_eq!(ghostty_cell_get(cell, CELL_DATA_HAS_TEXT, (&raw mut text).cast()), 0, "ghostty_cell_get failed");
            assert_eq!(ghostty_cell_get(cell, CELL_DATA_WIDE, (&raw mut wide).cast()), 0, "ghostty_cell_get failed");
        }
        text || wide == CELL_WIDE_SPACER_TAIL
    }

    /// The text of the cells from `start` to `end`, both included, a row a
    /// line. With `trim`, the spaces at the end of each line are left off.
    fn cells(&mut self, start: Point, end: Point, trim: bool) -> String {
        let empty = GridRef { node: std::ptr::null_mut(), x: 0, y: 0 };
        let mut selection = Selection { start: empty, end: empty, rectangle: false };
        unsafe {
            // Both points are made from the cursor and the grid.
            let result = ghostty_terminal_grid_ref(self.raw, start, &mut selection.start);
            assert_eq!(result, 0, "ghostty_terminal_grid_ref failed for the start");
            let result = ghostty_terminal_grid_ref(self.raw, end, &mut selection.end);
            assert_eq!(result, 0, "ghostty_terminal_grid_ref failed for the end");
        }
        self.format(&selection, trim, false)
    }

    /// The text of `selection`. With `unwrap`, rows that go on in the next are
    /// one line with it.
    fn format(&mut self, selection: &Selection, trim: bool, unwrap: bool) -> String {
        let mut out = Vec::new();
        unsafe {
            let mut formatter = std::ptr::null_mut();
            let result =
                ghostty_formatter_terminal_new(std::ptr::null(), &mut formatter, self.raw);
            assert_eq!(result, 0, "ghostty_formatter_terminal_new failed");
            let result = ghostty_formatter_set(formatter, FORMATTER_OPT_TRIM, (&raw const trim).cast());
            assert_eq!(result, 0, "ghostty_formatter_set failed for trim");
            let result = ghostty_formatter_set(formatter, FORMATTER_OPT_UNWRAP, (&raw const unwrap).cast());
            assert_eq!(result, 0, "ghostty_formatter_set failed for unwrap");
            let result = ghostty_formatter_set(formatter, FORMATTER_OPT_SELECTION, std::ptr::from_ref(selection).cast());
            assert_eq!(result, 0, "ghostty_formatter_set failed for the selection");
            let writer = Writer { write: collect, userdata: (&raw mut out).cast() };
            let result = ghostty_formatter_format(formatter, writer);
            ghostty_formatter_free(formatter);
            assert_eq!(result, 0, "ghostty_formatter_format failed");
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

/// What is done at a pane, as the shell's program asked to be told of it.
impl Terminal {
    /// What follows from it.
    #[must_use]
    pub fn done(&mut self, input: &Input) -> Done {
        match input {
            Input::Key(key) => self.key(key),
            Input::Paste(text) => self.pasted(text).into(),
            Input::Type(text) => self.typed(text).into(),
            Input::Replace { text, before, after } => {
                let mut bytes = Vec::new();
                for (key, count) in [(KEY_DELETE, *after), (KEY_BACKSPACE, *before)] {
                    for _ in 0..count.min(4096) {
                        bytes.extend(self.pressed(key));
                    }
                }
                bytes.extend(self.pasted(text));
                bytes.into()
            }
            Input::Mouse(mouse) => self.mouse(mouse),
            Input::Focus(focused) => self.focus(*focused).into(),
        }
    }

    /// A key of the user's: what it is bound to, or else what the program is
    /// told of it.
    fn key(&mut self, key: &Key) -> Done {
        let mut done = Done::default();
        let this = (key.key, key.unshifted, key.mods);
        if key.action == Action::Release {
            if self.consumed == Some(this) {
                return done;
            }
        } else if let Some(bound) = &key.bound {
            self.consumed = None;
            let performed = self.act(&bound.act, &mut done);
            if bound.consumed && (performed || !bound.performable) {
                self.consumed = Some(this);
                return done;
            }
        }
        let bytes = self.key_event(key);
        if key.key != 0 {
            self.down = (key.action != Action::Release).then(|| key.clone());
        }
        if key.key == KEY_ESCAPE && !bytes.is_empty() {
            self.select(None);
        }
        done.bytes.extend(bytes);
        done
    }

    fn focus(&mut self, focused: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        if std::mem::replace(&mut self.focused, focused) == focused {
            return bytes;
        }
        unsafe { ghostty_terminal_focus(self.raw, focused) };
        // What is let go elsewhere is not heard of here.
        if let Some(down) = self.down.take_if(|_| !focused) {
            bytes = self.key_event(&Key { action: Action::Release, text: None, ..down });
        }
        if self.mode(MODE_FOCUS_EVENT) {
            let (mut out, mut written) = ([0u8; 8], 0usize);
            unsafe { ghostty_focus_encode((!focused).into(), out.as_mut_ptr(), out.len(), &mut written) };
            bytes.extend(&out[..written]);
        }
        bytes
    }

    /// Whether the program has a DEC mode on.
    fn mode(&self, mode: u16) -> bool {
        let mut config = ModeConfig { mode, value: false };
        unsafe { ghostty_terminal_get(self.raw, DATA_MODE, (&raw mut config).cast()) };
        config.value
    }

    /// What one key event is to the shell. Nothing when the program is told
    /// nothing of it.
    fn key_event(&mut self, key: &Key) -> Vec<u8> {
        let text = key.text.as_deref().unwrap_or_default();
        // A printable shifted key has already used Shift to produce its text.
        let consumed = if key.text.is_some() && key.mods.shift { MODS_SHIFT } else { 0 };
        let (mut encoder, mut event) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut out = vec![0u8; text.len() + 64];
        let mut written = 0usize;
        unsafe {
            if ghostty_key_encoder_new(std::ptr::null(), &mut encoder) != 0 {
                return Vec::new();
            }
            if ghostty_key_event_new(std::ptr::null(), &mut event) != 0 {
                ghostty_key_encoder_free(encoder);
                return Vec::new();
            }
            ghostty_key_encoder_set_from_terminal(encoder, self.raw);
            ghostty_key_event_set_action(event, key.action as i32);
            ghostty_key_event_set_key(event, key.key);
            ghostty_key_event_set_mods(event, bits(key.mods));
            ghostty_key_event_set_consumed_mods(event, consumed);
            ghostty_key_event_set_unshifted_codepoint(event, key.unshifted);
            ghostty_key_event_set_utf8(event, Text { ptr: text.as_ptr(), len: text.len() });
            let mut result = ghostty_key_encoder_encode(encoder, event, out.as_mut_ptr(), out.len(), &mut written);
            if result == OUT_OF_SPACE {
                out.resize(written, 0);
                result = ghostty_key_encoder_encode(encoder, event, out.as_mut_ptr(), out.len(), &mut written);
            }
            ghostty_key_event_free(event);
            ghostty_key_encoder_free(encoder);
            if result != 0 {
                return Vec::new();
            }
        }
        out.truncate(written);
        out
    }

    /// `key` pressed and let go.
    fn pressed(&mut self, key: i32) -> Vec<u8> {
        let of = |action| Key { action, key, ..Key::default() };
        let mut bytes = self.key_event(&of(Action::Press));
        bytes.extend(self.key_event(&of(Action::Release)));
        bytes
    }

    /// `text` typed: a line end in it is Enter.
    fn typed(&mut self, text: &str) -> Vec<u8> {
        let lines = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut bytes = Vec::new();
        for (index, line) in lines.split('\n').enumerate() {
            if index > 0 {
                bytes.extend(self.pressed(KEY_ENTER));
            }
            if !line.is_empty() && !line.contains('\0') {
                bytes.extend(self.key_event(&Key { text: Some(line.to_owned()), ..Key::default() }));
            }
        }
        bytes
    }

    /// `text` pasted: marked as a paste for a program that asked for that,
    /// and with its line ends as Enter for one that did not.
    fn pasted(&mut self, text: &str) -> Vec<u8> {
        if text.is_empty() {
            return Vec::new();
        }
        let marked = self.mode(MODE_BRACKETED_PASTE);
        let mut data = text.as_bytes().to_vec();
        let mut out = vec![0u8; data.len() + 16];
        let mut written = 0usize;
        unsafe {
            let encode = |data: &mut Vec<u8>, out: &mut Vec<u8>, written: &mut usize| {
                ghostty_paste_encode(data.as_mut_ptr(), data.len(), marked, out.as_mut_ptr(), out.len(), written)
            };
            let mut result = encode(&mut data, &mut out, &mut written);
            if result == OUT_OF_SPACE {
                out.resize(written, 0);
                result = encode(&mut data, &mut out, &mut written);
            }
            if result != 0 {
                return Vec::new();
            }
        }
        out.truncate(written);
        out
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.pointer.free(self.raw);
        unsafe { ghostty_terminal_free(self.raw) };
    }
}

fn point(tag: i32, x: u16, y: u32) -> Point {
    Point { tag, value: PointValue { coordinate: Coordinate { x, y } } }
}

fn report(size: Size) -> SizeReport {
    SizeReport {
        rows: size.rows,
        columns: size.cols,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nterm_session::input::{Act, Bound, Button, Mouse, MouseAct, Picture};
    use nterm_session::lines::screen::Change;
    use nterm_session::protocol::MouseSettings;

    const GHOSTTY_KEY_A: i32 = 20;

    pub(super) fn size(cols: u16, rows: u16) -> Size {
        Size { cols, rows, cell_width: 9, cell_height: 18 }
    }

    fn terminal() -> Terminal {
        Terminal::new(size(80, 24), &TerminalSettings::default()).unwrap()
    }

    #[test]
    fn keys_and_pastes_are_written_as_the_program_asked_for_them() {
        let mut terminal = terminal();
        // A shell that asked for nothing.
        assert_eq!(terminal.typed("ls -l\necho hi"), b"ls -l\recho hi");
        assert_eq!(terminal.typed("one\r\n"), b"one\r");
        assert_eq!(terminal.pressed(KEY_ENTER), b"\r");
        assert_eq!(terminal.pressed(KEY_BACKSPACE), b"\x7f");
        assert_eq!(terminal.pressed(KEY_DELETE), b"\x1b[3~");
        assert_eq!(terminal.pasted("a\nb"), b"a\rb");
        assert_eq!(terminal.pasted(""), b"");
        // One that wants a paste marked.
        let _ = terminal.feed(b"\x1b[?2004h");
        assert_eq!(terminal.pasted("a\nb"), b"\x1b[200~a\nb\x1b[201~");
        let _ = terminal.feed(b"\x1b[?2004l");
        assert_eq!(terminal.pasted("a\nb"), b"a\rb");
        // One that wants the cursor keys of an application, and every key
        // as an escape code, its letting go too.
        let _ = terminal.feed(b"\x1b[>11u");
        assert_eq!(terminal.pressed(KEY_ENTER), b"\x1b[13u\x1b[13;1:3u");
        assert_eq!(terminal.pressed(KEY_DELETE), b"\x1b[3~\x1b[3;1:3~");
        let _ = terminal.feed(b"\x1b[<u");
        assert_eq!(terminal.pressed(KEY_ENTER), b"\r");
    }

    #[test]
    fn what_is_at_the_cursor_is_its_line_and_the_last_lines_printed() {
        let mut terminal = terminal();
        // Enough to push some lines into the history.
        for number in 0..40 {
            let _ = terminal.feed(format!("line {number}\r\n\r\n").as_bytes());
        }
        let _ = terminal.feed(b"PS C:/src> git switch main");
        // The cursor goes back over `main`.
        let _ = terminal.feed(b"\x1b[4D");
        let at = terminal.at_cursor();
        assert_eq!(at.line, "PS C:/src> git switch main");
        assert_eq!(at.before, "PS C:/src> git switch ");
        assert_eq!(at.column, 22);
        assert_eq!(at.recent.len(), 10);
        assert_eq!(at.recent[9], "PS C:/src> git switch main");
        assert_eq!(at.recent[8], "line 39");
        assert_eq!(at.recent[0], "line 31");
        // A terminal with nothing printed.
        assert_eq!(super::Terminal::new(size(80, 24), &TerminalSettings::default()).unwrap().at_cursor(), AtCursor::default());
    }

    #[test]
    fn what_is_before_the_cursor_is_its_cells_and_what_was_typed() {
        // Spaces typed after a command are before the cursor.
        let mut terminal = terminal();
        let _ = terminal.feed(b"PS C:\\src> git log ");
        let at = terminal.at_cursor();
        assert_eq!((at.line.as_str(), at.before.as_str(), at.column), ("PS C:\\src> git log", "PS C:\\src> git log ", 19));
        // A wide character is one character over two columns.
        let mut terminal = self::terminal();
        let _ = terminal.feed("> 日本 cd x".as_bytes());
        let _ = terminal.feed(b"\x1b[4D");
        let at = terminal.at_cursor();
        assert_eq!((at.before.as_str(), at.column), ("> 日本 ", 7));
        // On the second half of one (x3, 日's), that character is before the
        // cursor, as it is on the first half of the next (x4, 本's).
        let _ = terminal.feed(b"\r\x1b[3C");
        assert_eq!(terminal.at_cursor().before, "> 日");
        assert_eq!(terminal.at_cursor().column, 3);
        let _ = terminal.feed(b"\r\x1b[4C");
        assert_eq!(terminal.at_cursor().before, "> 日");
        // At the start of a row, nothing is.
        let _ = terminal.feed(b"\r");
        assert_eq!(terminal.at_cursor().before, "");
        // Cells passed over and never written are spaces.
        let mut terminal = self::terminal();
        let _ = terminal.feed(b"> a b\x1b[3C");
        assert_eq!(terminal.at_cursor().before, "> a b   ");
        let _ = terminal.feed(b"\r\x1b[K>\x1b[2Cc\x1b[2C");
        assert_eq!(terminal.at_cursor().before, ">  c  ");
        let _ = terminal.feed(b"\r\x1b[K\x1b[3C");
        assert_eq!(terminal.at_cursor().before, "   ");
    }

    #[test]
    fn a_wrapped_line_is_the_row_the_cursor_is_on() {
        let mut terminal = Terminal::new(size(20, 5), &TerminalSettings::default()).unwrap();
        let _ = terminal.feed(b"$ echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa bbb");
        let at = terminal.at_cursor();
        assert_eq!((at.line.as_str(), at.before.as_str(), at.column), ("aaa bbb", "aaa bbb", 7));
        assert_eq!(at.recent, ["$ echo aaaaaaaaaaaaa", "aaaaaaaaaaaaaaaaaaaa", "aaa bbb"]);
        // Waiting to wrap at the last column, its cell is before the cursor.
        let mut terminal = Terminal::new(size(20, 5), &TerminalSettings::default()).unwrap();
        let _ = terminal.feed(b"$ echo aaaaaaaaaaaaz");
        let at = terminal.at_cursor();
        assert_eq!((at.before.as_str(), at.column), ("$ echo aaaaaaaaaaaaz", 19));
        assert_eq!(at.recent, ["$ echo aaaaaaaaaaaaz"]);
    }

    #[test]
    fn the_recent_lines_end_at_the_cursor_and_are_the_last_256_rows() {
        let settings = TerminalSettings { scrollback_bytes: Some(1 << 26), ..Default::default() };
        let mut terminal = Terminal::new(size(80, 24), &settings).unwrap();
        for number in 0..20_000 {
            let _ = terminal.feed(format!("line {number}\r\n").as_bytes());
        }
        // Below the cursor: a list a shell drew under its prompt.
        let _ = terminal.feed(b"$ typed\r\n  suggestion one\r\n  suggestion two\x1b[2A\r\x1b[7C");
        assert!(terminal.total_rows() > 19_000);
        let at = terminal.at_cursor();
        assert_eq!((at.line.as_str(), at.before.as_str()), ("$ typed", "$ typed"));
        assert_eq!(at.recent.len(), 10);
        assert_eq!(at.recent[0], "line 19991");
        assert_eq!(at.recent[8], "line 19999");
        assert_eq!(at.recent[9], "$ typed");
        // Blank rows are passed over, as far back as the last 256.
        let _ = terminal.feed(b"\x1b[J");
        let _ = terminal.feed(&b"\r\n".repeat(255));
        assert_eq!(terminal.at_cursor().recent, ["$ typed"]);
        let _ = terminal.feed(b"\r\n");
        assert_eq!(terminal.at_cursor().recent, Vec::<String>::new());
    }

    /// Something a program might write, of anything that changes a screen.
    fn random_output(random: &mut impl FnMut(u32) -> u32) -> Vec<u8> {
        let mut out = String::new();
        for _ in 0..1 + random(12) {
            let (a, b, c) = (random(24) + 1, random(80) + 1, random(256));
            out += &match random(40) {
                0..12 => format!("word {a}{} ", ["", "\r\n", "\n", "\t"][random(4) as usize]),
                12..15 => "\r\n".repeat(random(4) as usize + 1),
                15 => ["宽字", "e\u{301}\u{302}", "👩‍👩‍👧", "🇩🇪", "한", "\u{200d}"][random(6) as usize].repeat(b as usize),
                16 => format!("\x1b[{a};{b}H"),
                17 => format!("\x1b[{};{c};{a}m", ["38;5", "48;5", "1;3;4:3;58;5"][random(3) as usize]),
                18 => format!("\x1b[38;2;{a};{b};{c}m"),
                19 | 20 => "\x1b[m".into(),
                21 => format!("\x1b[{a};{}r", a + random(12)),
                22 => "\x1b[r".into(),
                23 => format!("\x1b[{}{}", random(5), ["L", "M", "S", "T", "P", "@", "X"][random(7) as usize]),
                24 => format!("\x1b[{}{}", random(3), ["J", "K"][random(2) as usize]),
                25 => format!("\x1b[?1049{}", ["h", "l"][random(2) as usize]),
                26 => format!("\x1b[?5{}\x1b[?1000{0}", ["h", "l"][random(2) as usize]),
                27 => format!("\x1b]4;{};rgb:10/{a:02x}/20\x07", random(256)),
                28 => format!("\x1b]{};rgb:{a:02x}/{b:02x}/30\x07", 10 + random(3)),
                29 => ["\x1b]104\x07", "\x1b]110\x07\x1b]111\x07\x1b]112\x07"][random(2) as usize].into(),
                30 => format!("\x1b]8;;https://example.org/{a}\x07link {b}\x1b]8;;\x07"),
                31 => format!("\x1b[{} q\x1b[?25{}", random(7), ["h", "l"][random(2) as usize]),
                32 => ["\x1b]133;A\x07$ \x1b]133;B\x07typed", "\x1b]133;C\x07"][random(2) as usize].into(),
                33 => format!("\x1bM\x1b[{a}A"),
                34 if random(20) == 0 => "\x1bc".into(),
                34 => format!("\x1b_Ga=T,q=2,f=24,s=2,v=2,i={},c={a},r={},z={};{}\x1b\\", 1 + random(3), 1 + random(5), random(3), "AAAA".repeat(4)),
                36 => format!("\x1b_Ga=T,q=2,f=24,s=2,v=2,i=9,U=1,c=2,r=1;{}\x1b\\\x1b[38;5;9m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\x1b[m", "AAAA".repeat(4)),
                37 if random(4) == 0 => "\x1b_Ga=d,d=A\x1b\\".into(),
                // Long enough to wrap.
                35 => "x".repeat(b as usize * 2),
                _ => format!("{c} "),
            };
        }
        out.into_bytes()
    }

    /// Two that watch, one of which takes one screen in a few, have what the
    /// terminal shows each time they take what changed.
    #[test]
    fn a_copy_that_takes_every_change_shows_what_the_terminal_does() {
        let mut seed = 20261226u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % below
        };
        let mut terminal = Terminal::new(size(80, 24), &TerminalSettings { image_storage_limit: Some(1 << 20), ..Default::default() }).unwrap();
        let mut copies = [(Screen::blank(), None::<Screen>), (Screen::blank(), None)];
        let (mut sent, mut pictures) = (0, 0);
        for step in 0..4000 {
            if random(50) == 0 {
                let _ = terminal.resize(size(2 + random(120) as u16, 1 + random(40) as u16));
            } else {
                let _ = terminal.feed(&random_output(&mut random));
            }
            for (slow, (copy, last)) in copies.iter_mut().enumerate() {
                if slow > 0 && random(5) > 0 {
                    continue;
                }
                let screen = terminal.read().unwrap().screen();
                if let Some(change) = screen.since(last.as_ref()) {
                    let change = Change::decode(&change.encode()).unwrap();
                    sent += change.sent();
                    copy.take(change).unwrap();
                }
                assert!(copy.shows_as(&screen), "step {step}: {copy:?}\nis not\n{screen:?}");
                pictures += screen.pictures.placed.len();
                *last = Some(screen);
            }
        }
        assert!(sent > 4000 && pictures > 1000, "{sent}, {pictures}");
    }

    #[test]
    fn a_line_that_scrolls_the_screen_is_all_that_is_sent() {
        let mut terminal = terminal();
        let _ = terminal.feed((0..100).map(|line| format!("line {line}\r\n")).collect::<String>().as_bytes());
        let mut last = terminal.read().unwrap().screen();
        for line in 100..200 {
            let _ = terminal.feed(format!("line {line}\r\n").as_bytes());
            let screen = terminal.read().unwrap().screen();
            let change = screen.since(Some(&last)).unwrap();
            // It, and the blank one after it.
            assert!(change.sent() <= 2 && change.encode().len() < 80, "{change:?}");
            last = screen;
        }
    }

    #[test]
    fn what_is_seen_while_a_program_holds_the_screen_is_what_it_left_there() {
        let mut terminal = terminal();
        terminal.watch(true);
        let first = |terminal: &mut Terminal| {
            let page = terminal.read().unwrap().screen().page;
            format!("{:?}", page.lines[0].spans.first().map(|span| &span.text))
        };
        let _ = terminal.feed(b"one\x1b[?2026h\x1b[2J\x1b[Htwo");
        let turn = terminal.turn();
        assert!(terminal.held_since().is_some() && terminal.can_be_read());
        assert!(first(&mut terminal).contains("one"));
        // Nothing else is to be seen until it lets go, or is made to.
        let _ = terminal.feed(b" more");
        assert!(terminal.turn() == turn && !terminal.can_be_read());
        let _ = terminal.feed(b"\x1b[?2026l");
        assert!(terminal.turn() != turn && terminal.held_since().is_none());
        assert!(first(&mut terminal).contains("two more"));
        // Held, let go and held again in one output.
        let _ = terminal.feed(b"\x1b[?2026h\x1b[Ha\x1b[?2026l\x1b[?2026h\x1b[Hb");
        assert!(first(&mut terminal).contains("awo more"));
        terminal.end_hold();
        assert!(first(&mut terminal).contains("bwo more"));
        let _ = terminal.feed(b"\x1b[?2026h\x1b[Hc");
        assert!(terminal.held_since().is_some());
        // One that nobody watched as it began to hold has nothing to show.
        terminal.end_hold();
        terminal.watch(false);
        let _ = terminal.feed(b"\x1b[?2026h\x1b[Hd");
        assert!(!terminal.can_be_read());
    }

    /// Not run with the rest: how long a screen takes, by the size of a window.
    #[test]
    #[ignore = "it measures"]
    fn time_of_a_screen() {
        for (cols, rows) in [(160, 45), (420, 100)] {
            let mut terminal = Terminal::new(size(cols, rows), &TerminalSettings::default()).unwrap();
            let mut last = None;
            let mut times = [std::time::Duration::ZERO; 4];
            for round in 0..200 {
                let line = |y| format!("\x1b[3{}m{round}\x1b[m {}\r\n", y % 8, "some words ".repeat(usize::from(cols) / 14));
                let _ = terminal.feed((0..rows).map(line).collect::<String>().as_bytes());
                let mut at = Instant::now();
                let mut lap = |time: &mut std::time::Duration| *time += std::mem::replace(&mut at, Instant::now()).elapsed();
                let shown = terminal.read().unwrap();
                lap(&mut times[0]);
                let screen = shown.screen();
                lap(&mut times[1]);
                let change = screen.since(last.as_ref()).unwrap();
                lap(&mut times[2]);
                let bytes = change.encode();
                lap(&mut times[3]);
                if round == 199 {
                    println!("{cols}x{rows}: {} bytes; read, page, change, bytes {:?}", bytes.len(), times.map(|time| time / 200));
                }
                last = Some(screen);
            }
        }
    }

    /// A PNG of noise, which nothing packs small, and its pixel count.
    fn noise_png(width: u32, height: u32) -> Vec<u8> {
        let mut seed = 12345u32;
        let pixels: Vec<u8> = (0..width * height * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        out
    }

    pub(super) fn base64(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let bits = chunk.iter().fold(0u32, |bits, byte| bits << 8 | *byte as u32)
                << (8 * (3 - chunk.len()));
            for digit in 0..4 {
                out.push(if digit <= chunk.len() {
                    DIGITS[(bits >> (18 - 6 * digit) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        out
    }

    /// The kitty graphics command that shows a PNG as image `id`.
    fn show(id: u32, png: &[u8]) -> Vec<u8> {
        format!("\x1b_Ga=T,f=100,i={id};{}\x1b\\", base64(png)).into_bytes()
    }

    #[test]
    fn a_png_a_program_shows_is_kept_and_what_is_not_one_is_refused() {
        let mut terminal = terminal();
        let plain = terminal.screen().len();
        let reply = terminal.feed(&show(7, &noise_png(64, 64)));
        assert_eq!(String::from_utf8_lossy(&reply), "\x1b_Gi=7;OK\x1b\\");
        // The picture takes rows: what follows it is under it, as it is on
        // the UI's screen.
        let cursor = terminal.feed(b"\x1b[6n");
        assert_ne!(cursor, b"\x1b[1;1R", "{:?}", String::from_utf8_lossy(&cursor));
        // A screen has its pixels.
        let pixels = 64 * 64 * 3;
        let screen = terminal.screen();
        assert!(screen.len() >= plain + pixels);
        assert_eq!(Terminal::decode(&screen).unwrap().text(), terminal.text());
        // Once the picture has scrolled into the history its pixels are
        // not part of the screen.
        let _ = terminal.feed("
".repeat(200).as_bytes());
        assert!(terminal.screen().len() < plain + pixels);

        // What is not a PNG is refused, and the terminal goes on.
        let mut terminal = self::terminal();
        let reply = terminal.feed(&show(8, b"not a png at all"));
        let reply = String::from_utf8_lossy(&reply);
        assert!(reply.starts_with("\x1b_Gi=8;E"), "{reply:?}");
        assert_eq!(terminal.feed(b"\x1b[6n"), b"\x1b[1;1R");
    }

    #[test]
    fn queries_are_answered_with_nothing_attached() {
        let mut terminal = terminal();
        // Cursor position, then device attributes.
        assert_eq!(terminal.feed(b"\x1b[6n"), b"\x1b[1;1R");
        assert_eq!(terminal.feed(b"ab\r\ncd\x1b[6n"), b"\x1b[2;3R");
        let attributes = terminal.feed(b"\x1b[c");
        assert!(attributes.starts_with(b"\x1b[?"), "{attributes:?}");
    }

    fn identity() -> Identity {
        Identity {
            xtversion: "ghostty 1.2.3".into(),
            enquiry: "here".into(),
            conformance: 62,
            features: vec![22, 52],
            secondary: [1, 10, 0],
        }
    }

    #[test]
    fn the_terminal_names_itself_as_the_ui_does() {
        let mut terminal = terminal();
        // Left alone, the library answers as itself.
        assert_eq!(terminal.feed(b"\x1b[c"), b"\x1b[?62;22c");
        assert_eq!(terminal.feed(b"\x1b[>q"), b"\x1bP>|libghostty\x1b\\");
        assert_eq!(terminal.feed(b"\x05"), b"");

        let settings = TerminalSettings { identity: Some(identity()), ..Default::default() };
        assert!(terminal.apply(&settings).is_empty());
        assert_eq!(terminal.feed(b"\x1b[c"), b"\x1b[?62;22;52c");
        assert_eq!(terminal.feed(b"\x1b[>c"), b"\x1b[>1;10;0c");
        assert_eq!(terminal.feed(b"\x1b[>q"), b"\x1bP>|ghostty 1.2.3\x1b\\");
        assert_eq!(terminal.feed(b"\x05"), b"here");

        // A snapshot's mirror is a separate terminal and keeps none of it.
        let mut mirror = Terminal::decode(&terminal.screen()).unwrap();
        assert_eq!(mirror.feed(b"\x1b[>q"), b"\x1bP>|libghostty\x1b\\");
    }

    #[test]
    fn the_title_and_directory_the_shell_set_are_remembered() {
        let mut terminal = terminal();
        assert_eq!(terminal.title(), None);
        assert_eq!(terminal.pwd(), None);
        let _ = terminal.feed(b"\x1b]2;build log\x07\x1b]7;file://host/C:/src\x07");
        assert_eq!(terminal.title().as_deref(), Some("build log"));
        assert_eq!(terminal.pwd().as_deref(), Some("file://host/C:/src"));
        // A screen carries both, for the UI that starts from it: it is told
        // them by nothing else.
        let mut mirror = Terminal::decode(&terminal.screen()).unwrap();
        assert_eq!(mirror.title().as_deref(), Some("build log"));
        assert_eq!(mirror.pwd().as_deref(), Some("file://host/C:/src"));
    }

    #[test]
    fn size_queries_use_the_size_the_ui_gave() {
        let mut terminal = terminal();
        assert_eq!(terminal.feed(b"\x1b[18t"), b"\x1b[8;24;80t");
        assert_eq!(terminal.feed(b"\x1b[16t"), b"\x1b[6;18;9t");
        let _ = terminal.resize(size(100, 30));
        assert_eq!(terminal.feed(b"\x1b[18t"), b"\x1b[8;30;100t");
    }

    #[test]
    fn the_color_scheme_is_answered_once_known() {
        let mut terminal = terminal();
        assert_eq!(terminal.feed(b"\x1b[?996n"), b"");
        let settings = TerminalSettings { dark: Some(true), ..Default::default() };
        assert!(terminal.apply(&settings).is_empty());
        assert_eq!(terminal.feed(b"\x1b[?996n"), b"\x1b[?997;1n");
    }

    #[test]
    fn colors_from_settings_answer_color_queries() {
        let settings = TerminalSettings {
            foreground: Some([0x11, 0x22, 0x33]),
            background: Some([0xaa, 0xbb, 0xcc]),
            ..Default::default()
        };
        let mut terminal = Terminal::new(size(80, 24), &settings).unwrap();
        let reply = String::from_utf8(terminal.feed(b"\x1b]10;?\x07\x1b]11;?\x07")).unwrap();
        assert!(reply.contains("rgb:1111/2222/3333"), "{reply:?}");
        assert!(reply.contains("rgb:aaaa/bbbb/cccc"), "{reply:?}");
    }

    #[test]
    fn every_setting_is_accepted_at_creation_and_afterwards() {
        let settings = TerminalSettings {
            scrollback_bytes: Some(1 << 24),
            scrollback_lines: Some(50_000),
            foreground: Some([1, 2, 3]),
            background: Some([4, 5, 6]),
            cursor: Some([7, 8, 9]),
            palette: vec![[10, 20, 30]; 256],
            cursor_style: Some(CursorStyle::Bar),
            cursor_blink: Some(true),
            grapheme_cluster: Some(true),
            image_storage_limit: Some(1 << 20),
            dark: Some(false),
            identity: Some(identity()),
            mouse: Some(MouseSettings::default()),
        };
        let mut terminal = Terminal::new(size(80, 24), &settings).unwrap();
        let _ = terminal.feed(b"some output\r\n");
        assert_eq!(terminal.apply(&settings), Vec::<&str>::new());
        let short = TerminalSettings { palette: vec![[0, 0, 0]; 16], ..Default::default() };
        assert_eq!(terminal.apply(&short), vec!["palette"]);
    }

    /// A window on another machine is given these bytes by a daemon it has
    /// only ssh's word for. Whatever they are, decoding them must end: with a
    /// terminal or with an error, and never by bringing the process down.
    /// The window's terminal decodes with the same library.
    #[test]
    fn damaged_screen_bytes_are_refused_or_read_and_never_crash() {
        let mut terminal = Terminal::new(size(80, 24), &TerminalSettings::default()).unwrap();
        for line in 0..300 {
            let _ = terminal.feed(format!("\x1b[3{}mline {line} \u{e9}\x1b[0m\r\n", line % 8).as_bytes());
        }
        let _ = terminal.feed(b"\x1b]2;a title\x07\x1b]7;file://host/C:/src\x07prompt> \x1b[3");
        let mut next = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            next ^= next << 13;
            next ^= next >> 7;
            next ^= next << 17;
            next
        };
        let mut refused = 0;
        let mut attempt = |bytes: &[u8]| {
            if let Ok(mut decoded) = Terminal::decode(bytes) {
                // One that was read is one that can be used.
                let _ = decoded.text();
                let _ = decoded.feed(b"more\r\n");
            } else {
                refused += 1;
            }
        };
        let good = terminal.screen();
        // Cut short, anywhere.
        for _ in 0..200 {
            attempt(&good[..random() as usize % good.len()]);
        }
        // One byte wrong, then a run of them.
        for round in 0..600 {
            let mut bad = good.clone();
            let at = random() as usize % bad.len();
            let run = if round % 3 == 0 { 1 + random() as usize % 64 } else { 1 };
            for byte in bad.iter_mut().skip(at).take(run) {
                *byte = random() as u8;
            }
            attempt(&bad);
        }
        // Lengths and counts that claim far more than is there.
        for _ in 0..200 {
            let mut bad = good.clone();
            let at = random() as usize % bad.len().saturating_sub(8);
            bad[at..at + 8].copy_from_slice(&[0xff; 8]);
            attempt(&bad);
        }
        // Nothing of a snapshot at all.
        for length in [0, 1, 7, 64, 4096] {
            let noise: Vec<u8> = (0..length).map(|_| random() as u8).collect();
            attempt(&noise);
        }
        assert!(refused > 0, "nothing was refused: the damage did no damage");
    }

    #[test]
    fn a_screen_is_small_and_decodes_to_the_same_screen() {
        let settings =
            TerminalSettings { scrollback_bytes: Some(1 << 26), ..Default::default() };
        let mut terminal = Terminal::new(size(80, 24), &settings).unwrap();
        for line in 0..5000 {
            let _ = terminal.feed(format!("\x1b[3{}mline {line}\x1b[0m\r\n", line % 8).as_bytes());
        }
        let _ = terminal.feed(b"prompt> typed \x1b[3");
        assert!(terminal.total_rows() > 4000);

        let mut mirror = Terminal::decode(&terminal.screen()).unwrap();
        assert_eq!(mirror.grid(), (80, 24));
        // The screen comes with the rest of the page it sits on, so a few
        // hundred rows of recent history ride along, and no more.
        assert!((24..1000).contains(&mirror.total_rows()), "{}", mirror.total_rows());
        let text = mirror.text();
        assert!(text.contains("line 4999"), "{text}");
        assert!(text.trim_end().ends_with("prompt> typed"), "{text}");
        assert!(!text.contains("line 100\n"));

        // Both continue from the unfinished sequence the same way.
        let rest = b"1mbold\x1b[0m\x1b[6n";
        assert_eq!(terminal.feed(rest), mirror.feed(rest));
        assert!(mirror.text().trim_end().ends_with("prompt> typed bold"));
    }

    #[test]
    fn a_resize_reflows_and_the_screen_follows() {
        let mut terminal = terminal();
        let _ = terminal.feed("x".repeat(100).as_bytes());
        let _ = terminal.resize(size(120, 24));
        let mut mirror = Terminal::decode(&terminal.screen()).unwrap();
        assert_eq!(mirror.grid(), (120, 24));
        assert_eq!(mirror.text().trim_end(), "x".repeat(100));
    }

    #[test]
    fn a_history_is_every_row_and_says_where_the_cursor_is() {
        let mut terminal = Terminal::new(size(80, 24), &TerminalSettings::default()).unwrap();
        for line in 0..1000 {
            let _ = terminal.feed(format!("\x1b[3{}m{line}\x1b[0m 中文 e\u{301}\r\n", line % 8).as_bytes());
        }
        let _ = terminal.feed(b"\x1b[2;5H");
        let (_, history) = terminal.history();
        let (colors, _, pages) = lines::decode_history(&history).unwrap();
        let pages: Vec<Page> = pages.map(Result::unwrap).collect();
        assert_eq!(Some(&colors), terminal.page().unwrap().colors.as_ref());
        let rows: Vec<(&Page, usize)> =
            pages.iter().flat_map(|page| (0..usize::from(page.rows)).map(move |y| (page, y))).collect();
        assert_eq!(rows.len(), 1001);
        assert!(pages.len() > 5);
        for (line, (page, at)) in rows.iter().take(1000).enumerate() {
            let text = &page.lines[*at].spans[0];
            assert_eq!(text.text, lines::Text::Narrow(line.to_string()));
            assert_eq!(page.style(text).unwrap().foreground, lines::Color::Palette((line % 8) as u8));
        }
        let mut above = 0;
        let cursors: Vec<_> = (pages.iter())
            .filter_map(|page| {
                above += usize::from(page.rows);
                page.cursor.at.map(|[x, y]| (x, above - usize::from(page.rows) + usize::from(y)))
            })
            .collect();
        assert_eq!(cursors, [(4, 1001 - 24 + 1)]);
    }

    /// What a window draws of a terminal it only looks at is what its own
    /// would have shown for the same output: nterm saves the rows of that, see
    /// `saved_rows_are_those_a_surface_gives`.
    #[test]
    fn rows_are_those_a_surface_gives() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/grid/cases");
        // As a surface has them. One whose cursor may blink or not, as here, is
        // said to a daemon to be neither, and its terminal then starts without.
        let settings = TerminalSettings { cursor_blink: Some(true), grapheme_cluster: Some(true), ..Default::default() };
        let mut cases = 0;
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "vt") {
                continue;
            }
            let mut terminal = Terminal::new(size(80, 24), &settings).unwrap();
            let _ = terminal.feed(&std::fs::read(&path).unwrap());
            let mut page = terminal.page().unwrap();
            // They are sent without colors.
            (page.colors, page.cursor.color) = (None, None);
            assert_eq!(Page::decode(&std::fs::read(path.with_extension("rows")).unwrap()), Ok(page), "{}", path.display());
            cases += 1;
        }
        assert!(cases > 5);
    }

    /// The mouse so many pixels into a cell, in a picture with something clear
    /// around the cells.
    fn within(cell: [u16; 2], x: f32, act: MouseAct, mods: Mods) -> Input {
        let edges = [4, 2];
        let at = [f32::from(cell[0]) * 9.0 + 4.0 + x, f32::from(cell[1]) * 18.0 + 2.0 + 9.0];
        Input::Mouse(Mouse { act, mods, at, picture: Picture { size: [80 * 9 + 8, 24 * 18 + 4], edges } })
    }

    fn at(cell: [u16; 2], act: MouseAct, mods: Mods) -> Input {
        within(cell, 1.0, act, mods)
    }

    const PLAIN: Mods = Mods { shift: false, ctrl: false, alt: false };
    const SHIFT: Mods = Mods { shift: true, ..PLAIN };

    fn press(button: Button) -> MouseAct {
        MouseAct::Press { button, link: None }
    }

    fn release(button: Button) -> MouseAct {
        MouseAct::Release { button, followed: false }
    }

    impl Terminal {
        /// What a drag with the left button writes, over all of both cells, or a
        /// click at one.
        fn drag(&mut self, from: [u16; 2], to: [u16; 2], mods: Mods) -> String {
            let x = if from == to { 1.0 } else { 8.0 };
            let mut bytes = self.done(&at(from, press(Button::Left), mods)).bytes;
            bytes.extend(self.done(&within(to, x, MouseAct::Move, mods)).bytes);
            bytes.extend(self.done(&within(to, x, release(Button::Left), mods)).bytes);
            String::from_utf8(bytes).unwrap()
        }

        fn at_mouse(&mut self, cell: [u16; 2], act: MouseAct, mods: Mods) -> String {
            String::from_utf8(self.done(&at(cell, act, mods)).bytes).unwrap()
        }

        fn marks(&mut self) -> Vec<Option<[u16; 2]>> {
            self.read().unwrap().screen().page.lines.iter().map(|line| line.selected).collect()
        }
    }

    #[test]
    fn the_mouse_selects_cells_words_lines_and_blocks() {
        let mut terminal = terminal();
        let _ = terminal.feed(b"some words here\r\nand more\r\nlast");
        assert_eq!(terminal.selected_text(), "");
        let turn = terminal.turn();
        assert_eq!(terminal.drag([5, 0], [2, 1], PLAIN), "");
        assert_eq!(terminal.selected_text(), "words here\nand");
        assert_ne!(terminal.turn(), turn);
        assert_eq!(&terminal.marks()[..3], [Some([5, 79]), Some([0, 2]), None]);
        assert!(terminal.read().unwrap().screen().modes.selected);

        let block = Mods { ctrl: true, alt: true, ..PLAIN };
        // Not a second click where the last drag began.
        terminal.drag([1, 2], [1, 2], PLAIN);
        terminal.drag([5, 0], [7, 1], block);
        assert_eq!(terminal.selected_text(), "wor\nore");
        assert_eq!(&terminal.marks()[..3], [Some([5, 7]), Some([5, 7]), None]);

        // One click selects nothing, the second a word and the third a line.
        for text in ["", "words", "some words here"] {
            terminal.drag([7, 0], [7, 0], PLAIN);
            assert_eq!(terminal.selected_text(), text);
        }
        // A link is selected whole, if the window says that there is one.
        terminal.drag([1, 2], [1, 2], PLAIN);
        for _ in 0..2 {
            let link = Some([[5, 0], [2, 1]]);
            terminal.at_mouse([7, 0], MouseAct::Press { button: Button::Left, link }, PLAIN);
            terminal.at_mouse([7, 0], release(Button::Left), PLAIN);
        }
        assert_eq!(terminal.selected_text(), "words here\nand");

        // The right button copies and unselects.
        let done = terminal.done(&at([0, 0], press(Button::Right), PLAIN));
        assert_eq!(done, Done { bytes: Vec::new(), copied: Some("words here\nand".into()) });
        assert!(!terminal.read().unwrap().screen().modes.selected);
        assert_eq!(terminal.done(&at([0, 0], press(Button::Right), PLAIN)), Done::default());

        // Beside a screen that a program has made narrower than the pane, or
        // wider (DECCOLM).
        for columns in [80, 132] {
            let mut small = Terminal::new(size(100, 24), &TerminalSettings::default()).unwrap();
            let _ = small.feed(format!("\x1b[?40h\x1b[?3{}wide", if columns == 132 { 'h' } else { 'l' }).as_bytes());
            assert_eq!(small.grid().0, columns);
            small.drag([1, 0], [99, 0], PLAIN);
            assert_eq!(small.selected_text(), "ide");
        }
    }

    #[test]
    fn a_program_that_asks_is_told_of_the_mouse_and_shift_selects_all_the_same() {
        let mut terminal = terminal();
        let _ = terminal.feed(b"some words\x1b[?1000h\x1b[?1006h");
        assert!(terminal.read().unwrap().screen().modes.mouse);
        assert_eq!(terminal.drag([5, 0], [7, 0], PLAIN), "\x1b[<0;6;1M\x1b[<0;8;1m");
        assert_eq!(terminal.drag([5, 0], [7, 0], SHIFT), "");
        assert_eq!(terminal.selected_text(), "wor");
        // Motion with a button down, once for each cell, and any motion.
        let _ = terminal.feed(b"\x1b[?1002h");
        assert_eq!(terminal.drag([5, 0], [7, 0], PLAIN), "\x1b[<0;6;1M\x1b[<32;8;1M\x1b[<0;8;1m");
        assert_eq!(terminal.selected_text(), "");
        assert_eq!(terminal.at_mouse([1, 1], MouseAct::Move, PLAIN), "");
        let _ = terminal.feed(b"\x1b[?1003h");
        assert_eq!(terminal.at_mouse([2, 1], MouseAct::Move, PLAIN), "\x1b[<35;3;2M");
        assert_eq!(terminal.at_mouse([2, 1], MouseAct::Move, PLAIN), "");
        // One that takes Shift too gets it.
        let _ = terminal.feed(b"\x1b[>1s");
        assert_eq!(terminal.at_mouse([0, 0], press(Button::Left), SHIFT), "\x1b[<39;1;1M\x1b[<4;1;1M");
        terminal.at_mouse([0, 0], release(Button::Left), SHIFT);
        // Nothing is told where the user has turned that off.
        let mouse = MouseSettings { reporting: false, ..MouseSettings::default() };
        terminal.apply(&TerminalSettings { mouse: Some(mouse), ..TerminalSettings::default() });
        assert_eq!(terminal.drag([5, 0], [7, 0], PLAIN), "");
        assert_eq!(terminal.selected_text(), "wor");
    }

    #[test]
    fn the_wheel_goes_to_a_program_that_takes_it() {
        let mut terminal = terminal();
        let wheel = |x, y, pixels| MouseAct::Wheel { turned: [x, y], pixels };
        assert_eq!(terminal.at_mouse([0, 0], wheel(0.0, 1.0, false), PLAIN), "");
        // Three rows a notch: cursor keys on the alternate screen, in the form
        // that the program asked for.
        let _ = terminal.feed(b"\x1b[?1049h");
        assert_eq!(terminal.at_mouse([0, 0], wheel(0.0, 1.0, false), PLAIN), "\x1b[A\x1b[A\x1b[A");
        let _ = terminal.feed(b"\x1b[?1h");
        assert_eq!(terminal.at_mouse([0, 0], wheel(0.0, -1.0, false), PLAIN), "\x1bOB\x1bOB\x1bOB");
        // Buttons for one that is told of the mouse, and pixels add up.
        let _ = terminal.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(terminal.at_mouse([1, 0], wheel(0.0, 10.0, true), PLAIN), "");
        assert_eq!(terminal.at_mouse([1, 0], wheel(0.0, 10.0, true), PLAIN), "\x1b[<64;2;1M");
        assert_eq!(terminal.at_mouse([1, 0], wheel(-1.0, 0.0, false), PLAIN), "\x1b[<67;2;1M");
    }

    #[test]
    fn a_click_at_a_prompt_moves_the_cursor_there() {
        let mut terminal = terminal();
        let _ = terminal.feed(b"\x1b]133;A;cl=line\x07> \x1b]133;B\x07echo hi");
        assert_eq!(terminal.drag([4, 0], [4, 0], PLAIN), "\x1b[D".repeat(5));
        // Not one that opened a link, or dragged.
        terminal.at_mouse([4, 0], press(Button::Left), PLAIN);
        let followed = MouseAct::Release { button: Button::Left, followed: true };
        assert_eq!(terminal.at_mouse([4, 0], followed, PLAIN), "");
        assert_eq!(terminal.drag([4, 0], [6, 0], PLAIN), "");
    }

    #[test]
    fn a_program_is_told_whether_what_is_typed_goes_to_it() {
        let mut terminal = terminal();
        assert_eq!(terminal.done(&Input::Focus(true)), Done::default());
        // At once when it asks, and then of every change.
        assert_eq!(terminal.feed(b"\x1b[?1004h"), b"\x1b[I");
        assert_eq!(terminal.feed(b"\x1b[?1004h"), b"\x1b[I");
        assert_eq!(terminal.feed(b"\x1b[?1004l\x1bc"), b"");
        assert_eq!(terminal.feed(b"\x1b[?1004h"), b"\x1b[I");
        assert_eq!(terminal.done(&Input::Focus(false)).bytes, b"\x1b[O");
        // A key that is down then is let go, for a program that hears of that.
        let _ = terminal.feed(b"\x1b[>11u");
        let key = Key { key: GHOSTTY_KEY_A, unshifted: 'a'.into(), text: Some("a".into()), ..Key::default() };
        let _ = terminal.done(&Input::Focus(true));
        assert_eq!(terminal.done(&Input::Key(key)).bytes, b"\x1b[97u");
        assert_eq!(terminal.done(&Input::Focus(false)).bytes, b"\x1b[97;1:3u\x1b[O");
        assert_eq!(terminal.done(&Input::Focus(false)), Done::default());
    }

    #[test]
    fn a_bound_key_does_what_it_is_bound_to_and_is_not_told_of() {
        let mut terminal = terminal();
        // One that hears of keys that are let go.
        let _ = terminal.feed(b"some words\x1b[>11u");
        let key = |action, act: Act, performable| {
            let bound = Some(Bound { act, performable, consumed: true }).filter(|_| action != Action::Release);
            Input::Key(Key { action, key: GHOSTTY_KEY_A, unshifted: 'a'.into(), text: Some("a".into()), bound, ..Key::default() })
        };
        // Bound only where something is selected.
        assert_eq!(terminal.done(&key(Action::Press, Act::Copy, true)).bytes, b"\x1b[97u");
        assert_eq!(terminal.done(&key(Action::Release, Act::Copy, true)).bytes, b"\x1b[97;1:3u");
        assert_eq!(terminal.done(&key(Action::Press, Act::SelectAll, false)), Done::default());
        assert_eq!(terminal.done(&key(Action::Release, Act::SelectAll, false)), Done::default());
        assert_eq!(terminal.selected_text(), "some words");
        assert_eq!(terminal.done(&key(Action::Press, Act::Copy, true)), Done { bytes: Vec::new(), copied: Some("some words".into()) });
        assert_eq!(terminal.done(&key(Action::Press, Act::Adjust(0), true)), Done::default());
        assert_eq!(terminal.selected_text(), "some word");
        assert_eq!(terminal.done(&key(Action::Press, Act::Write(b"text".into()), false)).bytes, b"text");
        // Escape unselects.
        let escape = Key { key: KEY_ESCAPE, ..Key::default() };
        assert_eq!(terminal.done(&Input::Key(escape)).bytes, b"\x1b[27u");
        assert_eq!(terminal.selected_text(), "");
    }

    #[test]
    fn what_a_program_puts_on_the_clipboard_is_taken_once() {
        let mut terminal = terminal();
        assert_eq!(terminal.take_clipboard(), None);
        assert_eq!(terminal.feed(b"\x1b]52;c;aGVsbG8=\x07"), b"");
        assert_eq!(terminal.take_clipboard().as_deref(), Some("hello"));
        assert_eq!(terminal.take_clipboard(), None);
        // One that asks for it is not answered.
        assert_eq!(terminal.feed(b"\x1b]52;c;?\x07"), b"");
        assert_eq!(terminal.take_clipboard(), None);
    }
}

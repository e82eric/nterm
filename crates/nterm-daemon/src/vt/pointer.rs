//! What the mouse does at a pane, and what is selected there. A program that
//! asked to be told of the mouse is; otherwise it selects, as in a terminal of
//! Ghostty's: this does what its `Surface` does, step for step.
use super::*;
use nterm_session::input::{Act, Button, Mouse, MouseAct, Picture};
use nterm_session::protocol::{MouseSettings, ShiftCapture};

const OPT_SELECTION: i32 = 22;
const DATA_SELECTION: i32 = 31;
const DATA_MOUSE_SHIFT_CAPTURE: i32 = 43;
const POINT_VIEWPORT: i32 = 1;

const MODE_CURSOR_KEYS: u16 = 1;
const MODE_ALTERNATE_SCROLL: u16 = 1007;

const GESTURE_PRESS: i32 = 0;
const GESTURE_RELEASE: i32 = 1;
const GESTURE_DRAG: i32 = 2;
const GESTURE_CLICK_COUNT: i32 = 1;
const GESTURE_DRAGGED: i32 = 2;
const GESTURE_ANCHOR: i32 = 5;
const GESTURE_OPT_REF: i32 = 1;
const GESTURE_OPT_POSITION: i32 = 2;
const GESTURE_OPT_REPEAT_DISTANCE: i32 = 3;
const GESTURE_OPT_TIME_NS: i32 = 4;
const GESTURE_OPT_REPEAT_INTERVAL_NS: i32 = 5;
const GESTURE_OPT_WORD_BOUNDARIES: i32 = 6;
const GESTURE_OPT_BEHAVIORS: i32 = 7;
const GESTURE_OPT_RECTANGLE: i32 = 8;
const GESTURE_OPT_GEOMETRY: i32 = 9;
/// What one click selects, two and three: nothing, a word, and a line or, with
/// Ctrl, the output of a command.
const SELECTS_LINES: [i32; 3] = [0, 1, 2];
const SELECTS_OUTPUT: [i32; 3] = [0, 1, 3];

const ENCODER_OPT_SIZE: i32 = 3;
const ENCODER_OPT_ANY_BUTTON_PRESSED: i32 = 4;
const ENCODER_OPT_TRACK_LAST_CELL: i32 = 5;

const ACTION_PRESS: i32 = 0;
const ACTION_RELEASE: i32 = 1;
const ACTION_MOTION: i32 = 2;
const WHEEL_UP: i32 = 4;
const WHEEL_DOWN: i32 = 5;
const WHEEL_RIGHT: i32 = 6;
const WHEEL_LEFT: i32 = 7;

/// GhosttyCodepoints.
#[repr(C)]
struct Codepoints {
    ptr: *const u32,
    len: usize,
}

/// GhosttySelectionGestureGeometry.
#[repr(C)]
struct Geometry {
    columns: u32,
    cell_width: u32,
    padding_left: u32,
    screen_height: u32,
}

/// GhosttyMouseEncoderSize.
#[repr(C)]
struct EncoderSize {
    size: usize,
    screen: [u32; 2],
    cell: [u32; 2],
    top: u32,
    bottom: u32,
    right: u32,
    left: u32,
}

/// `ghostty_prompt_click_s`.
#[repr(C)]
struct PromptClick {
    event: [u8; 40],
    event_len: u8,
    left: u32,
    right: u32,
}

unsafe extern "C" {
    fn ghostty_selection_gesture_new(allocator: *const c_void, gesture: *mut *mut c_void) -> i32;
    fn ghostty_selection_gesture_free(gesture: *mut c_void, terminal: Raw);
    fn ghostty_selection_gesture_reset(gesture: *mut c_void, terminal: Raw);
    fn ghostty_selection_gesture_get(gesture: *mut c_void, terminal: Raw, data: i32, out: *mut c_void) -> i32;
    fn ghostty_selection_gesture_event_new(allocator: *const c_void, event: *mut *mut c_void, kind: i32) -> i32;
    fn ghostty_selection_gesture_event_free(event: *mut c_void);
    fn ghostty_selection_gesture_event_set(event: *mut c_void, option: i32, value: *const c_void) -> i32;
    fn ghostty_selection_gesture_event(gesture: *mut c_void, terminal: Raw, event: *mut c_void, out: *mut Selection) -> i32;
    fn ghostty_terminal_select_all(terminal: Raw, out: *mut Selection) -> i32;
    fn ghostty_terminal_selection_adjust(terminal: Raw, selection: *mut Selection, adjustment: i32) -> i32;
    fn ghostty_terminal_prompt_click(terminal: Raw, x: u16, y: u16, out: *mut PromptClick) -> bool;
    fn ghostty_mouse_encoder_new(allocator: *const c_void, encoder: *mut *mut c_void) -> i32;
    fn ghostty_mouse_encoder_free(encoder: *mut c_void);
    fn ghostty_mouse_encoder_set(encoder: *mut c_void, option: i32, value: *const c_void) -> i32;
    fn ghostty_mouse_encoder_set_from_terminal(encoder: *mut c_void, terminal: Raw) -> i32;
    fn ghostty_mouse_encoder_encode(encoder: *mut c_void, event: *mut c_void, buf: *mut u8, len: usize, written: *mut usize) -> i32;
    fn ghostty_mouse_event_new(allocator: *const c_void, event: *mut *mut c_void) -> i32;
    fn ghostty_mouse_event_free(event: *mut c_void);
    fn ghostty_mouse_event_set_action(event: *mut c_void, action: i32) -> i32;
    fn ghostty_mouse_event_set_button(event: *mut c_void, button: i32) -> i32;
    fn ghostty_mouse_event_set_mods(event: *mut c_void, mods: u16) -> i32;
    fn ghostty_mouse_event_set_position(event: *mut c_void, at: Position) -> i32;
}

/// GhosttyMousePosition.
#[repr(C)]
struct Position {
    x: f32,
    y: f32,
}

/// What a terminal knows of the mouse.
pub(super) struct Pointer {
    pub(super) settings: MouseSettings,
    /// The library's own of the clicks and of what they select.
    gesture: *mut c_void,
    encoder: *mut c_void,
    /// Where the mouse was last, in pixels.
    at: [f32; 2],
    /// The buttons that are down: left, right and middle.
    down: [bool; 3],
    /// How far the wheel was turned that is less than a cell.
    turned: [f64; 2],
    /// When the left button was last pressed to select, and what that time is
    /// counted from.
    clicked: Option<Instant>,
    made: Instant,
}

impl Pointer {
    pub(super) fn new() -> Self {
        let (mut gesture, mut encoder) = (std::ptr::null_mut(), std::ptr::null_mut());
        unsafe {
            assert_eq!(ghostty_selection_gesture_new(std::ptr::null(), &mut gesture), 0, "ghostty_selection_gesture_new failed");
            assert_eq!(ghostty_mouse_encoder_new(std::ptr::null(), &mut encoder), 0, "ghostty_mouse_encoder_new failed");
            let track = true;
            ghostty_mouse_encoder_set(encoder, ENCODER_OPT_TRACK_LAST_CELL, (&raw const track).cast());
        }
        let settings = MouseSettings::default();
        Self { settings, gesture, encoder, at: [-1.0; 2], down: [false; 3], turned: [0.0; 2], clicked: None, made: Instant::now() }
    }

    /// Before the terminal goes, which it is of.
    pub(super) fn free(&mut self, terminal: Raw) {
        unsafe {
            ghostty_selection_gesture_free(self.gesture, terminal);
            ghostty_mouse_encoder_free(self.encoder);
        }
    }
}

/// An event of the gesture's, with what it is made of.
struct Gesture(*mut c_void);

impl Gesture {
    fn new(kind: i32) -> Self {
        let mut event = std::ptr::null_mut();
        assert_eq!(unsafe { ghostty_selection_gesture_event_new(std::ptr::null(), &mut event, kind) }, 0, "ghostty_selection_gesture_event_new failed");
        Self(event)
    }

    fn set<T>(&self, option: i32, value: &T) {
        unsafe { ghostty_selection_gesture_event_set(self.0, option, std::ptr::from_ref(value).cast()) };
    }

    /// Where words end, if that is configured.
    fn bound(&self, boundaries: &[u32]) {
        if !boundaries.is_empty() {
            self.set(GESTURE_OPT_WORD_BOUNDARIES, &Codepoints { ptr: boundaries.as_ptr(), len: boundaries.len() });
        }
    }
}

impl Drop for Gesture {
    fn drop(&mut self) {
        unsafe { ghostty_selection_gesture_event_free(self.0) };
    }
}

impl Selection {
    fn none() -> Self {
        let empty = GridRef { node: std::ptr::null_mut(), x: 0, y: 0 };
        Self { start: empty, end: empty, rectangle: false }
    }
}

impl Terminal {
    pub(super) fn mouse(&mut self, mouse: &Mouse) -> Done {
        match mouse.act {
            MouseAct::Move => self.moved(mouse).into(),
            MouseAct::Press { button, link } => self.pressed_at(mouse, button, link),
            MouseAct::Release { button, followed } => self.released_at(mouse, button, followed).into(),
            MouseAct::Wheel { turned, pixels } => self.turned_at(mouse, turned, pixels).into(),
        }
    }

    /// Whether the program is told of the mouse.
    pub(super) fn reports_mouse(&self) -> bool {
        self.pointer.settings.reporting && self.tracks_mouse()
    }

    fn tracks_mouse(&self) -> bool {
        let mut tracks = false;
        unsafe { ghostty_terminal_get(self.raw, DATA_MOUSE_TRACKING, (&raw mut tracks).cast()) };
        tracks
    }

    /// Whether the program is told of it with Shift held too.
    fn takes_shift(&self) -> bool {
        let mut asked = false;
        let says = unsafe { ghostty_terminal_get(self.raw, DATA_MOUSE_SHIFT_CAPTURE, (&raw mut asked).cast()) } == 0;
        match self.pointer.settings.shift {
            ShiftCapture::Never => false,
            ShiftCapture::Always => true,
            _ if says => asked,
            shift => shift == ShiftCapture::Yes,
        }
    }

    fn moved(&mut self, mouse: &Mouse) -> Vec<u8> {
        if mouse.at.iter().zip(self.pointer.at).all(|(at, was)| (at - was).abs() < 1.0) {
            return Vec::new();
        }
        self.pointer.at = mouse.at;
        self.moved_to(mouse)
    }

    fn moved_to(&mut self, mouse: &Mouse) -> Vec<u8> {
        let selects = mouse.mods.shift && !self.takes_shift() && self.pointer.down.contains(&true);
        if self.reports_mouse() && !selects {
            let button = self.pointer.down.iter().zip(1..).find_map(|(down, button)| down.then_some(button));
            return self.report(mouse, ACTION_MOTION, button);
        }
        let mut anchor = GridRef { node: std::ptr::null_mut(), x: 0, y: 0 };
        if self.pointer.down[0] && self.clicks() > 0 && self.gesture_data(GESTURE_ANCHOR, &mut anchor) {
            let event = Gesture::new(GESTURE_DRAG);
            event.set(GESTURE_OPT_REF, &self.cell_at(self.cell(mouse)));
            event.set(GESTURE_OPT_POSITION, &mouse.at.map(f64::from));
            event.set(GESTURE_OPT_RECTANGLE, &(mouse.mods.ctrl && mouse.mods.alt));
            event.bound(&self.pointer.settings.word_boundaries);
            let geometry = Geometry {
                columns: self.hooks.size.columns.into(),
                cell_width: self.hooks.size.cell_width,
                padding_left: mouse.picture.edges[0],
                screen_height: mouse.picture.size[1],
            };
            event.set(GESTURE_OPT_GEOMETRY, &geometry);
            let selected = self.gesture(&event);
            self.select(selected);
        }
        Vec::new()
    }

    fn pressed_at(&mut self, mouse: &Mouse, button: Button, link: Option<[[u16; 2]; 2]>) -> Done {
        let mut done = Done::from(self.moved(mouse));
        self.pointer.down[button as usize] = true;
        let takes_shift = self.takes_shift();
        let interval = self.pointer.settings.click_interval_ns;
        if button == Button::Left && mouse.mods.shift && !takes_shift && self.clicks() > 0 && self.selected().is_some()
            && self.pointer.clicked.is_some_and(|at| at.elapsed().as_nanos() > interval.into())
        {
            // What is selected goes on to here.
            done.bytes.extend(self.moved_to(mouse));
            return done;
        }
        if self.reports_mouse() && !(mouse.mods.shift && !takes_shift) {
            done.bytes.extend(self.tell_button(mouse, ACTION_PRESS, button));
            return done;
        }
        match button {
            Button::Left => self.click(mouse, link),
            Button::Right => {
                done.copied = self.copy();
                self.select(None);
            }
            // It pastes in Ghostty, which asks its host for the text: nterm
            // gives a surface none.
            Button::Middle => {}
        }
        done
    }

    fn released_at(&mut self, mouse: &Mouse, button: Button, followed: bool) -> Vec<u8> {
        let mut bytes = self.moved(mouse);
        self.pointer.down[button as usize] = false;
        if button == Button::Left {
            let event = Gesture::new(GESTURE_RELEASE);
            event.set(GESTURE_OPT_REF, &self.cell_at(self.cell(mouse)));
            self.gesture(&event);
            if followed {
                return bytes;
            }
            if let Some(moves) = self.prompt_click(mouse) {
                bytes.extend(moves);
                return bytes;
            }
        }
        if self.reports_mouse() && (!mouse.mods.shift || self.takes_shift()) {
            bytes.extend(self.tell_button(mouse, ACTION_RELEASE, button));
        }
        bytes
    }

    fn turned_at(&mut self, mouse: &Mouse, turned: [f64; 2], pixels: bool) -> Vec<u8> {
        let [precision, notch] = self.pointer.settings.scroll;
        let cell = [self.hooks.size.cell_width, self.hooks.size.cell_height].map(|size| f64::from(size.max(1)));
        let mut whole = |axis: usize, by: f64| {
            let all = self.pointer.turned[axis] + by;
            let cells = (all / cell[axis]).trunc();
            self.pointer.turned[axis] = all - cells * cell[axis];
            cells as i32
        };
        let rows = match turned[1] {
            0.0 => 0,
            by => whole(1, if pixels { by * precision } else { by * cell[1] * notch }),
        };
        let columns = match turned[0] {
            0.0 => 0,
            by if pixels => whole(0, by),
            by => by.round() as i32,
        };
        let reports = self.reports_mouse();
        if reports {
            self.select(None);
        }
        let mut alternate = 0i32;
        unsafe { ghostty_terminal_get(self.raw, DATA_ACTIVE_SCREEN, (&raw mut alternate).cast()) };
        if alternate != 0 && !self.tracks_mouse() && self.mode(MODE_ALTERNATE_SCROLL) {
            if rows != 0 {
                self.select(None);
            }
            return self.cursor_keys(if rows > 0 { b'A' } else { b'B' }, rows.unsigned_abs());
        }
        let mut bytes = Vec::new();
        if reports {
            let turns = [(rows, WHEEL_UP, WHEEL_DOWN), (columns, WHEEL_RIGHT, WHEEL_LEFT)];
            for (count, forth, back) in turns {
                for _ in 0..count.unsigned_abs() {
                    bytes.extend(self.report(mouse, ACTION_PRESS, Some(if count > 0 { forth } else { back })));
                }
            }
        }
        bytes
    }

    /// The left button is pressed where the program is not told of it.
    fn click(&mut self, mouse: &Mouse, link: Option<[[u16; 2]; 2]>) {
        let now = Instant::now();
        self.pointer.clicked = Some(now);
        let event = Gesture::new(GESTURE_PRESS);
        event.set(GESTURE_OPT_TIME_NS, &((now - self.pointer.made).as_nanos() as u64));
        event.set(GESTURE_OPT_REF, &self.cell_at(self.cell(mouse)));
        event.set(GESTURE_OPT_POSITION, &mouse.at.map(f64::from));
        event.set(GESTURE_OPT_REPEAT_DISTANCE, &f64::from(self.hooks.size.cell_width));
        event.set(GESTURE_OPT_REPEAT_INTERVAL_NS, &self.pointer.settings.click_interval_ns);
        event.set(GESTURE_OPT_BEHAVIORS, if mouse.mods.ctrl { &SELECTS_OUTPUT } else { &SELECTS_LINES });
        event.bound(&self.pointer.settings.word_boundaries);
        let mut selected = self.gesture(&event);
        let clicks = self.clicks();
        if let Some([start, end]) = link.filter(|_| clicks == 2) {
            selected = Some(Selection { start: self.cell_at(start), end: self.cell_at(end), rectangle: false });
        }
        if selected.is_some() || clicks == 1 {
            self.select(selected);
        }
    }

    /// The left button was let go at a prompt, whose shell is told if it takes
    /// clicks, or has its cursor moved there.
    fn prompt_click(&mut self, mouse: &Mouse) -> Option<Vec<u8>> {
        let mut dragged = false;
        self.gesture_data(GESTURE_DRAGGED, &mut dragged);
        if !self.pointer.settings.moves_cursor || self.clicks() == 0 || dragged || self.selected().is_some() {
            return None;
        }
        let [x, y] = self.cell(mouse);
        let mut click = PromptClick { event: [0; 40], event_len: 0, left: 0, right: 0 };
        if !unsafe { ghostty_terminal_prompt_click(self.raw, x, y, &mut click) } {
            return None;
        }
        let mut bytes = click.event[..usize::from(click.event_len)].to_vec();
        bytes.extend(self.cursor_keys(b'D', click.left));
        bytes.extend(self.cursor_keys(b'C', click.right));
        Some(bytes)
    }

    fn cursor_keys(&self, key: u8, count: u32) -> Vec<u8> {
        let form = if self.mode(MODE_CURSOR_KEYS) { b'O' } else { b'[' };
        [0x1b, form, key].repeat(count as usize)
    }

    fn tell_button(&mut self, mouse: &Mouse, action: i32, button: Button) -> Vec<u8> {
        self.select(None);
        unsafe { ghostty_selection_gesture_reset(self.pointer.gesture, self.raw) };
        self.report(mouse, action, Some(button as i32 + 1))
    }

    /// What the program is told of the mouse, if it asked for that.
    fn report(&mut self, mouse: &Mouse, action: i32, button: Option<i32>) -> Vec<u8> {
        let Picture { size: [width, height], edges: [left, top] } = mouse.picture;
        let grid = self.hooks.size;
        let size = EncoderSize {
            size: size_of::<EncoderSize>(),
            screen: [width, height],
            cell: [grid.cell_width, grid.cell_height],
            top,
            bottom: height.saturating_sub(top + u32::from(grid.rows) * grid.cell_height),
            right: width.saturating_sub(left + u32::from(grid.columns) * grid.cell_width),
            left,
        };
        let any = self.pointer.down.contains(&true);
        let (mut out, mut written) = ([0u8; 64], 0usize);
        let mut event = std::ptr::null_mut();
        unsafe {
            let encoder = self.pointer.encoder;
            ghostty_mouse_encoder_set_from_terminal(encoder, self.raw);
            ghostty_mouse_encoder_set(encoder, ENCODER_OPT_SIZE, (&raw const size).cast());
            ghostty_mouse_encoder_set(encoder, ENCODER_OPT_ANY_BUTTON_PRESSED, (&raw const any).cast());
            if ghostty_mouse_event_new(std::ptr::null(), &mut event) != 0 {
                return Vec::new();
            }
            ghostty_mouse_event_set_action(event, action);
            if let Some(button) = button {
                ghostty_mouse_event_set_button(event, button);
            }
            ghostty_mouse_event_set_mods(event, bits(mouse.mods));
            ghostty_mouse_event_set_position(event, Position { x: mouse.at[0], y: mouse.at[1] });
            let result = ghostty_mouse_encoder_encode(encoder, event, out.as_mut_ptr(), out.len(), &mut written);
            ghostty_mouse_event_free(event);
            if result != 0 {
                return Vec::new();
            }
        }
        out[..written].to_vec()
    }

    /// The cell that was pointed at, or the one nearest to that.
    fn cell(&self, mouse: &Mouse) -> [u16; 2] {
        let size = &self.hooks.size;
        // A program can have made it wider or narrower than the pane.
        let (columns, rows) = self.grid();
        let cell = |axis: usize, cell: u32, count: u16| {
            let at = (mouse.at[axis] - mouse.picture.edges[axis] as f32) / cell.max(1) as f32;
            // Below nothing and past everything are the edges.
            (at as u16).min(count.saturating_sub(1))
        };
        [cell(0, size.cell_width, columns), cell(1, size.cell_height, rows)]
    }

    fn cell_at(&self, [x, y]: [u16; 2]) -> GridRef {
        let mut cell = GridRef { node: std::ptr::null_mut(), x: 0, y: 0 };
        let (columns, rows) = self.grid();
        let (x, y) = (x.min(columns.saturating_sub(1)), y.min(rows.saturating_sub(1)));
        let result = unsafe { ghostty_terminal_grid_ref(self.raw, point(POINT_VIEWPORT, x, y.into()), &mut cell) };
        assert_eq!(result, 0, "ghostty_terminal_grid_ref failed for a cell of the view");
        cell
    }

    fn gesture(&mut self, event: &Gesture) -> Option<Selection> {
        let mut selection = Selection::none();
        let result = unsafe { ghostty_selection_gesture_event(self.pointer.gesture, self.raw, event.0, &mut selection) };
        (result == 0).then_some(selection)
    }

    fn gesture_data<T>(&self, data: i32, out: &mut T) -> bool {
        unsafe { ghostty_selection_gesture_get(self.pointer.gesture, self.raw, data, std::ptr::from_mut(out).cast()) == 0 }
    }

    /// How many clicks there have been one after another.
    fn clicks(&self) -> u8 {
        let mut clicks = 0u8;
        self.gesture_data(GESTURE_CLICK_COUNT, &mut clicks);
        clicks
    }

    fn selected(&self) -> Option<Selection> {
        let mut selection = Selection::none();
        let result = unsafe { ghostty_terminal_get(self.raw, DATA_SELECTION, (&raw mut selection).cast()) };
        (result == 0).then_some(selection)
    }

    pub(super) fn is_selected(raw: Raw) -> bool {
        let mut selection = Selection::none();
        unsafe { ghostty_terminal_get(raw, DATA_SELECTION, (&raw mut selection).cast()) == 0 }
    }

    pub(super) fn select(&mut self, selection: Option<Selection>) {
        if selection.is_none() && self.selected().is_none() {
            return;
        }
        let selection = selection.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        unsafe { ghostty_terminal_set(self.raw, OPT_SELECTION, selection.cast()) };
        self.turn += 1;
    }

    /// What is selected, as text: what wraps is one line, and the spaces at the
    /// ends of lines are there without `trim`.
    fn text_of_selection(&mut self, trim: bool) -> Option<String> {
        let selection = self.selected()?;
        Some(self.format(&selection, trim, true))
    }

    pub fn selected_text(&mut self) -> String {
        self.text_of_selection(false).unwrap_or_default()
    }

    fn copy(&mut self) -> Option<String> {
        self.text_of_selection(self.pointer.settings.trims)
    }

    /// Do `act`. Whether it did anything.
    pub(super) fn act(&mut self, act: &Act, done: &mut Done) -> bool {
        match act {
            Act::Nothing => false,
            Act::Copy => {
                done.copied = self.copy();
                done.copied.is_some()
            }
            Act::SelectAll => {
                let mut all = Selection::none();
                if unsafe { ghostty_terminal_select_all(self.raw, &mut all) } == 0 {
                    self.select(Some(all));
                }
                true
            }
            Act::Adjust(to) => {
                let Some(mut selection) = self.selected() else { return false };
                if unsafe { ghostty_terminal_selection_adjust(self.raw, &mut selection, i32::from(*to)) } == 0 {
                    self.select(Some(selection));
                }
                true
            }
            Act::Write(bytes) => {
                done.bytes.extend(bytes);
                true
            }
        }
    }
}

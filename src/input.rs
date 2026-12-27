use crate::ghostty_ffi::{
    Host, nterm_host_key, nterm_host_mouse_button, nterm_host_mouse_pos, nterm_host_mouse_scroll,
    nterm_host_preedit, nterm_host_text,
};
use nterm_session::input::{Action, Bound, Button, Input, Key, Mods, MouseAct};
use std::ffi::CString;

/// A turn of the wheel, in pixels, or else in notches. Up is positive.
pub(crate) struct Turn {
    pub(crate) y: f64,
    pub(crate) pixels: bool,
}

/// What is done at a pane.
pub(crate) enum Event {
    /// For its shell.
    Input(Input),
    /// With the mouse, so many pixels from the left and the top of the pane.
    Mouse { act: MouseAct, mods: Mods, at: [f32; 2] },
    /// An input method is composing this, or no longer if it is empty.
    Composed(String),
}

/// A pane that something may be done at.
pub(crate) struct At<'a> {
    pub(crate) rect: egui::Rect,
    pub(crate) scale: f32,
    /// In pixels.
    pub(crate) size: [u32; 2],
    pub(crate) keyboard_blocked: bool,
    /// What the terminal's configuration has bound to a key.
    pub(crate) bound: &'a dyn Fn(&Key) -> Option<Bound>,
}

/// What was done at a pane by `events`, in order.
pub(crate) fn events(events: &[egui::Event], ui: &egui::Ui, pane: &At<'_>) -> Vec<Event> {
    let pointer_owned = ui.ctx().egui_wants_pointer_input();
    let keyboard_owned = pane.keyboard_blocked || ui.ctx().egui_wants_keyboard_input();
    let mouse_owned = pointer_owned || pane.keyboard_blocked;
    let (modifiers, hovered) = ui.input(|input| (input.modifiers, input.pointer.hover_pos()));
    let mut done = Vec::new();
    let key = |mut key: Key| {
        key.bound = (key.action != Action::Release).then(|| (pane.bound)(&key)).flatten();
        Event::Input(Input::Key(key))
    };
    let text = |text: &str| Some(text.to_owned()).filter(|text| !text.contains('\0'));
    let mouse = |act, mods, at: egui::Pos2| {
        let at = (at - pane.rect.min) * pane.scale;
        Event::Mouse { act, mods: held(mods), at: [at.x, at.y] }
    };

    for (index, event) in events.iter().enumerate() {
        match event {
            // egui-winit takes Ctrl+C for the clipboard's before it gives it as
            // a key. In the terminal it is one.
            egui::Event::Copy if !keyboard_owned => {
                let (c, unshifted) = library_key(egui::Key::C).expect("C has a number");
                for action in [Action::Press, Action::Release] {
                    done.push(key(Key { action, key: c, mods: held(egui::Modifiers::CTRL), unshifted, ..Key::default() }));
                }
            }
            egui::Event::Key { key: logical, physical_key, pressed, repeat, modifiers, .. } if !keyboard_owned => {
                let action = match (pressed, repeat) {
                    (false, _) => Action::Release,
                    (true, true) => Action::Repeat,
                    (true, false) => Action::Press,
                };
                // The text of a key comes right after it, and is part of it.
                let typed = paired_key_text(events, index).filter(|_| *pressed).and_then(text);
                let native = physical_key.unwrap_or(*logical);
                #[cfg(windows)]
                if let Some(sequence) = win32_picker_key(native, *modifiers, *pressed) {
                    // ConPTY accepts Win32 key events as CSI ... _. This preserves
                    // Ctrl+Shift for PSReadLine, which asks for mode 9001; the
                    // legacy Ctrl+G byte loses Shift before it reaches it.
                    done.push(key(Key { text: sequence.into_string().ok(), ..Key::default() }));
                    continue;
                }
                let Some((number, unshifted)) = library_key(native).or_else(|| typed.as_ref().map(|_| (0, 0))) else {
                    continue;
                };
                done.push(key(Key { action, key: number, mods: held(*modifiers), unshifted, text: typed, bound: None }));
            }
            egui::Event::Text(typed) if !keyboard_owned && !text_follows_key(events, index) => {
                if let Some(typed) = text(typed) {
                    done.push(key(Key { mods: held(modifiers), text: Some(typed), ..Key::default() }));
                }
            }
            egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) if !keyboard_owned => done.push(Event::Composed(text.clone())),
            egui::Event::Ime(egui::ImeEvent::Commit(typed)) if !keyboard_owned => {
                done.push(Event::Composed(String::new()));
                if let Some(typed) = text(typed) {
                    done.push(key(Key { text: Some(typed), ..Key::default() }));
                }
            }
            egui::Event::Paste(text) if !keyboard_owned => done.push(Event::Input(Input::Paste(text.clone()))),
            egui::Event::PointerMoved(at) if !mouse_owned && pane.rect.contains(*at) => {
                done.push(mouse(MouseAct::Move, modifiers, *at));
            }
            egui::Event::PointerButton { pos, button, pressed, modifiers } if !mouse_owned && pane.rect.contains(*pos) => {
                let button = match button {
                    egui::PointerButton::Primary => Button::Left,
                    egui::PointerButton::Secondary => Button::Right,
                    egui::PointerButton::Middle => Button::Middle,
                    _ => continue,
                };
                let act = match pressed {
                    true => MouseAct::Press { button, link: None },
                    false => MouseAct::Release { button, followed: false },
                };
                done.push(mouse(act, *modifiers, *pos));
            }
            egui::Event::MouseWheel { unit, delta, .. } if !pointer_owned => {
                let Some(at) = hovered.filter(|at| pane.rect.contains(*at)) else { continue };
                let (factor, pixels) = match unit {
                    egui::MouseWheelUnit::Point => (f64::from(pane.scale), true),
                    egui::MouseWheelUnit::Line => (1.0, false),
                    egui::MouseWheelUnit::Page => (f64::from(pane.size[1]), true),
                };
                let turned = [f64::from(delta.x) * factor, f64::from(delta.y) * factor];
                done.push(mouse(MouseAct::Wheel { turned, pixels }, modifiers, at));
            }
            _ => {}
        }
    }
    done
}

fn held(value: egui::Modifiers) -> Mods {
    Mods { shift: value.shift, ctrl: value.ctrl, alt: value.alt }
}

/// The library's number for a key (`GHOSTTY_KEY_*`), and what the key types
/// without Shift.
fn library_key(key: egui::Key) -> Option<(i32, u32)> {
    let (usb, unshifted) = key_to_usb(key)?;
    let number = match usb & 0xffff {
        letter @ 0x04..=0x1d => letter as i32 + 16,
        digit @ 0x1e..=0x26 => digit as i32 - 0x1e + 7,
        0x27 => 6,
        0x28 => 58,
        0x29 => 120,
        0x2a => 53,
        0x2b => 64,
        0x2c => 63,
        0x2d => 46,
        0x2e => 16,
        0x2f => 3,
        0x30 => 4,
        0x31 => 2,
        0x33 => 49,
        0x34 => 48,
        0x35 => 1,
        0x36 => 5,
        0x37 => 47,
        0x38 => 50,
        function @ 0x3a..=0x45 => function as i32 - 0x3a + 121,
        0x4a => 71,
        0x4b => 74,
        0x4c => 68,
        0x4d => 69,
        0x4e => 73,
        0x4f => 77,
        0x50 => 76,
        0x51 => 75,
        0x52 => 78,
        _ => return None,
    };
    Some((number, unshifted))
}

/// Give the terminal its input. The turns of the wheel over it are given back
/// instead if `keep_wheel`.
pub(crate) fn forward(
    host: *mut Host,
    terminal_size: [u32; 2],
    ui: &egui::Ui,
    rect: egui::Rect,
    scale: f32,
    modal_input_blocked: bool,
    keep_wheel: bool,
) -> Vec<Turn> {
    let events = ui.input(|input| input.events.clone());
    let pointer_owned = ui.ctx().egui_wants_pointer_input();
    let keyboard_owned = modal_input_blocked || ui.ctx().egui_wants_keyboard_input();
    let mut turns = Vec::new();

    for (index, event) in events.iter().cloned().enumerate() {
        match event {
            egui::Event::Copy if !keyboard_owned => {
                // egui-winit consumes Ctrl+C as a clipboard shortcut before it
                // can emit a Key event. In the terminal it must reach the PTY.
                let (usb, unshifted) = key_to_usb(egui::Key::C).expect("C has a USB keycode");
                unsafe {
                    nterm_host_key(
                        host,
                        1,
                        mods(egui::Modifiers::CTRL),
                        usb,
                        unshifted,
                        std::ptr::null(),
                    );
                    nterm_host_key(
                        host,
                        0,
                        mods(egui::Modifiers::CTRL),
                        usb,
                        unshifted,
                        std::ptr::null(),
                    );
                }
            }
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
                ..
            } if !keyboard_owned => {
                // egui-winit emits translated Text immediately after its Key.
                // Keep them in one Ghostty key event; sending Text through the
                // paste API makes each typed character a bracketed paste.
                let text = if pressed {
                    paired_key_text(&events, index).and_then(|text| CString::new(text).ok())
                } else {
                    None
                };
                let native_key = physical_key.unwrap_or(key);
                #[cfg(windows)]
                if let Some(sequence) = win32_picker_key(native_key, modifiers, pressed) {
                    // ConPTY accepts Win32 key events as CSI ... _. This preserves
                    // Ctrl+Shift for PSReadLine, which asks for mode 9001; the
                    // legacy Ctrl+G byte loses Shift before it reaches it.
                    unsafe {
                        nterm_host_key(host, 1, 0, 0, 0, sequence.as_ptr());
                    }
                    continue;
                }
                let Some((usb, unshifted)) =
                    key_to_usb(native_key).or_else(|| text.as_ref().map(|_| (0, 0)))
                else {
                    continue;
                };
                let action = if !pressed {
                    0
                } else if repeat {
                    2
                } else {
                    1
                };
                unsafe {
                    nterm_host_key(
                        host,
                        action,
                        mods(modifiers),
                        usb,
                        unshifted,
                        text.as_ref().map_or(std::ptr::null(), |text| text.as_ptr()),
                    );
                }
            }
            egui::Event::Text(text) if !keyboard_owned && !text_follows_key(&events, index) => {
                if let Ok(text) = CString::new(text.as_str()) {
                    unsafe {
                        nterm_host_key(
                            host,
                            1,
                            mods(ui.input(|input| input.modifiers)),
                            0,
                            0,
                            text.as_ptr(),
                        );
                    }
                }
            }
            egui::Event::Paste(text) if !keyboard_owned => unsafe {
                nterm_host_text(host, text.as_ptr().cast(), text.len());
            },
            egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) if !keyboard_owned => unsafe {
                nterm_host_preedit(host, text.as_ptr().cast(), text.len());
            },
            egui::Event::Ime(egui::ImeEvent::Commit(text)) if !keyboard_owned => {
                unsafe { nterm_host_preedit(host, "".as_ptr().cast(), 0) };
                if let Ok(text) = CString::new(text.as_str()) {
                    unsafe { nterm_host_key(host, 1, 0, 0, 0, text.as_ptr()) };
                }
            }
            egui::Event::PointerMoved(pos)
                if !pointer_owned && !modal_input_blocked && rect.contains(pos) =>
            unsafe {
                let (x, y) = surface_pointer_position(pos, rect);
                nterm_host_mouse_pos(host, x, y, mods(ui.input(|i| i.modifiers)));
            },
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } if !pointer_owned && !modal_input_blocked && rect.contains(pos) => {
                let button = match button {
                    egui::PointerButton::Primary => 1,
                    egui::PointerButton::Secondary => 2,
                    egui::PointerButton::Middle => 3,
                    _ => continue,
                };
                unsafe {
                    let (x, y) = surface_pointer_position(pos, rect);
                    nterm_host_mouse_pos(host, x, y, mods(modifiers));
                    nterm_host_mouse_button(
                        host,
                        if pressed { 1 } else { 0 },
                        button,
                        mods(modifiers),
                    );
                }
            }
            egui::Event::MouseWheel { unit, delta, .. }
                if !pointer_owned
                    && ui.input(|input| {
                        input
                            .pointer
                            .hover_pos()
                            .is_some_and(|pos| rect.contains(pos))
                    }) =>
            {
                let (factor, scroll_mods) = match unit {
                    egui::MouseWheelUnit::Point => (scale as f64, 1),
                    egui::MouseWheelUnit::Line => (1.0, 0),
                    egui::MouseWheelUnit::Page => (terminal_size[1] as f64, 1),
                };
                if keep_wheel {
                    turns.push(Turn { y: delta.y as f64 * factor, pixels: scroll_mods == 1 });
                    continue;
                }
                unsafe {
                    nterm_host_mouse_scroll(
                        host,
                        delta.x as f64 * factor,
                        delta.y as f64 * factor,
                        scroll_mods,
                    );
                }
            }
            _ => {}
        }
    }
    turns
}

fn surface_pointer_position(pos: egui::Pos2, rect: egui::Rect) -> (f64, f64) {
    // Ghostty's embedded surface converts these logical coordinates to pixels
    // using its content scale. Scaling here would apply the factor twice.
    ((pos.x - rect.left()) as f64, (pos.y - rect.top()) as f64)
}

fn mods(value: egui::Modifiers) -> i32 {
    (if value.shift { 1 } else { 0 })
        | (if value.ctrl { 2 } else { 0 })
        | (if value.alt { 4 } else { 0 })
}

#[cfg(windows)]
fn win32_picker_key(key: egui::Key, modifiers: egui::Modifiers, pressed: bool) -> Option<CString> {
    if !modifiers.shift {
        return None;
    }
    // SHIFT_PRESSED with LEFT_CTRL_PRESSED, or with LEFT_ALT_PRESSED.
    let (virtual_key, scan_code, unicode, state) = match (modifiers.ctrl, modifiers.alt, key) {
        (true, false, egui::Key::B) => (66, 48, 2, 24),
        (true, false, egui::Key::G) => (71, 34, 7, 24),
        (true, false, egui::Key::H) => (72, 35, 8, 24),
        (true, false, egui::Key::O) => (79, 24, 15, 24),
        (true, false, egui::Key::P) => (80, 25, 16, 24),
        (true, false, egui::Key::T) => (84, 20, 20, 24),
        // As a byte this is the same as Ctrl+Space without Shift.
        (true, false, egui::Key::Space) => (32, 57, 32, 24),
        // As bytes this is ESC O, which is also how the codes of function
        // keys begin: the console waits for the rest, and takes the next
        // key typed for it.
        (false, true, egui::Key::O) => (79, 24, 79, 18),
        _ => return None,
    };
    // CSI Vk;Sc;Uc;Kd;Cs;Rc _
    CString::new(format!(
        "\x1b[{virtual_key};{scan_code};{unicode};{};{state};1_",
        u8::from(pressed)
    ))
    .ok()
}

fn paired_key_text(events: &[egui::Event], index: usize) -> Option<&str> {
    match events.get(index + 1) {
        Some(egui::Event::Text(text)) => Some(text),
        _ => None,
    }
}

fn text_follows_key(events: &[egui::Event], index: usize) -> bool {
    matches!(
        index
            .checked_sub(1)
            .and_then(|previous| events.get(previous)),
        Some(egui::Event::Key { pressed: true, .. })
    )
}

pub(crate) fn key_to_usb(key: egui::Key) -> Option<(u32, u32)> {
    use egui::Key;
    let pair = match key {
        Key::A => (0x04, 'a'),
        Key::B => (0x05, 'b'),
        Key::C => (0x06, 'c'),
        Key::D => (0x07, 'd'),
        Key::E => (0x08, 'e'),
        Key::F => (0x09, 'f'),
        Key::G => (0x0a, 'g'),
        Key::H => (0x0b, 'h'),
        Key::I => (0x0c, 'i'),
        Key::J => (0x0d, 'j'),
        Key::K => (0x0e, 'k'),
        Key::L => (0x0f, 'l'),
        Key::M => (0x10, 'm'),
        Key::N => (0x11, 'n'),
        Key::O => (0x12, 'o'),
        Key::P => (0x13, 'p'),
        Key::Q => (0x14, 'q'),
        Key::R => (0x15, 'r'),
        Key::S => (0x16, 's'),
        Key::T => (0x17, 't'),
        Key::U => (0x18, 'u'),
        Key::V => (0x19, 'v'),
        Key::W => (0x1a, 'w'),
        Key::X => (0x1b, 'x'),
        Key::Y => (0x1c, 'y'),
        Key::Z => (0x1d, 'z'),
        Key::Num1 => (0x1e, '1'),
        Key::Num2 => (0x1f, '2'),
        Key::Num3 => (0x20, '3'),
        Key::Num4 => (0x21, '4'),
        Key::Num5 => (0x22, '5'),
        Key::Num6 => (0x23, '6'),
        Key::Num7 => (0x24, '7'),
        Key::Num8 => (0x25, '8'),
        Key::Num9 => (0x26, '9'),
        Key::Num0 => (0x27, '0'),
        Key::Enter => (0x28, '\r'),
        Key::Escape => (0x29, '\0'),
        Key::Backspace => (0x2a, '\0'),
        Key::Tab => (0x2b, '\t'),
        Key::Space => (0x2c, ' '),
        Key::Minus => (0x2d, '-'),
        Key::Equals | Key::Plus => (0x2e, '='),
        Key::OpenBracket | Key::OpenCurlyBracket => (0x2f, '['),
        Key::CloseBracket | Key::CloseCurlyBracket => (0x30, ']'),
        Key::Backslash | Key::Pipe => (0x31, '\\'),
        Key::Semicolon | Key::Colon => (0x33, ';'),
        Key::Quote => (0x34, '\''),
        Key::Backtick => (0x35, '`'),
        Key::Comma => (0x36, ','),
        Key::Period => (0x37, '.'),
        Key::Slash | Key::Questionmark => (0x38, '/'),
        Key::F1 => (0x3a, '\0'),
        Key::F2 => (0x3b, '\0'),
        Key::F3 => (0x3c, '\0'),
        Key::F4 => (0x3d, '\0'),
        Key::F5 => (0x3e, '\0'),
        Key::F6 => (0x3f, '\0'),
        Key::F7 => (0x40, '\0'),
        Key::F8 => (0x41, '\0'),
        Key::F9 => (0x42, '\0'),
        Key::F10 => (0x43, '\0'),
        Key::F11 => (0x44, '\0'),
        Key::F12 => (0x45, '\0'),
        Key::Home => (0x4a, '\0'),
        Key::PageUp => (0x4b, '\0'),
        Key::Delete => (0x4c, '\0'),
        Key::End => (0x4d, '\0'),
        Key::PageDown => (0x4e, '\0'),
        Key::ArrowRight => (0x4f, '\0'),
        Key::ArrowLeft => (0x50, '\0'),
        Key::ArrowDown => (0x51, '\0'),
        Key::ArrowUp => (0x52, '\0'),
        _ => return None,
    };
    // Ghostty stores USB keys as the HID usage page in the high 16 bits and
    // the usage ID in the low 16 bits. Keyboard/keypad is usage page 0x07.
    Some((0x0007_0000 | pair.0, pair.1 as u32))
}

#[cfg(test)]
mod tests {
    use super::{key_to_usb, paired_key_text, surface_pointer_position, text_follows_key};

    #[test]
    fn pointer_coordinates_are_local_and_unscaled_for_ghostty() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 500.0));
        assert_eq!(
            surface_pointer_position(egui::pos2(300.0, 175.0), rect),
            (200.0, 125.0)
        );
    }

    #[test]
    #[cfg(windows)]
    fn powershell_picker_chords_preserve_control_and_shift() {
        use super::win32_picker_key;
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        assert_eq!(
            win32_picker_key(egui::Key::B, modifiers, true)
                .unwrap()
                .to_bytes(),
            b"\x1b[66;48;2;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::G, modifiers, true)
                .unwrap()
                .to_bytes(),
            b"\x1b[71;34;7;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::H, modifiers, false)
                .unwrap()
                .to_bytes(),
            b"\x1b[72;35;8;0;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::P, modifiers, true)
                .unwrap()
                .to_bytes(),
            b"\x1b[80;25;16;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::O, modifiers, true).unwrap().to_bytes(),
            b"\x1b[79;24;15;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::T, modifiers, false).unwrap().to_bytes(),
            b"\x1b[84;20;20;0;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::Space, modifiers, true).unwrap().to_bytes(),
            b"\x1b[32;57;32;1;24;1_"
        );
        assert!(win32_picker_key(egui::Key::Space, egui::Modifiers::CTRL, true).is_none());
        let alt_shift = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        assert_eq!(
            win32_picker_key(egui::Key::O, alt_shift, true).unwrap().to_bytes(),
            b"\x1b[79;24;79;1;18;1_"
        );
        assert!(win32_picker_key(egui::Key::T, alt_shift, true).is_none());
        assert!(win32_picker_key(egui::Key::O, egui::Modifiers::ALT, true).is_none());
        assert!(win32_picker_key(egui::Key::G, egui::Modifiers::CTRL, true).is_none());
    }

    #[test]
    fn keys_include_the_usb_keyboard_usage_page() {
        assert_eq!(
            key_to_usb(egui::Key::Enter),
            Some((0x0007_0028, '\r' as u32))
        );
        assert_eq!(key_to_usb(egui::Key::A), Some((0x0007_0004, 'a' as u32)));
    }

    /// Keys, text and the mouse, one after another; and only what is over the
    /// pane.
    #[test]
    fn what_is_done_at_a_pane_is_given_in_order() {
        use super::*;
        use nterm_session::input::Act;
        let key = |key, pressed| egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let click = |pos: [f32; 2], pressed| egui::Event::PointerButton {
            pos: pos.into(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::SHIFT,
        };
        let done = vec![
            egui::Event::PointerMoved([20.0, 30.0].into()),
            key(egui::Key::A, true),
            egui::Event::Text("a".into()),
            click([20.0, 30.0], true),
            egui::Event::Paste("two\nlines".into()),
            click([5.0, 30.0], false),
            key(egui::Key::A, false),
            egui::Event::Ime(egui::ImeEvent::Preedit { text: "ni".into(), active_range_chars: None }),
            egui::Event::Ime(egui::ImeEvent::Commit("\u{4f60}".into())),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let ctx = egui::Context::default();
        let given = |keyboard_blocked| {
            // In a window that has been drawn, what is not over a widget is the pane's.
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
            let mut said = Vec::new();
            let input = egui::RawInput { events: done.clone(), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let bound = |key: &Key| (key.key == 20).then(|| Bound { act: Act::Copy, performable: true, consumed: true });
                let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 100.0));
                let pane = At { rect, scale: 2.0, size: [200, 200], keyboard_blocked, bound: &bound };
                said = events(&ui.input(|input| input.events.clone()), ui, &pane)
                    .into_iter()
                    .map(|event| match event {
                        Event::Input(Input::Key(key)) => format!("{:?} {:?} {}", key.action, key.text, key.bound.is_some()),
                        Event::Input(Input::Paste(text)) => format!("paste {text:?}"),
                        Event::Input(input) => format!("{input:?}"),
                        Event::Composed(text) => format!("composes {text:?}"),
                        Event::Mouse { act, mods, at } => {
                            let act = format!("{act:?}");
                            format!("{} {} {at:?}", act.split(' ').next().unwrap(), mods.shift)
                        }
                    })
                    .collect();
            });
            output.textures_delta.clear();
            said
        };
        assert_eq!(
            given(false),
            [
                "Move false [20.0, 40.0]",
                "Press Some(\"a\") true",
                "Press true [20.0, 40.0]",
                "paste \"two\\nlines\"",
                "Release None false",
                "composes \"ni\"",
                "composes \"\"",
                "Press Some(\"\u{4f60}\") false",
            ]
        );
        assert_eq!(given(true), Vec::<String>::new());
    }

    #[test]
    fn translated_text_is_attached_to_its_key_once() {
        let events = [
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("a".into()),
            egui::Event::Paste("pasted".into()),
        ];
        assert_eq!(paired_key_text(&events, 0), Some("a"));
        assert!(text_follows_key(&events, 1));
        assert_eq!(paired_key_text(&events, 1), None);
        assert!(!text_follows_key(&events, 2));
    }
}

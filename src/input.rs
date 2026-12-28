use nterm_session::input::{Act, Action, Button, Input, Key, Mods, MouseAct};

/// Whether it comes from the keyboard, as egui says it. What is held is said
/// before a `Copy`, and goes with it.
pub(crate) fn is_typed(event: &egui::Event) -> bool {
    use egui::Event::{Copy, Cut, Ime, Key, ModifiersChanged, Paste, Text};
    matches!(event, Key { .. } | Text(_) | Paste(_) | Ime(_) | ModifiersChanged(_) | Copy | Cut)
}

/// Take what was typed of the pass after the event `at`, which closed what had
/// the keys: it is for what has them then.
pub(crate) fn typed_after(events: &mut Vec<egui::Event>, at: usize) -> Vec<egui::Event> {
    events.extract_if(at + 1.., |event| is_typed(event)).collect()
}

/// What is done at a pane.
pub(crate) enum Event {
    /// For its shell.
    Input(Input),
    /// Typed for copy mode: what it is to that and to the shell, as in
    /// `Input::Typed`, and what it is made of.
    Typed { keys: Vec<nfm_egui::keys::Event>, or: Vec<Input>, from: Vec<egui::Event> },
    /// With the mouse, so many pixels from the left and the top of the pane.
    Mouse { act: MouseAct, mods: Mods, at: [f32; 2] },
    /// An input method is composing this, or no longer if it is empty.
    Composed(String),
}

/// A pane that something may be done at.
pub(crate) struct At {
    pub(crate) rect: egui::Rect,
    pub(crate) scale: f32,
    /// In pixels.
    pub(crate) size: [u32; 2],
    pub(crate) keyboard_blocked: bool,
    /// What is typed is for copy mode.
    pub(crate) copying: bool,
    /// It shows a page, whose links the mouse opens in copy mode.
    pub(crate) page: bool,
}

/// Say before each `Copy` what is held then, which it doesn't say itself. What
/// holds events back, or splits them, keeps the two together.
pub(crate) fn say_what_copies(held: &mut egui::Modifiers, events: &mut Vec<egui::Event>) {
    let mut said = Vec::with_capacity(events.len());
    for event in events.drain(..) {
        match event {
            egui::Event::ModifiersChanged(now) => *held = now,
            egui::Event::Copy => said.push(egui::Event::ModifiersChanged(*held)),
            _ => {}
        }
        said.push(event);
    }
    *events = said;
}

/// What was done at a pane by `events`, in order.
pub(crate) fn events(events: &[egui::Event], ui: &egui::Ui, pane: &At) -> Vec<Event> {
    let pointer_owned = ui.ctx().egui_wants_pointer_input();
    let keyboard_owned = pane.keyboard_blocked || !pane.copying && ui.ctx().egui_wants_keyboard_input();
    let mouse_owned = pointer_owned || pane.keyboard_blocked || pane.copying && !pane.page;
    let (modifiers, hovered) = ui.input(|input| (input.modifiers, input.pointer.hover_pos()));
    let mut done = Vec::new();
    let key = |mut key: Key| {
        key.bound = bound(&key).filter(|_| key.action != Action::Release);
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
            // a key, with Shift too. In the terminal it is one.
            egui::Event::Copy if !keyboard_owned => {
                let (c, unshifted) = library_key(egui::Key::C).expect("C has a number");
                // What was held is said right before it: see `say_what_copies`.
                let shift = matches!(events[..index].last(), Some(egui::Event::ModifiersChanged(held)) if held.shift);
                let mods = Mods { shift, ctrl: true, alt: false };
                for action in [Action::Press, Action::Release] {
                    done.push(key(Key { action, key: c, mods, unshifted, ..Key::default() }));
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
                    done.push(key(Key { text: Some(sequence), ..Key::default() }));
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

/// What was done by `events` at a pane that has copy mode on, in order. What was
/// typed is said as what it is to copy mode, and to the shell.
pub(crate) fn copying(events: &[egui::Event], ui: &egui::Ui, pane: &At) -> Vec<Event> {
    // What comes with a key, or is said for a copy, stays with that.
    let one = |first: &egui::Event, next: &egui::Event| {
        matches!(
            (first, next),
            (egui::Event::Key { pressed: true, .. }, egui::Event::Text(_)) | (egui::Event::ModifiersChanged(_), egui::Event::Copy)
        )
    };
    let mut done = Vec::new();
    for from in events.chunk_by(one) {
        let mut or = Vec::new();
        for event in self::events(from, ui, pane) {
            match event {
                Event::Input(input) => or.push(input),
                Event::Mouse { .. } => done.push(event),
                Event::Typed { .. } | Event::Composed(_) => {}
            }
        }
        let keys: Vec<_> = from.iter().filter_map(nfm_egui::keys::typed).collect();
        if !(keys.is_empty() && or.is_empty()) {
            done.push(Event::Typed { keys, or, from: from.to_vec() });
        }
    }
    done
}

fn held(value: egui::Modifiers) -> Mods {
    Mods { shift: value.shift, ctrl: value.ctrl, alt: value.alt }
}

/// What a key does at the pane, as in Ghostty where nothing is configured. Not
/// what Ghostty does with keys that nterm has no use for: the program is told of
/// those.
fn bound(key: &Key) -> Option<Act> {
    let letter = char::from_u32(key.unshifted)?;
    match (key.mods, key.key, letter) {
        (CTRL_SHIFT, _, 'c') => Some(Act::Copy),
        (CTRL_SHIFT, _, 'a') => Some(Act::SelectAll),
        (SHIFT, KEY_LEFT, _) => Some(Act::Adjust(0)),
        (SHIFT, KEY_RIGHT, _) => Some(Act::Adjust(1)),
        (SHIFT, KEY_UP, _) => Some(Act::Adjust(2)),
        (SHIFT, KEY_DOWN, _) => Some(Act::Adjust(3)),
        _ => None,
    }
}

const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
const CTRL_SHIFT: Mods = Mods { ctrl: true, ..SHIFT };
const KEY_DOWN: i32 = 75;
const KEY_LEFT: i32 = 76;
const KEY_RIGHT: i32 = 77;
const KEY_UP: i32 = 78;

/// The library's number for a key (`GHOSTTY_KEY_*`), and what the key types
/// without Shift.
fn library_key(key: egui::Key) -> Option<(i32, u32)> {
    let (usb, unshifted) = key_to_usb(key)?;
    let number = match usb {
        letter @ 0x04..=0x1d => letter + 16,
        digit @ 0x1e..=0x26 => digit - 0x1e + 7,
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
        function @ 0x3a..=0x45 => function - 0x3a + 121,
        0x4a => 71,
        0x4b => 74,
        0x4c => 68,
        0x4d => 69,
        0x4e => 73,
        0x4f => KEY_RIGHT,
        0x50 => KEY_LEFT,
        0x51 => KEY_DOWN,
        0x52 => KEY_UP,
        _ => return None,
    };
    Some((number, unshifted))
}

#[cfg(windows)]
fn win32_picker_key(key: egui::Key, modifiers: egui::Modifiers, pressed: bool) -> Option<String> {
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
    Some(format!("\x1b[{virtual_key};{scan_code};{unicode};{};{state};1_", u8::from(pressed)))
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

/// The key's number on USB keyboards, and what it types without Shift.
fn key_to_usb(key: egui::Key) -> Option<(i32, u32)> {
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
    Some((pair.0, pair.1 as u32))
}

#[cfg(test)]
mod tests {
    use super::{library_key, paired_key_text, text_follows_key};

    #[test]
    #[cfg(windows)]
    fn powershell_picker_chords_preserve_control_and_shift() {
        use super::win32_picker_key;
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        assert_eq!(
            win32_picker_key(egui::Key::B, modifiers, true).unwrap(),
            "\x1b[66;48;2;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::G, modifiers, true).unwrap(),
            "\x1b[71;34;7;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::H, modifiers, false).unwrap(),
            "\x1b[72;35;8;0;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::P, modifiers, true).unwrap(),
            "\x1b[80;25;16;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::O, modifiers, true).unwrap(),
            "\x1b[79;24;15;1;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::T, modifiers, false).unwrap(),
            "\x1b[84;20;20;0;24;1_"
        );
        assert_eq!(
            win32_picker_key(egui::Key::Space, modifiers, true).unwrap(),
            "\x1b[32;57;32;1;24;1_"
        );
        assert!(win32_picker_key(egui::Key::Space, egui::Modifiers::CTRL, true).is_none());
        let alt_shift = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        assert_eq!(
            win32_picker_key(egui::Key::O, alt_shift, true).unwrap(),
            "\x1b[79;24;79;1;18;1_"
        );
        assert!(win32_picker_key(egui::Key::T, alt_shift, true).is_none());
        assert!(win32_picker_key(egui::Key::O, egui::Modifiers::ALT, true).is_none());
        assert!(win32_picker_key(egui::Key::G, egui::Modifiers::CTRL, true).is_none());
    }

    #[test]
    fn keys_have_the_librarys_numbers() {
        assert_eq!(library_key(egui::Key::Enter), Some((58, '\r' as u32)));
        assert_eq!(library_key(egui::Key::A), Some((20, 'a' as u32)));
    }

    #[test]
    fn the_keys_that_do_something_at_the_pane_do_it_with_no_other_held() {
        use super::*;
        let keys = [egui::Key::A, egui::Key::C, egui::Key::J, egui::Key::ArrowLeft, egui::Key::ArrowRight, egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::Home, egui::Key::Enter];
        let mut found = Vec::new();
        for of in keys {
            let (key, unshifted) = library_key(of).unwrap();
            for held in 0..8 {
                let mods = Mods { shift: held & 1 != 0, ctrl: held & 2 != 0, alt: held & 4 != 0 };
                if let Some(act) = bound(&Key { key, unshifted, mods, ..Key::default() }) {
                    found.push((of, held, act));
                }
            }
        }
        let adjusts = [egui::Key::ArrowLeft, egui::Key::ArrowRight, egui::Key::ArrowUp, egui::Key::ArrowDown];
        let mut expected = vec![(egui::Key::A, 3, Act::SelectAll), (egui::Key::C, 3, Act::Copy)];
        expected.extend(adjusts.into_iter().zip(0..).map(|(key, way)| (key, 1, Act::Adjust(way))));
        assert_eq!(found, expected);
    }

    #[test]
    fn ctrl_shift_c_copies_and_ctrl_c_is_the_programs() {
        use super::*;
        let press = |held: &mut egui::Modifiers, mut events: Vec<egui::Event>| {
            say_what_copies(held, &mut events);
            let mut given = Vec::new();
            let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                let pane = At { rect: egui::Rect::NOTHING, scale: 1.0, size: [0; 2], keyboard_blocked: false, copying: false, page: false };
                given = super::events(&events, ui, &pane);
            });
            output.textures_delta.clear();
            let Event::Input(Input::Key(key)) = given.remove(0) else { panic!("a key") };
            (key.mods, key.bound)
        };
        let ctrl = (Mods { ctrl: true, ..Mods::default() }, None);
        let [both, let_go] = [egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Modifiers::NONE];
        let changed = egui::Event::ModifiersChanged;
        let mut held = egui::Modifiers::NONE;
        assert_eq!(press(&mut held, vec![changed(egui::Modifiers::CTRL), egui::Event::Copy, changed(both)]), ctrl);
        // They were held before these events, and are let go of in them.
        assert_eq!(press(&mut held, vec![egui::Event::Copy, changed(let_go)]), (CTRL_SHIFT, Some(Act::Copy)));
        assert_eq!(held, let_go);
    }

    /// Keys, text and the mouse, one after another; and only what is over the
    /// pane.
    #[test]
    fn what_is_done_at_a_pane_is_given_in_order() {
        use super::*;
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
        let given = |keyboard_blocked, copying, page| {
            // In a window that has been drawn, what is not over a widget is the pane's.
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
            let mut said = Vec::new();
            let input = egui::RawInput { events: done.clone(), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(100.0, 100.0));
                let pane = At { rect, scale: 2.0, size: [200, 200], keyboard_blocked, copying, page };
                let events = ui.input(|input| input.events.clone());
                said = if copying { super::copying(&events, ui, &pane) } else { super::events(&events, ui, &pane) }
                    .into_iter()
                    .map(|event| match event {
                        Event::Input(Input::Key(key)) => format!("{:?} {:?}", key.action, key.text),
                        Event::Input(Input::Paste(text)) => format!("paste {text:?}"),
                        Event::Input(input) => format!("{input:?}"),
                        Event::Composed(text) => format!("composes {text:?}"),
                        Event::Typed { keys, or, from } => format!("{} {} {}", from.len(), keys.len(), or.len()),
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
            given(false, false, false),
            [
                "Move false [20.0, 40.0]",
                "Press Some(\"a\")",
                "Press true [20.0, 40.0]",
                "paste \"two\\nlines\"",
                "Release None",
                "composes \"ni\"",
                "composes \"\"",
                "Press Some(\"\u{4f60}\")",
            ]
        );
        assert_eq!(given(true, false, false), Vec::<String>::new());
        // In copy mode, how many events each key is made of, and how many it is to
        // copy mode and to the shell; and nothing with the mouse. Letting go of a
        // key is nothing to copy mode, nor is what is pasted or composed.
        assert_eq!(given(false, true, false), ["2 2 1", "1 0 1", "1 0 1", "1 0 1"]);
        // On a page the mouse opens links.
        assert_eq!(given(false, true, true)[..3], ["Move false [20.0, 40.0]", "2 2 1", "Press true [20.0, 40.0]"]);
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

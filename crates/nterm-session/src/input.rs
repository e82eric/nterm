//! What is done at a pane, sent to the daemon as it was done: the daemon's
//! terminal makes of it what the shell's program asked to be told.
use crate::copying::Copying;
use bincode::Options as _;
use nfm_copy_mode::keys;
use serde::{Deserialize, Serialize};

/// One thing that was done. They are taken up in the order they were sent in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Input {
    Key(Key),
    /// Text that is pasted.
    Paste(String),
    /// Text that is typed, where a line's end is Enter.
    Type(String),
    /// The prompt's text around the cursor, so many characters before and after
    /// it, is replaced with this, which is pasted.
    Replace { text: String, before: u32, after: u32 },
    Mouse(Mouse),
    /// What is typed goes to it from now on, or no longer.
    Focus(bool),
    /// What is typed while the window's copy of the rows has copy mode on: what
    /// that is to copy mode, and what it is to the program, if anything. It is
    /// for the program if copy mode has ended by then. For its number see
    /// `copying::Said`.
    Typed { number: u32, keys: Vec<keys::Event>, or: Vec<Input> },
    Copying(Copying),
}

/// A key, or text that no key is known for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub action: Action,
    /// The library's number for it (`GHOSTTY_KEY_*`), or zero.
    pub key: i32,
    pub mods: Mods,
    /// What it types without Shift, or zero.
    pub unshifted: u32,
    /// What it typed.
    pub text: Option<String>,
    /// What it does at the pane. Where that does nothing, the program is told of
    /// it as of any other.
    pub bound: Option<Act>,
}

/// What a key does instead of reaching the program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Act {
    /// Copy what is selected.
    Copy,
    SelectAll,
    /// Move the end of what is selected: `GHOSTTY_SELECTION_ADJUST_*`.
    Adjust(u8),
}

/// How many rows a notch of the wheel is.
pub const ROWS_A_NOTCH: f64 = 3.0;

/// Something done with the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mouse {
    pub act: MouseAct,
    pub mods: Mods,
    /// In pixels, from the top left of the picture of the terminal.
    pub at: [f32; 2],
    pub picture: Picture,
}

/// How a terminal's cells are in the picture of it that was pointed at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    /// In pixels, with what is clear around the cells.
    pub size: [u32; 2],
    /// What is clear of cells at the left and at the top.
    pub edges: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum MouseAct {
    Move,
    /// The link that is there, by the column and row of its first cell and of
    /// its last, is what a double click selects.
    Press { button: Button, link: Option<[[u16; 2]; 2]> },
    /// With `followed`, the window has opened the link that is there.
    Release { button: Button, followed: bool },
    /// Right and up are positive: in pixels, or else in notches.
    Wheel { turned: [f64; 2], pixels: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Release,
    #[default]
    Press,
    Repeat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

fn form() -> impl bincode::Options {
    bincode::DefaultOptions::new()
}

impl Input {
    pub fn encode(&self) -> Vec<u8> {
        form().serialize(self).expect("an input is not serialized")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        form().deserialize(bytes).map_err(|error| error.to_string())
    }
}

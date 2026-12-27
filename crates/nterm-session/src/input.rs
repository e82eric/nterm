//! What is done at a pane, sent to the daemon as it was done: the daemon's
//! terminal makes of it what the shell's program asked to be told.
use bincode::Options as _;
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

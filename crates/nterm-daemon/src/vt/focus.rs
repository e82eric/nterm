//! When a program asks to be told of the focus. libghostty-vt keeps that it did, and does
//! not say that it asks again. On Windows it always is again: ConPTY has asked before it.

/// Follows what a program writes, which comes in pieces that may end anywhere.
#[derive(Default)]
pub(super) struct Asks {
    /// Of a sequence `ESC [ ? 1 ; 2 h`, once there is one: see `At`.
    at: At,
}

#[derive(Default)]
enum At {
    #[default]
    Text,
    Escape,
    Bracket,
    /// The number that is being read, and whether one before it was the wanted.
    Modes(u32, bool),
}

const FOCUS: u32 = super::MODE_FOCUS_EVENT as u32;

impl Asks {
    /// Where the first sequence in `bytes` ends that sets the mode, or puts it back to
    /// what was saved.
    pub(super) fn find(&mut self, bytes: &[u8]) -> Option<usize> {
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            at += 1;
            self.at = match (&self.at, byte) {
                (_, 0x1b) => At::Escape,
                (At::Text, _) => {
                    at += bytes[at..].iter().position(|byte| *byte == 0x1b).unwrap_or(bytes.len() - at);
                    At::Text
                }
                (At::Escape, b'[') => At::Bracket,
                (At::Bracket, b'?') => At::Modes(0, false),
                (At::Modes(mode, found), b'0'..=b'9') => At::Modes(mode.saturating_mul(10).saturating_add((byte - b'0').into()), *found),
                (At::Modes(mode, found), b';') => At::Modes(0, *found || *mode == FOCUS),
                (At::Modes(mode, found), b'h' | b'r') if *found || *mode == FOCUS => {
                    self.at = At::Text;
                    return Some(at);
                }
                _ => At::Text,
            };
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many characters into `pieces` each request ends.
    fn found(pieces: &[&str]) -> Vec<usize> {
        let (mut asks, mut before, mut all) = (Asks::default(), 0, Vec::new());
        for piece in pieces {
            let mut from = 0;
            while let Some(end) = asks.find(&piece.as_bytes()[from..]) {
                from += end;
                all.push(before + from);
            }
            before += piece.len();
        }
        all
    }

    #[test]
    fn a_request_is_found_wherever_it_is() {
        assert_eq!(found(&["some\x1b[?1004hthing\x1b[?25;1004;7r\x1b[?1004h"]), [12, 30, 38]);
        assert_eq!(found(&["\x1b", "[", "?1", "004", "h."]), [8]);
        assert_eq!(found(&["\x1b[?1\x1b[?1004h"]), [12]);
        for other in ["\x1b[?1004l", "\x1b[1004h", "?1004h", "\x1b[?10041h", "\x1b[?1004$p", "\x1b[?99999999999h"] {
            assert!(found(&[other]).is_empty(), "{other:?}");
        }
    }
}

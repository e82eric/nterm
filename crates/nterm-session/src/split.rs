//! The way a program in a pane's shell has the daemon add a pane beside
//! its own, running what the program says: see `Control::Split`.

use crate::{
    pipe,
    protocol::{Control, Frame, PaneId},
};
use std::io::BufReader;

/// What a program asks for: see `Control::Split`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Split {
    pub float: bool,
    pub focus: bool,
    pub command: Option<String>,
    pub cwd: Option<String>,
}

/// Ask the daemon serving `session` for a pane beside pane `pane`, for a
/// program in that pane's shell. The pane that was added, or why none was.
pub fn ask(session: &str, pane: PaneId, split: Split) -> Result<PaneId, String> {
    let lost = |error: std::io::Error| format!("unable to reach the session daemon: {error}");
    let connection = pipe::connect(session).map_err(lost)?;
    let mut writer = connection.writer().map_err(lost)?;
    let Split { float, focus, command, cwd } = split;
    Frame::Control(Control::Split { pane, float, focus, command, cwd }).write(&mut writer).map_err(lost)?;
    let mut reader = BufReader::new(connection.reader().map_err(lost)?);
    let answer = loop {
        match Frame::read(&mut reader) {
            Ok(Frame::Control(Control::SplitAdded { pane })) => break Ok(pane),
            Ok(Frame::Control(Control::Error { message, .. })) => break Err(message),
            Ok(_) => {}
            Err(error) => break Err(format!("the session daemon did not answer: {error}")),
        }
    };
    connection.close();
    answer
}

/// The words of a command as the one line a pane's program is started
/// with, which Windows parts into the same words again: one with a space
/// or a quote in it is quoted. None with no words.
pub fn command_line(words: &[String]) -> Option<String> {
    let quoted = |word: &String| {
        if !word.is_empty() && !word.contains([' ', '\t', '\n', '"']) {
            return word.clone();
        }
        // A backslash is itself, but before a quote, where each is two:
        // so those before the quote that ends the word are doubled.
        let mut line = String::from('"');
        let mut slashes = 0;
        for letter in word.chars() {
            match letter {
                '\\' => slashes += 1,
                '"' => {
                    line.extend(std::iter::repeat_n('\\', slashes + 1));
                    slashes = 0;
                }
                _ => slashes = 0,
            }
            line.push(letter);
        }
        line.extend(std::iter::repeat_n('\\', slashes));
        line.push('"');
        line
    };
    (!words.is_empty()).then(|| words.iter().map(quoted).collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::command_line;

    #[test]
    fn a_command_is_a_line_that_parts_into_its_words() {
        let line = |words: &[&str]| command_line(&words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>());
        assert_eq!(line(&[]), None);
        assert_eq!(line(&["claude", "--resume", "a-1"]).as_deref(), Some("claude --resume a-1"));
        assert_eq!(line(&[r"C:\a b\c.exe", ""]).as_deref(), Some(r#""C:\a b\c.exe" """#));
        assert_eq!(line(&["say", r#"a "b" c"#]).as_deref(), Some(r#"say "a \"b\" c""#));
        assert_eq!(line(&[r"a b\", r#"c\"d"#]).as_deref(), Some(r#""a b\\" "c\\\"d""#));
    }
}

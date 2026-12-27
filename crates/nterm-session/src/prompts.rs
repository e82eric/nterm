//! The prompts of a machine's shells and programs that do not mark their
//! own: patterns the user lists as `prompt_patterns` in the machine's
//! `nterm-daemon.lua`. The daemon checks them when it reads the file and
//! sends them to each window, which finds with them, as well as with what
//! OSC 133 marks, where each command starts. There are none unless the
//! user lists some.

use nfm_copy_mode::copy_mode::CellPosition;

/// What OSC 133 shell integration marks say about a logical line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinePrompt {
    /// It has cells of a prompt, or of one that goes on in it.
    pub marked: bool,
    /// The first cell of the command typed at the prompt (after OSC 133;B).
    pub input: Option<CellPosition>,
}

/// The byte offset in a logical line's text, of which `cells` has the cell of
/// each byte, where the command typed at its prompt starts. OSC 133 input
/// marks are exact, so a marked line uses them even when a pattern also
/// matches; other lines use the patterns.
pub fn command_start(
    patterns: &Patterns,
    text: &str,
    cells: &[CellPosition],
    prompt: LinePrompt,
) -> Option<usize> {
    if !prompt.marked {
        return patterns.prefix_end(text);
    }
    let input = prompt.input?;
    cells.iter().position(|cell| (cell.y, cell.x) >= (input.y, input.x))
}

/// The patterns, each a regular expression that matches a prompt from the
/// start of a line.
#[derive(Clone, Debug)]
pub struct Patterns(Vec<regex::Regex>);

impl Patterns {
    /// None at all: only what a shell marks is a prompt.
    pub fn none() -> Self {
        Self(Vec::new())
    }

    /// The list as written, or why one of them is not a pattern.
    pub fn compile(patterns: &[String]) -> Result<Self, String> {
        patterns
            .iter()
            .enumerate()
            .map(|(index, pattern)| {
                regex::Regex::new(pattern).map_err(|error| format!("prompt_patterns[{}]: {error}", index + 1))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    /// Where in `line` the longest prompt that starts it ends, in bytes.
    pub fn prefix_end(&self, line: &str) -> Option<usize> {
        self.0
            .iter()
            .filter_map(|pattern| pattern.find(line).filter(|found| found.start() == 0).map(|found| found.end()))
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_start_prefers_osc_input_marks() {
        let patterns = Patterns::compile(&[r"^PS [^>]*>\s*".into(), r"^\d+:\d+>\s*".into()]).unwrap();
        // Every byte has a column of its own, so "ls" is at 9.
        let start = |text: &str, marked, input: Option<u32>| {
            let cells: Vec<_> = (0..text.len() as u32).map(|x| CellPosition { x, y: 7 }).collect();
            let input = input.map(|x| CellPosition { x, y: 7 });
            command_start(&patterns, text, &cells, LinePrompt { marked, input })
        };
        assert_eq!(start("~/src λ ls", true, Some(9)).map(|i| &"~/src λ ls"[i..]), Some("ls"));
        // The pattern would stop after "> "; the mark says the command starts later.
        assert_eq!(start("PS C:\\> x> y", true, Some(11)), Some(11));
        // A marked prompt with nothing typed has no command.
        assert_eq!(start("PS C:\\> ", true, None), None);
        assert_eq!(start("0:000> k", false, None), Some(7));
        assert_eq!(start("plain output", false, None), None);
    }

    #[test]
    fn a_prompt_is_matched_from_the_start_of_the_line_and_the_longest_wins() {
        let patterns = Patterns::compile(&[r"^PS [^>]*>\s*".into(), r"^PS ".into(), r"\d+>".into()]).unwrap();
        assert_eq!(patterns.prefix_end(r"PS C:\src> dir"), Some(11));
        // Found later in the line is not a prompt.
        assert_eq!(patterns.prefix_end("echo 0:000> k"), None);
        assert_eq!(patterns.prefix_end("12> k"), Some(3));
        assert_eq!(Patterns::none().prefix_end(r"PS C:\src> dir"), None);
        assert_eq!(Patterns::compile(&[]).unwrap().prefix_end("> x"), None);
        let error = Patterns::compile(&["ok".into(), "[".into()]).unwrap_err();
        assert!(error.starts_with("prompt_patterns[2]: "), "{error}");
    }
}

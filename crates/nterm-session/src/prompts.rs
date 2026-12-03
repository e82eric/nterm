//! The prompts of a machine's shells and programs that do not mark their
//! own: patterns the user lists as `prompt_patterns` in the machine's
//! `nterm-daemon.lua`. The daemon checks them when it reads the file and
//! sends them to each window, which finds with them, as well as with what
//! OSC 133 marks, where each command starts. There are none unless the
//! user lists some.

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

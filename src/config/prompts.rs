use nfm_egui::copy_mode::CellPosition;
/// The prompt patterns of a pane's machine: its daemon sends them.
pub(crate) use nterm_session::prompts::Patterns;

/// What OSC 133 shell integration marks say about a logical line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LinePrompt {
    /// It has cells of a prompt, or of one that goes on in it.
    pub(crate) marked: bool,
    /// The first cell of the command typed at the prompt (after OSC 133;B).
    pub(crate) input: Option<CellPosition>,
}

/// The byte offset in a logical line's text, of which `cells` has the cell of
/// each byte, where the command typed at its prompt starts. OSC 133 input
/// marks are exact, so a marked line uses them even when a pattern also
/// matches; other lines use the patterns.
pub(crate) fn command_start(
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
}

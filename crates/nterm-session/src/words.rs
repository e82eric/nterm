//! A program and its arguments as one command line, as the machine that
//! is to run it reads one. Only that machine knows how: a program that
//! runs there, such as npick, writes the line itself from the words.

/// `args` as one command line for this machine: one a Windows program
/// splits itself, or one `sh` reads.
pub fn command_line(args: &[String]) -> String {
    let word = if cfg!(windows) { windows_word } else { sh_word };
    args.iter().map(|arg| word(arg)).collect::<Vec<_>>().join(" ")
}

/// `arg` as one word of a line `sh` reads.
pub fn sh_word(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        return arg.to_owned();
    }
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// `arg` as one word of a command line a Windows program splits itself.
pub fn windows_word(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut word = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            // The backslashes before a quote are doubled, and it is escaped.
            '"' => {
                word.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        word.push(c);
    }
    // And those before the closing quote.
    word.extend(std::iter::repeat_n('\\', slashes));
    word.push('"');
    word
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_written_as_each_kind_of_machine_reads_them() {
        assert_eq!(sh_word("it's"), r"'it'\''s'");
        assert_eq!(sh_word("a;b"), "'a;b'");
        assert_eq!(windows_word(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(windows_word(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!((sh_word(""), windows_word("")), ("''".into(), r#""""#.into()));
        let line = command_line(&["nvim".to_owned(), "my notes;x".to_owned()]);
        assert_eq!(line, if cfg!(windows) { r#"nvim "my notes;x""# } else { "nvim 'my notes;x'" });
    }
}

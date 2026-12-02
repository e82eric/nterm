//! npick: open a picker of the session daemon from the shell and print the
//! selection.
//!
//!   npick [OPTIONS] NAME [KEY=VALUE...]   open a picker of nterm-daemon.lua
//!   COMMAND | npick [OPTIONS]             pick one of the lines on stdin
//!   COMMAND | npick --stdin NAME [KEY=VALUE...]
//!                                         stdin's lines are picker NAME's rows
//!
//! Exits 0 with the selected value on stdout, 130 when cancelled, and 2 on
//! errors, so `sel=$(npick ...) || return` works in scripts.

mod client;

fn main() {
    let code = match unix::main(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("npick: {message}");
            2
        }
    };
    std::process::exit(code);
}

mod unix {
    use super::client::{self, Item, Outcome};
    use serde_json::{Map, Value, json};
    use std::io::{BufRead, IsTerminal, Write};

    const USAGE: &str = "\
Usage: npick [OPTIONS] NAME [KEY=VALUE...]
       COMMAND | npick [OPTIONS]
       COMMAND | npick --stdin [OPTIONS] NAME [KEY=VALUE...]

Opens a picker over the nterm pane this shell runs in and prints the
selected value. The session daemon that runs this shell runs the picker:
it lists and searches on this machine, and the window only shows it, so
it works the same in a window on another machine.

NAME is one of the pickers of the nterm-daemon.lua of this machine, or
prompt, which has no rows: it asks for a line of text and prints what is
typed (prompt=TEXT is shown before it, placeholder=TEXT while there is
none). Without NAME, each line of stdin is a row of the daemon's own
picker items. With --stdin and NAME, stdin's lines are the rows of the
picker NAME. KEY=VALUE are the picker's parameters; cwd is this directory
unless one is given.

Options:
  -q, --query TEXT       initial query
  -d, --delimiter TEXT   field separator for --display/--value (default: tab)
      --display N        show field N (1-based) instead of the whole line
      --value N          return field N instead of the whole line
      --json             each line is {\"text\": ..., \"value\": ...}
      --stdin            stdin's lines are the rows of the picker NAME
  -h, --help             show this help

Exit status: 0 selected, 130 cancelled, 2 error.";

    /// The daemon's picker whose rows are stdin's lines.
    const ITEMS: &str = "items";

    #[derive(Debug, Default, PartialEq)]
    pub(crate) struct Args {
        pub(crate) query: Option<String>,
        pub(crate) delimiter: Option<String>,
        pub(crate) display: Option<usize>,
        pub(crate) value: Option<usize>,
        pub(crate) json: bool,
        pub(crate) stdin: bool,
        pub(crate) name: Option<String>,
        pub(crate) params: Vec<(String, String)>,
        pub(crate) help: bool,
    }

    impl Args {
        /// Whether the picker's rows are stdin's lines.
        fn rows_on_stdin(&self) -> bool {
            self.stdin || self.name.is_none()
        }
    }

    fn field(option: &str, value: Option<String>) -> Result<usize, String> {
        value
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .ok_or_else(|| format!("{option} needs a field number starting at 1"))
    }

    pub(crate) fn parse(args: Vec<String>) -> Result<Args, String> {
        let mut parsed = Args::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let (option, inline) = match arg.split_once('=') {
                Some((option, value)) if option.starts_with("--") => {
                    (option.to_owned(), Some(value.to_owned()))
                }
                _ => (arg.clone(), None),
            };
            let mut value = || inline.clone().or_else(|| args.next());
            match option.as_str() {
                "-h" | "--help" => parsed.help = true,
                "-q" | "--query" => parsed.query = Some(value().ok_or("--query needs a value")?),
                "-d" | "--delimiter" => {
                    let delimiter = value().ok_or("--delimiter needs a value")?;
                    if delimiter.is_empty() {
                        return Err("--delimiter cannot be empty".into());
                    }
                    parsed.delimiter = Some(delimiter);
                }
                "--display" => parsed.display = Some(field("--display", value())?),
                "--value" => parsed.value = Some(field("--value", value())?),
                "--json" => parsed.json = true,
                "--stdin" => parsed.stdin = true,
                "--" => {
                    for rest in args.by_ref() {
                        positional(&mut parsed, rest)?;
                    }
                }
                _ if arg.starts_with('-') && arg.len() > 1 => {
                    return Err(format!("unknown option {arg}; see npick --help"));
                }
                _ => positional(&mut parsed, arg)?,
            }
        }
        if parsed.json && (parsed.display.is_some() || parsed.value.is_some()) {
            return Err("--json cannot be combined with --display or --value".into());
        }
        if parsed.stdin && parsed.name.is_none() {
            return Err("--stdin needs a picker NAME".into());
        }
        // How rows on stdin are read goes with rows on stdin.
        let rows_read = parsed.json || parsed.delimiter.is_some() || parsed.display.is_some() || parsed.value.is_some();
        if !parsed.rows_on_stdin() && rows_read {
            return Err("--json, --delimiter, --display and --value say how rows on stdin are read: with a NAME they need --stdin".into());
        }
        Ok(parsed)
    }

    fn positional(parsed: &mut Args, arg: String) -> Result<(), String> {
        if parsed.name.is_none() {
            parsed.name = Some(arg);
        } else {
            let (key, value) = arg
                .split_once('=')
                .ok_or_else(|| format!("expected KEY=VALUE, got {arg:?}"))?;
            parsed.params.push((key.to_owned(), value.to_owned()));
        }
        Ok(())
    }

    /// Turn one input line into a candidate, or `None` to skip it.
    pub(crate) fn item(args: &Args, line: &str) -> Result<Option<Item>, String> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            return Ok(None);
        }
        if args.json {
            let parsed: Value =
                serde_json::from_str(line).map_err(|e| format!("invalid JSON line: {e}"))?;
            let text = parsed["text"]
                .as_str()
                .ok_or("JSON lines need a string \"text\" field")?
                .to_owned();
            let value = match &parsed["value"] {
                Value::Null => text.clone(),
                Value::String(value) => value.clone(),
                other => other.to_string(),
            };
            return Ok(Some(Item { text, value }));
        }
        let delimiter = args.delimiter.as_deref().unwrap_or("\t");
        let pick = |n: Option<usize>| match n {
            Some(n) => line.split(delimiter).nth(n - 1).unwrap_or("").to_owned(),
            None => line.to_owned(),
        };
        Ok(Some(Item {
            text: pick(args.display),
            value: pick(args.value),
        }))
    }

    /// What opens the picker, beside the message's type and number: the
    /// daemon's picker and its parameters.
    pub(crate) fn opening(args: &Args) -> Value {
        let mut params: Map<String, Value> = args
            .params
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        // A picker lists and runs commands from the caller's directory.
        if let (false, Ok(cwd)) = (params.contains_key("cwd"), std::env::current_dir()) {
            if let Some(cwd) = cwd.to_str() {
                params.insert("cwd".into(), cwd.into());
            }
        }
        if let Some(query) = &args.query {
            params.entry("query").or_insert_with(|| query.clone().into());
        }
        json!({"picker": args.name.as_deref().unwrap_or(ITEMS), "params": params})
    }

    pub(super) fn main(args: Vec<String>) -> Result<i32, String> {
        let args = parse(args)?;
        if args.help {
            println!("{USAGE}");
            return Ok(0);
        }
        let connection = client::connect()?;
        let opening = opening(&args);
        let items = if args.rows_on_stdin() {
            if std::io::stdin().is_terminal() {
                return Err(
                    "pass a picker NAME or pipe candidates on stdin; see npick --help".into(),
                );
            }
            Some(read_stdin(args)?)
        } else {
            None
        };
        match client::run(connection, opening, items)? {
            Outcome::Accepted(value) => {
                let mut stdout = std::io::stdout().lock();
                let _ = match value {
                    Value::String(value) => writeln!(stdout, "{value}"),
                    other => writeln!(stdout, "{other}"),
                };
                Ok(0)
            }
            Outcome::Cancelled => Ok(130),
        }
    }

    /// Read candidates on a background thread so the picker can open, and be
    /// accepted, while a slow producer is still writing.
    fn read_stdin(args: Args) -> Result<crossbeam_channel::Receiver<Item>, String> {
        let (tx, rx) = crossbeam_channel::bounded(4096);
        std::thread::Builder::new()
            .name("npick stdin".into())
            .spawn(move || {
                let mut stdin = std::io::stdin().lock();
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match stdin.read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if line.last() == Some(&b'\n') {
                        line.pop();
                    }
                    match item(&args, &String::from_utf8_lossy(&line)) {
                        Ok(Some(item)) => {
                            if tx.send(item).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(message) => eprintln!("npick: {message}"),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(rx)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn args(list: &[&str]) -> Args {
            parse(list.iter().map(|s| s.to_string()).collect()).unwrap()
        }

        fn refused(list: &[&str]) -> String {
            parse(list.iter().map(|s| s.to_string()).collect()).unwrap_err()
        }

        #[test]
        fn a_name_asks_the_daemon_for_its_picker_with_its_parameters() {
            let asked = opening(&args(&["-q", "src", "Files", "roots=/tmp", "pattern=TODO"]));
            assert_eq!(asked["picker"], "Files");
            assert_eq!(asked["params"]["roots"], "/tmp");
            assert_eq!(asked["params"]["pattern"], "TODO");
            assert_eq!(asked["params"]["query"], "src");
            let cwd = std::env::current_dir().unwrap();
            assert_eq!(asked["params"]["cwd"], cwd.to_str().unwrap());
            assert_eq!(opening(&args(&["Files", "cwd=/tmp"]))["params"]["cwd"], "/tmp");
            assert!(!args(&["Files"]).rows_on_stdin());
        }

        #[test]
        fn rows_on_stdin_are_the_daemons_items_or_the_named_pickers() {
            let piped = args(&["-q", "x"]);
            assert!(piped.rows_on_stdin());
            let asked = opening(&piped);
            assert_eq!(asked["picker"], "items");
            assert_eq!(asked["params"]["query"], "x");
            let named = args(&["--stdin", "--display", "1", "Completions", "commandName=ls"]);
            assert!(named.rows_on_stdin());
            let asked = opening(&named);
            assert_eq!(asked["picker"], "Completions");
            assert_eq!(asked["params"]["commandName"], "ls");
        }

        #[test]
        fn options_of_the_window_s_pickers_are_unknown() {
            for option in ["--daemon", "--position", "--rows", "--preview", "--pane", "--focus", "--cwd"] {
                let why = refused(&[option, "x", "Files"]);
                assert_eq!(why, format!("unknown option {option}; see npick --help"));
            }
            assert_eq!(refused(&["--rows=5"]), "unknown option --rows=5; see npick --help");
        }

        #[test]
        fn how_rows_on_stdin_are_read_goes_with_rows_on_stdin() {
            for list in [&["--json"][..], &["-d", ","], &["--display", "1"], &["--value", "2"]] {
                let named: Vec<&str> = list.iter().copied().chain(["Files"]).collect();
                assert!(refused(&named).contains("need --stdin"), "{named:?}");
                assert!(parse(list.iter().map(|s| s.to_string()).collect()).is_ok(), "{list:?}");
                let streamed: Vec<&str> = list.iter().copied().chain(["--stdin", "Files"]).collect();
                assert!(parse(streamed.iter().map(|s| s.to_string()).collect()).is_ok(), "{streamed:?}");
            }
            let piped = args(&["--stdin", "-d", ",", "--display", "1", "--value", "2", "items"]);
            assert_eq!(item(&piped, "shown,given").unwrap().map(|item| (item.text, item.value)), Some(("shown".into(), "given".into())));
        }

        #[test]
        fn rejects_invalid_arguments() {
            for list in [
                &["--stdin"][..],
                &["--bogus"][..],
                &["--display", "0"],
                &["--json", "--value", "2"],
                &["files", "not-a-pair"],
                &["--delimiter", ""],
            ] {
                assert!(
                    parse(list.iter().map(|s| s.to_string()).collect()).is_err(),
                    "{list:?}"
                );
            }
        }

        #[test]
        fn splits_lines_into_display_and_value_fields() {
            let whole = args(&[]);
            assert_eq!(
                item(&whole, "a b\r").unwrap(),
                Some(Item {
                    text: "a b".into(),
                    value: "a b".into()
                })
            );
            assert_eq!(item(&whole, "").unwrap(), None);
            let fields = args(&["--display", "2", "--value", "1"]);
            assert_eq!(
                item(&fields, "/x/readme\treadme").unwrap(),
                Some(Item {
                    text: "readme".into(),
                    value: "/x/readme".into()
                })
            );
            let custom = args(&["-d", ":", "--value", "3"]);
            assert_eq!(item(&custom, "a:b").unwrap().unwrap().value, "");
        }

        #[test]
        fn reads_json_lines() {
            let json = args(&["--json"]);
            assert_eq!(
                item(&json, r#"{"text":"shown","value":"kept"}"#).unwrap(),
                Some(Item {
                    text: "shown".into(),
                    value: "kept".into()
                })
            );
            assert_eq!(
                item(&json, r#"{"text":"n","value":{"a":1}}"#)
                    .unwrap()
                    .unwrap()
                    .value,
                r#"{"a":1}"#
            );
            assert!(item(&json, r#"{"value":"x"}"#).is_err());
        }
    }
}

//! `nterm-daemon [--session NAME] [--idle-seconds N]`
//!
//! Started by the UI when the session has no daemon. Exits when told to, or
//! when it has had no panes and no UI for the idle time.
//!
//! `nterm-daemon --relay [--session NAME]` is not a daemon but a way to one:
//! see `relay`.
//!
//! `nterm-daemon clipboard paste [--lf]` is not a daemon either, but a
//! program for a pane's shell: it prints the text on the clipboard of the
//! window showing the pane. See `clipboard`.
//!
//! `nterm-daemon show PATH [--float] [--title TEXT] [--replace PANE]` and
//! `nterm-daemon show --close PANE` are another: a web pane beside the pane
//! it is run in, showing a page of this machine's files, or with `-` for
//! `PATH` the one read from its input. A markdown file is shown laid out,
//! with its pictures and diagrams. See `nterm_session::web`.
//!
//! `nterm-daemon split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]`
//! is another: a pane beside the one it is run in, running the command.
//! See `nterm_session::split`.
//!
//! `nterm-daemon install [claude [--remove]]` has Claude Code load the
//! plugin installed with the daemon, or says whether it does. See
//! `nterm_daemon::install`.
//!
//! `nterm-daemon list [--session NAME] [--json]` prints what a daemon runs:
//! its workspaces and their panes. See `nterm_daemon::list`.
//!
//! `nterm-daemon --version` prints the commit it was built from, its
//! ghostty's, and the protocol it speaks.

fn main() {
    use nterm_daemon::{log, server};
    use std::time::Duration;

    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("nterm-daemon {}", nterm_session::version());
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("clipboard") {
        clipboard(std::env::args().skip(2).collect());
    }
    if std::env::args().nth(1).as_deref() == Some("show") {
        show(std::env::args().skip(2).collect());
    }
    if std::env::args().nth(1).as_deref() == Some("split") {
        split(std::env::args().skip(2).collect());
    }
    if std::env::args().nth(1).as_deref() == Some("list") {
        list(std::env::args().skip(2).collect());
    }
    if std::env::args().nth(1).as_deref() == Some("install") {
        match nterm_daemon::install::run(&std::env::args().skip(2).collect::<Vec<_>>()) {
            Ok(done) => {
                println!("{done}");
                return;
            }
            Err(error) => {
                eprintln!("nterm-daemon install: {error}");
                std::process::exit(1);
            }
        }
    }

    let mut session = nterm_session::DEFAULT_SESSION.to_owned();
    let mut idle = Duration::from_secs(10);
    let mut relay = false;
    let mut pickers = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--relay" => relay = true,
            "--lua-config" => match args.next() {
                Some(value) => pickers = Some(std::path::PathBuf::from(value)),
                None => usage(),
            },
            "--session" => match args.next() {
                Some(value) => session = value,
                None => usage(),
            },
            "--idle-seconds" => match args.next().and_then(|value| value.parse().ok()) {
                Some(seconds) => idle = Duration::from_secs(seconds),
                None => usage(),
            },
            _ => usage(),
        }
    }

    if relay {
        // Not the daemon: a go-between for a UI that cannot reach its pipe.
        if let Err(error) = nterm_daemon::relay::run(&session) {
            eprintln!("nterm-daemon --relay: {error}");
            std::process::exit(1);
        }
        return;
    }

    // Started from a terminal or an SSH session, the daemon outlives it:
    // its hangup is not the daemon's. Its shells set it back.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    log::open(&session);
    // Not the directory of whichever UI happened to start the daemon, which
    // would be held open for as long as the daemon runs.
    let _ = std::env::set_current_dir(log::directory());

    match server::run(server::Options { session, idle, pickers }) {
        Ok(()) => {}
        // Another daemon serves the session; the UI connects to that one.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            log::log(format_args!("cannot serve: {error}"));
            std::process::exit(1);
        }
    }
}

/// `clipboard paste [--lf]`: the text, as it is, on standard output; with
/// `--lf`, its line ends as `\n`. Exits 1, saying why, when there is none
/// to give.
fn clipboard(args: Vec<String>) -> ! {
    use std::io::Write;
    let lf = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["paste"] => false,
        ["paste", "--lf"] => true,
        _ => usage(),
    };
    match nterm_daemon::clipboard::paste() {
        Ok(text) => {
            let text = if lf { nterm_daemon::clipboard::lf(&text) } else { text };
            let mut out = std::io::stdout().lock();
            if out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_err() {
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("nterm-daemon clipboard paste: {error}");
            std::process::exit(1);
        }
    }
}

/// `show PATH [--markdown] [--float] [--title TEXT] [--replace PANE]`, or `show --close
/// PANE`: a web pane beside the pane this was run in, showing the folder
/// `PATH`, which has an `index.html`, or the one file `PATH`, or with `-`
/// for `PATH` the one file read from its input. A `.md` file is markdown,
/// and any file or input with `--markdown`: its pictures are found from
/// its folder, or for input the one this was run in, and those it goes
/// without are said on standard error. Prints the web pane's number,
/// which `--replace` and `--close` take. Exits 1, saying why, when it is
/// not done.
fn show(args: Vec<String>) -> ! {
    use nterm_session::{protocol::WebAsk, shell, web};
    let (mut path, mut float, mut title, mut replace, mut close, mut markdown) = (None, false, None, None, None, false);
    let mut args = args.into_iter();
    let pane = |value: Option<String>| value.and_then(|value| value.parse::<u32>().ok()).unwrap_or_else(|| usage());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--markdown" => markdown = true,
            "--float" => float = true,
            "--title" => title = Some(args.next().unwrap_or_else(|| usage())),
            "--replace" => replace = Some(pane(args.next())),
            "--close" => close = Some(pane(args.next())),
            _ if arg.starts_with("--") || path.is_some() => usage(),
            _ => path = Some(std::path::PathBuf::from(arg)),
        }
    }
    let done = (|| {
        let session = std::env::var(shell::DAEMON_VARIABLE).ok().filter(|session| !session.is_empty());
        let here = std::env::var(shell::PANE_VARIABLE).ok().and_then(|pane| pane.parse().ok());
        let (Some(session), Some(here)) = (session, here) else {
            return Err("not running in an nterm pane whose shell a session daemon runs (NTERM_DAEMON is not set)".to_owned());
        };
        let (ask, path) = match (close, replace, path) {
            (Some(web), None, None) if !float && !markdown && title.is_none() => (WebAsk::Close { web }, None),
            (None, Some(web), Some(path)) if !float => (WebAsk::Replace { web, title }, Some(path)),
            (None, None, Some(path)) => (WebAsk::Show { float, title }, Some(path)),
            _ => usage(),
        };
        let laid_out = |(bundle, without): (web::Bundle, Vec<String>)| {
            for picture in without {
                eprintln!("nterm-daemon show: without a picture: {picture}");
            }
            bundle
        };
        let read = |path: std::path::PathBuf| {
            let kind = path.extension().and_then(|kind| kind.to_str()).unwrap_or("").to_ascii_lowercase();
            if path.to_str() == Some("-") {
                let from = std::io::stdin().lock();
                return if markdown { web::Bundle::markdown(from, std::path::Path::new("")).map(laid_out) } else { web::Bundle::page(from) };
            }
            if path.is_file() && (markdown || ["md", "markdown"].contains(&kind.as_str())) {
                let file = std::fs::File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
                return web::Bundle::markdown(file, path.parent().unwrap_or(std::path::Path::new(""))).map(laid_out);
            }
            web::Bundle::read(&path)
        };
        let bundle = path.map(read).transpose()?;
        web::ask(&session, here, ask, bundle.as_ref())
    })();
    match done {
        Ok(pane) => {
            println!("{pane}");
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("nterm-daemon show: {error}");
            std::process::exit(1);
        }
    }
}

/// `split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]`: a pane
/// beside the pane this was run in, running the command with its
/// arguments as they are, or the usual shell without one. It is after this
/// pane among the panes this one is among, with focus only with `--focus`,
/// or with `--float` a float of its own, which shows. It starts in `DIR`,
/// a whole path, or without one where this pane is. Prints the pane's
/// number. Exits 1, saying why, when it is not done.
fn split(args: Vec<String>) -> ! {
    use nterm_session::{shell, split};
    let mut asked = split::Split::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--float" => asked.float = true,
            "--focus" => asked.focus = true,
            "--cwd" => asked.cwd = Some(args.next().unwrap_or_else(|| usage())),
            "--" => asked.command = split::command_line(&args.by_ref().collect::<Vec<_>>()),
            _ => usage(),
        }
    }
    let session = std::env::var(shell::DAEMON_VARIABLE).ok().filter(|session| !session.is_empty());
    let here = std::env::var(shell::PANE_VARIABLE).ok().and_then(|pane| pane.parse().ok());
    let done = match (session, here) {
        (Some(session), Some(here)) => split::ask(&session, here, asked),
        _ => Err("not running in an nterm pane whose shell a session daemon runs (NTERM_DAEMON is not set)".to_owned()),
    };
    match done {
        Ok(pane) => {
            println!("{pane}");
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("nterm-daemon split: {error}");
            std::process::exit(1);
        }
    }
}

/// `list [--session NAME] [--json]`: the workspaces the daemon keeps and
/// the panes of each, for the daemon that runs this shell, or `default`
/// outside a pane, or the one named. With `--json`, all that the daemon
/// says of them. Exits 1, saying why, when no daemon answers.
fn list(args: Vec<String>) -> ! {
    use nterm_daemon::list;
    let (mut session, mut json) = (None, false);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--session" => session = Some(args.next().unwrap_or_else(|| usage())),
            _ => usage(),
        }
    }
    let here = || std::env::var(nterm_session::shell::DAEMON_VARIABLE).ok().filter(|session| !session.is_empty());
    let session = session.or_else(here).unwrap_or_else(|| nterm_session::DEFAULT_SESSION.to_owned());
    let listed = list::ask(&session).and_then(|listing| match json {
        true => serde_json::to_string_pretty(&listing).map_err(|error| error.to_string()),
        false => Ok(list::text(&listing)),
    });
    match listed {
        Ok(listed) => {
            println!("{listed}");
            std::process::exit(0);
        }
        Err(error) => {
            eprintln!("nterm-daemon list: {error}");
            std::process::exit(1);
        }
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: nterm-daemon [--session NAME] [--idle-seconds N] [--lua-config FILE]\n       \
         nterm-daemon --relay [--session NAME]\n       \
         nterm-daemon clipboard paste [--lf]\n       \
         nterm-daemon show PATH|- [--markdown] [--float] [--title TEXT] [--replace PANE]\n       \
         nterm-daemon show --close PANE\n       \
         nterm-daemon split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]\n       \
         nterm-daemon install [claude [--remove]]\n       \
         nterm-daemon list [--session NAME] [--json]\n       \
         nterm-daemon --version"
    );
    std::process::exit(2);
}

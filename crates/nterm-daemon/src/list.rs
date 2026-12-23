//! `nterm-daemon list`: what a daemon runs, asked of it as a window asks.
//!
//! A window that connects is told who the daemon is and then every
//! workspace it keeps, with its panes. This connects as one, takes that,
//! and goes: it shows no workspace, so nothing changes for the windows
//! that do.

use nterm_session::{
    pipe,
    protocol::{Control, Frame, PaneInfo, SessionInfo},
};
use serde::Serialize;
use std::io::BufReader;

/// A daemon, and the workspaces it keeps.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Listing {
    /// The name the daemon serves under.
    pub daemon: String,
    pub pid: u32,
    pub machine: String,
    pub user: String,
    /// The nterm commit it was built from, and the protocol it speaks.
    pub nterm: String,
    pub protocol: u32,
    pub workspaces: Vec<SessionInfo>,
}

/// What the daemon serving `session` runs, or why that is not known.
pub fn ask(session: &str) -> Result<Listing, String> {
    let lost = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("no daemon serves \"{session}\""),
        _ => format!("unable to reach the session daemon: {error}"),
    };
    let connection = pipe::connect(session).map_err(lost)?;
    let mut writer = connection.writer().map_err(lost)?;
    let hello = Control::Hello {
        protocol: nterm_session::protocol::PROTOCOL_VERSION,
        ghostty: nterm_session::GHOSTTY_REVISION.to_owned(),
        snapshot: crate::vt::snapshot_version(),
        command: None,
        directory: None,
    };
    Frame::Control(hello).write(&mut writer).map_err(lost)?;
    let mut reader = BufReader::new(connection.reader().map_err(lost)?);
    let mut listing = None;
    let answer = loop {
        match Frame::read(&mut reader) {
            Ok(Frame::Control(Control::Welcome { protocol, pid, session, machine, user, nterm, .. })) => {
                listing = Some(Listing { daemon: session, pid, machine, user, nterm, protocol, workspaces: Vec::new() });
            }
            Ok(Frame::Control(Control::Sessions { sessions })) => match listing.take() {
                Some(listing) => break Ok(Listing { workspaces: sessions, ..listing }),
                None => break Err("the session daemon did not say who it is".into()),
            },
            Ok(Frame::Control(Control::Error { message, .. })) => break Err(message),
            Ok(_) => {}
            Err(error) => break Err(format!("the session daemon did not answer: {error}")),
        }
    };
    connection.close();
    answer
}

/// A listing as lines to read: the daemon, then each workspace and its
/// panes, the tiled ones first and then each float's.
pub fn text(listing: &Listing) -> String {
    let mut lines = Vec::new();
    let who = [listing.user.as_str(), listing.machine.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join("@");
    let mut daemon = format!("daemon {}  pid {}", listing.daemon, listing.pid);
    for part in [who, listing.nterm.clone()] {
        if !part.is_empty() {
            daemon.push_str(&format!("  {part}"));
        }
    }
    lines.push(format!("{daemon}  protocol {}", listing.protocol));
    if listing.workspaces.is_empty() {
        lines.push("  no workspaces".into());
    }
    for workspace in &listing.workspaces {
        let named = workspace.layout.name.as_ref().filter(|name| **name != workspace.id).map(|name| format!(" \"{name}\"")).unwrap_or_default();
        let shown = if workspace.shown { "shown" } else { "not shown" };
        lines.push(format!("workspace {}{named}  {shown}", workspace.id));
        let of = |pane| workspace.panes.iter().find(|info: &&PaneInfo| info.pane == pane);
        let tiled = &workspace.layout.tiled.arranged;
        let mut listed = Vec::new();
        for pane in &tiled.panes {
            lines.extend(of(*pane).map(|info| line(info, "", tiled.focused == Some(*pane))));
            listed.push(*pane);
        }
        for float in &workspace.layout.floats {
            let place = if workspace.layout.visible == Some(float.id) { "float, showing" } else { "float" };
            for pane in &float.arranged.panes {
                lines.extend(of(*pane).map(|info| line(info, place, float.arranged.focused == Some(*pane))));
                listed.push(*pane);
            }
        }
        // One the layout does not have, as while it is being added.
        for info in workspace.panes.iter().filter(|info| !listed.contains(&info.pane)) {
            lines.push(line(info, "", false));
        }
    }
    lines.join("\n")
}

/// One pane: its number, with a mark on the one its group has the focus
/// on, and what is known of it.
fn line(info: &PaneInfo, place: &str, focused: bool) -> String {
    let mark = if focused { '*' } else { ' ' };
    let mut parts = vec![format!("{mark}{:>4}", info.pane)];
    match &info.web {
        Some(web) => {
            parts.push(if web.markdown { "markdown" } else { "web" }.into());
            parts.extend(info.title.as_ref().map(|title| format!("\"{title}\"")));
            let files = if web.files == 1 { "file" } else { "files" };
            parts.push(format!("{} {files}, {}, version {}", web.files, size(web.bytes), web.version));
        }
        None => {
            parts.push(match info.exited {
                Some(code) => format!("exited {code}"),
                None => format!("pid {}", info.pid),
            });
            parts.push(format!("{}x{}", info.size.cols, info.size.rows));
            parts.push(if info.command.trim().is_empty() { "(shell)".into() } else { info.command.clone() });
            parts.extend(info.pwd.as_ref().filter(|pwd| !pwd.is_empty()).map(|pwd| format!("in {}", folder(pwd))));
            parts.extend(info.title.as_ref().filter(|title| !title.is_empty()).map(|title| format!("\"{title}\"")));
        }
    }
    if !place.is_empty() {
        parts.push(format!("({place})"));
    }
    parts.join("  ")
}

/// The folder a shell reported, which may be as a URL naming its machine
/// (OSC 7): the path of it, as its machine writes one.
fn folder(reported: &str) -> &str {
    let Some((_, rest)) = reported.split_once("://") else { return reported };
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    // `/C:/a` is `C:/a`.
    match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

/// A number of bytes, as a person reads it.
fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nterm_session::protocol::{Size, WebInfo};

    #[test]
    fn a_pane_is_a_line_of_what_is_known_of_it() {
        let size = Size { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let shell = PaneInfo {
            pane: 3,
            pid: 77,
            creation_time: 0,
            command: String::new(),
            size,
            exited: None,
            title: Some("vim".into()),
            pwd: Some("kitty-shell-cwd://host/E:/src/a b".into()),
            web: None,
            starting: false,
            failed: None,
        };
        assert_eq!(line(&shell, "", true), "*   3  pid 77  80x24  (shell)  in E:/src/a b  \"vim\"");
        let ended = PaneInfo { exited: Some(1), command: "cmd.exe /c x".into(), pwd: None, title: None, ..shell.clone() };
        assert_eq!(line(&ended, "float", false), "    3  exited 1  80x24  cmd.exe /c x  (float)");
        let web = Some(WebInfo { files: 1, bytes: 2000, version: 2, markdown: false });
        let page = PaneInfo { pane: 12, web, title: Some("A design".into()), ..shell };
        assert_eq!(line(&page, "", false), "   12  web  \"A design\"  1 file, 2 KB, version 2");
        assert_eq!((folder("file://host/home/me"), folder(r"C:\a"), folder("x://host")), ("/home/me", r"C:\a", ""));
    }
}

//! The rows of the picker of workspaces and sessions: this window's
//! workspaces, the sessions that wait in a daemon, and the places they
//! are on. What each is called, where it is, and what runs there.

use super::workspace::{Workspace, Workspaces};
use crate::actions::AppAction;
use nterm_session::layout::Workspace as Saved;
use nterm_session::protocol::SessionInfo;

/// The rows of the picker of workspaces and sessions: this window's
/// workspaces, the sessions the daemon holds that no window shows, and
/// a new one. An open picker is given them each time it is shown, and
/// takes them when they are not the rows it has: a shell's new title
/// or directory is in its row as soon as the window knows it. Rows it
/// takes leave what is typed, and the selection where it is in the
/// list, whatever row comes to be there.
pub(super) fn rows(workspaces: &Workspaces, actions: &[String], page: Option<&crate::session::Place>) -> Vec<crate::actions::Entry> {
    let mut entries = match options(workspaces, workspaces.current_id()).source {
        crate::picker::config::Source::Workspaces(entries) => entries,
        _ => Vec::new(),
    };
    // Each float after the tiled panes, as a session's row counts them.
    for (entry, workspace) in entries.iter_mut().zip(workspaces.iter()) {
        let floats = workspace.layout.made_first().into_iter().map(|float| float.arranged.panes.len());
        entry.cells[3] = counted(workspace.tiled().panes.len(), floats);
    }
    for (entry, workspace) in entries.iter_mut().zip(workspaces.iter()) {
        let panes = workspace.tiled().panes.iter().filter_map(|id| workspace.terminals.get(id));
        let titles: Vec<String> = panes.clone().map(|pane| pane.terminal().title()).collect();
        let places: Vec<String> = panes.filter_map(|pane| pane.terminal().pwd()).collect();
        let (name, running) = called(&titles, &places);
        entry.cells[0] = row_name(&name, Some(workspace.id) == workspaces.current_id(), &workspace.place);
        entry.cells.push(running);
    }
    // A remote's page has the window's workspaces that are on it.
    if let Some(page) = page {
        let mut on_page = workspaces.iter().map(|workspace| workspace.place == *page);
        entries.retain(|_| on_page.next().unwrap_or(false));
    }
    // Each place the page lists: the sessions there that no window
    // shows, once the window is connected to its daemon, and its row.
    // Until it is connected there are none of that place: the first
    // page looks at every remote as it opens, and each one's are
    // added when it answers. The first page has a row for each remote,
    // and for this machine while it is not connected; a remote's page
    // has the remote's own while it is not: with no session to list
    // and no daemon to find it folders, the page would say nothing of
    // why.
    use crate::session::Status;
    let remotes = crate::session::remotes();
    let mut starts = Vec::new();
    for place in session_places(page, remotes.iter().map(|remote| remote.name.as_str())) {
        let status = crate::session::status(&place);
        if status == Status::Connected
            && let Some(listing) = crate::session::sessions(&place)
        {
            entries.extend(session_rows(&listing));
        }
        starts.extend(place_row(&place, &status, page));
    }
    // What the configuration adds to the first page: each shows the
    // picker it names as a page on top of this one.
    if page.is_none() {
        starts.extend(actions.iter().map(|name| crate::actions::Entry {
            id: format!("action.{name}"),
            label: String::new(),
            shortcut: None,
            cells: vec![name.clone(), String::new(), String::new(), String::new(), String::new()],
            action: AppAction::WindowPage(name.clone()),
        }));
    }
    // After them the picker lists the folders a new workspace can be
    // started in, which the daemon of the page's place finds: see
    // `open_workspace_picker`.
    entries.extend(starts);
    entries
}


/// The picker of this window's workspaces, a row for each: see `rows`.
pub(crate) fn options(
    workspaces: &[Workspace],
    current: Option<u64>,
) -> crate::picker::config::Options {
    use crate::picker::config::*;
    Options {
        scope: Scope::Workspace,
        position: Position::Bottom,
        sort: Sort::Score,
        source: Source::Workspaces(
            workspaces
                .iter()
                .map(|w| crate::actions::Entry {
                    id: format!("workspace.{}", w.id),
                    // One with no number has none to show.
                    label: w.index.map_or_else(String::new, |index| index.to_string()),
                    shortcut: None,
                    // What it is called, state, layout and panes. It is
                    // called by the folders its shells are in, which, with
                    // what runs, is for whoever has its panes to say. A
                    // workspace of the window has no state.
                    cells: vec![
                        row_name("", Some(w.id) == current, &w.place),
                        String::new(),
                        w.tiled().layout.tag().to_owned(),
                        w.tiled().panes.len().to_string(),
                    ],
                    action: AppAction::SelectWorkspaceId(w.id),
                })
                .collect(),
        ),
        ..Options::default()
    }
}
/// What a workspace's row calls it: its folders, with `*` before those of
/// the window's current one, and `@` and the machine its shells are on when
/// that is another. Both are where the eye reads the folders.
fn row_name(name: &str, current: bool, place: &crate::session::Place) -> String {
    let name = at_place(name, place);
    if current { format!("*{name}") } else { name }
}

/// How a session that can be taken is laid out, as its daemon says: one
/// its daemon says nothing shows. A session is taken whole, as it is.
pub(super) fn waits(session: &SessionInfo) -> Option<&Saved> {
    if session.shown { None } else { Some(&session.layout) }
}

/// How many panes a row says there are: the tiled ones, then those in each
/// float, as `3 + 1 + 2`.
pub(super) fn counted(tiled: usize, floats: impl IntoIterator<Item = usize>) -> String {
    let counts = std::iter::once(tiled).chain(floats);
    counts.map(|count| count.to_string()).collect::<Vec<_>>().join(" + ")
}

/// What a row calls a workspace or a session, and what it says runs there.
/// It is called by the folders its shells are in, each once, in the order
/// of its panes, and what the shells call themselves is said beside. One
/// none of whose shells has said where it is is called by what they call
/// themselves. The name the user gave it is not said: the folders are what
/// one is known by.
pub(super) fn called(titles: &[String], places: &[String]) -> (String, String) {
    let short = |title: &String| {
        // A path says less than the program it ends in.
        let short = title.rsplit(['\\', '/']).next().filter(|short| !short.is_empty());
        let short = short.unwrap_or(title);
        short.chars().filter(|c| !c.is_control()).collect::<String>()
    };
    // A shell that has not said what it is called says nothing here.
    let titles: Vec<&String> = titles.iter().filter(|title| !title.trim().is_empty()).collect();
    let mut names: Vec<String> = titles.iter().take(3).map(|title| short(title)).collect();
    if titles.len() > names.len() {
        names.push(format!("+{}", titles.len() - names.len()));
    }
    let names = names.join(", ");
    let mut folders: Vec<String> = Vec::new();
    for folder in places.iter().map(|pwd| place(pwd)) {
        if !folder.is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    if folders.is_empty() { (names, String::new()) } else { (folders.join(", "), names) }
}

/// What a row calls a workspace or a session whose shells are on `place`:
/// its name, then `@` and the machine's when that is another, where the
/// name is read and found.
pub(super) fn at_place(name: &str, place: &crate::session::Place) -> String {
    match place.name() {
        Some(place) => format!("{name}@{place}"),
        None => name.to_owned(),
    }
}

/// A picker's rows for the sessions the daemon holds that nothing is
/// showing. Their cells are those of a workspace's row after its number,
/// which a session has none of: the folders its shells are in and the
/// machine it is on, that it is detached, its layout, how many panes, and
/// what runs.
pub(super) fn session_rows(listing: &crate::session::Listing) -> Vec<crate::actions::Entry> {
    let row = |session: &SessionInfo| {
        let saved = waits(session)?;
        let panes = &session.panes;
        let titles: Vec<String> = panes
            .iter()
            .map(|pane| {
                let title = pane.title.as_deref().filter(|title| !title.trim().is_empty());
                title.unwrap_or(&pane.command).to_owned()
            })
            .collect();
        let places: Vec<String> = panes.iter().filter_map(|pane| pane.pwd.clone()).collect();
        let (name, running) = called(&titles, &places);

        let held = crate::session::Held { place: listing.place.clone(), id: session.id.clone() };
        Some(crate::actions::Entry {
            id: match listing.place.name() {
                Some(place) => format!("session@{place}.{}", session.id),
                None => format!("session.{}", session.id),
            },
            label: String::new(),
            shortcut: None,
            cells: vec![
                // A session of another machine says which.
                at_place(&name, &listing.place),
                "detached".into(),
                saved.tiled.arranged.layout.tag().to_owned(),
                counted(saved.tiled.arranged.panes.len(), saved.made_first().into_iter().map(|float| float.arranged.panes.len())),
                running,
            ],
            action: AppAction::AttachSession(held),
        })
    };
    listing.sessions.iter().filter_map(row).collect()
}

/// The directory in what a shell reported, which is a URL such as
/// `kitty-shell-cwd://host/C:/src`: the path alone, and a drive without the
/// slash before it.
fn place(pwd: &str) -> String {
    let path = match pwd.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |at| &rest[at..]),
        None => pwd,
    };
    let drive = path.strip_prefix('/').filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    drive.unwrap_or(path).to_owned()
}

/// The folder above `folder`, a whole path of any machine, as it would be
/// spelled there: none above a drive, `/`, or a share.
pub(super) fn folder_above(folder: &str) -> Option<String> {
    let between = |c: char| c == '/' || c == '\\';
    let named = folder.trim_end_matches(between);
    let at = named.rfind(between)?;
    let above = &named[..at];
    // `\\machine\share` is as far up as there are folders.
    let shared = folder.starts_with(r"\\") || folder.starts_with("//");
    if shared && !above.trim_start_matches(between).contains(between) {
        return None;
    }
    // A drive, and the folder every other is in, end in what is between.
    let top = above.is_empty() || above.ends_with(':');
    Some(if top { named[..=at].to_owned() } else { above.to_owned() })
}

/// What is in the folder of the selected row, in the picker's preview
/// `preview`: as its daemon said, a name on a line, the folders first, or
/// why it could not say. Nothing until it has said. What does not fit is
/// not drawn.
pub(super) fn show_inside(ctx: &egui::Context, preview: egui::Rect, font: egui::FontId, inside: Option<Result<String, String>>) {
    let Some(inside) = inside else { return };
    let palette = crate::colors::palette();
    let (text, color) = match inside {
        Ok(text) => (text, palette.text),
        Err(why) => (why, palette.error),
    };
    let within = preview.shrink(INSIDE_MARGIN);
    // Above the picker, which is drawn in its own layer.
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("workspace-folder-inside"));
    let painter = ctx.layer_painter(layer).with_clip_rect(within);
    painter.text(within.left_top(), egui::Align2::LEFT_TOP, text, font, color);
}

/// What is around the names of what is in a folder, in the preview.
const INSIDE_MARGIN: f32 = 8.0;

/// The places whose waiting sessions a page of the picker of workspaces
/// lists: a remote's own page its own, and the first page this machine's and
/// then those of every remote, in the order `remotes` names them.
fn session_places<'a>(
    page: Option<&crate::session::Place>,
    remotes: impl Iterator<Item = &'a str>,
) -> Vec<crate::session::Place> {
    use crate::session::Place;
    match page {
        Some(page) => vec![page.clone()],
        None => std::iter::once(Place::Here).chain(remotes.map(|name| Place::Remote(name.to_owned()))).collect(),
    }
}

/// Whether the first page tries a remote as it opens: one not connected to
/// and not being tried already.
pub(super) fn looks_at(status: &crate::session::Status) -> bool {
    use crate::session::Status;
    matches!(status, Status::Idle | Status::Unavailable(_) | Status::Lost)
}

/// What a place's row says of the connection to it: its state, in a few
/// words, as every row's state is, and why it cannot be reached when it
/// cannot. The reason is the last line of what was said, and can be long.
fn place_state(status: &crate::session::Status) -> (String, String) {
    use crate::session::Status;
    let state = match status {
        Status::Connected => "connected",
        Status::Idle => "not connected",
        Status::Connecting => "connecting\u{2026}",
        Status::Lost => "connection lost",
        Status::Unavailable(_) => "cannot be reached",
    };
    let why = match status {
        Status::Unavailable(reason) => reason.lines().last().unwrap_or_default().trim().to_owned(),
        _ => String::new(),
    };
    (state.to_owned(), why)
}

/// The row of `place`, whose connection is as `status` says, on `page` of
/// the picker of workspaces: it says how the place is, and Enter on it
/// connects to it and goes to its page. The first page (`None`) is this
/// machine's own, and a remote's page the remote's. The place whose page
/// it is has no row while it is connected: its sessions and folders are
/// there.
fn place_row(
    place: &crate::session::Place,
    status: &crate::session::Status,
    page: Option<&crate::session::Place>,
) -> Option<crate::actions::Entry> {
    let own = page.unwrap_or(&crate::session::Place::Here) == place;
    if own && *status == crate::session::Status::Connected {
        return None;
    }
    let name = place.name().unwrap_or(crate::session::LOCAL);
    let (state, why) = place_state(status);
    Some(crate::actions::Entry {
        id: format!("place.{name}"),
        label: String::new(),
        shortcut: None,
        // Why is in the last column, under what runs: however long, it
        // makes no column before it wider.
        cells: vec![name.to_owned(), state, String::new(), String::new(), why],
        action: AppAction::PlacePage(place.clone()),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use super::super::workspace;
    use nterm_session::layout::{Group, Mode};
    use nterm_session::protocol::{PaneInfo, SessionInfo, Size};

    pub(in crate::terminal) fn pane(number: u32, title: Option<&str>) -> PaneInfo {
        PaneInfo {
            pane: number,
            pid: 1,
            creation_time: 1,
            command: r"C:\Windows\system32\cmd.exe".into(),
            size: Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 },
            exited: None,
            title: title.map(str::to_owned),
            pwd: None,
        }
    }

    /// Group `id` as a daemon has it: `panes`, the one with focus
    /// `focused`, arranged by `layout`.
    pub(in crate::terminal) fn group(id: u32, panes: &[u32], focused: u32, layout: Mode) -> Group {
        let arranged = nterm_session::arrange::Group { panes: panes.to_vec(), focused: Some(focused), layout };
        Group { id: nterm_session::layout::GroupId(id), arranged }
    }

    /// A layout of tiled `panes`, and a float of each of `floats`, none
    /// of which shows.
    fn layout(panes: &[u32], floats: &[u32]) -> Saved {
        let floats = floats.iter().zip(2..).map(|(pane, id)| group(id, &[*pane], *pane, Mode::Tile)).collect();
        let saved = Saved { tiled: group(1, panes, panes[0], Mode::Tile), floats, visible: None, name: None, appearance: None };
        assert_eq!(saved.check(), Ok(()));
        saved
    }

    pub(in crate::terminal) fn session(id: &str, layout: Saved, panes: &[PaneInfo]) -> SessionInfo {
        SessionInfo { id: id.into(), panes: panes.to_vec(), layout, shown: false }
    }

    fn labels(sessions: Vec<SessionInfo>) -> Vec<String> {
        let rows = session_rows(&crate::session::Listing::of(sessions));
        rows.into_iter().map(|row| row.cells[0].clone()).collect()
    }

    #[test]
    fn a_reported_directory_is_shown_as_a_path() {
        assert_eq!(place("kitty-shell-cwd://localhost/C:/src/nterm"), "C:/src/nterm");
        // A new pane is started in the path, as the shell would spell it.
        let path = nterm_session::url_path;
        assert_eq!(path("file://host/C:/my%20src/caf%C3%A9"), "/C:/my src/café");
        assert_eq!(path("C:\\src\\100%"), "C:\\src\\100%");
        assert_eq!(place("file://host/home/me"), "/home/me");
        assert_eq!(place("C:/src"), "C:/src");
        assert_eq!(place("file://host"), "");
    }

    #[test]
    fn waiting_sessions_are_offered_and_shown_ones_are_not() {
        let sessions = vec![
            session("a", layout(&[1, 2], &[]), &[pane(1, Some("build")), pane(2, None)]),
            // Its daemon says it is shown.
            SessionInfo { shown: true, ..session("b", layout(&[3], &[]), &[pane(3, None)]) },
        ];
        let rows = session_rows(&crate::session::Listing::of(sessions));
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["session.a"]);
        assert_eq!(rows[0].cells[..2], ["build, cmd.exe", "detached"]);
        assert_eq!(rows[0].cells[3..], ["2", ""]);
    }

    #[test]
    fn a_session_is_called_by_its_folders_and_not_its_name_and_says_what_runs_beside_them() {
        let named = Saved { name: Some("build".into()), ..layout(&[1, 2], &[]) };
        let mut panes = [pane(1, None), pane(2, Some("vim"))];
        panes[0].pwd = Some("file://host/C:/src/nterm".into());
        panes[1].pwd = Some("file://host/C:/src/swm".into());
        let listing = crate::session::Listing::of(vec![session("a", named, &panes)]);
        let rows = session_rows(&listing);
        // Its folders, that nothing shows it, its layout, two tiled panes,
        // and what runs there. Its name is not said.
        let folders = "C:/src/nterm, C:/src/swm";
        assert_eq!(rows[0].cells, [folders, "detached", "T", "2", "cmd.exe, vim"]);
        // One of another machine says which after its folders.
        let mut remote = crate::session::Listing::of(listing.sessions.clone());
        remote.place = crate::session::Place::Remote("vm".into());
        assert_eq!(session_rows(&remote)[0].cells[0], format!("{folders}@vm"));
        // What is typed is trimmed and kept to a line; nothing is no name.
        assert_eq!(workspace::named("  api\tserver\n "), Some("apiserver".into()));
        assert_eq!(workspace::named("   "), None);
    }

    #[test]
    fn a_row_says_what_runs_where_and_how_many_panes() {
        let titles = [r"C:\tools\cargo.exe".to_owned(), String::new(), "vim".to_owned()];
        let places = ["file://host/C:/src", "file://host/C:/work", "file://host/C:/src", "file://host"];
        let places = places.map(String::from);
        // It is called by its folders, each once and in the panes' order,
        // and one that says no path is passed over. What runs is beside
        // them, and one with no title is passed over.
        assert_eq!(called(&titles, &places), ("C:/src, C:/work".into(), "cargo.exe, vim".into()));
        // Where no shell has said where it is, it is called by what runs.
        assert_eq!(called(&titles, &[]), ("cargo.exe, vim".into(), String::new()));
        // Nothing running that has said what it is leaves the folders alone.
        assert_eq!(called(&[String::new()], &places[..1]), ("C:/src".into(), String::new()));
        assert_eq!(called(&[], &[]), (String::new(), String::new()));
        // Three tiled and two floating.
        assert_eq!((counted(3, [1, 2]), counted(1, [])), ("3 + 1 + 2".into(), "1".into()));
    }

    #[test]
    fn a_sessions_row_says_what_its_shells_say_now() {
        let rows = |sessions| session_rows(&crate::session::Listing::of(sessions));
        let was = rows(vec![session("a", layout(&[1], &[]), &[pane(1, Some("idle"))])]);
        // A shell's new title is in the row, which is the same row.
        let titled = rows(vec![session("a", layout(&[1], &[]), &[pane(1, Some("compiling"))])]);
        assert_eq!((titled.len(), &titled[0].id), (1, &was[0].id));
        assert_ne!(titled[0].cells, was[0].cells);
        assert!(titled[0].cells.iter().any(|cell| cell.contains("compiling")));
        // And so is the directory it has gone to.
        let mut moved = pane(1, Some("compiling"));
        moved.pwd = Some("file://host/C:/src".into());
        let moved = rows(vec![session("a", layout(&[1], &[]), &[moved])]);
        assert_ne!(moved[0].cells, titled[0].cells);
    }

    #[test]
    fn the_first_page_lists_the_sessions_of_every_remote_and_a_remotes_page_its_own() {
        use crate::session::{Place, Status};
        let remote = |name: &str| Place::Remote(name.into());
        // This machine's first, then each remote's as `remotes` names them.
        assert_eq!(
            super::session_places(None, ["vm", "linux"].into_iter()),
            [Place::Here, remote("vm"), remote("linux")]
        );
        assert_eq!(super::session_places(None, std::iter::empty()), [Place::Here]);
        // A remote's page has that remote's alone.
        assert_eq!(super::session_places(Some(&remote("vm")), ["vm", "linux"].into_iter()), [remote("vm")]);
        // As the first page opens, a remote is tried unless it is connected
        // to or being tried: one that failed or was lost is tried again.
        for (status, tried) in [
            (Status::Idle, true),
            (Status::Unavailable("ssh: connect to host vm port 22: Connection timed out".into()), true),
            (Status::Lost, true),
            (Status::Connecting, false),
            (Status::Connected, false),
        ] {
            assert_eq!(super::looks_at(&status), tried, "{status:?}");
        }
    }

    /// A place has a row unless the page is its own and it is connected:
    /// this machine's is the first page, where it is called `local`.
    #[test]
    fn a_place_has_a_row_unless_the_page_is_its_own_and_it_is_connected() {
        use crate::actions::AppAction;
        use crate::session::{Place, Status};
        let row = |place: &Place, status: Status, page: Option<&Place>| {
            super::place_row(place, &status, page).map(|row| {
                assert!(matches!(&row.action, AppAction::PlacePage(to) if to == place));
                assert_eq!(row.cells.len(), 5);
                (row.id, row.cells[0].clone(), row.cells[1].clone(), row.cells[4].clone())
            })
        };
        let said = |id: &str, name: &str, state: &str, why: &str| Some((id.to_owned(), name.to_owned(), state.to_owned(), why.to_owned()));
        let unreached = || Status::Unavailable("no daemon:\n it would not start \n".into());
        // This machine, on the first page.
        assert_eq!(row(&Place::Here, Status::Connected, None), None);
        assert_eq!(row(&Place::Here, Status::Idle, None), said("place.local", "local", "not connected", ""));
        assert_eq!(row(&Place::Here, Status::Connecting, None), said("place.local", "local", "connecting\u{2026}", ""));
        assert_eq!(row(&Place::Here, Status::Lost, None), said("place.local", "local", "connection lost", ""));
        assert_eq!(row(&Place::Here, unreached(), None), said("place.local", "local", "cannot be reached", "it would not start"));
        // A remote, on the first page and on its own.
        let vm = Place::Remote("vm".into());
        assert_eq!(row(&vm, Status::Connected, None), said("place.vm", "vm", "connected", ""));
        assert_eq!(row(&vm, unreached(), None), said("place.vm", "vm", "cannot be reached", "it would not start"));
        assert_eq!(row(&vm, Status::Connected, Some(&vm)), None);
        assert_eq!(row(&vm, Status::Lost, Some(&vm)), said("place.vm", "vm", "connection lost", ""));
    }

    #[test]
    fn a_places_row_says_its_state_shortly_and_why_apart() {
        use crate::session::Status;
        let failed = Status::Unavailable("ssh said:\n  the nterm on linux is another build \n".into());
        let said = super::place_state(&failed);
        assert_eq!(said, ("cannot be reached".into(), "the nterm on linux is another build".into()));
        assert_eq!(super::place_state(&Status::Connected), ("connected".into(), String::new()));
        assert_eq!(super::place_state(&Status::Lost), ("connection lost".into(), String::new()));
    }

    #[test]
    fn the_folder_above_one_is_its_machines_whichever_this_one_is() {
        let above = |folder: &str| super::folder_above(folder);
        assert_eq!(above(r"C:\src\nterm").as_deref(), Some(r"C:\src"));
        assert_eq!(above(r"C:\src\").as_deref(), Some(r"C:\"));
        assert_eq!(above("C:/src").as_deref(), Some("C:/"));
        assert_eq!(above("/home/me").as_deref(), Some("/home"));
        assert_eq!(above("/home").as_deref(), Some("/"));
        // Nothing is above a drive, the first folder, or a share.
        for top in [r"C:\", "C:", "/", r"\\vm\share", r"\\vm\share\"] {
            assert_eq!(above(top), None, "{top}");
        }
        assert_eq!(above(r"\\vm\share\src").as_deref(), Some(r"\\vm\share"));
    }

    #[test]
    fn a_workspace_row_names_the_current_one_and_where_its_shells_are() {
        use crate::session::Place;
        let vm = Place::Remote("vm".into());
        assert_eq!(super::row_name("nterm-plexer3", true, &vm), "*nterm-plexer3@vm");
        assert_eq!(super::row_name("nterm-plexer3", false, &vm), "nterm-plexer3@vm");
        assert_eq!(super::row_name("notes", true, &Place::Here), "*notes");
        assert_eq!(super::row_name("notes", false, &Place::Here), "notes");
    }
}

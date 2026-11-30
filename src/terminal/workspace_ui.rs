use super::{
    TerminalView, floating,
    move_keys::{self, KeyOverlay},
    workspace::{self, Layout, Request, Workspace},
};
use super::WindowPicker;
use super::layout::Laid as _;
use crate::{actions::AppAction, graphics as glow};
use nterm_session::arrange::Act;
const WORKSPACE_FONT_SIZE: f32 = 13.0;
const WORKSPACE_CELL: f32 = 22.0;
const WORKSPACE_GAP: f32 = 3.0;
pub(crate) enum HostRequest {
    Floating(super::floating::Request),
    Workspace(Request),
}
pub(crate) fn workspace_picker_options(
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
                    label: w.index.to_string(),
                    shortcut: None,
                    // What it is called, state, layout and panes. It is
                    // called by the folders its shells are in, which, with
                    // what runs, is for whoever has its panes to say. A
                    // workspace of the window has no state.
                    cells: vec![
                        row_name("", Some(w.id) == current, &w.place),
                        String::new(),
                        w.layout.tag().to_owned(),
                        w.panes.len().to_string(),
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
    let name = super::restore::at_place(name, place);
    if current { format!("*{name}") } else { name }
}
/// How much of the window's height the picker of workspaces takes. Most of
/// it is the preview, where the selected workspace is drawn small.
const PICKER_HEIGHT: f32 = 0.75;
/// How many rows the picker of workspaces shows: twice what others do, as
/// its groups and their titles share them.
const PICKER_ROWS: usize = 14;
/// A picker over rows that each run an action, placed like the workspace
/// picker. Its preview is room left empty, for the selected
/// workspace to be drawn in.
pub(super) fn entry_picker(entries: Vec<crate::actions::Entry>) -> crate::picker::config::Options {
    use crate::picker::config::*;
    Options {
        scope: Scope::Workspace,
        position: Position::Bottom,
        sort: Sort::Score,
        source: Source::Workspaces(entries),
        preview: Some(Preview::Host),
        preview_visible: true,
        height: Some(PICKER_HEIGHT),
        result_rows: PICKER_ROWS,
        ..Options::default()
    }
}
/// A workspace action. Config, Lua and the command palette name actions as
/// strings; `parse` converts them once and they stay typed from then on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceAction {
    CreateWorkspace,
    RemoveWorkspace,
    /// Ask for a name for the workspace.
    RenameWorkspace,
    /// Take the workspace out of the window; its shells stay in the daemon.
    DetachWorkspace,
    /// End every shell in the workspace.
    EndWorkspace,
    WorkspacePicker,
    NextWorkspace,
    PreviousWorkspace,
    LastWorkspace,
    /// The 1-based workspace index shown in the bar.
    SelectWorkspace(usize),
    CreatePane,
    /// Closes the visible float, or else the focused tiled pane.
    ClosePane,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    /// Moves the focused pane as far as it goes that way; with a float shown,
    /// moves the float to that edge of the workspace.
    MoveFarLeft,
    MoveFarRight,
    MoveFarUp,
    MoveFarDown,
    MoveToMain,
    /// Floats the focused tiled pane, or tiles the visible float.
    FloatOrTilePane,
    SetTile,
    SetTileReversed,
    SetMonocle,
    SetDeck,
    SetGrid,
    SetHorizontalGrid,
}
impl WorkspaceAction {
    /// The actions without an index argument, in command palette order.
    pub(crate) const ALL: &[Self] = &[
        Self::CreateWorkspace,
        Self::RemoveWorkspace,
        Self::RenameWorkspace,
        Self::DetachWorkspace,
        Self::EndWorkspace,
        Self::WorkspacePicker,
        Self::NextWorkspace,
        Self::PreviousWorkspace,
        Self::LastWorkspace,
        Self::CreatePane,
        Self::ClosePane,
        Self::FocusLeft,
        Self::FocusRight,
        Self::FocusUp,
        Self::FocusDown,
        Self::MoveLeft,
        Self::MoveRight,
        Self::MoveUp,
        Self::MoveDown,
        Self::MoveFarLeft,
        Self::MoveFarRight,
        Self::MoveFarUp,
        Self::MoveFarDown,
        Self::MoveToMain,
        Self::FloatOrTilePane,
        Self::SetTile,
        Self::SetTileReversed,
        Self::SetMonocle,
        Self::SetDeck,
        Self::SetGrid,
        Self::SetHorizontalGrid,
    ];
    /// Parses a config name, including `SelectWorkspace:N` with N >= 1,
    /// and the old `SetHorizontalDeck` name.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        if name == "SetHorizontalDeck" {
            return Some(Self::SetHorizontalGrid);
        }
        if let Some(action) = Self::ALL.iter().find(|a| a.name() == name) {
            return Some(*action);
        }
        let index = |prefix| {
            name.strip_prefix(prefix)?
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
        };
        index("SelectWorkspace:").map(Self::SelectWorkspace)
    }
    /// The config name. Spelled out rather than derived from the variant so
    /// renaming a variant cannot silently break existing configs.
    pub(crate) fn name(self) -> std::borrow::Cow<'static, str> {
        use WorkspaceAction::*;
        match self {
            SelectWorkspace(index) => format!("SelectWorkspace:{index}").into(),
            CreateWorkspace => "CreateWorkspace".into(),
            RemoveWorkspace => "RemoveWorkspace".into(),
            RenameWorkspace => "RenameWorkspace".into(),
            DetachWorkspace => "DetachWorkspace".into(),
            EndWorkspace => "EndWorkspace".into(),
            WorkspacePicker => "WorkspacePicker".into(),
            NextWorkspace => "NextWorkspace".into(),
            PreviousWorkspace => "PreviousWorkspace".into(),
            LastWorkspace => "LastWorkspace".into(),
            CreatePane => "CreatePane".into(),
            ClosePane => "ClosePane".into(),
            FocusLeft => "FocusLeft".into(),
            FocusRight => "FocusRight".into(),
            FocusUp => "FocusUp".into(),
            FocusDown => "FocusDown".into(),
            MoveLeft => "MoveLeft".into(),
            MoveRight => "MoveRight".into(),
            MoveUp => "MoveUp".into(),
            MoveDown => "MoveDown".into(),
            MoveFarLeft => "MoveFarLeft".into(),
            MoveFarRight => "MoveFarRight".into(),
            MoveFarUp => "MoveFarUp".into(),
            MoveFarDown => "MoveFarDown".into(),
            MoveToMain => "MoveToMain".into(),
            FloatOrTilePane => "FloatOrTilePane".into(),
            SetTile => "SetTile".into(),
            SetTileReversed => "SetTileReversed".into(),
            SetMonocle => "SetMonocle".into(),
            SetDeck => "SetDeck".into(),
            SetGrid => "SetGrid".into(),
            SetHorizontalGrid => "SetHorizontalGrid".into(),
        }
    }
    /// The name in sentence case, matching the other palette entries, e.g.
    /// "Focus left" or "Select workspace 3".
    pub(crate) fn label(self) -> String {
        let mut label = String::new();
        for (i, c) in self.name().chars().enumerate() {
            if c == ':' {
                label.push(' ');
            } else if i > 0 && c.is_uppercase() {
                label.push(' ');
                label.extend(c.to_lowercase());
            } else {
                label.push(c);
            }
        }
        label
    }
    /// The `Far` version of a `Move*` action, which a key table's `far`
    /// modifier runs in its place.
    pub(crate) fn far(self) -> Option<Self> {
        use WorkspaceAction::*;
        Some(match self {
            MoveLeft => MoveFarLeft,
            MoveRight => MoveFarRight,
            MoveUp => MoveFarUp,
            MoveDown => MoveFarDown,
            _ => return None,
        })
    }
    /// Whether this is one of the `Move*` or `MoveFar*` actions.
    pub(crate) fn is_move(self) -> bool {
        use WorkspaceAction::*;
        matches!(
            self,
            MoveLeft
                | MoveRight
                | MoveUp
                | MoveDown
                | MoveFarLeft
                | MoveFarRight
                | MoveFarUp
                | MoveFarDown
        )
    }
    /// Whether holding the key runs the action again on each auto-repeat.
    /// Navigation repeats; creating, closing and switching do
    /// not. Every variant is listed so a new action must choose.
    pub(crate) fn allows_key_repeat(self) -> bool {
        use WorkspaceAction::*;
        match self {
            FocusLeft | FocusRight | FocusUp | FocusDown | MoveLeft | MoveRight | MoveUp
            | MoveDown | MoveFarLeft | MoveFarRight | MoveFarUp | MoveFarDown => true,
            CreateWorkspace
            | RemoveWorkspace
            | RenameWorkspace
            | DetachWorkspace
            | EndWorkspace
            | WorkspacePicker
            | NextWorkspace
            | PreviousWorkspace
            | LastWorkspace
            | SelectWorkspace(_)
            | CreatePane
            | ClosePane
            | MoveToMain
            | FloatOrTilePane
            | SetTile
            | SetTileReversed
            | SetMonocle
            | SetDeck
            | SetGrid
            | SetHorizontalGrid => false,
        }
    }
}
impl std::fmt::Display for WorkspaceAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}
pub(crate) fn default_bindings() -> Vec<crate::picker::config::KeyBinding> {
    use crate::config::keybindings::{BindingTrigger, KeyBinding, parse_key};
    use crate::picker::config::BindingTarget;
    use WorkspaceAction::*;
    let mut keys = Vec::new();
    let mut add = |key: &str, shift: bool, action: WorkspaceAction| {
        keys.push(KeyBinding {
            trigger: BindingTrigger::Key(parse_key(key).unwrap()),
            mods: egui::Modifiers {
                ctrl: true,
                alt: true,
                shift,
                ..Default::default()
            },
            description: action.label(),
            action: BindingTarget::Action(AppAction::Workspace(action)),
        })
    };
    for (key, action) in [
        ("h", FocusLeft),
        ("j", FocusDown),
        ("k", FocusUp),
        ("l", FocusRight),
        ("Enter", MoveToMain),
        ("f", FloatOrTilePane),
        ("m", SetMonocle),
        ("y", SetDeck),
        ("u", SetGrid),
        ("t", SetTile),
        ("w", WorkspacePicker),
        ("c", CreatePane),
    ] {
        add(key, false, action);
    }
    for (key, action) in [
        ("h", MoveLeft),
        ("j", MoveDown),
        ("k", MoveUp),
        ("l", MoveRight),
        ("w", CreateWorkspace),
        ("y", SetHorizontalGrid),
    ] {
        add(key, true, action);
    }
    for index in 1..=10 {
        let key = (index % 10).to_string();
        add(&key, false, SelectWorkspace(index));
    }
    keys
}
/// The default `key_tables`: `move`, entered with Ctrl+Shift+R, which
/// leaves on Enter or Escape. A config's table of the same name merges
/// over it.
///
/// In it h/j/k/l or the arrows move like `Move*`, swapping the focused
/// pane with its neighbour; with Shift, its `far` modifier, `MoveFar*`
/// moves it as far as it goes. Alt with those keys moves focus like
/// `Focus*`, to pick another pane, or with a float shown, cycles the
/// floats.
pub(crate) fn default_key_tables()
-> std::collections::BTreeMap<String, crate::picker::config::KeyTable> {
    use crate::config::keybindings::{BindingTrigger, KeyBinding, parse_key};
    use crate::picker::config::{BindingTarget, KeyTable};
    use WorkspaceAction::*;
    let binding = |key: &str, mods: egui::Modifiers, action: AppAction| KeyBinding {
        trigger: BindingTrigger::Key(parse_key(key).unwrap()),
        mods,
        description: String::new(),
        action: BindingTarget::Action(action),
    };
    let none = egui::Modifiers::NONE;
    let alt = egui::Modifiers::ALT;
    let mut moving = vec![binding("Enter", none, AppAction::ExitKeyTable)];
    for (keys, focus, step) in [
        (["h", "Left"], FocusLeft, MoveLeft),
        (["j", "Down"], FocusDown, MoveDown),
        (["k", "Up"], FocusUp, MoveUp),
        (["l", "Right"], FocusRight, MoveRight),
    ] {
        for key in keys {
            moving.push(binding(key, none, AppAction::Workspace(step)));
            moving.push(binding(key, alt, AppAction::Workspace(focus)));
        }
    }
    [("move".to_owned(), KeyTable { keys: moving, far: Some(egui::Modifiers::SHIFT) })].into()
}
pub(crate) fn install_lua_helpers(lua: &mlua::Lua, nterm: &mlua::Table) -> mlua::Result<()> {
    nterm.set(
        "workspace_keys",
        lua.create_function(|lua, mods: String| {
            crate::config::keybindings::parse_modifiers(&mods)
                .map_err(|e| mlua::Error::external(format!("unknown modifier {e}")))?;
            let list = lua.create_table()?;
            for (i, binding) in default_bindings().into_iter().enumerate() {
                let row = lua.create_table()?;
                if let crate::config::keybindings::BindingTrigger::Key(key) = binding.trigger {
                    row.set("key", key.name())?;
                }
                row.set(
                    "mods",
                    if binding.mods.shift {
                        format!("{mods}|SHIFT")
                    } else {
                        mods.clone()
                    },
                )?;
                if let crate::picker::config::BindingTarget::Action(AppAction::Workspace(action)) =
                    binding.action
                {
                    row.set("action", action.to_string())?;
                }
                list.set(i + 1, row)?;
            }
            Ok(list)
        })?,
    )
}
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
fn looks_at(status: &crate::session::Status) -> bool {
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

impl TerminalView {
    /// The rows of the picker of workspaces and sessions: this window's
    /// workspaces, the sessions the daemon holds that no window shows, and
    /// a new one. With them, what they are rows of: an open picker is given
    /// its rows again when that changes, and not for a waiting shell's new
    /// title or directory, which its row shows as they were. Rows given
    /// again leave the selection where it is in the list, whatever row
    /// comes to be there.
    pub(super) fn workspace_picker_rows(&self, page: Option<&crate::session::Place>) -> (Vec<crate::actions::Entry>, String) {
        let options = workspace_picker_options(&self.workspaces, self.workspaces.current_id());
        let mut entries = match options.source {
            crate::picker::config::Source::Workspaces(entries) => entries,
            _ => Vec::new(),
        };
        // Each float after the tiled panes, as a session's row counts them.
        for (entry, workspace) in entries.iter_mut().zip(&self.workspaces) {
            let floats = workspace.floats.ids().iter().filter_map(|id| self.floating.get(*id));
            let floats = floats.map(|float| float.panes.len());
            entry.cells[3] = super::restore::counted(workspace.panes.len(), floats);
        }
        // So far all a workspace's row says is the user's doing, with which
        // is current and which machine its shells are on. What they call
        // themselves and the folders they are in is left out of what the
        // rows are of, as for a session: see `session_rows_key`.
        let mut of: String =
            entries.iter().map(|row| format!("{:?}{:?}", row.label, row.cells)).collect();
        for (entry, workspace) in entries.iter_mut().zip(&self.workspaces) {
            let panes = workspace.panes.iter().filter_map(|id| self.tiled_ref(*id));
            let titles: Vec<String> = panes.clone().map(|pane| pane.title()).collect();
            let places: Vec<String> = panes.filter_map(|pane| pane.pwd()).collect();
            let (name, running) = super::restore::called(&titles, &places);
            entry.cells[0] = row_name(&name, Some(workspace.id) == self.workspaces.current_id(), &workspace.place);
            entry.cells.push(running);
        }
        // A remote's page has the window's workspaces that are on it.
        if let Some(page) = page {
            let mut on_page = self.workspaces.iter().map(|workspace| workspace.place == *page);
            entries.retain(|_| on_page.next().unwrap_or(false));
            of.push_str(&format!("{page:?}"));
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
            of.push_str(&format!("{place:?}{status:?}"));
            if status == Status::Connected
                && let Some(listing) = crate::session::sessions(&place)
            {
                entries.extend(super::restore::session_rows(&listing));
                of.push_str(&super::restore::session_rows_key(&listing));
            }
            starts.extend(place_row(&place, &status, page));
        }
        // After them the picker lists the folders a new workspace can be
        // started in, which the daemon of the page's place finds: see
        // `open_workspace_picker`.
        entries.extend(starts);
        (entries, of)
    }

    /// Open the picker of workspaces and sessions on `page`: a remote's,
    /// or the first. The window holds it, with or without a terminal: it
    /// is about no pane. Its rows are given to it, so it reads no terminal.
    pub(super) fn open_workspace_picker(&mut self, ctx: &egui::Context, page: Option<crate::session::Place>) {
        self.close_window_picker();
        // The first page lists the sessions that wait on every remote, so
        // each one not connected to is tried, once, as it opens. The picker
        // does not wait for them: a remote's sessions are added when it
        // answers, and its row says if it cannot be reached.
        if page.is_none() {
            for remote in crate::session::remotes() {
                let place = crate::session::Place::Remote(remote.name);
                if looks_at(&crate::session::status(&place)) {
                    crate::session::look(&place);
                }
            }
        }
        let (rows, of) = self.workspace_picker_rows(page.as_ref());
        let mut picker = Box::new(crate::picker::Picker::start_replacing(
            std::ptr::null_mut(),
            None,
            false,
            0,
            ctx.clone(),
            entry_picker(rows),
            &self.picker_bindings.prompt_patterns,
            None,
        ));
        // Drawn once its rows or folders are found. What is found before
        // this is drawn by the frame asked for below.
        picker.bind_search_wake(self.proxy.clone(), self.window.id);
        // After those rows, the folders a new one can be started in, which
        // the daemon of the page's place finds: see `show_window_picker`.
        let (place, roots, _) = self.page_folders(page.as_ref());
        let folders = picker.list_folders(place).and_then(|folders| {
            // It has none until a search of them answers: with no roots
            // none are looked for, and with no connection none can be.
            folders.set(&[], true);
            (!roots.is_empty()).then_some((folders, None))
        });
        self.window_picker = Some(WindowPicker::Workspaces { picker, page, rows_of: of, folders });
        ctx.request_repaint();
    }

    /// The place whose folders the page of the picker of workspaces lists,
    /// the folders they are inside, and to how many levels: this machine's
    /// on the first page, a remote's on its own.
    fn page_folders(&self, page: Option<&crate::session::Place>) -> (crate::session::Place, Vec<String>, i32) {
        use crate::session::Place;
        let depth = self.picker_bindings.new_workspace_depth;
        let Some(place) = page else {
            let roots = self.picker_bindings.new_workspace_roots.iter();
            return (Place::Here, roots.map(|root| root.to_string_lossy().into_owned()).collect(), depth);
        };
        let remote = crate::session::remotes().into_iter().find(|remote| place.name() == Some(&remote.name));
        match remote {
            Some(remote) => (place.clone(), remote.new_roots, remote.new_depth.unwrap_or(depth)),
            None => (place.clone(), Vec::new(), depth),
        }
    }

    pub(super) fn close_window_picker(&mut self) {
        if let Some(open) = self.window_picker.take() {
            open.picker().surrender_focus();
            self.context.request_repaint();
        }
    }

    /// A frame of the window's picker, across `content`; one over the
    /// window is placed by `pane`, the active pane's place, when there is
    /// one. Returns the action that was chosen, once: the picker has then
    /// gone, as it has when it was left with nothing chosen.
    pub(super) fn show_window_picker(
        &mut self,
        ctx: &egui::Context,
        content: egui::Rect,
        pane: Option<egui::Rect>,
    ) -> Option<AppAction> {
        self.window_picker.as_ref()?;
        // Text is sized to a terminal's cells, when there is a terminal.
        let typography = self
            .active_pane()
            .and_then(|pane| self.pane_mut(pane))
            .map(|pane| pane.picker_typography(ctx));
        let builtin = self.picker_bindings.builtin_pickers;
        let padding = self.picker_bindings.cursor_scroll_padding;
        let picker = self.window_picker.as_mut()?.picker_mut();
        if let Some(typography) = typography {
            picker.typography = typography;
        }
        picker.builtin_pickers = builtin;
        picker.set_cursor_scroll_padding(padding);
        // One over the window is placed as a pane's is, by the active
        // pane, and is gone with what it answers.
        if let Some(WindowPicker::Over(picker)) = &mut self.window_picker {
            let action = picker.show_scoped(ctx, pane.unwrap_or(content), Some(content), true)?;
            self.close_window_picker();
            // What is done to a row, a workspace's in the palette, is done
            // as what is chosen is: the palette does not stay through it.
            return match action {
                crate::picker::Action::Execute(action) | crate::picker::Action::Stay { action, .. } => Some(action),
                _ => None,
            };
        }
        let Some(WindowPicker::Workspaces { page, .. }) = &self.window_picker else {
            return None;
        };
        let page = page.clone();
        let (rows, of) = self.workspace_picker_rows(page.as_ref());
        let listed = self.page_folders(page.as_ref());
        let Some(WindowPicker::Workspaces { picker, rows_of, folders, .. }) = self.window_picker.as_mut() else {
            return None;
        };
        // The folders it lists are found by the daemon of the page's place,
        // for what is typed. Asked for once there is a connection, and again
        // over a new one. Those found over one that has gone go with it.
        if let Some((rows, search)) = folders {
            if !search.as_ref().is_some_and(|search| search.live()) {
                if search.take().is_some() {
                    rows.set(&[], true);
                }
                let (place, roots, depth) = listed;
                let to = rows.clone();
                let found = move |found: Vec<String>, done| to.set(&found, done);
                *search = crate::session::folders(&place, roots, depth, found);
            }
            if let Some(search) = search {
                search.typed(picker.typed());
            }
        }
        // The daemon says when the sessions change. Rows of what the picker
        // already has rows of are left alone.
        if of != *rows_of {
            *rows_of = of;
            picker.set_entries(ctx, rows);
        }
        let action = picker.show_scoped(ctx, content, None, true)?;
        // Its rows run no Lua.
        if matches!(action, crate::picker::Action::Custom(_)) {
            return None;
        }
        // Escape on a remote's page goes back to the first.
        if matches!(action, crate::picker::Action::Cancel) && page.is_some() {
            self.open_workspace_picker(ctx, None);
            return None;
        }
        // Done to a row with the picker left open. Its rows change as the
        // window and the daemon do, and it says what was done.
        if let crate::picker::Action::Stay { action, said } = action {
            let done = match action {
                AppAction::DetachWorkspaceId(id) => self.detach_workspace(id),
                AppAction::EndWorkspaceId(id) => Ok(self.end_workspace(id)),
                AppAction::EndSession(held) => Ok(self.end_session(&held)),
                _ => Ok(()),
            };
            match done {
                Ok(()) => {
                    if let (Some(said), Some(WindowPicker::Workspaces { picker, .. })) = (said, self.window_picker.as_mut()) {
                        picker.notify(ctx, said);
                    }
                }
                Err(error) => self.show_error("Workspace action failed", error),
            }
            return None;
        }
        self.close_window_picker();
        match action {
            crate::picker::Action::Execute(action) => Some(action),
            _ => None,
        }
    }
    /// Make a workspace and go to it: in `folder`, a folder of a place, and
    /// then of that place and called after the folder; without one, where
    /// the current workspace is, its first shell where the active pane is.
    pub(super) fn create_workspace_in(
        &mut self,
        folder: Option<(crate::session::Place, String)>,
    ) -> Result<(), String> {
        let name = folder.as_ref().and_then(|(_, cwd)| workspace::named_after(cwd, &self.workspaces));
        let options = match folder {
            Some((place, cwd)) => workspace::CreateOptions::in_folder(place, cwd),
            None => workspace::CreateOptions::default(),
        };
        let place = options.place.clone().unwrap_or_else(|| self.current_place());
        let spawn = super::pane::SpawnOptions {
            cwd: options.cwd.clone(),
            there: options.there.clone(),
            place: Some(place.clone()),
            ..Default::default()
        };
        let spawn = self.beside_active(spawn);
        let mode = options.layout.unwrap_or(self.picker_bindings.default_layout);
        // It is here, and gone to, when its daemon says it is there.
        let asked = super::restore::Asked { select: true };
        self.ask_for_workspace(&place, &spawn, mode, name, asked)
    }
    /// Ask what to call a workspace, starting from what it is called now.
    /// Nothing typed takes its name away.
    pub(super) fn rename_workspace_prompt(&mut self, id: u64, ctx: &egui::Context) {
        use crate::picker::config::{PickerEntry, PromptAction, PromptOptions, Scope};
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else {
            return;
        };
        let options = PromptOptions {
            scope: Scope::Workspace,
            position: Default::default(),
            action: PromptAction::App(std::rc::Rc::new(move |name| {
                AppAction::RenameWorkspace { id, name }
            })),
            params: workspace
                .name
                .iter()
                .map(|name| ("query".to_owned(), name.clone()))
                .collect(),
            prompt: Some(format!("Name for workspace {}:", workspace.index)),
            placeholder: Some("nothing, for no name".into()),
        };
        let bindings = self.picker_bindings.clone();
        if let Some(pane) = self.active_pane().and_then(|p| self.pane_mut(p)) {
            pane.open_picker(ctx, PickerEntry::Prompt(options), None, &bindings);
        }
    }
    /// Call workspace `id` `name`, or nothing. Its daemon is asked to, and
    /// it is called so here when the daemon says: see `follow`.
    pub(super) fn rename_workspace(&mut self, id: u64, name: &str) {
        let name = workspace::named(name);
        let Some(workspace) = self.workspaces.iter().find(|w| w.id == id) else { return };
        if let Some(session) = workspace.session.as_ref() {
            let change = nterm_session::layout::Change::SetName { name };
            crate::session::change_layout(&workspace.place, self.asks_as, session.clone(), change);
        }
        self.context.request_repaint();
    }
    /// The workspace the window shows, if it has one.
    pub(super) fn current(&self) -> Option<&Workspace> {
        self.workspaces.current()
    }
    pub(super) fn focused_id(&self) -> Option<u64> {
        self.current()?.focused
    }
    pub(super) fn tiled_ref(&self, id: u64) -> Option<&super::TerminalPane> {
        self.tiled.iter().find(|(i, _)| *i == id).map(|(_, p)| p)
    }
    pub(super) fn tiled_mut(&mut self, id: u64) -> Option<&mut super::TerminalPane> {
        self.tiled
            .iter_mut()
            .find(|(i, _)| *i == id)
            .map(|(_, p)| p)
    }
    /// Go to workspace `id`: the one way the current workspace is
    /// changed for another of the window's. The window's picker goes as
    /// it does.
    pub(super) fn select_workspace(&mut self, id: u64) -> Result<(), String> {
        if !self.workspaces.iter().any(|w| w.id == id) {
            return Err("workspace does not exist".into());
        }
        if self.workspaces.select(id) {
            self.close_window_picker();
        }
        Ok(())
    }
    /// The current workspace's floats: none, with no workspace.
    pub(super) fn floats(&self) -> &floating::Floats {
        self.current().map_or(&floating::NO_FLOATS, |w| &w.floats)
    }
    /// The rows of a command palette about to open: every action, the
    /// current workspace's floats and every workspace. Labels capture
    /// float titles at this moment. With no workspace, only what needs
    /// none.
    pub(super) fn palette_rows(&self) -> Vec<crate::actions::Entry> {
        let copying = self.active_pane_opt().is_some_and(|pane| pane.copying());
        let mut entries = crate::actions::catalog(&self.picker_bindings, copying);
        let floats = self.floats();
        entries.extend(
            floats
                .ids()
                .iter()
                .filter_map(|id| Some((self.floating.get(*id)?, self.float_pane(*id)?)))
                .map(|(p, pane)| crate::actions::floating_pane_entry(p.id, &pane.title(), floats.visible() == Some(p.id))),
        );
        entries.extend(self.workspaces.iter().map(|w| crate::actions::Entry {
            id: format!("workspace.{}", w.id),
            label: format!("Workspace {}", w.index),
            shortcut: None,
            cells: Vec::new(),
            action: AppAction::SelectWorkspaceId(w.id),
        }));
        if self.workspaces.is_empty() {
            entries.retain(|entry| entry.action.without_workspace());
        }
        entries
    }
    pub(super) fn visible_float(&self) -> Option<&floating::Entry<workspace::Group>> {
        self.floating.get(self.floats().visible()?)
    }
    /// The pane a float has focus on: the one that is the float wherever a
    /// float is treated as one terminal.
    pub(super) fn float_pane_id(&self, float: u64) -> Option<u64> {
        let group = &self.floating.get(float)?.value;
        group.focused.or_else(|| group.panes.first().copied())
    }
    pub(super) fn float_pane(&self, float: u64) -> Option<&super::TerminalPane> {
        self.tiled_ref(self.float_pane_id(float)?)
    }
    pub(super) fn visible_float_pane(&self) -> Option<&super::TerminalPane> {
        self.float_pane(self.floats().visible()?)
    }
    /// Keeps a terminal as a pane of this window and returns its new id.
    /// Which group shows it is for the caller to say.
    pub(super) fn add_terminal(&mut self, pane: super::TerminalPane) -> u64 {
        let id = self.next_pane;
        self.next_pane += 1;
        self.tiled.push((id, pane));
        id
    }
    /// Takes a terminal out of this window. Its group is for the caller to
    /// take it out of.
    pub(super) fn take_terminal(&mut self, id: u64) -> Option<super::TerminalPane> {
        let at = self.tiled.iter().position(|(i, _)| *i == id)?;
        Some(self.tiled.remove(at).1)
    }
    /// The group the pane keys act on: the shown float's, or else the
    /// workspace's tiled panes. None with no workspace.
    pub(super) fn active_group(&self) -> Option<&workspace::Group> {
        match self.visible_float() {
            Some(float) => Some(&float.value),
            None => self.current().map(|w| &w.group),
        }
    }
    /// Where this window shows a workspace drawn as `appearance` says, or
    /// as workspaces are when it says nothing: where it last drew one,
    /// with that workspace's own padding and gaps. A workspace that is
    /// asked for is said to be shown there, whichever is drawn now. None
    /// until the window has been drawn.
    pub(super) fn space_of(&self, appearance: Option<&workspace::Appearance>) -> Option<nterm_session::layout::Space> {
        use nterm_session::arrange::Rect;
        let workspace::Drawn { content, float, scale } = self.drawn?;
        let style = appearance.unwrap_or(&self.picker_bindings.workspace_appearance);
        let cells = self.app.cells(scale, style.padding)?;
        let rect = |of: egui::Rect| Rect { left: of.left(), top: of.top(), right: of.right(), bottom: of.bottom() };
        Some(nterm_session::layout::Space {
            cells,
            bounds: rect(content),
            outer_gap: style.outer_gap,
            inner_gap: style.inner_gap,
            float: rect(float),
        })
    }
    /// The window draws a workspace's tiled panes in `content` and a float
    /// in `float`, at `scale` pixels to a point, and its daemons are told:
    /// see `tell_spaces`.
    pub(super) fn say_space(&mut self, content: egui::Rect, float: egui::Rect, scale: f32) {
        self.drawn = Some(workspace::Drawn { content, float, scale });
        self.tell_spaces();
        self.check_cells();
    }
    /// A daemon sizes a pane by what this window says a cell is, and the
    /// pane's terminal draws cells of the size its own font has. The two
    /// are the same but for a moment as a font changes. While they are
    /// not, a pane is drawn in a space a cell too small or too large,
    /// and nothing else would say why: it is written to the window's log,
    /// once for each way they differ.
    fn check_cells(&mut self) {
        let mut differs = None;
        for workspace in &self.workspaces {
            let Some(space) = self.space_of(workspace.appearance.as_ref()) else { continue };
            let told = (space.cells.cell_width, space.cells.cell_height);
            let panes = workspace.panes.iter().filter_map(|id| self.tiled.iter().find(|(of, _)| of == id));
            let own = panes.map(|(_, pane)| pane.cells()).find(|own| own.0 != 0 && *own != told);
            if let Some(own) = own {
                differs = Some([own.0, own.1, told.0, told.1]);
                break;
            }
        }
        if differs != self.cells_differ {
            match differs {
                Some([width, height, told_width, told_height]) => crate::session::window_log(format_args!(
                    "window {}: a pane's cells are {width}x{height}, and its daemon was told {told_width}x{told_height}",
                    self.asks_as
                )),
                None => crate::session::window_log(format_args!(
                    "window {}: its panes' cells are what its daemons were told again",
                    self.asks_as
                )),
            }
            self.cells_differ = differs;
        }
    }
    /// Tell the daemon that keeps each workspace where this window shows
    /// it: the one drawn now and those behind it, which are shown there
    /// when they are gone to. The daemon then starts a pane it adds at the
    /// size the pane has here, with nothing more asked of it. Said when
    /// it changes, and to a daemon that has not been told of the session.
    ///
    /// TODO: as the window's edge is dragged this is said for every
    /// workspace at every frame, and its daemon resizes every shell of
    /// each. Measured on this machine that was nothing to notice (six
    /// shells, five steps, a quarter of a second). Over ssh, or with many
    /// workspaces, it may be: then say only the last of a run of frames.
    fn tell_spaces(&mut self) {
        for at in 0..self.workspaces.len() {
            let workspace = &self.workspaces[at];
            let Some(session) = workspace.session.clone() else { continue };
            let Some(space) = self.space_of(workspace.appearance.as_ref()) else { continue };
            let Some(daemon) = crate::session::daemon_number(&workspace.place) else { continue };
            let now = workspace::Told { daemon, session, space };
            if workspace.told.as_ref() == Some(&now) {
                continue;
            }
            // Over the connection of the daemon it is: one that takes
            // its place meanwhile is told when this is next gone through.
            if crate::session::show_space(&workspace.place, self.asks_as, now.session.clone(), space) == Some(daemon) {
                self.workspaces[at].told = Some(now);
            }
        }
    }
    /// How the panes of a float are laid out inside it. The float's frame is
    /// around them all, so they keep a gap from it and cast no shadows.
    pub(super) fn float_group_style(style: &workspace::Appearance) -> workspace::Appearance {
        let mut style = style.clone();
        style.outer_gap = style.inner_gap;
        style.shadow_size = 0.0;
        style
    }
    /// Where each pane of the shown float goes, in the float's `rect`. One
    /// pane is the whole float.
    pub(super) fn float_rects(
        &self,
        rect: egui::Rect,
        style: &workspace::Appearance,
    ) -> Vec<(u64, egui::Rect)> {
        match self.visible_float() {
            Some(float) => Self::group_rects(float, rect, style),
            None => Vec::new(),
        }
    }
    /// Where each pane of a float's `group` goes, in the float's `rect`.
    pub(super) fn group_rects(
        group: &workspace::Group,
        rect: egui::Rect,
        style: &workspace::Appearance,
    ) -> Vec<(u64, egui::Rect)> {
        if let [only] = group.panes[..] {
            return vec![(only, rect)];
        }
        group.rectangles(rect, &Self::float_group_style(style))
    }
    /// A new pane in the group pane `from` is in, a float's or a workspace's
    /// tiled panes, wherever that is shown or not. It starts where `from`
    /// is unless `spawn` says. The pane is here once its daemon says its
    /// shell runs.
    pub(super) fn create_pane_beside(
        &mut self,
        from: u64,
        mut spawn: super::pane::SpawnOptions,
        focus: bool,
    ) -> Result<(), String> {
        spawn.validate()?;
        // In the place of the workspace `from` is in, tiled or in a float.
        let owner = self.workspaces.iter().find(|w| {
            let in_float = |float: &u64| {
                self.floating.get(*float).is_some_and(|entry| entry.panes.contains(&from))
            };
            w.panes.contains(&from) || w.floats.ids().iter().any(in_float)
        });
        let owner_id = owner.map(|w| w.id);
        let place = owner.map_or_else(|| self.current_place(), |w| w.place.clone());
        spawn.place = Some(place.clone());
        let spawn = super::pane::beside(self.tiled_ref(from), spawn, &place);
        let float = self
            .floating
            .entries
            .iter()
            .find(|float| float.panes.contains(&from))
            .map(|float| float.id);
        if float.is_none() && !self.workspaces.iter().any(|w| w.panes.contains(&from)) {
            return Err("the pane that asked has gone".into());
        }
        let workspace = owner_id.expect("the workspace just found");
        self.place_pane(spawn, workspace, float, None, focus)
    }
    /// Do `act` to a group of panes: the tiled panes of workspace
    /// `workspace`, or those of its float `float`. The daemon that keeps
    /// the workspace is asked to, and the group is so here once it says:
    /// see `apply_layout_changes`. Says whether it would change anything,
    /// and nothing when there is no such group.
    pub(super) fn change_group_of(&mut self, workspace: u64, float: Option<u64>, act: Act<u64>) -> Option<bool> {
        let mut after = match float {
            Some(float) => self.floating.get(float)?.value.clone(),
            None => self.workspaces.iter().find(|w| w.id == workspace)?.group.clone(),
        };
        // What changes nothing is not asked for: tried on the group as it
        // is here, laid out where its daemon has been told it is shown.
        let owner = self.workspaces.iter().find(|w| w.id == workspace)?;
        let within = match self.space_of(owner.appearance.as_ref()) {
            Some(space) => space.within(float.is_some(), after.panes.len()),
            // Not drawn yet: nothing is beside anything.
            None => nterm_session::arrange::Within { left: 0.0, top: 0.0, width: 0.0, height: 0.0, outer_gap: 0.0, inner_gap: 0.0 },
        };
        let changed = after.act(&act, &within);
        if changed {
            self.ask_for_act(workspace, float, &act);
        }
        Some(changed)
    }
    /// The same, of the group the keys act in.
    pub(super) fn change_group(&mut self, act: Act<u64>) -> bool {
        let Some(current) = self.workspaces.current_id() else { return false };
        let float = self.floats().visible().filter(|float| self.floating.get(*float).is_some());
        match self.change_group_of(current, float, act.clone()) {
            Some(changed) => changed,
            // No float after all: the tiled panes, which there always are.
            None => self.change_group_of(current, None, act).unwrap_or(false),
        }
    }
    /// Ask the daemon that keeps workspace `workspace` to do `act` to a
    /// group of it: its float `float`, or its tiled panes. False when it
    /// is not asked: no daemon keeps the workspace, or the connection to
    /// the one that does is lost.
    fn ask_for_act(&mut self, workspace: u64, float: Option<u64>, act: &Act<u64>) -> bool {
        let Some(owner) = self.workspaces.iter().find(|w| w.id == workspace) else { return false };
        let Some(session) = owner.session.as_ref() else {
            return false;
        };
        let number = |id: u64| self.tiled_ref(id).and_then(|pane| pane.session_pane());
        // Every pane of the group is one the daemon knows.
        let group = match float {
            Some(float) => self.floating.get(float).map(|entry| &entry.value),
            None => Some(&owner.group),
        };
        let Some(known) = group.and_then(|group| group.panes.iter().map(|id| number(*id)).collect::<Option<Vec<u32>>>())
        else {
            return false;
        };
        // A float is known to the daemon by any pane of it.
        let float = match float {
            Some(_) => match known.first() {
                Some(first) => Some(*first),
                None => return false,
            },
            None => None,
        };
        let Some(act) = act.of(number) else { return false };
        let change = nterm_session::layout::Change::Act { float, act };
        crate::session::change_layout(&owner.place, self.asks_as, session.clone(), change).is_some()
    }
    /// Have a pane made with `spawn` in a group of workspace `workspace`:
    /// its float `float`, or its tiled panes. After pane `after`, or last,
    /// with focus if `focus` or nothing in the group has it. The daemon
    /// that keeps the workspace is asked for it, and starts its shell.
    /// Nothing is kept of what was asked: the pane is here, in its group,
    /// when the daemon says so, and what it refuses it says. See
    /// `apply_layout_changes`. A workspace is made with its first pane:
    /// see `ask_for_workspace`.
    pub(super) fn place_pane(
        &mut self,
        spawn: super::pane::SpawnOptions,
        workspace: u64,
        float: Option<u64>,
        after: Option<u64>,
        focus: bool,
    ) -> Result<(), String> {
        if self.ask_for_pane(&spawn, workspace, float, after, focus) {
            return Ok(());
        }
        if !self.workspaces.iter().any(|w| w.id == workspace) {
            return Err("workspace does not exist".into());
        }
        Err(NOT_ASKED.into())
    }
    /// Ask the daemon of `place` to make a workspace around one new pane,
    /// made with `spawn`: arranged by `mode`, and called and drawn as
    /// said. `asked` is what it is for, which the daemon says back: the
    /// workspace is here when the daemon says it is there.
    pub(super) fn ask_for_workspace(
        &mut self,
        place: &crate::session::Place,
        spawn: &super::pane::SpawnOptions,
        mode: workspace::Layout,
        name: Option<String>,
        asked: super::restore::Asked,
    ) -> Result<(), String> {
        const UNREACHED: &str = "the session daemon cannot be reached";
        // The daemon starts the pane as it makes the workspace, at the
        // size it has where this window shows a workspace drawn as the
        // configuration says: a new one is drawn so.
        let space = self.space_of(None).ok_or("the window has not been drawn yet")?;
        let asks = crate::session::spawn_request(place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
        let spec = asks.ok_or(UNREACHED)?;
        let change = nterm_session::layout::Change::Make {
            command: spec.command,
            args: Vec::new(),
            note: Some(asked.note()),
            cwd: spec.cwd,
            beside: spawn.beside,
            mode,
            name,
            appearance: None,
            // Where it is shown, so that its pane has its size here.
            space,
        };
        let session = super::restore::new_id();
        let ticket = crate::session::change_layout(place, self.asks_as, session, change).ok_or(UNREACHED)?;
        // A window with nothing to show waits for this, and says so.
        self.asked.push(ticket);
        Ok(())
    }
    /// Ask the daemon that keeps the current workspace for a float of one
    /// new pane, made with `spawn`. The float is here once the daemon
    /// says. False when no daemon keeps the workspace, or its daemon is
    /// not reached.
    pub(super) fn ask_for_new_float(&mut self, spawn: &super::pane::SpawnOptions) -> bool {
        let Some(owner) = self.current() else { return false };
        let Some(session) = owner.session.as_ref().map(|session| session.clone()) else {
            return false;
        };
        let place = owner.place.clone();
        let asks = crate::session::spawn_request(&place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
        let Some(spec) = asks else { return false };
        let change = nterm_session::layout::Change::AddFloat {
            command: Some(spec.command),
            args: Vec::new(),
            cwd: spec.cwd,
            beside: spawn.beside,
        };
        if crate::session::change_layout(&place, self.asks_as, session, change).is_none() {
            return false;
        }
        true
    }
    fn ask_for_pane(
        &mut self,
        spawn: &super::pane::SpawnOptions,
        workspace: u64,
        float: Option<u64>,
        after: Option<u64>,
        focus: bool,
    ) -> bool {
        let Some(owner) = self.workspaces.iter().find(|w| w.id == workspace) else { return false };
        let Some(session) = owner.session.as_ref() else {
            return false;
        };
        let number = |id: u64| self.tiled_ref(id).and_then(|pane| pane.session_pane());
        let asks = crate::session::spawn_request(&owner.place, spawn.command.clone(), spawn.cwd.clone(), spawn.there.clone());
        let Some(spec) = asks else { return false };
        // A float is known to the daemon by any pane of it.
        let float = match float {
            None => None,
            Some(float) => {
                let first = self.floating.get(float).and_then(|entry| entry.panes.first().copied());
                let Some(known) = first.and_then(number) else { return false };
                Some(known)
            }
        };
        let after = after.and_then(number);
        let change = nterm_session::layout::Change::AddPane {
            command: spec.command,
            args: Vec::new(),
            cwd: spec.cwd,
            beside: spawn.beside,
            float,
            after,
            focus,
        };
        if crate::session::change_layout(&owner.place, self.asks_as, session.clone(), change).is_none() {
            return false;
        }
        true
    }
    /// Ask the daemon that keeps the workspace of pane `id` to close that
    /// pane: it goes from the workspace there and its shell is ended, and
    /// it goes from here when the daemon says. False when it is not
    /// asked: no daemon keeps the workspace, the connection to the one
    /// that does is lost, or it was asked and would not. It is asked
    /// once: a pane whose shell has ended is closed again every frame
    /// until it has gone.
    fn ask_to_close(&mut self, id: u64) -> bool {
        if self.unclosed.contains(&id) {
            return false;
        }
        if self.closing.values().any(|asked| *asked == id) {
            return true;
        }
        match self.ask_about(id, |pane| nterm_session::layout::Change::Close { pane }) {
            Some((request, _)) => {
                self.closing.insert(request, id);
                true
            }
            None => false,
        }
    }
    /// Whether a daemon keeps the workspace of pane `id`, and is there
    /// to say so: it then takes out a pane whose shell has ended, and the
    /// pane goes from here when it says.
    fn daemon_closes(&self, id: u64) -> bool {
        if self.tiled_ref(id).and_then(|pane| pane.session_pane()).is_none() {
            return false;
        }
        let owner = self.workspaces.iter().find(|w| {
            let in_float = |float: &u64| {
                self.floating.get(*float).is_some_and(|entry| entry.panes.contains(&id))
            };
            w.panes.contains(&id) || w.floats.ids().iter().any(in_float)
        });
        let Some(owner) = owner else { return false };
        owner.session.is_some() && matches!(crate::session::status(&owner.place), crate::session::Status::Connected)
    }
    /// Close every pane here whose connection to its daemon has been
    /// lost, wherever it is: in a group, shown or in a workspace not yet
    /// looked at; waiting to be put in one; or the first of a workspace
    /// that waits to be made. None of them has anything more to show, and
    /// the connection its place has next knows none of them.
    fn close_lost(&mut self) {
        let lost: Vec<u64> = self.tiled.iter().filter(|(_, pane)| pane.lost()).map(|(id, _)| *id).collect();
        if lost.is_empty() {
            return;
        }
        for id in lost {
            // From its group, as when its daemon keeps its workspace no
            // more; one in no group only goes.
            self.close_refused(id);
            if let Some(pane) = self.take_terminal(id) {
                self.closed_panes.push(pane);
            }
        }
        self.prune_workspaces();
        self.context.request_repaint();
    }
    /// Close pane `id` here, its daemon not being there to: the
    /// connection to it was lost. What a daemon that answers would not
    /// close is left to what that daemon says of the workspace.
    pub(super) fn close_refused(&mut self, id: u64) {
        self.unclosed.insert(id);
        let float = self.floating.entries.iter().find(|float| float.panes.contains(&id)).map(|float| float.id);
        match float {
            Some(float) => self.close_float_pane(float, id),
            None => {
                let _ = self.close_tiled(id);
            }
        }
        self.unclosed.remove(&id);
    }
    /// Ask the daemon that keeps the workspace of pane `id` for the change
    /// `change` gives for the pane's number there. The request and the
    /// daemon's place, or `None` when it is not asked: no daemon keeps
    /// the workspace, or the connection to the one that does is lost.
    fn ask_about(
        &mut self,
        id: u64,
        change: impl FnOnce(u32) -> nterm_session::layout::Change,
    ) -> Option<(crate::session::Ticket, crate::session::Place)> {
        let owner = self.workspaces.iter().find(|w| {
            let in_float = |float: &u64| {
                self.floating.get(*float).is_some_and(|entry| entry.panes.contains(&id))
            };
            w.panes.contains(&id) || w.floats.ids().iter().any(in_float)
        });
        let session = owner.and_then(|w| w.session.as_ref());
        let pane = self.tiled_ref(id).and_then(|pane| pane.session_pane());
        let (Some(owner), Some(session), Some(pane)) = (owner, session, pane) else {
            return None;
        };
        let request = crate::session::change_layout(&owner.place, self.asks_as, session.clone(), change(pane))?;
        Some((request, owner.place.clone()))
    }
    /// Change which of the current workspace's floats shows, or where they
    /// are shown. `edit` is given the floats as they are and leaves them
    /// as they should be. As `change_group`: its daemon is asked when it
    /// keeps the workspace, and the floats are so here once it says.
    pub(super) fn change_floats(&mut self, edit: impl FnOnce(&mut floating::Floats)) {
        use nterm_session::layout::Change;
        let before = self.floats().clone();
        let mut after = before.clone();
        edit(&mut after);
        // Floats that come and go are not only shown or put away.
        if before.ids() != after.ids() || after.visible() == before.visible() {
            return;
        }
        // A float is known to the daemon by any pane of it; one it does
        // not know is not its to show.
        let float = match after.visible() {
            Some(float) => {
                let pane = self.floating.get(float).and_then(|float| float.panes.first().copied());
                let Some(known) = pane.and_then(|pane| self.tiled_ref(pane)?.session_pane()) else { return };
                Some(known)
            }
            None => None,
        };
        let Some(owner) = self.current() else { return };
        if let Some(session) = owner.session.as_ref() {
            crate::session::change_layout(&owner.place, self.asks_as, session.clone(), Change::ShowFloat { float });
        }
    }
    /// Give pane `id` focus in the group the keys act in.
    fn give_focus(&mut self, id: u64) {
        if self.active_group().and_then(|group| group.focused) != Some(id) {
            self.change_group(Act::Focus { pane: id });
        }
    }
    /// A new float around a pane this window already has. Which workspace
    /// it belongs to is for the caller to say.
    pub(super) fn float_around(&mut self, pane: u64) -> u64 {
        let mut group = workspace::Group::default();
        group.panes.push(pane);
        group.focused = Some(pane);
        self.floating.insert(group)
    }
    /// Closes floats in any workspace. Their terminals are released next
    /// frame, after this frame's paint callbacks.
    pub(super) fn close_floats(&mut self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            // By the daemon that keeps the float's workspace, if it knows
            // every pane of it. The float that shows next is the one that
            // would here: the one that last did.
            let panes = self.floating.get(id).map(|float| float.panes.clone()).unwrap_or_default();
            let known = |pane: &u64| self.tiled_ref(*pane).is_some_and(|pane| pane.session_pane().is_some());
            if !panes.is_empty() && panes.iter().all(known) {
                let next = self.workspaces.iter().find(|w| w.floats.contains(id)).and_then(|w| {
                    let mut floats = w.floats.clone();
                    let shown = floats.visible() == Some(id);
                    floats.remove(id);
                    floats.visible().filter(|_| shown).map(|next| (w.id, next))
                });
                let asked: Vec<bool> = panes.iter().map(|pane| self.ask_to_close(*pane)).collect();
                if asked.iter().all(|asked| *asked) {
                    if let Some((_, next)) = next.filter(|(workspace, _)| Some(*workspace) == self.workspaces.current_id()) {
                        self.change_floats(|floats| floats.show(next));
                    }
                    continue;
                }
            }
            self.drop_floats([id]);
        }
    }
    /// Take floats out of this window, with their terminals, and ask no
    /// daemon for anything: for floats no daemon keeps, or keeps no more.
    pub(super) fn drop_floats(&mut self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            for w in &mut self.workspaces {
                w.floats.remove(id);
            }
            for pane in self.floating.remove(id).map(|group| group.panes).unwrap_or_default() {
                if let Some(pane) = self.take_terminal(pane) {
                    self.closed_panes.push(pane);
                }
            }
        }
    }
    /// Closes one pane of a float, and the float with its last.
    pub(super) fn close_float_pane(&mut self, float: u64, pane: u64) {
        let Some(entry) = self.floating.get_mut(float) else {
            return;
        };
        if entry.panes.len() <= 1 {
            return self.close_floats([float]);
        }
        if self.ask_to_close(pane) {
            return;
        }
        let Some(entry) = self.floating.get_mut(float) else {
            return;
        };
        entry.value.remove(pane);
        if let Some(pane) = self.take_terminal(pane) {
            self.closed_panes.push(pane);
        }
    }
    /// Workspaces whose last tiled pane has gone go too. One whose daemon
    /// has floats of still is not such a one: the daemon makes a float's
    /// panes the tiled ones as the last tiled pane goes, and says so, and
    /// this window does not decide it too. Floats left in a workspace
    /// that goes here are no daemon's to close, and only go. The last
    /// one goes as any does: the window has no workspace then.
    pub(super) fn prune_workspaces(&mut self) {
        let removed = self.workspaces.prune();
        for workspace in &removed {
            // A float pane its daemon knows still should not come to
            // this: say so.
            let floats = workspace.floats.ids().iter().filter_map(|float| self.floating.get(*float));
            let panes = floats.flat_map(|float| float.panes.iter().filter_map(|pane| self.tiled_ref(*pane)));
            let numbers: Vec<u32> = panes.filter_map(|pane| pane.session_pane()).collect();
            if !numbers.is_empty() {
                crate::session::window_log(format_args!(
                    "window {}: workspace {} of session {} has no tiled pane here and goes; its daemon keeps float panes {numbers:?} as shown by this window",
                    self.asks_as,
                    workspace.id,
                    workspace.session.as_deref().unwrap_or("none")
                ));
            }
        }
        self.drop_floats(removed.iter().flat_map(|w| w.floats.ids().to_vec()).collect::<Vec<_>>());
    }
    /// Moves a tiled pane's terminal into its workspace's floats and shows it.
    /// Returns the workspace and the new float ID, which there is none of
    /// yet when the daemon that keeps the workspace was asked.
    pub(super) fn float_tiled(&mut self, id: u64) -> Result<(u64, Option<u64>), String> {
        let w = self
            .workspaces
            .iter()
            .find(|w| w.panes.contains(&id))
            .ok_or("pane does not exist")?;
        if w.panes.len() == 1 {
            return Err("a workspace needs at least one tiled pane".into());
        }
        let workspace = w.id;
        if self.ask_about(id, |pane| nterm_session::layout::Change::Float { pane }).is_some() {
            return Ok((workspace, None));
        }
        Err(NOT_ASKED.into())
    }
    /// Moves the pane a float has focus on into its workspace's tiled panes,
    /// after the focused pane, and focuses it. Returns the pane's ID.
    pub(super) fn tile_float(&mut self, id: u64) -> Result<u64, String> {
        if !self.workspaces.iter().any(|w| w.floats.contains(id)) {
            return Err("floating pane does not exist".into());
        }
        if let Some(pane) = self.float_pane_id(id) {
            if self.ask_about(pane, |pane| nterm_session::layout::Change::Tile { pane }).is_some() {
                return Ok(pane);
            }
        }
        Err(NOT_ASKED.into())
    }
    pub(super) fn close_tiled(&mut self, id: u64) -> Result<(), String> {
        if !self.workspaces.iter().any(|w| w.panes.contains(&id)) {
            return Err("pane does not exist".into());
        }
        if self.ask_to_close(id) {
            return Ok(());
        }
        for w in &mut self.workspaces {
            w.remove(id);
        }
        self.prune_workspaces();
        if let Some(i) = self.tiled.iter().position(|(i, _)| *i == id) {
            let (_, p) = self.tiled.remove(i);
            self.closed_panes.push(p);
        }
        self.context.request_repaint();
        Ok(())
    }
    pub(super) fn host_request(
        &mut self,
        request: HostRequest,
        gl: &glow::Context,
    ) -> Result<serde_json::Value, String> {
        match request {
            HostRequest::Floating(r) => self.floating_request(r, gl),
            HostRequest::Workspace(r) => self.workspace_request(r, gl),
        }
    }
    pub(super) fn workspace_request(
        &mut self,
        request: Request,
        gl: &glow::Context,
    ) -> Result<serde_json::Value, String> {
        use serde_json::{Value, json};
        match request {
            Request::Ensure(o) => {
                if let Some(w) = self.workspaces.iter().find(|w| o.index == Some(w.index)) {
                    return Ok(json!(w));
                }
                self.workspace_request(Request::Create(o), gl)
            }
            Request::Create(o) => {
                if o.index == Some(0) {
                    return Err("workspace index must be positive".into());
                }
                // A new one is after the others: an index is only
                // checked to be the one it will have.
                let index = o.index.unwrap_or(self.workspaces.len() + 1);
                if self.workspaces.iter().any(|w| w.index == index) {
                    return Err("workspace index already exists".into());
                }
                // Indexes stay contiguous, so only the next one can be new.
                if index > self.workspaces.len() + 1 {
                    return Err(format!(
                        "workspace index {index} would leave a gap; the next index is {}",
                        self.workspaces.len() + 1
                    ));
                }
                // Spawn before publishing the workspace so failures leave the
                // workspace collection and focus untouched.
                let place = o.place.clone().unwrap_or_else(|| self.current_place());
                let spawn = super::pane::SpawnOptions {
                    cwd: o.cwd.clone(),
                    there: o.there.clone(),
                    place: Some(place.clone()),
                    ..Default::default()
                };
                let spawn = self.beside_active(spawn);
                let mode = o.layout.unwrap_or(self.picker_bindings.default_layout);
                // It is here when its daemon says it is there: there is
                // nothing of it to give back yet.
                let asked = super::restore::Asked { select: false };
                self.ask_for_workspace(&place, &spawn, mode, None, asked)?;
                Ok(Value::Null)
            }
            Request::List => Ok(json!(self.workspaces)),
            Request::Get(id) => Ok(json!(
                // None, with no workspace to be the current one.
                id.or(self.workspaces.current_id()).and_then(|id| self.workspaces.iter().find(|w| w.id == id))
            )),
            Request::Select(id) => {
                self.select_workspace(id)?;
                Ok(Value::Null)
            }
            Request::Remove(id) => {
                let w = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == id)
                    .ok_or("workspace does not exist")?;
                if !w.panes.is_empty() {
                    return Err("move or close panes before removing a workspace".into());
                }
                // Floats close with their workspace: their daemon is
                // asked to end them, and they go from here with it.
                let floats = w.floats.ids().to_vec();
                self.close_floats(floats.clone());
                self.drop_floats(floats);
                self.workspaces.remove(id);
                Ok(Value::Null)
            }
            Request::SetLayout(id, layout) => {
                self.change_group_of(id, None, Act::SetMode { mode: layout })
                    .ok_or("workspace does not exist")?;
                Ok(Value::Null)
            }
            Request::CreatePane(options) => {
                let mut spawn = options.spawn();
                spawn.validate()?;
                let target = options.workspace.or(self.workspaces.current_id()).ok_or(NO_WORKSPACE)?;
                if !self.workspaces.iter().any(|w| w.id == target) {
                    return Err("workspace does not exist".into());
                }
                spawn.place = Some(self.place_of(target));
                let spawn = self.beside_active(spawn);
                // It is here when its daemon says its shell runs.
                self.place_pane(spawn, target, None, None, true)?;
                Ok(Value::Null)
            }
            Request::ClosePane(id) => {
                self.close_tiled(id)?;
                Ok(Value::Null)
            }
            Request::FocusPane(id) => {
                let target = self
                    .workspaces
                    .iter()
                    .find(|w| w.panes.contains(&id))
                    .ok_or("pane does not exist")?
                    .id;
                self.select_workspace(target)?;
                if self.focused_id() != Some(id) {
                    self.change_group_of(target, None, Act::Focus { pane: id });
                }
                Ok(Value::Null)
            }
            Request::FocusDirection(direction) | Request::MovePaneDirection(direction) => {
                use super::workspace::Direction::*;
                use WorkspaceAction::*;
                let moving = matches!(request, Request::MovePaneDirection(_));
                let action = match (direction, moving) {
                    (Left, false) => FocusLeft,
                    (Right, false) => FocusRight,
                    (Up, false) => FocusUp,
                    (Down, false) => FocusDown,
                    (Left, true) => MoveLeft,
                    (Right, true) => MoveRight,
                    (Up, true) => MoveUp,
                    (Down, true) => MoveDown,
                };
                self.navigate(action);
                Ok(Value::Null)
            }
            Request::ListPanes => Ok(json!(
                self.workspaces
                    .iter()
                    .flat_map(|w| w.panes.iter().map(
                        move |id| json!({"id":id,"workspace":w.id,"focused":w.focused==Some(*id)})
                    ))
                    .collect::<Vec<_>>()
            )),
            Request::Appearance(a) => {
                a.validate()?;
                std::rc::Rc::make_mut(&mut self.picker_bindings).workspace_appearance = a;
                Ok(Value::Null)
            }
            Request::SetAppearance(id, a) => {
                a.validate()?;
                // As a name: see `rename_workspace`.
                let workspace = self.workspaces.iter().find(|w| w.id == id).ok_or("workspace does not exist")?;
                let session = workspace.session.as_ref().ok_or(NOT_ASKED)?;
                let change = nterm_session::layout::Change::SetAppearance { appearance: serde_json::to_value(&a).ok() };
                crate::session::change_layout(&workspace.place, self.asks_as, session.clone(), change).ok_or(NOT_ASKED)?;
                Ok(Value::Null)
            }
        }
    }
    pub(super) fn workspace_action(
        &mut self,
        action: WorkspaceAction,
        ctx: &egui::Context,
        gl: &glow::Context,
    ) {
        use WorkspaceAction::*;
        // They are done to a workspace or in one: with none there is
        // nothing to do, and nothing to say.
        let Some(current) = self.workspaces.current_id() else { return };
        let result = (|| -> Result<(), String> {
            match action {
                SelectWorkspace(index) => {
                    let id = self
                        .workspaces
                        .iter()
                        .find(|w| w.index == index)
                        .map(|w| w.id)
                        .ok_or("workspace index does not exist")?;
                    self.select_workspace(id)?;
                }
                CreateWorkspace => {
                    // Where the current one is. One in a folder is started
                    // from the picker of workspaces.
                    self.create_workspace_in(None)?;
                }
                WorkspacePicker => self.open_workspace_picker(ctx, None),
                RemoveWorkspace => {
                    self.workspace_request(Request::Remove(current), gl)?;
                }
                RenameWorkspace => self.rename_workspace_prompt(current, ctx),
                DetachWorkspace => self.detach_workspace(current)?,
                EndWorkspace => self.end_workspace(current),
                NextWorkspace | PreviousWorkspace => {
                    // The one after it, or before it, around the list.
                    let ids: Vec<u64> = self.workspaces.iter().map(|w| w.id).collect();
                    let next = ids.iter().position(|id| *id == current).and_then(|at| {
                        let step = if action == NextWorkspace { 1 } else { ids.len() - 1 };
                        ids.get((at + step) % ids.len()).copied()
                    });
                    if let Some(next) = next {
                        self.select_workspace(next)?;
                    }
                }
                LastWorkspace => {
                    if let Some(previous) = self.workspaces.previous_id() {
                        self.select_workspace(previous)?;
                    }
                }
                // Creates in the group that has focus: one more pane in the
                // float while one is shown.
                CreatePane => {
                    if self.floats().visible().is_some() {
                        let spawn = self.beside_active(Default::default());
                        let float = self.floats().visible();
                        self.place_pane(spawn, current, float, None, true)?;
                    } else {
                        self.workspace_request(Request::CreatePane(Default::default()), gl)?;
                    }
                }
                ClosePane => {
                    if let Some(float) = self.floats().visible() {
                        if let Some(pane) = self.float_pane_id(float) {
                            self.close_float_pane(float, pane);
                        }
                    } else if let Some(id) = self.focused_id() {
                        self.close_tiled(id)?;
                    }
                }
                FloatOrTilePane => {
                    if let Some(id) = self.floats().visible() {
                        self.tile_float(id)?;
                    } else if let Some(id) = self.focused_id() {
                        self.float_tiled(id)?;
                    }
                }
                MoveToMain => {
                    self.change_group(Act::MoveToMain);
                }
                SetTile => drop(self.change_group(Act::SetMode { mode: Layout::Tile })),
                SetTileReversed => drop(self.change_group(Act::SetMode { mode: Layout::TileReversed })),
                SetMonocle => drop(self.change_group(Act::SetMode { mode: Layout::Monocle })),
                SetDeck => drop(self.change_group(Act::SetMode { mode: Layout::Deck })),
                SetGrid => drop(self.change_group(Act::SetMode { mode: Layout::Grid })),
                SetHorizontalGrid => drop(self.change_group(Act::SetMode { mode: Layout::HorizontalGrid })),
                FocusLeft | FocusRight | FocusUp | FocusDown | MoveLeft | MoveRight | MoveUp
                | MoveDown | MoveFarLeft | MoveFarRight | MoveFarUp | MoveFarDown => {
                    self.navigate(action)
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.show_error("Workspace action failed", error);
        }
        ctx.request_repaint();
    }
    fn navigate(&mut self, action: WorkspaceAction) {
        use super::layout::Motion;
        use WorkspaceAction::*;
        let (motion, moving, far) = match action {
            FocusLeft => (Motion::Left, false, false),
            FocusRight => (Motion::Right, false, false),
            FocusUp => (Motion::Up, false, false),
            FocusDown => (Motion::Down, false, false),
            MoveLeft => (Motion::Left, true, false),
            MoveRight => (Motion::Right, true, false),
            MoveUp => (Motion::Up, true, false),
            MoveDown => (Motion::Down, true, false),
            MoveFarLeft => (Motion::Left, true, true),
            MoveFarRight => (Motion::Right, true, true),
            MoveFarUp => (Motion::Up, true, true),
            MoveFarDown => (Motion::Down, true, true),
            _ => return,
        };
        // What a key reaches is what is beside the pane where the
        // workspace is shown, which its daemon reckons: see
        // `change_group_of`. While a float is shown the keys act in it.
        // Focus with nowhere to go in it goes to the workspace's next
        // float.
        if self.floats().visible().is_some() {
            if moving && far {
                self.change_group(Act::MoveFar { motion });
                return;
            }
            let changed = self.change_group(Act::Navigate { motion, moving });
            if !changed && !moving {
                let next = matches!(motion, Motion::Down | Motion::Right);
                self.change_floats(|floats| floats.cycle(next));
            }
            return;
        }
        if far {
            self.change_group(Act::MoveFar { motion });
            return;
        }
        self.change_group(Act::Navigate { motion, moving });
    }
    fn workspace_bar_detail(&self, font: &egui::FontId) -> egui::text::LayoutJob {
        let palette = crate::colors::palette();
        let mut job = egui::text::LayoutJob::default();
        // Of the group the pane keys act on: the shown float's, if any.
        let Some(w) = self.active_group() else { return job };
        let pane = w.pane_number();
        let mut append = |text: &str, color: egui::Color32| {
            job.append(text, 0.0, egui::TextFormat::simple(font.clone(), color));
        };
        append(w.layout.tag(), palette.accent);
        append(" · ", palette.muted_text);
        append(&format!("{pane}/{}", w.panes.len()), palette.text);
        job
    }
    /// How high the status bar is: 24 at the default size of its text, and
    /// as much more as its text is bigger.
    pub(super) fn status_height(&self) -> f32 {
        24.0 * self.picker_bindings.status_scale()
    }
    pub(super) fn workspace_bar_width(&self, ui: &egui::Ui, available: f32) -> f32 {
        // With no workspace there is no bar of them.
        if self.workspaces.is_empty() {
            return 0.0;
        }
        let scale = self.picker_bindings.status_scale();
        let font = egui::FontId::monospace(WORKSPACE_FONT_SIZE * scale);
        let detail = ui.painter().layout_job(self.workspace_bar_detail(&font));
        (self.workspaces.len() as f32 * (WORKSPACE_CELL * scale + WORKSPACE_GAP)
            + WORKSPACE_GAP
            + 10.0
            + detail.size().x)
            .min(available.max(0.0) * 0.65)
    }
    pub(super) fn workspace_bar(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        if rect.width() < 32.0 || rect.height() < 8.0 {
            return;
        }
        let palette = crate::colors::palette();
        let painter = ui.painter().with_clip_rect(rect);
        let scale = self.picker_bindings.status_scale();
        let font = egui::FontId::monospace(WORKSPACE_FONT_SIZE * scale);
        let inner = egui::Rect::from_center_size(
            rect.center() + egui::vec2(0.0, 1.0),
            egui::vec2(rect.width(), (rect.height() - 8.0 * scale).clamp(8.0, 22.0 * scale)),
        );
        // Status text sits on the right: layout tag and focused/total panes.
        let galley = painter.layout_job(self.workspace_bar_detail(&font));
        let mut right = inner.right();
        let detail_rect = egui::Rect::from_min_max(
            egui::pos2((right - galley.size().x).max(inner.left()), inner.top()),
            egui::pos2(right, inner.bottom()),
        );
        painter.galley(
            egui::pos2(
                detail_rect.left(),
                detail_rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            palette.text,
        );
        right = detail_rect.left() - 10.0;
        // Workspace pills fill the remaining space, hugging the status text.
        let strip = egui::Rect::from_min_max(
            inner.min,
            egui::pos2(right.max(inner.left()), inner.bottom()),
        );
        let cell_width = WORKSPACE_CELL * scale;
        let pitch = cell_width + WORKSPACE_GAP;
        let slots = ((strip.width() + WORKSPACE_GAP) / pitch).floor().max(1.0) as usize;
        let overflow = self.workspaces.len() > slots;
        let visible = if overflow {
            slots.saturating_sub(1).max(1)
        } else {
            self.workspaces.len()
        };
        let current = self
            .workspaces
            .iter()
            .position(|w| Some(w.id) == self.workspaces.current_id())
            .unwrap_or(0);
        let start = if current >= visible {
            current + 1 - visible
        } else {
            0
        };
        let used = (visible + usize::from(overflow)) as f32 * pitch - WORKSPACE_GAP;
        let origin = (strip.right() - used).max(strip.left());
        let pill_fill = egui::Color32::from_white_alpha(14);
        let hover_fill = egui::Color32::from_white_alpha(32);
        let mut selected = None;
        for (slot, w) in self.workspaces.iter().skip(start).take(visible).enumerate() {
            let cell = egui::Rect::from_min_size(
                egui::pos2(origin + slot as f32 * pitch, strip.top()),
                egui::vec2(cell_width, strip.height()),
            )
            .intersect(strip);
            // CLICK without FOCUSABLE: Tab must stay with the terminal, not
            // move egui keyboard focus onto the bar.
            let response = ui.interact(
                cell,
                ui.id().with(("workspace-bar", w.id)),
                egui::Sense::CLICK,
            );
            let active = Some(w.id) == self.workspaces.current_id();
            let occupied = !w.panes.is_empty();
            // Active is filled with the accent, occupied gets a subtle fill,
            // and empty workspaces are only outlined.
            let (fill, color) = if active {
                (palette.accent, palette.background)
            } else if response.hovered() {
                (hover_fill, palette.text)
            } else if occupied {
                (pill_fill, palette.text)
            } else {
                (egui::Color32::TRANSPARENT, palette.muted_text)
            };
            painter.rect_filled(cell, 4.0, fill);
            if fill == egui::Color32::TRANSPARENT {
                painter.rect_stroke(
                    cell,
                    4.0,
                    egui::Stroke::new(1.0, pill_fill),
                    egui::StrokeKind::Inside,
                );
            }
            let label = if w.index == 10 {
                "0".to_owned()
            } else {
                w.index.to_string()
            };
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                color,
            );
            if response.clicked() {
                selected = Some(w.id);
            }
            response.on_hover_text(format!(
                "{} · {} · {} panes",
                w.name.as_deref().map_or_else(
                    || w.index.to_string(),
                    |name| format!("{}: {name}", w.index)
                ),
                w.layout.tag(),
                w.panes.len()
            ));
        }
        if overflow && slots > 1 {
            let cell = egui::Rect::from_min_size(
                egui::pos2(origin + visible as f32 * pitch, strip.top()),
                egui::vec2(cell_width, strip.height()),
            );
            let response = ui
                .interact(cell, ui.id().with("workspace-overflow"), egui::Sense::CLICK)
                .on_hover_text("All workspaces");
            if response.hovered() {
                painter.rect_filled(cell, 4.0, hover_fill);
            }
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                format!("+{}", self.workspaces.len() - visible),
                egui::FontId::monospace((WORKSPACE_FONT_SIZE - 2.0) * scale),
                palette.muted_text,
            );
            if response.clicked() {
                self.open_workspace_picker(ui.ctx(), None);
            }
        }
        ui.interact(
            detail_rect,
            ui.id().with("workspace-layout-status"),
            egui::Sense::hover(),
        )
        .on_hover_text("Layout and focused pane / total panes");
        if let Some(id) = selected {
            let _ = self.select_workspace(id);
        }
    }
    /// Pane lifecycle work before building a frame: releases terminals closed
    /// during the previous frame, whose paint callbacks have run or been
    /// dropped by now, then closes panes whose shell exited. Those are released
    /// before the next frame, like any other close.
    pub(crate) fn before_frame(&mut self) {
        for mut p in self.closed_panes.drain(..) {
            p.destroy();
        }
        self.close_lost();
        let exited: Vec<_> = self
            .workspaces
            .iter()
            .flat_map(|w| w.panes.iter())
            .filter(|id| self.tiled_ref(**id).is_some_and(|p| p.should_close()))
            .copied()
            // Its daemon takes it out of the workspace, and says so.
            .filter(|id| !self.daemon_closes(*id))
            .collect();
        for id in exited {
            let _ = self.close_tiled(id);
        }
        let exited: Vec<(u64, u64)> = self
            .floating
            .entries
            .iter()
            .flat_map(|float| float.panes.iter().map(|pane| (float.id, *pane)))
            .filter(|(_, pane)| self.tiled_ref(*pane).is_some_and(|p| p.should_close()))
            .filter(|(_, pane)| !self.daemon_closes(*pane))
            .collect();
        for (float, pane) in exited {
            self.close_float_pane(float, pane);
        }
    }
    pub(super) fn update_workspaces(&mut self, ui: &mut egui::Ui, gl: &glow::Context) {
        let ctx = ui.ctx().clone();
        if self.close_requested {
            return;
        }
        // A window with no workspace says why, or asks what to show.
        if self.workspaces.is_empty() {
            self.update_empty(ui, gl);
            return;
        }
        // Leaving the window leaves a key table, so returning to it does not
        // swallow typing unexpectedly.
        if ui.input(|i| i.viewport().focused == Some(false)) {
            self.key_table = None;
        }
        let (shortcut, consumed) = if let Some(table) = self.key_table.clone() {
            let input = ui.input_mut(|i| self.picker_bindings.consume_table(&table, &mut i.events));
            if input.exit {
                self.key_table = None;
            }
            (input.action, true)
        } else {
            let context = self.action_context();
            ui.input_mut(|i| {
                self.picker_bindings
                    .consume_when(&mut i.events, |a, m| context.allows(a, m))
            })
        };
        let shortcut = match shortcut {
            Some(a) if a.is_global() => {
                self.execute_action(a, false, &ctx, gl);
                None
            }
            a => a,
        };
        // A global shortcut may have closed the window's last pane, or
        // left it with no workspace to draw.
        if self.close_requested || self.workspaces.is_empty() {
            ctx.request_repaint();
            return;
        }
        let available = ui.max_rect();
        // Workspaces share the existing status row; reserve only one bar.
        let status_height = self.status_height().min(available.height());
        let status = egui::Rect::from_min_max(
            egui::pos2(available.left(), available.bottom() - status_height),
            available.max,
        );
        let content = egui::Rect::from_min_max(available.min, status.right_top());
        for (_, pane) in &mut self.tiled {
            pane.workspace_bounds = Some(content);
        }
        let Some(shown) = self.current() else { return };
        let mut style = shown.appearance.as_ref().unwrap_or(&self.picker_bindings.workspace_appearance).clone();
        let floating_style = style.clone();
        if shown.panes.len() == 1 {
            style.inner_gap = 0.0;
            style.outer_gap = 0.0;
            style.corner_radius = 0.0;
            style.shadow_size = 0.0;
        }
        let scale = ctx.pixels_per_point();
        let floating_active = self.floats().visible().is_some();
        let focused_window = ui.input(|i| i.viewport().focused.unwrap_or(false));
        let picker_active = self.window_picker.is_some();
        let rects = shown.rectangles(content, &style);
        let floating_rect = self.floating_rect_for(content);
        self.say_space(content, floating_rect, scale);
        // The shown float's panes, which are what a press can reach then.
        let float_rects = self.float_rects(floating_rect, &floating_style);
        if !picker_active {
            if let Some(pos) = ui.input(|i| {
                if i.pointer.any_pressed() {
                    i.pointer.interact_pos()
                } else {
                    None
                }
            }) {
                let pressed = if floating_active { &float_rects } else { &rects };
                if let Some((id, _)) = pressed.iter().find(|(_, r)| r.contains(pos)) {
                    self.give_focus(*id);
                }
            }
        }
        // The pane with focus in the shown float.
        let float_focus = self.visible_float().and_then(|float| float.focused);
        let float_focused_rect = float_rects.iter().find(|(id, _)| float_focus == Some(*id)).copied();
        let focus = self.focused_id();
        // Activate the destination first: deactivating the old pane first can
        // briefly blur the shared native app and wake every terminal renderer.
        let target = self.active_pane();
        if let Some(pane) = target {
            if let Some(p) = self.pane_mut(pane) {
                p.set_active(&ctx, true, focused_window);
            }
        }
        let target_id = target.and_then(|pane| self.pane_id(pane));
        for (id, p) in &mut self.tiled {
            if target_id != Some(*id) {
                p.set_active(&ctx, false, focused_window);
            }
        }
        // A key table that moves marks what its keys act on, the focused
        // pane of the shown float or of the tiled panes, with the sides it
        // can move toward.
        let focused_rect = rects.iter().find(|(id, _)| focus == Some(*id));
        let overlay = if self.key_table_moves() {
            let sides = if floating_active {
                self.active_group().map(|group| group.move_sides(floating_rect, &Self::float_group_style(&floating_style)))
            } else {
                self.current().map(|shown| shown.move_sides(content, &style))
            };
            let sides = sides.unwrap_or_default();
            KeyOverlay::Move { sides }
        } else {
            KeyOverlay::None
        };
        // The move overlay replaces the focus highlight, which is the same colour
        // in some themes and would compete with them.
        let overlaid = !overlay.is_none();
        for (id, r) in &rects {
            if r.width() < 1.0 || r.height() < 1.0 {
                continue;
            }
            if style.inner_gap > 0.0 || style.outer_gap > 0.0 {
                let highlight = focus == Some(*id) && !floating_active && !overlaid;
                style.paint_frame(ui.painter(), *r, highlight);
            }
            let padding = style
                .padding
                .min((r.width().min(r.height()) - 1.0).max(0.0) / 2.0);
            let inner = r.shrink(padding);
            ui.painter()
                .rect_filled(*r, style.corner_radius, crate::colors::palette().background);
            if let Some(p) = self.tiled_mut(*id) {
                p.update_modes(&ctx);
                if p.resize(inner, scale) {
                    p.refresh_decorations();
                }
                p.set_corner_radius((style.corner_radius - padding).max(0.0) * scale);
                ui.painter().add(egui::PaintCallback {
                    rect: inner,
                    callback: p.paint_callback(),
                });
            }
        }
        if !overlay.is_none()
            && !floating_active
            && let Some((id, r)) = focused_rect
        {
            // Everything else recedes behind the pane the keys act on.
            let others = rects.iter().filter(|(i, _)| i != id).map(|(_, r)| *r);
            move_keys::dim_others(ui.painter(), others, style.corner_radius);
            overlay.paint(ui.painter(), *r, style.corner_radius, style.border_width);
        }
        let key_hints = self.key_table.as_deref().map_or_else(Vec::new, |name| {
            move_keys::hints(&self.picker_bindings.key_table_keys(name))
        });
        // Layouts that hide panes show where the focused one sits among them.
        let hidden = self.current().filter(|w| match w.layout {
            Layout::Monocle => w.panes.len() > 1,
            Layout::Deck => w.panes.len() > 2,
            _ => false,
        });
        if let Some(w) = hidden.filter(|_| !floating_active) {
            if let Some((_, r)) = focused_rect {
                Self::paint_pane_dots(ui.painter(), *r, w.pane_number(), w.panes.len());
            }
        }
        for (id, r) in &rects {
            if floating_active || focus != Some(*id) {
                if let Some(p) = self.tiled_mut(*id) {
                    p.show_background_overlays(&ctx, *r);
                }
            }
        }
        for (id, r) in &float_rects {
            let inner = floating_style.content_rect(*r);
            if let Some(p) = self.tiled_mut(*id) {
                p.update_modes(&ctx);
                if p.resize(inner, scale) {
                    p.refresh_decorations();
                }
                let padding = (r.width() - inner.width()) / 2.0;
                p.set_corner_radius((floating_style.corner_radius - padding).max(0.0) * scale);
            }
        }
        if let Some(a) = shortcut {
            self.execute_action(a, floating_active, &ctx, gl);
        }
        let origin = self.active_pane();
        let bounds = if self.floats().visible().is_some() {
            float_focused_rect.map(|(_, r)| floating_style.content_rect(r))
        } else {
            self.focused_id().and_then(|id| {
                rects.iter().find(|(i, _)| *i == id).map(|(_, r)| {
                    r.shrink(
                        style
                            .padding
                            .min((r.width().min(r.height()) - 1.0).max(0.0) / 2.0),
                    )
                })
            })
        };
        // What the daemons changed in the layouts shown here, before anything
        // is drawn from them.
        self.apply_layout_changes(gl);
        let bindings = self.picker_bindings.clone();
        #[cfg(any(windows, unix))]
        {
            let origin_id = origin.and_then(|pane| self.pane_id(pane));
            let mut asked = Vec::new();
            for (id, p) in &mut self.tiled {
                p.handle_pipe_requests(&ctx, &bindings, origin_id == Some(*id));
                asked.extend(p.pipe_panes.drain(..).map(|pane| (*id, pane)));
            }
            for (from, (spawn, focus, session)) in asked {
                // Asked of the daemon, and no more is known here: the
                // pane is there when the daemon says, and what it will
                // not do it says in this window.
                match self.create_pane_beside(from, spawn, focus) {
                    Ok(()) => session.finish("accepted", serde_json::json!({"selected":[]})),
                    Err(message) => session.finish(
                        "error",
                        serde_json::json!({"code":"pane_failed","message":message}),
                    ),
                }
            }
        }
        let mut action = None;
        // Escape dismisses the window's toasts along with the focused pane's.
        let window_toasts = !self.toasts.is_empty();
        let mut toasts_dismissed = false;
        let windowed = self.window_picker.is_some();
        if let (Some(origin), Some(bounds)) = (origin, bounds) {
            let bindings = self.picker_bindings.clone();
            if let Some(p) = self.pane_mut(origin) {
                toasts_dismissed = !consumed
                    && (p.has_toasts() || window_toasts)
                    && p.escape_dismisses_toasts()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if toasts_dismissed {
                    p.dismiss_toasts();
                }
                let input = if windowed {
                    // The window's picker has the keys; what the pane shows
                    // stays beneath it.
                    p.show_background_overlays(&ctx, bounds);
                    super::pane::PaneInput {
                        keyboard_blocked: true,
                        suppress_forward: true,
                        action: None,
                    }
                } else {
                    p.handle_input(ui, bounds, &bindings)
                };
                p.forward_input(
                    ui,
                    bounds,
                    input.keyboard_blocked || consumed,
                    input.suppress_forward || consumed,
                );
                action = input.action;
                p.show_toasts(&ctx, bounds);
            }
            self.run_picker_callback(origin, gl, &ctx);
        }
        if toasts_dismissed {
            self.toasts.clear();
        }
        if let Some(action) = action {
            self.execute_action(action, self.floats().visible().is_some(), &ctx, gl);
        }
        if let Some(action) = self.show_window_picker(&ctx, content, bounds) {
            self.execute_action(action, self.floats().visible().is_some(), &ctx, gl);
        }
        // The selected workspace, small, in the picker's preview.
        self.show_miniature(&ctx, content, &style, gl);
        self.show_mode_status(ui, status, &key_hints);
        let float_overlay = if floating_active {
            overlay
        } else {
            KeyOverlay::None
        };
        self.show_floating(
            ui,
            content,
            floating_rect,
            &floating_style,
            &float_overlay,
            &float_rects,
            float_focus,
        );
        for (_, p) in &mut self.tiled {
            p.drain_clipboard(&ctx);
            p.answer_laters(&ctx);
        }
        self.toasts
            .show(&ctx, content, egui::Id::new("window-toasts"), None, 0.0);
    }
}
#[cfg(test)]
mod tests {
    use super::WorkspaceAction;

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
    fn a_workspace_row_names_the_current_one_and_where_its_shells_are() {
        use crate::session::Place;
        let vm = Place::Remote("vm".into());
        assert_eq!(super::row_name("nterm-plexer3", true, &vm), "*nterm-plexer3@vm");
        assert_eq!(super::row_name("nterm-plexer3", false, &vm), "nterm-plexer3@vm");
        assert_eq!(super::row_name("notes", true, &Place::Here), "*notes");
        assert_eq!(super::row_name("notes", false, &Place::Here), "notes");
    }

    #[test]
    fn workspace_action_names_round_trip() {
        for action in WorkspaceAction::ALL.iter().copied().chain([WorkspaceAction::SelectWorkspace(3)]) {
            assert_eq!(WorkspaceAction::parse(&action.name()), Some(action));
        }
        assert_eq!(
            WorkspaceAction::parse("SetHorizontalDeck"),
            Some(WorkspaceAction::SetHorizontalGrid)
        );
        for invalid in [
            "",
            "focusleft",
            "SelectWorkspace:0",
            "MoveToWorkspace:1",
            "Unknown",
        ] {
            assert_eq!(WorkspaceAction::parse(invalid), None, "{invalid}");
        }
        assert_eq!(WorkspaceAction::FocusLeft.label(), "Focus left");
        assert_eq!(
            WorkspaceAction::FloatOrTilePane.label(),
            "Float or tile pane"
        );
        assert_eq!(
            WorkspaceAction::SelectWorkspace(3).label(),
            "Select workspace 3"
        );
    }
}

/// Why nothing was done: it is done in a workspace, and the window has
/// none.
pub(crate) const NO_WORKSPACE: &str = "the window has no workspace";

/// Why nothing was done: what a workspace holds and how it is laid out is
/// its session daemon's to change, and that daemon could not be asked.
pub(crate) const NOT_ASKED: &str = "The workspace's session daemon cannot be asked just now.";


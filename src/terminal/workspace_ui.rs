use super::{
    TerminalView,
    move_keys::{self, KeyOverlay},
    workspace::{self, FloatAt, Layout, PaneAt, Request},
};
use super::{Browse, Kept, Listing};
use super::layout::Laid as _;
use crate::{actions::AppAction, graphics as glow, grid::PainterFactory};
use nterm_session::arrange::Act;
use nterm_session::protocol::PaneId;
const WORKSPACE_FONT_SIZE: f32 = 13.0;
const WORKSPACE_CELL: f32 = 22.0;
const WORKSPACE_GAP: f32 = 3.0;
pub(crate) enum HostRequest {
    Floating(super::floating::Request),
    Workspace(Request),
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
    /// Ask for the index the workspace is to have.
    SwapWorkspace,
    /// Give the workspace this 1-based index: it changes places with the
    /// one that has it.
    SwapWorkspaceTo(usize),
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
        Self::RenameWorkspace,
        Self::DetachWorkspace,
        Self::EndWorkspace,
        Self::WorkspacePicker,
        Self::NextWorkspace,
        Self::PreviousWorkspace,
        Self::LastWorkspace,
        Self::SwapWorkspace,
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
    /// Parses a config name, including `SelectWorkspace:N` and
    /// `SwapWorkspace:N`, and the old `SetHorizontalDeck` name.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        if name == "SetHorizontalDeck" {
            return Some(Self::SetHorizontalGrid);
        }
        if let Some(action) = Self::ALL.iter().find(|a| a.name() == name) {
            return Some(*action);
        }
        let index = |prefix| {
            let number = name.strip_prefix(prefix)?;
            // Digits alone, so that a name is read back as it is written.
            number.parse::<usize>().ok().filter(|n| n.to_string() == number)
        };
        index("SelectWorkspace:")
            .map(Self::SelectWorkspace)
            .or_else(|| index("SwapWorkspace:").map(Self::SwapWorkspaceTo))
    }
    /// The config name. Spelled out rather than derived from the variant so
    /// renaming a variant cannot silently break existing configs.
    pub(crate) fn name(self) -> std::borrow::Cow<'static, str> {
        use WorkspaceAction::*;
        match self {
            SelectWorkspace(index) => format!("SelectWorkspace:{index}").into(),
            SwapWorkspace => "SwapWorkspace".into(),
            SwapWorkspaceTo(index) => format!("SwapWorkspace:{index}").into(),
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
            RenameWorkspace
            | DetachWorkspace
            | EndWorkspace
            | WorkspacePicker
            | NextWorkspace
            | PreviousWorkspace
            | LastWorkspace
            | SelectWorkspace(_)
            | SwapWorkspace
            | SwapWorkspaceTo(_)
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
/// Why a number is not given or gone to: it is none a workspace has.
fn no_such_number() -> String {
    "workspaces are numbered 1 to 9, and 0".into()
}
/// The number typed where `SwapWorkspace` asks for one: a whole number
/// from 0 to 9.
fn swap_index(typed: &str) -> Result<usize, String> {
    typed
        .parse::<usize>()
        .ok()
        .filter(|index| *index < workspace::SLOTS)
        .ok_or_else(|| format!("{typed:?} is not a workspace number: {}", no_such_number()))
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
        ("y", SetHorizontalGrid),
    ] {
        add(key, true, action);
    }
    for index in 0..workspace::SLOTS {
        add(&index.to_string(), false, SelectWorkspace(index));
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
impl TerminalView {
    /// Open the picker of workspaces and sessions on `page`: a remote's,
    /// or the first. The window holds it, with or without a terminal: it
    /// is about no pane. Its rows are given to it, so it reads no terminal.
    /// The first page shows alone, in place of what the window held; a
    /// remote's is a page on top of the first, which Escape comes back to,
    /// and takes the place of another remote's.
    pub(super) fn open_workspace_picker(&mut self, ctx: &egui::Context, page: Option<crate::session::Place>) {
        // A page of folders is on top of the page it was opened from.
        if matches!(self.pages.top_with(), Some((_, Kept::Workspaces(Listing { browse: Some(_), .. })))) {
            drop(self.pages.back());
        }
        match (&page, self.pages.top_with().map(|(_, kept)| kept)) {
            (None, _) => self.close_window_picker(),
            (Some(_), Some(Kept::Workspaces(Listing { page: None, .. }))) => {}
            (Some(_), Some(Kept::Workspaces(Listing { page: Some(_), .. }))) => drop(self.pages.back()),
            (Some(_), Some(Kept::Builtin | Kept::Named) | None) => self.open_workspace_picker(ctx, None),
        }
        // The first page lists the sessions that wait on every remote, so
        // each one not connected to is tried, once, as it opens. The picker
        // does not wait for them: a remote's sessions are added when it
        // answers, and its row says if it cannot be reached.
        if page.is_none() {
            for remote in crate::session::remotes() {
                let place = crate::session::Place::Remote(remote.name);
                if super::workspace_picker::looks_at(&crate::session::status(&place)) {
                    crate::session::look(&place);
                }
            }
        }
        let rows = super::workspace_picker::rows(&self.workspaces, &self.picker_bindings.workspace_actions, page.as_ref());
        let alone = page.is_none();
        self.place_listing(ctx, alone, rows, Listing { page, browse: None, folders: None });
    }

    /// Show a page of folders alone, of `place`: on top of the page of the
    /// picker of workspaces that shows, and in place of another page of
    /// folders. Enter on a folder starts a workspace in it, as on any page
    /// of the picker, and Escape goes back to the page beneath.
    pub(super) fn open_folder_page(&mut self, ctx: &egui::Context, place: crate::session::Place, browse: Browse) {
        match self.pages.top_with().map(|(_, kept)| kept) {
            Some(Kept::Workspaces(Listing { browse: Some(_), .. })) => drop(self.pages.back()),
            Some(Kept::Workspaces(_)) => {}
            // It is opened from the picker, and from nowhere else.
            _ => return,
        }
        let page = (place != crate::session::Place::Here).then_some(place);
        self.place_listing(ctx, false, Vec::new(), Listing { page, browse: Some(browse), folders: None });
    }

    /// Show a page of the picker of workspaces, with `rows` and then the
    /// folders `listing` says it has, which the daemon of its place finds:
    /// see `show_window_picker`.
    fn place_listing(&mut self, ctx: &egui::Context, alone: bool, rows: Vec<crate::actions::Entry>, mut listing: Listing) {
        let mut picker = crate::picker::Picker::start_replacing(
            None,
            None,
            ctx.clone(),
            entry_picker(rows),
            &crate::config::prompts::Patterns::none(),
            None,
        );
        // Drawn once its rows or folders are found. What is found before
        // this is drawn by the frame asked for below.
        picker.bind_search_wake(self.proxy.clone(), self.window.id);
        let place = listing.page.clone().unwrap_or_default();
        listing.folders = picker.list_folders(place).map(|folders| {
            // It has none until a search of them answers, and with no
            // connection none can be.
            folders.set(&[], true);
            (folders, None)
        });
        self.pages.place_with(alone, picker, Kept::Workspaces(listing));
        ctx.request_repaint();
    }

    /// What the daemon of a page of the picker of workspaces is asked to
    /// look for: the place whose folders they are, the folders they are
    /// inside and to how many levels, and to how many its drives after
    /// them. The first page has this machine's and a remote's its own: the
    /// folders the configuration names, and the drives with what is in
    /// each. A page of folders has one folder and what is in it, or the
    /// drives alone.
    fn page_folders(
        &self,
        page: Option<&crate::session::Place>,
        browse: Option<&Browse>,
    ) -> (crate::session::Place, Vec<String>, i32, Option<u32>) {
        use crate::session::Place;
        let place = page.cloned().unwrap_or_default();
        match browse {
            Some(Browse::Drives) => return (place, Vec::new(), 0, Some(0)),
            Some(Browse::Folder(folder)) => return (place, vec![folder.clone()], 1, None),
            None => {}
        }
        let depth = self.picker_bindings.new_workspace_depth;
        if place == Place::Here {
            let roots = self.picker_bindings.new_workspace_roots.iter();
            return (place, roots.map(|root| root.to_string_lossy().into_owned()).collect(), depth, Some(1));
        }
        let remote = crate::session::remotes().into_iter().find(|remote| place.name() == Some(&remote.name));
        match remote {
            Some(remote) => (place, remote.new_roots, remote.new_depth.unwrap_or(depth), Some(1)),
            None => (place, Vec::new(), depth, Some(1)),
        }
    }

    /// Close the pages the window holds, and give up the keys the one
    /// showing had.
    pub(super) fn close_window_picker(&mut self) {
        if !self.pages.is_empty() {
            self.pages.end();
            self.context.request_repaint();
        }
    }

    /// Whether the page the window shows is one of the picker of
    /// workspaces and sessions.
    pub(super) fn shows_workspaces(&self) -> bool {
        matches!(self.pages.top_with(), Some((_, Kept::Workspaces(_))))
    }

    /// The picker of workspaces and sessions, while its page is the one
    /// the window shows.
    pub(super) fn workspaces_picker(&self) -> Option<&crate::picker::Picker> {
        match self.pages.top_with() {
            Some((page, Kept::Workspaces(_))) => page.picker(),
            _ => None,
        }
    }

    /// A frame of the page the window shows. The picker of workspaces is
    /// across `content`; any other is placed as a pane's is, by `pane`,
    /// the active pane's place, when there is one. Returns the action that
    /// was chosen, once: the pages have then gone, as they have when the
    /// last was left with nothing chosen. A Lua action a page runs is run
    /// here, and what it asks is done to the window's pages.
    pub(super) fn show_window_picker(
        &mut self,
        ctx: &egui::Context,
        content: egui::Rect,
        pane: Option<egui::Rect>,
        gl: &glow::Context,
    ) -> Option<AppAction> {
        use crate::picker::Action;
        if self.pages.is_empty() {
            return None;
        }
        // Text is sized to a terminal's cells, when there is a terminal.
        let typography = self
            .workspaces
            .active_pane()
            .and_then(|pane| self.workspaces.terminal_mut(pane))
            .map(|pane| pane.picker_typography(ctx));
        /// Which page shows: see `Kept`.
        enum Shown {
            Workspaces(Option<crate::session::Place>, Option<Browse>),
            Builtin,
            Named,
        }
        let shown = match self.pages.top_with()?.1 {
            Kept::Workspaces(listing) => Shown::Workspaces(listing.page.clone(), listing.browse.clone()),
            Kept::Builtin => Shown::Builtin,
            Kept::Named => Shown::Named,
        };
        if let Shown::Workspaces(page, browse) = &shown {
            // A page of folders has none of the picker's own rows.
            let rows = match browse {
                Some(_) => Vec::new(),
                None => super::workspace_picker::rows(&self.workspaces, &self.picker_bindings.workspace_actions, page.as_ref()),
            };
            let (place, roots, depth, drives) = self.page_folders(page.as_ref(), browse.as_ref());
            if let Some((top, Kept::Workspaces(Listing { folders, .. }))) = self.pages.top_with_mut()
                && let Some(picker) = top.picker_mut()
            {
                // The folders it lists are found by the daemon of the
                // page's place, for what is typed. Asked for once there is
                // a connection, and again over a new one. Those found over
                // one that has gone go with it.
                if let Some((rows, search)) = folders {
                    if !search.as_ref().is_some_and(|search| search.live()) {
                        if search.take().is_some() {
                            rows.set(&[], true);
                        }
                        let to = rows.clone();
                        let found = move |serial, found: Vec<(u64, String)>, done| to.found(serial, &found, done);
                        *search = crate::session::folders(&place, roots, depth, drives, found);
                        // What is in one of them, the search's daemon says.
                        // The rows do not keep the search: it ends when the
                        // page goes.
                        let asked = search.as_ref().map(std::sync::Arc::downgrade);
                        rows.say_inside_with(asked.map(|asked| {
                            let inside: crate::picker::Inside = std::sync::Arc::new(move |serial, row, cancelled| {
                                let search = asked.upgrade().ok_or("The folders are no longer looked for")?;
                                search.inside(serial, row, cancelled)
                            });
                            inside
                        }));
                    }
                    if let Some(search) = search {
                        search.typed(picker.typed());
                    }
                }
                // The daemon says when the sessions change, and a shell
                // when its title does. Rows that are what the picker has
                // are left alone.
                picker.set_entries(ctx, rows);
            }
        }
        let painter_factory = PainterFactory::new(self.app.clone(), gl);
        // The picker of workspaces is across the window; any other is
        // placed as a pane's is.
        let (bounds, within) = match shown {
            Shown::Workspaces(..) => (content, None),
            Shown::Builtin | Shown::Named => (pane.unwrap_or(content), Some(content)),
        };
        let bindings = self.picker_bindings.clone();
        let (action, _) = self.pages.show(ctx, &painter_factory, typography, bounds, within, &bindings)?;
        match (shown, action) {
            // The rows of the picker of workspaces run no Lua, and it
            // stays.
            (Shown::Workspaces(..), Action::Custom(_)) => None,
            // Nor do the palette, the theme picker and the messages
            // picker, which are gone with whatever they answer.
            (Shown::Builtin, Action::Custom(_)) => {
                self.close_window_picker();
                None
            }
            (Shown::Named, Action::Custom(action)) => {
                self.run_window_callback(action, gl, ctx);
                None
            }
            // Done to a row with the picker left open. Its rows change as
            // the window and the daemon do, and it says what was done.
            (Shown::Workspaces(..), Action::Stay { action, said }) => {
                let done = match action {
                    AppAction::DetachWorkspaceId(id) => self.detach_workspace(id),
                    AppAction::EndWorkspaceId(id) => self.workspaces.end_workspace(id),
                    AppAction::EndSession(held) => Ok(self.workspaces.end_session(&held)),
                    _ => Ok(()),
                };
                match done {
                    Ok(()) => {
                        let picker = self.pages.top_mut().and_then(crate::picker::Page::picker_mut);
                        if let (Some(said), Some(picker)) = (said, picker) {
                            picker.notify(ctx, said);
                        }
                    }
                    Err(error) => self.show_error("Workspace action failed", error),
                }
                None
            }
            // A row that shows another page, of a place, of a picker the
            // configuration names or of folders: this one stays, beneath
            // it, or the page of folders it is gives way to the next.
            (
                Shown::Workspaces(..),
                Action::Execute(
                    action @ (AppAction::PlacePage(_)
                    | AppAction::WindowPage(_)
                    | AppAction::FolderPage(..)
                    | AppAction::FolderUp),
                ),
            ) => Some(action),
            // Escape goes back a page, and anything else ends them all.
            (_, action) => {
                let ended = self.pages.leave(ctx, &action);
                match action {
                    // What is done to a row, a workspace's in the palette,
                    // is done as what is chosen is: the palette does not
                    // stay through it.
                    Action::Execute(action) | Action::Stay { action, .. } => Some(action),
                    // Text for the shell, which the pane goes back to.
                    Action::SendInput(text) if ended => {
                        let sent = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal_mut(at)).map(|pane| {
                            pane.return_to_shell();
                            pane.send(crate::lua_callbacks::Command::Paste(text));
                        });
                        if sent.is_none() {
                            self.show_error("Could not send text", "There is no pane here to send it to".into());
                        }
                        None
                    }
                    _ => None,
                }
            }
        }
    }
    /// Make a workspace and go to it: in `cwd`, a folder of `place`. It is
    /// of that place and called after the folder, and is on the
    /// number `slot` if it names one.
    pub(super) fn create_workspace_in(&mut self, place: crate::session::Place, cwd: String, slot: Option<usize>) -> Result<(), String> {
        let name = workspace::named_after(&cwd, &self.workspaces);
        let options = workspace::CreateOptions::in_folder(place.clone(), cwd);
        let spawn = self.beside_active(options.spawns(&place)?.remove(0));
        let mode = self.picker_bindings.default_layout;
        // It is here, and gone to, from now: its daemon says what is in it.
        let asked = super::shown::Asked { select: true, slot };
        let id = self.workspaces.ask_for_workspace(&place, &[spawn], mode, name, asked)?;
        self.asked_for(id, true);
        Ok(())
    }
    /// Workspace `id` was just asked of its daemon and is here. When the
    /// window shows it, the picker it was asked with goes, as it does
    /// when a workspace is gone to: any page with `select`, and the
    /// picker of workspaces whenever, which a window with nothing else
    /// to show had up.
    fn asked_for(&mut self, id: u64, select: bool) {
        if self.workspaces.current_id() == Some(id) && (select || self.shows_workspaces()) {
            self.close_window_picker();
        }
        self.context.request_repaint();
    }
    /// Do `what`, a row's action of the picker of workspaces, so that the
    /// workspace is on the number `slot`: one of the window is given it,
    /// as `Workspaces::swap` does, and gone to; a session shown or a
    /// workspace started has it from when it is asked for.
    pub(super) fn open_on_number(&mut self, what: AppAction, slot: usize) -> Result<(), String> {
        if slot >= workspace::SLOTS {
            return Err(no_such_number());
        }
        match what {
            AppAction::SelectWorkspaceId(id) => {
                self.workspaces.swap(id, slot);
                self.select_workspace(id)
            }
            AppAction::CreateWorkspaceIn(place, cwd) => self.create_workspace_in(place, cwd, Some(slot)),
            AppAction::AttachSession(held) => self.attach_session(&held, Some(slot)),
            _ => Ok(()),
        }
    }
    /// Ask what to call a workspace, starting from what it is called now.
    /// Nothing typed takes its name away.
    pub(super) fn rename_workspace_prompt(&mut self, id: u64) {
        use crate::picker::config::{PickerEntry, PromptAction, PromptOptions, Scope};
        let Some(workspace) = self.workspaces.by_id(id) else {
            return;
        };
        let options = PromptOptions {
            scope: Scope::Workspace,
            position: Default::default(),
            action: PromptAction::App(std::rc::Rc::new(move |name| {
                AppAction::RenameWorkspace { id, name }
            })),
            params: workspace
                .name()
                .iter()
                .map(|name| ("query".to_owned(), name.clone()))
                .collect(),
            prompt: Some(format!("Name for {}:", workspace.numbered())),
            placeholder: Some("nothing, for no name".into()),
        };
        if let Some(pane) = self.workspaces.active_pane().and_then(|p| self.workspaces.terminal_mut(p)) {
            pane.open_picker(PickerEntry::Prompt(options));
        }
    }
    /// Ask which number workspace `id` is to have, in a prompt over the
    /// active pane. What is typed is taken by `swap_workspace`.
    pub(super) fn swap_workspace_prompt(&mut self, id: u64) {
        use crate::picker::config::{PickerEntry, PromptAction, PromptOptions, Scope};
        let Some(workspace) = self.workspaces.by_id(id) else {
            return;
        };
        let options = PromptOptions {
            scope: Scope::Workspace,
            position: Default::default(),
            action: PromptAction::App(std::rc::Rc::new(move |index| {
                AppAction::SwapWorkspace { id, index }
            })),
            params: Default::default(),
            prompt: Some(format!("Number for {}:", workspace.numbered())),
            placeholder: Some(match workspace.index {
                Some(index) => format!("1 to 9, or 0; a workspace that has it takes {index}"),
                None => "1 to 9, or 0; a workspace that has it is left with none".into(),
            }),
        };
        if let Some(pane) = self.workspaces.active_pane().and_then(|p| self.workspaces.terminal_mut(p)) {
            pane.open_picker(PickerEntry::Prompt(options));
        }
    }
    /// Give workspace `id` the number typed, as `Workspaces::swap` does.
    /// Nothing typed asks for nothing.
    pub(super) fn swap_workspace(&mut self, id: u64, typed: &str) -> Result<(), String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Ok(());
        }
        let index = swap_index(typed)?;
        self.workspaces.swap(id, index);
        Ok(())
    }
    /// Go to workspace `id`: the one way the current workspace is
    /// changed for another of the window's. The window's picker goes as
    /// it does.
    pub(super) fn select_workspace(&mut self, id: u64) -> Result<(), String> {
        if self.workspaces.by_id(id).is_none() {
            return Err("workspace does not exist".into());
        }
        if self.workspaces.select(id) {
            self.close_window_picker();
        }
        Ok(())
    }
    /// The rows of a command palette about to open: every action, the
    /// current workspace's floats and every workspace. Labels capture
    /// float titles at this moment. With no workspace, only what needs
    /// none.
    pub(super) fn palette_rows(&self) -> Vec<crate::actions::Entry> {
        let copying = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).is_some_and(|pane| pane.copying());
        let mut entries = crate::actions::catalog(&self.picker_bindings, copying);
        // In the order they were made, each by the title of the pane it
        // has focus on, and as the float of this workspace that it is.
        if let Some(shown) = self.workspaces.current() {
            entries.extend(shown.layout.made_first().into_iter().filter_map(|float| {
                let pane = shown.terminal(float.arranged.focused?)?;
                let at = FloatAt { workspace: shown.id, float: float.id };
                Some(crate::actions::floating_pane_entry(at, &pane.terminal().title(), shown.layout.visible == Some(float.id)))
            }));
        }
        entries.extend(self.workspaces.iter().map(|w| crate::actions::Entry {
            id: format!("workspace.{}", w.id),
            label: match w.index {
                Some(index) => format!("Workspace {index}"),
                None => "Workspace with no number".into(),
            },
            shortcut: None,
            cells: Vec::new(),
            action: AppAction::SelectWorkspaceId(w.id),
        }));
        if self.workspaces.is_empty() {
            entries.retain(|entry| entry.action.without_workspace());
        }
        entries
    }
    /// How a workspace is drawn: as its daemon says, or as the configuration
    /// does when it says nothing.
    pub(super) fn appearance_of<'a>(&'a self, own: Option<&'a workspace::Appearance>) -> &'a workspace::Appearance {
        own.unwrap_or(&self.picker_bindings.workspace_appearance)
    }
    /// How the panes of a float are drawn inside it. The float's frame is
    /// around them all, so they cast no shadows.
    pub(super) fn float_group_style(style: &workspace::Appearance) -> workspace::Appearance {
        let mut style = style.clone();
        style.shadow_size = 0.0;
        style
    }
    /// Where each pane of the shown float goes, in the float's `rect`. One
    /// pane is the whole float.
    pub(super) fn float_rects(
        &self,
        rect: egui::Rect,
        style: &workspace::Appearance,
    ) -> Vec<(PaneId, egui::Rect)> {
        match self.workspaces.visible_float() {
            Some(float) => float.arranged.rectangles(rect, true, style),
            None => Vec::new(),
        }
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
                if let Some(w) = o.index.and_then(|index| self.workspaces.numbered(index)) {
                    let (id, found) = (w.id, json!(w));
                    if o.select {
                        self.select_workspace(id)?;
                    }
                    return Ok(found);
                }
                self.workspace_request(Request::Create(o), gl)
            }
            Request::Create(o) => {
                // A number it names is one nothing has. With none named
                // it has the lowest that is free.
                if let Some(index) = o.index {
                    if index >= workspace::SLOTS {
                        return Err(format!("workspace index {index}: {}", no_such_number()));
                    }
                    if self.workspaces.numbered(index).is_some() {
                        return Err("workspace index already exists".into());
                    }
                }
                // Spawn before publishing the workspace so failures leave the
                // workspace collection and focus untouched.
                let place = o.place.clone().unwrap_or_else(|| self.workspaces.current_place());
                // Each pane that names no folder starts where the active
                // pane is, as the first always has.
                let spawns: Vec<_> = o.spawns(&place)?.into_iter().map(|spawn| self.beside_active(spawn)).collect();
                let mode = o.layout.unwrap_or(self.picker_bindings.default_layout);
                // It is here with no pane until its daemon answers:
                // there is nothing of it to give back yet.
                let asked = super::shown::Asked { select: o.select, slot: o.index };
                let id = self.workspaces.ask_for_workspace(&place, &spawns, mode, None, asked)?;
                self.asked_for(id, o.select);
                Ok(Value::Null)
            }
            Request::List => Ok(json!(*self.workspaces)),
            Request::Get(id) => Ok(json!(
                // None, with no workspace to be the current one.
                id.or(self.workspaces.current_id()).and_then(|id| self.workspaces.by_id(id))
            )),
            Request::Select(id) => {
                self.select_workspace(id)?;
                Ok(Value::Null)
            }
            Request::SetLayout(id, layout) => {
                self.workspaces.change_group_of(id, None, Act::SetMode { mode: layout })
                    .ok_or("workspace does not exist")?;
                Ok(Value::Null)
            }
            Request::CreatePane(options) => {
                let mut spawn = options.spawn();
                spawn.validate()?;
                let target = options.workspace.or(self.workspaces.current_id()).ok_or(NO_WORKSPACE)?;
                if self.workspaces.by_id(target).is_none() {
                    return Err("workspace does not exist".into());
                }
                spawn.place = Some(self.workspaces.place_of(target));
                let spawn = self.beside_active(spawn);
                // It is here when its daemon says its shell runs.
                self.workspaces.place_pane(spawn, target, None, true)?;
                Ok(Value::Null)
            }
            Request::ClosePane(id) => {
                let at = PaneId::try_from(id).ok().and_then(|id| self.workspaces.whose(id)).ok_or("pane does not exist")?;
                self.workspaces.close_tiled(at)?;
                Ok(Value::Null)
            }
            Request::FocusPane(id) => {
                let at = PaneId::try_from(id).ok().and_then(|id| self.workspaces.whose(id)).ok_or("pane does not exist")?;
                let (target, id) = (at.workspace, at.pane);
                self.select_workspace(target)?;
                if self.workspaces.focused_id() != Some(id) {
                    self.workspaces.change_group_of(target, None, Act::Focus { pane: id });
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
                    .flat_map(|w| w.tiled().panes.iter().map(
                        move |id| json!({"id":id,"workspace":w.id,"focused":w.tiled().focused==Some(*id)})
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
                self.workspaces.set_appearance(id, &a)?;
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
                SelectWorkspace(index) => match self.workspaces.numbered(index).map(|w| w.id) {
                    Some(id) => self.select_workspace(id)?,
                    None if index < workspace::SLOTS => return Err(format!("no workspace has the number {index}")),
                    None => return Err(no_such_number()),
                },
                WorkspacePicker => self.open_workspace_picker(ctx, None),
                RenameWorkspace => self.rename_workspace_prompt(current),
                DetachWorkspace => self.detach_workspace(current)?,
                EndWorkspace => self.workspaces.end_workspace(current)?,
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
                SwapWorkspace => self.swap_workspace_prompt(current),
                SwapWorkspaceTo(index) => {
                    if index >= workspace::SLOTS {
                        return Err(no_such_number());
                    }
                    self.workspaces.swap(current, index);
                }
                // Creates in the group that has focus: one more pane in the
                // float while one is shown.
                CreatePane => {
                    if let Some(float) = self.workspaces.visible_float().map(|float| float.id) {
                        let spawn = self.beside_active(Default::default());
                        self.workspaces.place_pane(spawn, current, Some(float), true)?;
                    } else {
                        self.workspace_request(Request::CreatePane(Default::default()), gl)?;
                    }
                }
                ClosePane => {
                    if let Some(float) = self.workspaces.visible_float() {
                        // The pane the float has focus on: the float goes
                        // with its last pane, which is its daemon's to say.
                        let pane = float.arranged.focused.ok_or("pane does not exist")?;
                        if !self.workspaces.ask_to_close(PaneAt { workspace: current, pane }) {
                            return Err(NOT_ASKED.into());
                        }
                    } else if let Some(pane) = self.workspaces.focused_id() {
                        self.workspaces.close_tiled(PaneAt { workspace: current, pane })?;
                    }
                }
                FloatOrTilePane => {
                    if let Some(float) = self.workspaces.visible_float().map(|float| float.id) {
                        self.workspaces.tile_float(FloatAt { workspace: current, float })?;
                    } else if let Some(pane) = self.workspaces.focused_id() {
                        self.workspaces.float_tiled(PaneAt { workspace: current, pane })?;
                    }
                }
                MoveToMain => {
                    self.workspaces.change_group(Act::MoveToMain);
                }
                SetTile => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::Tile })),
                SetTileReversed => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::TileReversed })),
                SetMonocle => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::Monocle })),
                SetDeck => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::Deck })),
                SetGrid => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::Grid })),
                SetHorizontalGrid => drop(self.workspaces.change_group(Act::SetMode { mode: Layout::HorizontalGrid })),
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
        if let Some(shown) = self.workspaces.current().filter(|w| w.layout.visible.is_some()) {
            let (shown, beside) = (shown.id, [shown.float_beside(false), shown.float_beside(true)]);
            if moving && far {
                self.workspaces.change_group(Act::MoveFar { motion });
                return;
            }
            let changed = self.workspaces.change_group(Act::Navigate { motion, moving });
            if !changed && !moving {
                let next = matches!(motion, Motion::Down | Motion::Right);
                let float = beside[usize::from(next)];
                self.workspaces.show_float(shown, float);
            }
            return;
        }
        if far {
            self.workspaces.change_group(Act::MoveFar { motion });
            return;
        }
        self.workspaces.change_group(Act::Navigate { motion, moving });
    }
    fn workspace_bar_detail(&self, font: &egui::FontId) -> egui::text::LayoutJob {
        let palette = crate::colors::palette();
        let mut job = egui::text::LayoutJob::default();
        // Of the group the pane keys act on: the shown float's, if any.
        let Some(w) = self.workspaces.active_group() else { return job };
        let pane = w.pane_number();
        let mut append = |text: &str, color: egui::Color32| {
            job.append(text, 0.0, egui::TextFormat::simple(font.clone(), color));
        };
        // As wide as the longest tag, so that what is left of it stays
        // where it is when the layout changes.
        append(&format!("{:>2}", w.layout.tag()), palette.accent);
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
        // A cell for each workspace that has a number, and one more while
        // one has none.
        let numbered = self.workspaces.iter().filter(|w| w.index.is_some()).count();
        let cells = numbered + usize::from(numbered < self.workspaces.len());
        (cells as f32 * (WORKSPACE_CELL * scale + WORKSPACE_GAP)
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
        let fits = ((strip.width() + WORKSPACE_GAP) / pitch).floor().max(1.0) as usize;
        // A cell for each workspace that has a number, in the order of
        // their numbers: a number nothing has is not shown, and is seen to
        // be free by not being there. After them one cell for the
        // workspaces that have no number, or that there is no room for.
        let current = self.workspaces.current_id();
        let numbered = self.workspaces.iter().filter(|w| w.index.is_some()).count();
        let overflow = numbered < self.workspaces.len() || numbered > fits;
        let visible = if overflow {
            fits.saturating_sub(1).max(1).min(numbered)
        } else {
            numbered
        };
        // With no room for them all, those up to the current one. The
        // numbered ones are first in the list.
        let at = self.workspaces.iter().take(numbered).position(|w| Some(w.id) == current).unwrap_or(0);
        let start = (at + 1).saturating_sub(visible);
        let hidden = self.workspaces.len() - visible;
        let used = ((visible + usize::from(overflow)) as f32 * pitch - WORKSPACE_GAP).max(0.0);
        let origin = (strip.right() - used).max(strip.left());
        let pill_fill = egui::Color32::from_white_alpha(26);
        let hover_fill = egui::Color32::from_white_alpha(44);
        let mut selected = None;
        for (cell_at, w) in self.workspaces.iter().skip(start).take(visible).enumerate() {
            let Some(number) = w.index else { continue };
            let cell = egui::Rect::from_min_size(
                egui::pos2(origin + cell_at as f32 * pitch, strip.top()),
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
            // Active is filled with the accent, and the others with a
            // fill of their own.
            let (fill, color) = if Some(w.id) == current {
                (palette.accent, palette.background)
            } else if response.hovered() {
                (hover_fill, palette.text)
            } else {
                (pill_fill, palette.text)
            };
            painter.rect_filled(cell, 4.0, fill);
            // The last is shown as its key is.
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                number.to_string(),
                font.clone(),
                color,
            );
            if response.clicked() {
                selected = Some(w.id);
            }
            response.on_hover_text(format!(
                "{} · {} · {} panes",
                w.name().as_deref().map_or_else(|| number.to_string(), |name| format!("{number}: {name}")),
                w.tiled().layout.tag(),
                w.tiled().panes.len()
            ));
        }
        if overflow && (fits > 1 || visible == 0) {
            let cell = egui::Rect::from_min_size(
                egui::pos2(origin + visible as f32 * pitch, strip.top()),
                egui::vec2(cell_width, strip.height()),
            );
            let response = ui
                .interact(cell, ui.id().with("workspace-overflow"), egui::Sense::CLICK)
                .on_hover_text("All workspaces");
            // Filled as a number's cell is while the workspace shown has
            // no number.
            let active = self.workspaces.current().is_some_and(|w| w.index.is_none());
            if active {
                painter.rect_filled(cell, 4.0, palette.accent);
            } else if response.hovered() {
                painter.rect_filled(cell, 4.0, hover_fill);
            }
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                format!("+{hidden}"),
                egui::FontId::monospace((WORKSPACE_FONT_SIZE - 2.0) * scale),
                if active { palette.background } else { palette.muted_text },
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
    /// What is done before a frame is built: see `ShownWorkspaces::before_frame`.
    pub(crate) fn before_frame(&mut self) {
        crate::grid::Library::threads(&*self.app).collect();
        if self.workspaces.before_frame() {
            self.context.request_repaint();
        }
    }
    /// Ask the daemon of a waiting session to let this window show it:
    /// see `ShownWorkspaces::attach_session`.
    pub(super) fn attach_session(&mut self, held: &crate::session::Held, slot: Option<usize>) -> Result<(), String> {
        // Nothing looks at the session once it is shown.
        self.miniature.close(&mut self.workspaces);
        let id = self.workspaces.attach_session(held, slot)?;
        self.asked_for(id, true);
        Ok(())
    }
    /// Take a workspace out of this window and leave its session
    /// waiting in the daemon: see `ShownWorkspaces::detach_workspace`.
    pub(super) fn detach_workspace(&mut self, id: u64) -> Result<(), String> {
        self.workspaces.detach_workspace(id)?;
        self.context.request_repaint();
        Ok(())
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
        // A page that has the keyboard has it within this window.
        let web_focused = self.web_focused();
        if !web_focused && ui.input(|i| i.viewport().focused == Some(false)) {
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
        for pane in self.workspaces.terminals_mut() {
            pane.workspace_bounds = Some(content);
        }
        let Some(shown) = self.workspaces.current() else { return };
        let shown_id = shown.id;
        // One its daemon has not said the layout of has no pane, and says
        // that it waits, or why it is not shown.
        let (unanswered, says) = (shown.unshown.is_some(), shown.says());
        let floating_style = self.appearance_of(shown.appearance().as_ref()).clone();
        let style = floating_style.tiled(shown.tiled().panes.len());
        let scale = ctx.pixels_per_point();
        let floating_active = self.workspaces.visible_float().is_some();
        let focused_window = web_focused || ui.input(|i| i.viewport().focused.unwrap_or(false));
        let picker_active = !self.pages.is_empty();
        let rects = shown.tiled().rectangles(content, false, &style);
        let framed = shown.tiled().spaced(content, false, &style);
        let floating_rect = self.floating_rect_for(content);
        self.workspaces.say_space(content, floating_rect, scale, &self.picker_bindings.workspace_appearance);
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
                    self.workspaces.give_focus(*id);
                }
            }
        }
        // The pane with focus in the shown float.
        let float_focus = self.workspaces.visible_float().and_then(|float| float.arranged.focused);
        let float_focused_rect = float_rects.iter().find(|(id, _)| float_focus == Some(*id)).copied();
        let focus = self.workspaces.focused_id();
        // Activate the destination first: deactivating the old pane first can
        // briefly blur the shared native app and wake every terminal renderer.
        let target = self.workspaces.active_pane();
        if let Some(pane) = target {
            if let Some(p) = self.workspaces.terminal_mut(pane) {
                p.set_active(&ctx, true, focused_window);
            }
        }
        let target_id = target;
        for w in self.workspaces.iter_mut() {
            let workspace = w.id;
            for (pane, p) in w.live_mut() {
                if target_id != Some(PaneAt { workspace, pane }) {
                    p.set_active(&ctx, false, focused_window);
                }
            }
        }
        // A key table that moves marks what its keys act on, the focused
        // pane of the shown float or of the tiled panes, with the sides it
        // can move toward.
        let focused_rect = rects.iter().find(|(id, _)| focus == Some(*id));
        let overlay = if self.key_table_moves() {
            let sides = if floating_active {
                self.workspaces.active_group().map(|group| group.move_sides(floating_rect, true, &floating_style))
            } else {
                self.workspaces.current().map(|shown| shown.tiled().move_sides(content, false, &style))
            };
            let sides = sides.unwrap_or_default();
            KeyOverlay::Move { sides }
        } else {
            KeyOverlay::None
        };
        // The move overlay replaces the focus highlight, which is the same colour
        // in some themes and would compete with them. A window without focus
        // highlights no pane.
        let marked = focused_window && overlay.is_none();
        let painter_factory = PainterFactory::new(self.app.clone(), gl);
        let webs = self.place_webs(&ctx, &painter_factory, shown_id, &rects, &float_rects, &style, &floating_style, picker_active);
        if unanswered {
            ui.painter().rect_filled(content, 0.0, crate::colors::palette().background);
        }
        if let Some(says) = &says {
            super::empty::say(ui.painter(), content, says);
        }
        // What waits and says nothing yet says so when it has waited long
        // enough, with nothing else to draw the window for.
        if let Some(left) = self.workspaces.quiet_for() {
            ctx.request_repaint_after(left);
        }
        // What the trial shows in the panes without focus.
        let focused_at = focus.map(|pane| PaneAt { workspace: shown_id, pane });
        let trial_page = self
            .trial
            .as_ref()
            .and_then(|_| self.workspaces.terminal(focused_at?)?.terminal().page());
        for (id, r) in &rects {
            if r.width() < 1.0 || r.height() < 1.0 {
                continue;
            }
            if framed {
                let highlight = focus == Some(*id) && !floating_active && marked;
                style.paint_frame(ui.painter(), *r, highlight);
            }
            let padding = style
                .padding
                .min((r.width().min(r.height()) - 1.0).max(0.0) / 2.0);
            let inner = r.shrink(padding);
            ui.painter()
                .rect_filled(*r, style.corner_radius, crate::colors::palette().background);
            if let Some(p) = self.workspaces.terminal_mut(PaneAt { workspace: shown_id, pane: *id }) {
                p.update_modes(&ctx);
                if p.resize(inner, scale) {
                    p.refresh_decorations();
                }
                let radius = (style.corner_radius - padding).max(0.0) * scale;
                p.terminal().set_corner_radius(radius);
                let mut callback = p.terminal().paint_callback();
                if let (Some(trial), Some(page)) = (&mut self.trial, &trial_page)
                    && focus != Some(*id)
                {
                    let at = PaneAt { workspace: shown_id, pane: *id };
                    let (size, scale, _) = p.terminal().drawn_for();
                    match trial.show(&self.app, gl, at, size, scale, radius, page, focused_window && !floating_active) {
                        Ok(grid) => callback = grid,
                        Err(error) => crate::error_log::error("trial", "A pane's rows could not be drawn", &error),
                    }
                }
                ui.painter().add(egui::PaintCallback { rect: inner, callback });
            }
            if let Some(web) = webs.iter().find(|web| web.at == (PaneAt { workspace: shown_id, pane: *id })) {
                web.paint(ui);
            }
            // One with no shell yet, or that will have none, says so.
            if let Some(says) = self.workspaces.waiting(PaneAt { workspace: shown_id, pane: *id }).and_then(|waiting| waiting.says()) {
                super::empty::say(ui.painter(), inner, &says);
            }
        }
        if let Some(trial) = &mut self.trial {
            let panes: Vec<_> = rects.iter().map(|(pane, _)| PaneAt { workspace: shown_id, pane: *pane }).collect();
            trial.keep(&panes);
            if let Some(page) = &trial_page
                && let Some(p) = focused_at.and_then(|at| self.workspaces.terminal(at))
            {
                trial.check(&self.app, gl, p.terminal(), page);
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
        let hidden = self.workspaces.current().filter(|w| match w.tiled().layout {
            Layout::Monocle => w.tiled().panes.len() > 1,
            Layout::Deck => w.tiled().panes.len() > 2,
            _ => false,
        });
        if let Some(w) = hidden.filter(|_| !floating_active) {
            if let Some((_, r)) = focused_rect {
                Self::paint_pane_dots(ui.painter(), *r, w.tiled().pane_number(), w.tiled().panes.len());
            }
        }
        for (id, r) in &rects {
            if floating_active || focus != Some(*id) {
                if let Some(p) = self.workspaces.terminal_mut(PaneAt { workspace: shown_id, pane: *id }) {
                    p.show_background_overlays(&ctx, &painter_factory, *r);
                }
            }
        }
        for (id, r) in &float_rects {
            let inner = floating_style.content_rect(*r);
            if let Some(p) = self.workspaces.terminal_mut(PaneAt { workspace: shown_id, pane: *id }) {
                p.update_modes(&ctx);
                if p.resize(inner, scale) {
                    p.refresh_decorations();
                }
                let padding = (r.width() - inner.width()) / 2.0;
                p.terminal().set_corner_radius((floating_style.corner_radius - padding).max(0.0) * scale);
            }
        }
        if let Some(a) = shortcut {
            self.execute_action(a, floating_active, &ctx, gl);
        }
        let origin = self.workspaces.active_pane();
        let bounds = if self.workspaces.visible_float().is_some() {
            float_focused_rect.map(|(_, r)| floating_style.content_rect(r))
        } else {
            self.workspaces.focused_id().and_then(|id| {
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
            for w in self.workspaces.iter_mut() {
                let workspace = w.id;
                for (pane, p) in w.live_mut() {
                    let at = PaneAt { workspace, pane };
                    p.handle_pipe_requests(&ctx, &bindings, origin == Some(at));
                }
            }
        }
        let mut action = None;
        // Escape dismisses the window's toasts along with the focused pane's.
        let window_toasts = !self.toasts.is_empty();
        let mut toasts_dismissed = false;
        let windowed = !self.pages.is_empty();
        if let (Some(origin), Some(bounds)) = (origin, bounds) {
            let bindings = self.picker_bindings.clone();
            if let Some(p) = self.workspaces.terminal_mut(origin) {
                toasts_dismissed = !consumed
                    && (p.terminal().has_toasts() || window_toasts)
                    && p.escape_dismisses_toasts()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if toasts_dismissed {
                    p.dismiss_toasts();
                }
                let input = if windowed {
                    // The window's picker has the keys; what the pane shows
                    // stays beneath it.
                    p.show_background_overlays(&ctx, &painter_factory, bounds);
                    super::pane::PaneInput {
                        keyboard_blocked: true,
                        suppress_forward: true,
                        action: None,
                    }
                } else {
                    p.handle_input(ui, &painter_factory, bounds, &bindings)
                };
                p.forward_input(
                    ui,
                    bounds,
                    input.keyboard_blocked || consumed,
                    input.suppress_forward || consumed,
                );
                action = input.action;
                p.show_toasts(&ctx, bounds);
            } else if !windowed && !consumed && !egui::Popup::is_any_open(&ctx) {
                toasts_dismissed = window_toasts && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if let Some(web) = self.web(origin) {
                    web.keys(&ctx);
                }
            }
            self.run_picker_callback(origin, gl, &ctx);
        }
        if toasts_dismissed {
            self.toasts.clear();
        }
        if let Some(action) = action {
            self.execute_action(action, self.workspaces.visible_float().is_some(), &ctx, gl);
        }
        if let Some(action) = self.show_window_picker(&ctx, content, bounds, gl) {
            self.execute_action(action, self.workspaces.visible_float().is_some(), &ctx, gl);
        }
        // The selected workspace, small, in the picker's preview.
        self.show_miniature(&ctx, content, gl);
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
            marked,
            &webs,
        );
        for p in self.workspaces.terminals_mut() {
            p.terminal().drain_clipboard(&ctx);
        }
        self.answer_laters(&ctx);
        // Last, before anything is drawn: a held copy that nothing reads
        // any more, closed this frame on this pane or another, is let go.
        for p in self.workspaces.terminals_mut() {
            p.settle_snapshot();
        }
        self.toasts
            .show(&ctx, content, egui::Id::new("window-toasts"), None, 0.0);
    }
}
#[cfg(test)]
mod tests {
    use super::WorkspaceAction;

    #[test]
    fn workspace_action_names_round_trip() {
        let indexed = [
            WorkspaceAction::SelectWorkspace(3),
            WorkspaceAction::SelectWorkspace(0),
            WorkspaceAction::SwapWorkspaceTo(2),
            WorkspaceAction::SwapWorkspaceTo(0),
        ];
        for action in WorkspaceAction::ALL.iter().copied().chain(indexed) {
            assert_eq!(WorkspaceAction::parse(&action.name()), Some(action));
        }
        assert_eq!(
            WorkspaceAction::parse("SetHorizontalDeck"),
            Some(WorkspaceAction::SetHorizontalGrid)
        );
        for invalid in [
            "",
            "focusleft",
            "SelectWorkspace:",
            "SelectWorkspace:03",
            "SwapWorkspace:+3",
            "SwapWorkspace:",
            "SwapWorkspace:two",
            "MoveToWorkspace:1",
            "Unknown",
            // A workspace is started from a folder of the picker.
            "CreateWorkspace",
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
        assert_eq!(WorkspaceAction::SwapWorkspace.label(), "Swap workspace");
        assert_eq!(WorkspaceAction::SwapWorkspaceTo(2).label(), "Swap workspace 2");
    }
    /// What is typed where `SwapWorkspace` asks is a number a workspace
    /// can have: 1 to 9, or 0 for the tenth.
    #[test]
    fn a_swap_takes_a_number_a_workspace_can_have() {
        assert_eq!(super::swap_index("2"), Ok(2));
        assert_eq!(super::swap_index("0"), Ok(0));
        for typed in ["10", "11", "-1", "two", "2.5", "2 3"] {
            let why = format!("{typed:?} is not a workspace number: workspaces are numbered 1 to 9, and 0");
            assert_eq!(super::swap_index(typed), Err(why));
        }
    }
}

/// Why nothing was done: it is done in a workspace, and the window has
/// none.
pub(crate) const NO_WORKSPACE: &str = "the window has no workspace";

/// Why nothing was done: what a workspace holds and how it is laid out is
/// its session daemon's to change, and that daemon could not be asked.
pub(crate) const NOT_ASKED: &str = "The workspace's session daemon cannot be asked just now.";


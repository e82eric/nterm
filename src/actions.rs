use crate::picker::config::{BindingTarget, Bindings, KeyBinding};
use crate::terminal::workspace_ui::WorkspaceAction;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AppAction {
    Workspace(WorkspaceAction),
    /// Picker results that refer to window-local IDs, not config indexes.
    SelectWorkspaceId(u64),
    /// Take a workspace of this window out of it; its shells stay in the
    /// daemon.
    DetachWorkspaceId(u64),
    /// End every shell in a workspace of this window.
    EndWorkspaceId(u64),
    /// End every shell of a session waiting in the daemon, by its name.
    EndSession(crate::session::Held),
    /// Call a workspace of this window `name`; nothing takes its name away.
    RenameWorkspace { id: u64, name: String },
    /// Give a workspace of this window the index typed: it changes places
    /// with the one that has it.
    SwapWorkspace { id: u64, index: String },
    /// Do what a row of the picker of workspaces does, so that the
    /// workspace has the number `index`: the row's own action is kept
    /// with it. See `TerminalView::open_on_number`.
    OpenOnNumber { what: Box<AppAction>, index: usize },
    /// Make a workspace whose first shell starts in a directory, and go to
    /// it: a folder of that place, where the workspace then is.
    CreateWorkspaceIn(crate::session::Place, String),
    /// Show a session waiting in the session daemon as a workspace. The
    /// name is the daemon's; empty for the shells no session describes.
    AttachSession(crate::session::Held),
    /// Show, in the picker of workspaces, what that place has: its sessions
    /// and the folders one can be started in. It is connected to first.
    PlacePage(crate::session::Place),
    /// Show, on top of the picker of workspaces, a page of the folders in
    /// one folder of that place, which is first in it; with no folder, of
    /// the place's drives. It takes the place of another such page.
    FolderPage(crate::session::Place, Option<String>),
    /// Show the page of the folder above the one the page of folders
    /// lists, or of the drives above a drive, or from a page of the picker
    /// itself. Nothing on the page of the drives.
    FolderUp,
    ReloadConfig,
    NewWindow,
    ShowMessages,
    OpenErrorLog,
    /// Show what the window and each session daemon were built from: see
    /// `about`.
    ShowAbout,
    OpenThemePicker,
    ApplyTheme(String),
    /// A row of the palette: that float, of the workspace the palette
    /// was opened in.
    RestoreFloatingPane(crate::terminal::workspace::FloatAt),
    CreateFloatingPane,
    ToggleFloatingPane,
    /// The web pane spike: show its page over the active pane, or close
    /// the one that shows. See `web_pane`.
    ToggleWebPane,
    OpenPicker(String),
    /// Show again the picker the session daemon last showed over the pane,
    /// with the rows it had and what was typed.
    ResumePicker,
    /// A named picker that opens over the window: its source is a command
    /// palette, the themes or the messages (`Source::opens_on_window`).
    OpenWindowPicker(String),
    /// A row of the picker of workspaces that the configuration adds: show
    /// the named picker as a page of the window's, on top of the one
    /// showing.
    WindowPage(String),
    OpenSearch,
    EnterCopyMode,
    ExitCopyMode,
    /// Open a quick select: the built-in one, or a `quick_selects` entry by name.
    OpenQuickSelect(Option<String>),
    PreviousCommand,
    NextCommand,
    /// Enter copy mode if needed and scroll one row, like Ctrl+Y / Ctrl+E.
    ScrollLineUp,
    ScrollLineDown,
    /// Make a `key_tables` entry the active keys until `ExitKeyTable` or
    /// Escape: its keys run their actions and other keys are ignored.
    EnterKeyTable(String),
    ExitKeyTable,
    Lua(String),
}

/// Something to do with a picker's selected row other than what choosing
/// it does. The picker lists them as its actions for the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowCommand {
    /// Call the row's workspace what is typed: see `asks` and `answered`.
    RenameWorkspace,
    /// Give the row's workspace the number typed, and stay where the
    /// window is.
    SwapWorkspace,
    /// Open what the row is, on the number typed.
    OpenOn,
    DetachWorkspace,
    EndWorkspace,
    /// Show what is in the row's folder, as a page.
    OpenFolder,
    /// Show the folder above the one the page lists: see
    /// `AppAction::FolderUp`.
    ParentFolder,
}

impl RowCommand {
    /// What the picker of workspaces and sessions offers for a row, in the
    /// order the actions list has them.
    pub(crate) const WORKSPACE: [Self; 5] = [
        Self::RenameWorkspace,
        Self::SwapWorkspace,
        Self::OpenOn,
        Self::DetachWorkspace,
        Self::EndWorkspace,
    ];

    /// What the picker of workspaces itself offers for a row: those, and
    /// what is done with a folder's.
    pub(crate) const LISTING: [Self; 7] = [
        Self::RenameWorkspace,
        Self::SwapWorkspace,
        Self::OpenOn,
        Self::DetachWorkspace,
        Self::EndWorkspace,
        Self::OpenFolder,
        Self::ParentFolder,
    ];

    /// Whether the picker stays open through the command, as it does
    /// through a copy: its rows are given again and it says what was done.
    pub(crate) fn keeps_picker(self) -> bool {
        matches!(self, Self::DetachWorkspace | Self::EndWorkspace)
    }

    /// What the picker says once the command has been done to `row`.
    /// Nothing of a session that waits: its daemon ends it, if nothing
    /// shows it by then, and has only been asked. Its row going says it
    /// was, and the daemon says when it was not.
    pub(crate) fn done(self, row: &Entry) -> Option<String> {
        let what = match (self, &row.action) {
            (Self::DetachWorkspace, AppAction::SelectWorkspaceId(_)) => "Detached",
            (Self::EndWorkspace, AppAction::SelectWorkspaceId(_)) => "Closed",
            _ => return None,
        };
        let name = row.cells.first().map_or("", String::as_str);
        Some(match name.is_empty() {
            true => format!("{what} workspace {}", row.label),
            false => format!("{what} workspace {} ({name})", row.label),
        })
    }

    /// The key that does the command to the selected row without its being
    /// chosen from the picker's list of them. Chords the picker and the
    /// field typed in have no use for: Ctrl+X never arrives as a key, being
    /// that field's cut.
    pub(crate) fn key(self) -> Option<(egui::Modifiers, egui::Key)> {
        match self {
            Self::RenameWorkspace | Self::SwapWorkspace | Self::OpenOn => None,
            Self::DetachWorkspace => Some((egui::Modifiers::CTRL, egui::Key::D)),
            Self::EndWorkspace => Some((egui::Modifiers::CTRL, egui::Key::Q)),
            Self::OpenFolder => Some((egui::Modifiers::NONE, egui::Key::Tab)),
            Self::ParentFolder => Some((egui::Modifiers::CTRL, egui::Key::U)),
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::RenameWorkspace => "Rename",
            Self::SwapWorkspace => "Change its number (swaps with the one that has it)",
            Self::OpenOn => "Open on a number (swaps with the one that has it)",
            Self::DetachWorkspace => "Detach (its shells keep running)",
            Self::EndWorkspace => "Close (ends its shells)",
            Self::OpenFolder => "Show the folders in it",
            Self::ParentFolder => "Show the folder above, or the drives",
        }
    }

    /// What is before the text the command asks for, and what is said
    /// while none is typed, for a command that asks for text among the
    /// row's actions: see `answered`.
    pub(crate) fn asks(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::RenameWorkspace => Some(("Name:", "nothing, for no name")),
            Self::SwapWorkspace => Some(("Number:", "1 to 9, or 0")),
            Self::OpenOn => Some(("Open on:", "1 to 9, or 0")),
            Self::DetachWorkspace | Self::EndWorkspace | Self::OpenFolder | Self::ParentFolder => None,
        }
    }

    /// The action for a row that `row` is the action of. `None` for a row
    /// the command has nothing to do with: a waiting session is detached
    /// already, and a command that asks for text does nothing until it
    /// has it.
    pub(crate) fn of(self, row: &Entry) -> Option<AppAction> {
        match (self, &row.action) {
            (Self::DetachWorkspace, AppAction::SelectWorkspaceId(id)) => {
                Some(AppAction::DetachWorkspaceId(*id))
            }
            (Self::EndWorkspace, AppAction::SelectWorkspaceId(id)) => {
                Some(AppAction::EndWorkspaceId(*id))
            }
            (Self::EndWorkspace, AppAction::AttachSession(id)) => {
                Some(AppAction::EndSession(id.clone()))
            }
            (Self::OpenFolder, AppAction::CreateWorkspaceIn(place, folder)) => {
                Some(AppAction::FolderPage(place.clone(), Some(folder.clone())))
            }
            // Above what the page lists, whichever row is selected.
            (Self::ParentFolder, _) => Some(AppAction::FolderUp),
            _ => None,
        }
    }

    /// The action for `row` once `text` has been typed for a command that
    /// `asks` for it. `None` for a row the command has nothing to do with:
    /// a waiting session is named and numbered where it is shown, and a
    /// row that makes a new one is neither a workspace nor a session. No
    /// number typed does nothing, and what is not a number is refused as a
    /// number no workspace can have is.
    pub(crate) fn answered(self, row: &Entry, text: String) -> Option<AppAction> {
        match (self, &row.action) {
            (Self::RenameWorkspace, AppAction::SelectWorkspaceId(id)) => {
                Some(AppAction::RenameWorkspace { id: *id, name: text })
            }
            (Self::SwapWorkspace, AppAction::SelectWorkspaceId(id)) => {
                Some(AppAction::SwapWorkspace { id: *id, index: text })
            }
            (
                Self::OpenOn,
                what @ (AppAction::SelectWorkspaceId(_) | AppAction::AttachSession(_) | AppAction::CreateWorkspaceIn(..)),
            ) => {
                let text = text.trim();
                if text.is_empty() {
                    return None;
                }
                let index = text.parse().unwrap_or(usize::MAX);
                Some(AppAction::OpenOnNumber { what: Box::new(what.clone()), index })
            }
            _ => None,
        }
    }
}

impl AppAction {
    /// Whether a held key runs this action again on each auto-repeat.
    pub(crate) fn allows_key_repeat(&self) -> bool {
        match self {
            Self::Workspace(action) => action.allows_key_repeat(),
            Self::ScrollLineUp | Self::ScrollLineDown => true,
            _ => false,
        }
    }
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        if let Some(action) = WorkspaceAction::parse(name) {
            return Some(Self::Workspace(action));
        }
        if let Some(table) = name.strip_prefix("EnterKeyTable:") {
            return Some(Self::EnterKeyTable(table.to_owned()));
        }
        Some(match name {
            "ExitKeyTable" => Self::ExitKeyTable,
            "ReloadConfig" => Self::ReloadConfig,
            "NewWindow" => Self::NewWindow,
            "ShowMessages" => Self::ShowMessages,
            "OpenErrorLog" => Self::OpenErrorLog,
            "ShowAbout" => Self::ShowAbout,
            "OpenThemePicker" => Self::OpenThemePicker,
            "CreateFloatingPane" => Self::CreateFloatingPane,
            "ToggleFloatingPane" => Self::ToggleFloatingPane,
            "ToggleWebPane" => Self::ToggleWebPane,
            "OpenSearch" => Self::OpenSearch,
            "ResumePicker" => Self::ResumePicker,
            "EnterCopyMode" => Self::EnterCopyMode,
            "ExitCopyMode" => Self::ExitCopyMode,
            "OpenQuickSelect" => Self::OpenQuickSelect(None),
            "PreviousCommand" => Self::PreviousCommand,
            "NextCommand" => Self::NextCommand,
            "ScrollLineUp" => Self::ScrollLineUp,
            "ScrollLineDown" => Self::ScrollLineDown,
            _ => return None,
        })
    }

    /// Whether it does anything in a window with no workspace: what is the
    /// window's own, what the rows of the picker of workspaces do there,
    /// and the command palette, the theme picker and the messages picker,
    /// which open over it. Every other action is about a workspace or a
    /// pane of one.
    pub(crate) fn without_workspace(&self) -> bool {
        match self {
            Self::NewWindow
            | Self::ReloadConfig
            | Self::ApplyTheme(_)
            | Self::ShowMessages
            | Self::OpenErrorLog
            | Self::ShowAbout
            | Self::OpenThemePicker
            | Self::OpenWindowPicker(_)
            | Self::WindowPage(_)
            | Self::CreateWorkspaceIn(..)
            | Self::AttachSession(_)
            | Self::PlacePage(_)
            | Self::FolderPage(..)
            | Self::FolderUp
            | Self::OpenOnNumber { .. }
            | Self::EndSession(_) => true,
            Self::Workspace(_)
            | Self::SelectWorkspaceId(_)
            | Self::DetachWorkspaceId(_)
            | Self::EndWorkspaceId(_)
            | Self::RenameWorkspace { .. }
            | Self::SwapWorkspace { .. }
            | Self::RestoreFloatingPane(_)
            | Self::CreateFloatingPane
            | Self::ToggleFloatingPane
            | Self::ToggleWebPane
            | Self::OpenPicker(_)
            | Self::ResumePicker
            | Self::OpenSearch
            | Self::EnterCopyMode
            | Self::ExitCopyMode
            | Self::OpenQuickSelect(_)
            | Self::PreviousCommand
            | Self::NextCommand
            | Self::ScrollLineUp
            | Self::ScrollLineDown
            | Self::EnterKeyTable(_)
            | Self::ExitKeyTable
            | Self::Lua(_) => false,
        }
    }
    pub(crate) fn is_global(&self) -> bool {
        matches!(
            self,
            Self::Workspace(_)
                | Self::SelectWorkspaceId(_)
                | Self::RenameWorkspace { .. }
                | Self::CreateWorkspaceIn(..)
                | Self::SwapWorkspace { .. }
                | Self::OpenOnNumber { .. }
                | Self::DetachWorkspaceId(_)
                | Self::EndWorkspaceId(_)
                | Self::EndSession(_)
                | Self::AttachSession(_)
                | Self::PlacePage(_)
                | Self::FolderPage(..)
                | Self::FolderUp
                | Self::NewWindow
                | Self::ReloadConfig
                | Self::ShowMessages
                | Self::OpenErrorLog
                | Self::ShowAbout
                | Self::OpenThemePicker
                | Self::OpenWindowPicker(_)
                | Self::WindowPage(_)
                | Self::ApplyTheme(_)
                | Self::RestoreFloatingPane(_)
                | Self::CreateFloatingPane
                | Self::ToggleFloatingPane
                | Self::ToggleWebPane
                | Self::EnterKeyTable(_)
                | Self::ExitKeyTable
        )
    }
}

#[derive(Default)]
pub(crate) struct ActionContext {
    pub(crate) copying: bool,
    pub(crate) picker: bool,
    pub(crate) search: bool,
    pub(crate) quick_select: bool,
    pub(crate) palette: bool,
}

impl ActionContext {
    pub(crate) fn allows(&self, action: &AppAction, mods: egui::Modifiers) -> bool {
        if self.palette {
            return false;
        }
        if (self.picker || self.search || self.quick_select) && !mods.ctrl && !mods.alt {
            return false;
        }
        if action.is_global() {
            return true;
        }
        if self.picker {
            return false;
        }
        if self.quick_select {
            // The same shortcut closes it again.
            return matches!(action, AppAction::OpenQuickSelect(_));
        }
        if self.search {
            return *action == AppAction::OpenSearch;
        }
        if *action == AppAction::ExitCopyMode {
            return self.copying;
        }
        true
    }
}

pub(crate) fn default_bindings() -> Vec<KeyBinding> {
    let keys = [
        ("n", "CTRL|SHIFT", "NewWindow"),
        ("e", "CTRL|SHIFT", "ToggleFloatingPane"),
        ("w", "CTRL|SHIFT", "ClosePane"),
        ("/", "CTRL|SHIFT", "OpenSearch"),
        ("m", "CTRL|SHIFT", "EnterCopyMode"),
        ("r", "CTRL|SHIFT", "EnterKeyTable:move"),
        ("Space", "ALT", "OpenQuickSelect"),
        ("ArrowUp", "CTRL|SHIFT", "PreviousCommand"),
        ("ArrowDown", "CTRL|SHIFT", "NextCommand"),
        ("ArrowUp", "CTRL", "ScrollLineUp"),
        ("ArrowDown", "CTRL", "ScrollLineDown"),
    ]
    .into_iter()
    .map(|(key, mods, action)| KeyBinding {
        trigger: crate::config::keybindings::BindingTrigger::Key(
            crate::config::keybindings::parse_key(key).expect("known default key"),
        ),
        description: String::new(),
        mods: crate::config::keybindings::parse_modifiers(mods).expect("known default modifiers"),
        action: BindingTarget::Action(AppAction::from_name(action).expect("known default action")),
    })
    .collect::<Vec<_>>();
    let mut keys = keys;
    keys.extend(crate::terminal::workspace_ui::default_bindings());
    keys
}

pub(crate) fn shortcut_label(key: egui::Key, mods: egui::Modifiers) -> String {
    let mut parts = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl".to_owned());
    }
    if mods.shift {
        parts.push("Shift".to_owned());
    }
    if mods.alt {
        parts.push("Alt".to_owned());
    }
    parts.push(key.name().to_owned());
    parts.join("+")
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) shortcut: Option<String>,
    /// The columns after the first in a picker of workspaces and sessions,
    /// which has no shortcut column. A row with fewer leaves the rest empty.
    pub(crate) cells: Vec<String>,
    pub(crate) action: AppAction,
}

pub(crate) fn floating_pane_entry(at: crate::terminal::workspace::FloatAt, title: &str, active: bool) -> Entry {
    let id = at.float;
    let label = title;
    // Titles may contain controls; keep each palette item on one display line.
    let label: String = label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(256)
        .collect();
    let detail = if label.trim().is_empty() {
        String::new()
    } else {
        format!(" — {}", label.trim())
    };
    Entry {
        id: format!("floating.restore.{id}"),
        label: format!(
            "Restore floating pane {id}{detail}{}",
            if active { " (active)" } else { "" }
        ),
        shortcut: None,
        cells: Vec::new(),
        action: AppAction::RestoreFloatingPane(at),
    }
}

pub(crate) fn catalog(bindings: &Bindings, copying: bool) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (id, label, action, available) in [
        (
            "config.reload",
            "Reload configuration",
            AppAction::ReloadConfig,
            true,
        ),
        ("window.new", "New window", AppAction::NewWindow, true),
        (
            "errors.open",
            "Error history",
            AppAction::OpenErrorLog,
            !bindings.has_error_log_picker(),
        ),
        (
            "themes.open",
            "Choose theme",
            AppAction::OpenThemePicker,
            !bindings.has_themes_picker(),
        ),
        (
            "messages.show",
            "Show messages",
            AppAction::ShowMessages,
            true,
        ),
        ("about.show", "About nterm", AppAction::ShowAbout, true),
        (
            "floating.toggle",
            "Toggle floating pane",
            AppAction::ToggleFloatingPane,
            true,
        ),
        (
            "floating.create",
            "Create floating pane",
            AppAction::CreateFloatingPane,
            true,
        ),
        (
            "web.toggle",
            "Toggle web pane (spike)",
            AppAction::ToggleWebPane,
            true,
        ),
        (
            "search.open",
            "Search terminal",
            AppAction::OpenSearch,
            true,
        ),
        (
            "picker.resume",
            "Show the last picker again",
            AppAction::ResumePicker,
            true,
        ),
        (
            "copy.enter",
            "Enter copy mode",
            AppAction::EnterCopyMode,
            !copying,
        ),
        (
            "copy.exit",
            "Exit copy mode",
            AppAction::ExitCopyMode,
            copying,
        ),
        (
            "quick_select.open",
            "Quick select",
            AppAction::OpenQuickSelect(None),
            true,
        ),
        (
            "command.previous",
            "Previous command",
            AppAction::PreviousCommand,
            true,
        ),
        ("command.next", "Next command", AppAction::NextCommand, true),
    ] {
        if available {
            entries.push(Entry {
                id: id.into(),
                label: label.into(),
                shortcut: bindings.shortcut_for(&action),
        cells: Vec::new(),
                action,
            });
        }
    }
    for workspace_action in WorkspaceAction::ALL {
        let action = AppAction::Workspace(*workspace_action);
        entries.push(Entry {
            id: format!("workspace.{workspace_action}"),
            label: workspace_action.label(),
            shortcut: bindings.shortcut_for(&action),
        cells: Vec::new(),
            action,
        });
    }
    entries.extend(bindings.palette_entries().map(|(name, action, shortcut)| Entry {
        id: format!("picker.{name}"),
        label: match name {
            "builtin.themes" => "Choose theme".into(),
            "builtin.lines" => "Pick scrollback line".into(),
            "builtin.words" => "Pick scrollback word".into(),
            _ => format!("Open picker: {name}"),
        },
        shortcut,
        cells: Vec::new(),
        action,
    }));
    entries.extend(bindings.key_table_names().map(|name| {
        let action = AppAction::EnterKeyTable(name.to_owned());
        Entry {
            id: format!("key_table.{name}"),
            label: format!("Enter key table: {name}"),
            shortcut: bindings.shortcut_for(&action),
        cells: Vec::new(),
            action,
        }
    }));
    entries.extend(
        bindings
            .quick_selects
            .named
            .iter()
            .map(|(name, definition)| {
                let action = AppAction::OpenQuickSelect(Some(name.clone()));
                Entry {
                    id: format!("quick_select.{name}"),
                    label: definition.label.clone(),
                    shortcut: bindings.shortcut_for(&action),
        cells: Vec::new(),
                    action,
                }
            }),
    );
    entries.extend(bindings.lua_actions().map(|(name, action)| Entry {
        id: format!("action.{name}"),
        label: action.label.clone(),
        shortcut: bindings.shortcut_for(&AppAction::Lua(name.to_owned())),
        cells: Vec::new(),
        action: AppAction::Lua(name.to_owned()),
    }));
    entries
}

pub(crate) struct LuaAction {
    pub(crate) label: String,
    pub(crate) callback: std::rc::Rc<crate::lua_callbacks::Callback>,
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What a window with no workspace does: what is its own, and what
    /// its picker's rows ask. Its keys are read for each of them.
    #[test]
    fn a_window_with_no_workspace_does_only_what_needs_none() {
        use crate::session::Place;
        let does = [
            AppAction::NewWindow,
            AppAction::ReloadConfig,
            AppAction::ApplyTheme("dark".into()),
            AppAction::CreateWorkspaceIn(Place::Here, "C:/src".into()),
            AppAction::AttachSession("a".into()),
            AppAction::PlacePage(Place::Here),
            AppAction::EndSession("a".into()),
            AppAction::ShowMessages,
            AppAction::OpenErrorLog,
            AppAction::ShowAbout,
            AppAction::OpenThemePicker,
            AppAction::OpenWindowPicker("builtin.command_palette".into()),
        ];
        for action in does {
            assert!(action.without_workspace() && action.is_global(), "{action:?}");
        }
    }
    /// The rows of the command palette in a window with no workspace.
    #[test]
    fn a_palette_with_no_workspace_lists_what_needs_none() {
        let listed = |definitions: serde_json::Value| {
            let definitions = serde_json::from_value(definitions).unwrap();
            let bindings = Bindings::compile(Some(definitions), None).unwrap();
            let mut ids: Vec<_> = catalog(&bindings, false)
                .into_iter()
                .filter(|entry| entry.action.without_workspace())
                .map(|entry| entry.id)
                .collect();
            ids.sort();
            ids
        };
        assert_eq!(
            listed(serde_json::json!({})),
            ["about.show", "config.reload", "errors.open", "messages.show", "picker.builtin.themes", "window.new"]
        );
        assert_eq!(
            listed(serde_json::json!({ "errors": { "type": "ErrorLog" } })),
            ["about.show", "config.reload", "messages.show", "picker.builtin.themes", "picker.errors", "window.new"]
        );
    }
    /// The command palette opens over a picker, by its key, and no key
    /// runs an action over the palette.
    #[test]
    fn the_palette_opens_over_a_picker_and_nothing_over_it() {
        let open = AppAction::OpenWindowPicker("builtin.command_palette".into());
        let chord = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        assert!(ActionContext { picker: true, ..Default::default() }.allows(&open, chord));
        assert!(!ActionContext { picker: true, palette: true, ..Default::default() }.allows(&open, chord));
    }
    #[test]
    fn a_row_command_says_what_it_did_to_which_row() {
        let row = |label: &str, name: &str, action| Entry {
            id: String::new(),
            label: label.into(),
            shortcut: None,
            cells: vec![name.into()],
            action,
        };
        let workspace = row("2", "nterm", AppAction::SelectWorkspaceId(7));
        assert_eq!(RowCommand::EndWorkspace.done(&workspace).as_deref(), Some("Closed workspace 2 (nterm)"));
        assert_eq!(RowCommand::DetachWorkspace.done(&workspace).as_deref(), Some("Detached workspace 2 (nterm)"));
        let unnamed = row("3", "", AppAction::SelectWorkspaceId(8));
        assert_eq!(RowCommand::EndWorkspace.done(&unnamed).as_deref(), Some("Closed workspace 3"));
        // A session that waits is ended by its daemon, which has only been
        // asked: nothing is said of it.
        let session = row("", "build", AppAction::AttachSession("a".into()));
        assert_eq!(RowCommand::EndWorkspace.done(&session), None);

        // The picker stays through what changes its rows, not through a
        // command that asks something over it, and those have a key each.
        let keys: Vec<_> = RowCommand::WORKSPACE.iter().filter_map(|command| command.key()).collect();
        assert_eq!(keys.len(), 2);
        assert_ne!(keys[0], keys[1]);
        assert!(RowCommand::WORKSPACE.iter().all(|command| command.key().is_some() == command.keeps_picker()));
        // Each of the others asks for what it needs among the row's
        // actions, and nothing is done until that is typed.
        for command in RowCommand::WORKSPACE {
            assert_eq!(command.asks().is_some(), !command.keeps_picker());
            assert!(command.asks().is_none() || command.of(&workspace).is_none());
        }
        // What a row opens is opened on the number typed: a workspace, a
        // session that waits, or a folder.
        let folder = row("", "src", AppAction::CreateWorkspaceIn(Default::default(), "E:/src".into()));
        let on = |opened: &Entry, index| AppAction::OpenOnNumber { what: Box::new(opened.action.clone()), index };
        for opened in [&workspace, &session, &folder] {
            assert_eq!(RowCommand::OpenOn.answered(opened, " 5 ".into()), Some(on(opened, 5)));
        }
        let remote = row("", "hq", AppAction::PlacePage(Default::default()));
        assert_eq!(RowCommand::OpenOn.answered(&remote, "5".into()), None);
        // No number does nothing, and what is not one is a number no
        // workspace can have, which is refused where it is opened.
        assert_eq!(RowCommand::OpenOn.answered(&folder, " ".into()), None);
        assert_eq!(RowCommand::OpenOn.answered(&folder, "x".into()), Some(on(&folder, usize::MAX)));
        // A workspace is given the number typed, as `SwapWorkspace` takes
        // it, and a session that waits has none.
        let swaps = AppAction::SwapWorkspace { id: 7, index: "5".into() };
        assert_eq!(RowCommand::SwapWorkspace.answered(&workspace, "5".into()), Some(swaps));
        assert_eq!(RowCommand::SwapWorkspace.answered(&session, "5".into()), None);
        // And the name typed, which a session that waits has not.
        let named = AppAction::RenameWorkspace { id: 7, name: "build".into() };
        assert_eq!(RowCommand::RenameWorkspace.answered(&workspace, "build".into()), Some(named));
        assert_eq!(RowCommand::RenameWorkspace.answered(&session, "build".into()), None);
    }
    #[test]
    fn floating_entries_use_stable_ids_and_titles_and_mark_active() {
        use crate::terminal::workspace::FloatAt;
        let floating_pane_entry = |float, title, active| {
            let at = FloatAt { workspace: 3, float: nterm_session::layout::GroupId(float) };
            floating_pane_entry(at, title, active)
        };
        let named = floating_pane_entry(7, "tools", true);
        assert_eq!(named.id, "floating.restore.7");
        assert_eq!(named.label, "Restore floating pane 7 — tools (active)");
        let seven = FloatAt { workspace: 3, float: nterm_session::layout::GroupId(7) };
        assert_eq!(named.action, AppAction::RestoreFloatingPane(seven));
        assert_eq!(
            floating_pane_entry(8, "nvim README.md", false).label,
            "Restore floating pane 8 — nvim README.md"
        );
        assert_eq!(
            floating_pane_entry(9, "", false).label,
            "Restore floating pane 9"
        );
        assert!(
            !floating_pane_entry(10, "title\nnext\tline", false)
                .label
                .contains('\n')
        );
    }
    #[test]
    fn catalog_lists_unbound_pickers_skips_request_sources_and_checks_state() {
        let definitions = serde_json::from_value(serde_json::json!({
            "unbound": { "type": "Scrollback" },
            "bound": { "type": "Items", "items": [{ "text": "shown", "value": "value" }] },
            "completion": { "type": "Items" },
            "ripgrep": { "type": "Command", "args": ["rg", "{pattern}"] },
            "command": { "type": "Command", "args": ["echo", "hello"] }
        }))
        .unwrap();
        let keys = serde_json::from_value(serde_json::json!([
            { "key": "o", "mods": "CTRL|SHIFT", "picker": "bound" }
        ]))
        .unwrap();
        let bindings = Bindings::compile(Some(definitions), Some(keys)).unwrap();
        let entries = catalog(&bindings, false);
        assert!(entries.iter().any(|entry| entry.action
            == AppAction::OpenPicker("unbound".into())
            && entry.shortcut.is_none()));
        assert!(
            entries.iter().any(|entry| entry.id == "picker.bound"
                && entry.shortcut.as_deref() == Some("Ctrl+Shift+O"))
        );
        assert!(entries.iter().any(|entry| entry.id == "picker.command"));
        assert!(!entries.iter().any(|entry| matches!(
            entry.id.as_str(),
            "picker.completion" | "picker.ripgrep" | "copy.exit"
        )));
        let active = catalog(&bindings, true);
        assert!(
            active
                .iter()
                .any(|entry| entry.action == AppAction::ExitCopyMode)
        );
        assert!(
            !active
                .iter()
                .any(|entry| entry.action == AppAction::EnterCopyMode)
        );
    }
}

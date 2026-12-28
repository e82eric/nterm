use super::{Items, command, config};
use super::copied::{self, Copied};
use crate::terminal::HeldRows;
use nfm_egui::Selection;
use nfm_egui::copy_mode::{CellPosition, CellRange, TextRow};
use nfm_egui::fed::Rows;
use nfm_egui::styled_document::{DocumentBuilder, DocumentPreviewProvider, DocumentRange, StyledDocument};
use nfm_picker_sources::structured::{
    StructuredSchema, StructuredStreamingSnapshot, StructuredStreamingStore,
};
use nfm_search_core::fuzzy_search_session::SearchSnapshotProvider;
use nfm_search_core::search::RESULT_LIMIT;
use nfm_search_core::snapshot_store::SnapshotStore;
use nfm_search_core::store::ItemsSource;
use nfm_search_core::store::PublishingStreamingItemStoreWithPayload;
use std::collections::HashMap;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

enum Session {
    Streaming,
    /// Rows of the pane's copy, which the session daemon finds.
    Copied(Arc<Copied>),
    Structured {
        snapshot: Arc<StructuredStreamingSnapshot>,
    },
    /// A command with `columns`, streamed into structured rows.
    StructuredCommand {
        store: Arc<SnapshotStore<StructuredStreamingSnapshot>>,
    },
    /// The rows of a picker of workspaces, and the folders it lists after
    /// them. They are two members of the one picker: the rows are given
    /// again whenever the workspaces change, and the folders whenever a
    /// daemon finds more, without either being searched again for the other.
    /// It is made so, with no folders, and `list_folders` says which place's
    /// it lists: whose machine a workspace started in one is made on.
    Folders {
        snapshot: Arc<StructuredStreamingSnapshot>,
        store: Arc<FolderRows>,
        place: Option<crate::session::Place>,
    },
    FileSystem {
        store: Arc<nfm_file_system::walker_search_store::FileSystemSearchStore>,
        scan: nfm_file_system::walker::FileWalkerScan,
        layout: config::FileLayout,
    },
}
impl Session {
    fn stop(&self) {
        match self {
            Self::FileSystem { scan, .. } => scan.cancel(),
            Self::Copied(copied) => copied.close(),
            _ => {}
        }
    }
}

/// The number of the first row of a folder, in a picker of workspaces that
/// lists folders after its own rows. A folder's row is this far past where
/// the folder is among those found, so no row of the picker's own has its
/// number, however many of those there come to be.
const FOLDER_ROWS: usize = 1 << 40;

/// The folders a picker of workspaces lists after its rows: those a
/// daemon last said it found for what is typed, each a whole path. They
/// are given from outside the picker, and each lot takes the place of the
/// one before.
#[derive(Default)]
pub(crate) struct FolderRows {
    /// The folders, how many times they have been given, and the numbers
    /// of whoever found them for them, where it has any.
    rows: std::sync::Mutex<(Option<Arc<Items>>, u64, Option<Arc<Numbers>>)>,
    done: AtomicBool,
    subscribers: std::sync::Mutex<Vec<crossbeam_channel::Sender<()>>>,
    /// Who says what is in one of them: see `say_inside_with`.
    inside: std::sync::Mutex<Option<Inside>>,
}

/// A daemon's numbers for the folders it found: its number for the answer
/// they came in, and its number for each one's row, in their order. A row
/// is asked about by the two, as a row of any picker of the daemon's is.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Numbers {
    pub(super) serial: u64,
    pub(super) rows: Vec<u64>,
}

/// Says what is in a folder, as text, or why it cannot: the one that is
/// the row of the second number in the answer of the first. It waits for
/// whoever knows, until what it is given last says it is not wanted.
pub(crate) type Inside = Arc<dyn Fn(u64, u64, &dyn Fn() -> bool) -> Result<String, String> + Send + Sync>;

impl FolderRows {
    /// What is in a folder of them is said by `inside` from now: the
    /// search that finds them, whose daemon reads it. The picker shows it
    /// for the folder's row, as its preview.
    pub(crate) fn say_inside_with(&self, inside: Option<Inside>) {
        *self.inside.lock().unwrap() = inside;
    }
    /// What shows for the row `row` of `searched`, the rows it was
    /// selected in: what is in the folder, when the row is one of these, a
    /// daemon numbered them and someone says. The row brings the numbers
    /// it is asked about by: they are those of the folders it was one of,
    /// whatever has been found since. Nothing for a row of the picker's
    /// own, which the window shows small.
    pub(super) fn preview(&self, searched: Option<&Snapshot>, row: usize, cancelled: &dyn Fn() -> bool) -> Result<Option<String>, String> {
        let Some(at) = row.checked_sub(FOLDER_ROWS) else { return Ok(None) };
        let Some(Snapshot::Folders(_, _, numbers)) = searched else {
            return Err("The folders have changed".into());
        };
        let Some(numbers) = numbers else { return Ok(None) };
        let row = *numbers.rows.get(at).ok_or("The folders have changed")?;
        // Not held while it waits.
        let inside = self.inside.lock().unwrap().clone();
        inside.map(|inside| inside(numbers.serial, row, cancelled)).transpose()
    }
    /// These are the folders now, and nobody's to ask about: none, or
    /// some that no daemon found. `done` when no more are being looked for.
    pub(crate) fn set(&self, folders: &[String], done: bool) {
        self.give(folders.iter().map(String::as_str), None, done);
    }
    /// These are the folders now: those of a daemon's answer `serial`,
    /// each with the daemon's number for its row. `done` when no more are
    /// being looked for.
    pub(crate) fn found(&self, serial: u64, folders: &[(u64, String)], done: bool) {
        let rows = folders.iter().map(|(row, _)| *row).collect();
        self.give(folders.iter().map(|(_, folder)| folder.as_str()), Some(Arc::new(Numbers { serial, rows })), done);
    }
    fn give<'a>(&self, folders: impl Iterator<Item = &'a str>, numbers: Option<Arc<Numbers>>, done: bool) {
        let store = Arc::new(SnapshotStore::new());
        let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
        for folder in folders {
            publisher.add_item(folder.as_bytes(), CellRange::default());
        }
        publisher.complete();
        {
            let mut rows = self.rows.lock().unwrap();
            *rows = (store.snapshot(), rows.1 + 1, numbers);
        }
        self.done.store(done, Ordering::Release);
        let mut subscribers = self.subscribers.lock().unwrap();
        subscribers.retain(|wake| {
            !matches!(wake.try_send(()), Err(crossbeam_channel::TrySendError::Disconnected(_)))
        });
    }
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        let rows = self.rows.lock().unwrap();
        Some(Arc::new(Snapshot::Folders(rows.0.clone()?, rows.1, rows.2.clone())))
    }
    fn version(&self) -> u64 {
        self.rows.lock().unwrap().1
    }
    /// The folder that is row `index` of those given last.
    fn folder(&self, index: usize) -> Option<String> {
        let rows = self.rows.lock().unwrap();
        let rows = rows.0.as_ref()?;
        (index < rows.len()).then(|| rows.get_string_lossy(index, &mut Vec::new()))
    }
    fn subscribe(&self, wake: crossbeam_channel::Sender<()>) -> bool {
        self.subscribers.lock().unwrap().push(wake);
        true
    }
}

/// The row of a folder of `place`: one that starts a workspace there, in it.
fn folder_entry(place: crate::session::Place, path: String) -> crate::actions::Entry {
    crate::actions::Entry {
        id: format!("workspace.in.{path}"),
        label: String::new(),
        shortcut: None,
        cells: Vec::new(),
        action: crate::actions::AppAction::CreateWorkspaceIn(place, path),
    }
}

pub(super) struct Runtime {
    session: Session,
    store: Arc<SnapshotStore<Items>>,
    cancelled: Arc<AtomicBool>,
    /// The rows around a line that is split, once they are there.
    document: Arc<OnceLock<Arc<StyledDocument>>>,
}

impl Runtime {
    fn new(session: Session, store: Arc<SnapshotStore<Items>>) -> Self {
        Self { session, store, cancelled: Arc::default(), document: Arc::default() }
    }
}

pub(super) enum PickerSource {
    CommandPalette {
        runtime: Runtime,
        entries: Vec<crate::actions::Entry>,
        /// Whether the rows are workspaces and sessions, which have other
        /// columns than actions have.
        workspaces: bool,
    },
    FileSystem(Runtime),
    Scrollback(Runtime),
    Items {
        runtime: Runtime,
        values: Vec<String>,
    },
    Command {
        runtime: Runtime,
        values: Option<command::StreamValues>,
    },
}

impl PickerSource {
    /// A picker of what it lists, as `config` says.
    pub(super) fn picker(&self, id: impl egui::AsId, ctx: &egui::Context, config: nfm_egui::PickerConfig) -> nfm_egui::Picker<Snapshot> {
        if let Session::Copied(copied) = &self.runtime().session {
            return copied.feed(|ask| nfm_egui::Picker::new_fed(id, ctx, config, RESULT_LIMIT, ask));
        }
        // One of more than one source, as of workspaces and the folders after
        // them, is made of them all.
        match self.members() {
            Some(members) => nfm_egui::Picker::new_union(id, ctx, members, config),
            None => nfm_egui::Picker::new(id, ctx, self.provider(), config),
        }
    }
    /// Have `picker` list what this does, with `query` typed in it.
    pub(super) fn give(&self, picker: &mut nfm_egui::Picker<Snapshot>, ctx: &egui::Context, query: String) {
        if let Session::Copied(copied) = &self.runtime().session {
            return copied.feed(|ask| ((), picker.replace_fed(ctx, query, RESULT_LIMIT, ask)));
        }
        match self.members() {
            Some(members) => picker.replace_sources(ctx, members, query),
            None => picker.replace_source(ctx, self.provider(), query),
        }
    }
    /// What it lists of the pane's copy, if that.
    pub(super) fn copied(&self) -> Option<&Arc<Copied>> {
        match &self.runtime().session {
            Session::Copied(copied) => Some(copied),
            _ => None,
        }
    }
    /// Shows a row of the terminal with those around it.
    pub(super) fn scrollback_preview(&self) -> DocumentPreviewProvider<Candidate> {
        DocumentPreviewProvider::new(self.rows_around(), crate::colors::palette().selection_background)
    }
    /// The rows around what is selected, and what of them that is.
    pub(super) fn rows_around(
        &self,
    ) -> impl Fn(&Selection<Candidate>, &nfm_egui::Cancellation) -> Result<(Arc<StyledDocument>, Option<DocumentRange>), String> + use<> {
        let (copied, document) = (self.copied().cloned(), self.runtime().document.clone());
        move |selection: &Selection<Candidate>, cancel: &nfm_egui::Cancellation| {
            let range = selection.item.range.ok_or("No scrollback match selected")?;
            let (document, last) = match &copied {
                Some(copied) => {
                    let searched = selection.source_snapshot::<Snapshot>().ok_or("The rows have changed")?;
                    copied.around(&searched, selection.item.node_index, range, cancel)?
                }
                None => (document.get().ok_or("Scrollback document is loading")?.clone(), u64::MAX),
            };
            let at = |y: u64, x| document.source_position(y as usize, x).ok_or("Scrollback match unavailable");
            // A match can go on after the rows there are.
            let end = if range.end.y > last { at(last, u32::MAX)? } else { at(range.end.y, range.end.x)? };
            let range = DocumentRange { start: at(range.start.y, range.start.x)?, end };
            Ok((document, Some(range)))
        }
    }
    /// The parts of row `row` of a copy, of which `rows` are those from `first` on.
    pub(super) fn split_line(rows: &HeldRows, first: u64, row: u64) -> Result<Self, String> {
        let source = Self::splitting();
        let runtime = source.runtime();
        give_parts(&runtime.store, &runtime.document, rows, first, row)?;
        Ok(source)
    }
    /// The parts of the row that `selection` is in, a row of this picker of the
    /// pane's copy, once the session daemon has sent what is around it. `error` is
    /// why not.
    pub(super) fn split_selected(
        &self,
        selection: Selection<Candidate>,
        ctx: egui::Context,
        error: Arc<std::sync::Mutex<Option<String>>>,
    ) -> Option<Self> {
        let (copied, y) = (self.copied()?.clone(), selection.item.range?.start.y);
        let source = Self::splitting();
        let Runtime { store, document, cancelled, .. } = source.runtime();
        let (store, document, cancelled) = (store.clone(), document.clone(), cancelled.clone());
        let (failed, woken) = (error.clone(), ctx.clone());
        let split = move || {
            let split = || {
                let searched = selection.source_snapshot::<Snapshot>().ok_or("The rows have changed")?;
                let part = copied.part(&searched, selection.item.node_index, &|| cancelled.load(Ordering::Acquire))?;
                let first = part.first;
                give_parts(&store, &document, &part.rows()?, first, y)
            };
            if let Err(why) = split()
                && !cancelled.load(Ordering::Acquire)
            {
                *error.lock().unwrap() = Some(why);
                store.complete();
            }
            crate::app::wake(&ctx);
        };
        crate::worker::spawn("splitting a line", split, move |message| {
            *failed.lock().unwrap_or_else(|error| error.into_inner()) = Some(message);
            crate::app::wake(&woken);
        });
        Some(source)
    }
    /// The parts of a line, which are yet to be given.
    fn splitting() -> Self {
        Self::Scrollback(Runtime::new(Session::Streaming, Arc::new(SnapshotStore::new())))
    }
    pub(super) fn start(
        asked: Option<Result<u64, String>>,
        ctx: egui::Context,
        options: &mut config::Options,
    ) -> (Self, Arc<std::sync::Mutex<Option<String>>>) {
        let store = Arc::new(
            if matches!(
                &options.source,
                config::Source::Command(_) | config::Source::TextFile(_)
            ) {
                SnapshotStore::new_append_only()
            } else {
                SnapshotStore::new()
            },
        );
        let error = Arc::new(std::sync::Mutex::new(None));
        if let crate::picker::config::Source::Items(items) = &mut options.source {
            if let Some(provider) = &items.provider {
                match provider.read() {
                    Ok(values) => items.values = values,
                    Err(message) => {
                        crate::error_log::error(
                            "picker provider",
                            "Unable to load items",
                            &message,
                        );
                        *error.lock().unwrap() = Some(message);
                    }
                }
            }
        }
        let item_values = if let crate::picker::config::Source::Items(items) = &options.source {
            items.values.iter().map(|item| item.value.clone()).collect()
        } else {
            Vec::new()
        };
        let command_values = match &options.source {
            crate::picker::config::Source::Command(config)
                if config.line_continuation.is_some() || config.columns.is_some() =>
            {
                Some(Arc::default())
            }
            crate::picker::config::Source::TextFile(config)
                if config.line_continuation.is_some() =>
            {
                Some(Arc::default())
            }
            _ => None,
        };
        if let crate::picker::config::Source::FileSystem(files) = &mut options.source {
            if let Err(message) = crate::picker::files::resolve_roots(files) {
                crate::error_log::error("picker filesystem", "Unable to resolve roots", &message);
                *error.lock().unwrap() = Some(message);
            }
        }
        let session = match &options.source {
            crate::picker::config::Source::FileSystem(files) => {
                let shared =
                    Arc::new(nfm_file_system::walker_search_store::FileSystemSearchStore::new());
                let scan = nfm_file_system::walker::start_scan(
                    nfm_file_system::walker::ScanOptions {
                        roots: nfm_file_system::walker::ScanRoot::all(
                            files.roots.clone(),
                            nfm_file_system::walker::ScanRoot::levels(files.max_depth),
                        ),
                        files_only: files.files_only,
                        directories_only: files.directories_only,
                        relative: files.relative,
                    },
                    shared.clone(),
                );
                Session::FileSystem {
                    store: shared,
                    scan,
                    layout: files.layout,
                }
            }
            crate::picker::config::Source::Themes | crate::picker::config::Source::ErrorLog => {
                unreachable!("theme source must be resolved before starting")
            }
            crate::picker::config::Source::CommandPalette(entries) => Self::rows(entries, false),
            // Its rows and the folders after them, from the start: given
            // more of either, it is searched again with nothing else
            // replaced, so the selection stays where it is.
            crate::picker::config::Source::Workspaces(entries) => match Self::rows(entries, true) {
                Session::Structured { snapshot } => {
                    Session::Folders { snapshot, store: Default::default(), place: None }
                }
                rows => rows,
            },
            crate::picker::config::Source::Scrollback { .. } => {
                let ask = asked.and_then(|asked| asked.map_err(|why| *error.lock().unwrap() = Some(why)).ok());
                Session::Copied(Arc::new(Copied::new(ask)))
            }
            crate::picker::config::Source::Command(config) if config.columns.is_some() => {
                Session::StructuredCommand {
                    store: Arc::new(SnapshotStore::new()),
                }
            }
            // The session daemon runs its own: the pane asks it before any
            // of this, and one that came here all the same lists nothing.
            crate::picker::config::Source::Daemon(_)
            | crate::picker::config::Source::Items(_)
            | crate::picker::config::Source::Command(_)
            | crate::picker::config::Source::TextFile(_) => Session::Streaming,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        // What reads the rows ends by itself, or once it is cancelled.
        let _ = if let (
            crate::picker::config::Source::Command(config),
            Session::StructuredCommand { store: rows },
        ) = (&options.source, &session)
        {
            crate::picker::command::start_structured(
                config.clone(),
                config
                    .columns
                    .clone()
                    .expect("structured command has columns"),
                options.params.clone(),
                rows.clone(),
                command_values
                    .clone()
                    .expect("structured command records values"),
                cancelled.clone(),
                error.clone(),
                ctx.clone(),
            )
        } else if let crate::picker::config::Source::Command(config) = &options.source {
            crate::picker::command::start(
                config.clone(),
                options.params.clone(),
                store.clone(),
                cancelled.clone(),
                error.clone(),
                ctx.clone(),
                command_values.clone(),
            )
        } else if let crate::picker::config::Source::TextFile(config) = &options.source {
            crate::picker::command::start_file(
                config.clone(),
                &options.params,
                store.clone(),
                cancelled.clone(),
                error.clone(),
                ctx.clone(),
                command_values.clone(),
            )
        } else {
            if let crate::picker::config::Source::Items(items) = &options.source {
                let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
                for item in &items.values {
                    publisher.add_item(item.text.as_bytes(), CellRange::default());
                }
                publisher.complete();
                ctx.request_repaint();
            }
            None
        };

        let runtime = Runtime {
            session,
            store,
            cancelled,
            document: Arc::default(),
        };
        let source = match &options.source {
            config::Source::Themes | crate::picker::config::Source::ErrorLog => {
                unreachable!("theme source must be resolved before starting")
            }
            config::Source::CommandPalette(entries) | config::Source::Workspaces(entries) => {
                Self::CommandPalette {
                    runtime,
                    entries: entries.clone(),
                    workspaces: matches!(options.source, config::Source::Workspaces(_)),
                }
            }
            config::Source::FileSystem(_) => Self::FileSystem(runtime),
            config::Source::Scrollback { .. } => Self::Scrollback(runtime),
            config::Source::Items(_) | config::Source::Daemon(_) => Self::Items {
                runtime,
                values: item_values,
            },
            config::Source::Command(_) | config::Source::TextFile(_) => Self::Command {
                runtime,
                values: command_values,
            },
        };
        (source, error)
    }


    fn runtime(&self) -> &Runtime {
        match self {
            Self::FileSystem(runtime)
            | Self::Scrollback(runtime)
            | Self::Items { runtime, .. }
            | Self::CommandPalette { runtime, .. }
            | Self::Command { runtime, .. } => runtime,
        }
    }
    pub(super) fn is_scrollback(&self) -> bool {
        matches!(self, Self::Scrollback(_))
    }
    pub(super) fn is_filesystem(&self) -> bool {
        matches!(self, Self::FileSystem(_))
    }
    pub(super) fn label(&self) -> &'static str {
        match self {
            // At a launch too, when its window has none of its own yet.
            Self::CommandPalette { workspaces: true, .. } => "WORKSPACES",
            Self::FileSystem(_) => "FILESYSTEM PICKER",
            Self::Scrollback(_) => "SCROLLBACK PICKER",
            Self::Items { .. } => "ITEMS PICKER",
            Self::Command { .. } => "COMMAND PICKER",
            Self::CommandPalette { entries, .. }
                if entries.first().is_some_and(|entry| {
                    matches!(entry.action, crate::actions::AppAction::ApplyTheme(_))
                }) =>
            {
                "GHOSTTY THEMES"
            }
            Self::CommandPalette { .. } => "COMMAND PALETTE",
        }
    }
    /// Give a picker of workspaces or sessions its rows again. Whoever
    /// shows them has then to be given the provider again too. Returns
    /// whether they differ from the rows it had.
    pub(super) fn set_entries(&mut self, rows: Vec<crate::actions::Entry>) -> bool {
        let Self::CommandPalette { runtime, entries, workspaces } = self else { return false };
        let shown = |entry: &crate::actions::Entry| {
            (
                entry.id.clone(),
                entry.label.clone(),
                entry.shortcut.clone(),
                entry.cells.clone(),
                entry.action.clone(),
            )
        };
        if entries.iter().map(shown).eq(rows.iter().map(shown)) {
            return false;
        }
        let again = Self::rows(&rows, *workspaces);
        match (&mut runtime.session, again) {
            // The folders it lists are left as they are.
            (Session::Folders { snapshot, .. }, Session::Structured { snapshot: rows }) => {
                *snapshot = rows
            }
            (session, again) => *session = again,
        }
        *entries = rows;
        true
    }
    /// Have a picker of workspaces list the folders of `place` after its
    /// rows: those that are given to what this returns, which a daemon
    /// finds. None when it is not such a picker.
    pub(super) fn list_folders(&mut self, at: crate::session::Place) -> Option<Arc<FolderRows>> {
        let Self::CommandPalette { runtime, workspaces: true, .. } = self else {
            return None;
        };
        let Session::Folders { store, place, .. } = &mut runtime.session else { return None };
        *place = Some(at);
        Some(store.clone())
    }
    /// The sources of a picker that has more than one, which are searched
    /// apart and shown as one list: its rows, then the folders it lists.
    pub(super) fn members(&self) -> Option<Vec<nfm_egui::Member<Snapshot>>> {
        let Session::Folders { store, .. } = &self.runtime().session else { return None };
        Some(vec![self.provider(), Arc::new(Provider::Folders(store.clone()))])
    }
    pub(super) fn provider(&self) -> Arc<Provider> {
        Arc::new(match &self.runtime().session {
            Session::Streaming => Provider::Streaming(self.runtime().store.clone()),
            Session::Copied(_) => unreachable!("the daemon searches it"),
            Session::Structured { snapshot } => Provider::Structured(snapshot.clone()),
            Session::StructuredCommand { store } => Provider::StructuredStream(store.clone()),
            // Its rows; the folders after them are another member.
            Session::Folders { snapshot, .. } => Provider::Structured(snapshot.clone()),
            Session::FileSystem { store, layout, .. } => {
                Provider::FileSystem(store.clone(), *layout)
            }
        })
    }
    /// The rows of a command palette, or of a picker of workspaces or of
    /// sessions, which have a column for each of a row's cells.
    fn rows(entries: &[crate::actions::Entry], workspaces: bool) -> Session {
        let columns: &[&str] = if workspaces {
            &["#", "Folders", "State", "Layout", "Panes", "Running"]
        } else {
            &["Action", "Shortcut"]
        };
        let schema = StructuredSchema::new(columns.iter().map(|&column| column.to_owned()).collect())
            .expect("valid command palette schema");
        let mut structured = StructuredStreamingStore::new(schema);
        // What is typed finds a window's own workspaces before the sessions
        // no window shows, and those before the machines, and those before
        // what the configuration adds. The picker shows each group's title
        // before its rows.
        if workspaces {
            structured.set_group_titles(WORKSPACE_GROUPS.map(String::from).to_vec());
        }
        for entry in entries {
            // A row of workspaces has a cell for each column after its
            // first; any other has its shortcut.
            let rest: Vec<&str> = if workspaces {
                entry.cells.iter().map(String::as_str).collect()
            } else {
                vec![entry.shortcut.as_deref().unwrap_or_default()]
            };
            let mut record = vec![entry.label.as_str()];
            record.extend(rest.into_iter().chain(std::iter::repeat("")).take(columns.len() - 1));
            let record = csv::StringRecord::from(record);
            if workspaces {
                use crate::actions::AppAction;
                let group = match entry.action {
                    AppAction::SelectWorkspaceId(_) => 0,
                    AppAction::AttachSession(_) => 1,
                    AppAction::WindowPage(_) => 3,
                    _ => 2,
                };
                structured.add_record_in_group(&record, group)
            } else {
                structured.add_record(&record)
            }
            .expect("palette row matches schema");
        }
        Session::Structured { snapshot: structured.snapshot() }
    }
    /// The row a result is of, in a picker whose rows run actions.
    pub(super) fn entry(
        &self,
        row: usize,
    ) -> Option<std::borrow::Cow<'_, crate::actions::Entry>> {
        use std::borrow::Cow;
        let Self::CommandPalette { runtime, entries, .. } = self else { return None };
        if let Some(entry) = entries.get(row) {
            return Some(Cow::Borrowed(entry));
        }
        // A folder the picker lists after its rows, by where it is among
        // those found.
        let Session::Folders { store, place, .. } = &runtime.session else { return None };
        let folder = store.folder(row.checked_sub(FOLDER_ROWS)?)?;
        Some(Cow::Owned(folder_entry(place.clone()?, folder)))
    }
    /// What the row `row` is, which is given when it is chosen: `shown`, what
    /// it shows, where the source keeps nothing else for it.
    pub(super) fn accepted_value(&self, row: usize, shown: &str) -> String {
        let value = match self {
            Self::CommandPalette { .. } => self.entry(row).map(|entry| entry.id.clone()),
            Self::Items { values, .. } => values.get(row).cloned(),
            Self::Command {
                values: Some(values),
                ..
            } => values.lock().unwrap().get(&row).cloned(),
            _ => None,
        };
        value.unwrap_or_else(|| shown.to_owned())
    }

    pub(super) fn preview_value_resolver(
        &self,
    ) -> impl Fn(&nfm_egui::Selection<Candidate>) -> String + Send + Sync + 'static {
        let values = match self {
            Self::Items { values, .. } => Some(values.clone()),
            Self::CommandPalette { entries, .. } => {
                Some(entries.iter().map(|e| e.id.clone()).collect())
            }
            _ => None,
        };
        let command_values = match self {
            Self::Command { values, .. } => values.clone(),
            _ => None,
        };
        move |selection| {
            values
                .as_ref()
                .and_then(|v| v.get(selection.item.node_index).cloned())
                .or_else(|| {
                    command_values
                        .as_ref()
                        .and_then(|v| v.lock().unwrap().get(&selection.item.node_index).cloned())
                })
                .unwrap_or_else(|| selection.text.clone())
        }
    }

    pub(super) fn is_command_palette(&self) -> bool {
        matches!(self, Self::CommandPalette { .. })
    }

    pub(super) fn application_action(
        &self,
        row: usize,
    ) -> Option<crate::actions::AppAction> {
        self.entry(row).map(|entry| entry.action.clone())
    }
    /// What else the selected row can be asked to do, in a picker with
    /// rows for workspaces or sessions; see `RowCommand`.
    pub(super) fn row_commands(&self) -> &'static [crate::actions::RowCommand] {
        use crate::actions::{AppAction, RowCommand};
        let of_workspaces = |action: &AppAction| {
            matches!(action, AppAction::SelectWorkspaceId(_) | AppAction::AttachSession(_))
        };
        match self {
            // The picker of workspaces, whose rows are folders too.
            Self::CommandPalette { workspaces: true, .. } => &RowCommand::LISTING,
            Self::CommandPalette { entries, .. }
                if entries.iter().any(|entry| of_workspaces(&entry.action)) =>
            {
                &RowCommand::WORKSPACE
            }
            _ => &[],
        }
    }
    /// An items picker whose rows a test publishes to `store` as it goes,
    /// as they come from a program that is still writing them.
    #[cfg(test)]
    pub(super) fn test_items(store: Arc<SnapshotStore<Items>>) -> Self {
        Self::Items { runtime: Runtime::new(Session::Streaming, store), values: Vec::new() }
    }
}

impl Drop for PickerSource {
    fn drop(&mut self) {
        let runtime = match self {
            Self::FileSystem(runtime)
            | Self::Scrollback(runtime)
            | Self::Items { runtime, .. }
            | Self::CommandPalette { runtime, .. }
            | Self::Command { runtime, .. } => runtime,
        };
        runtime.cancelled.store(true, Ordering::Release);
        runtime.session.stop();
    }
}

pub(super) fn split_line_cells(
    row: u64,
    text: &TextRow,
    columns: usize,
) -> nfm_picker_sources::line_split::Line {
    use unicode_segmentation::UnicodeSegmentation;
    let graphemes = text.text.grapheme_indices(true).collect::<Vec<_>>();
    let cells = graphemes
        .iter()
        .filter_map(|&(byte, grapheme)| {
            let start = *text.columns.get(byte)? as usize;
            // Point-map entries locate grapheme starts, not their ends. A
            // following exported blank or newline can be far to the right.
            // Limit every grapheme to its own display width, including when
            // it is followed by whitespace rather than being last in the text.
            let end = (start + unicode_width::UnicodeWidthStr::width(grapheme).max(1)).min(columns);
            Some(nfm_picker_sources::line_split::Cell {
                text: grapheme.into(),
                columns: start..end.max(start + 1),
            })
        })
        .collect();
    nfm_picker_sources::line_split::Line {
        row,
        cells,
        wraps_to_next: text.wraps_to_next,
    }
}

/// Give a picker the parts of row `row` of a copy, of which `rows` are those from
/// `first` on.
fn give_parts(
    store: &Arc<SnapshotStore<Items>>,
    document: &OnceLock<Arc<StyledDocument>>,
    rows: &HeldRows,
    first: u64,
    row: u64,
) -> Result<(), String> {
    let start = row.saturating_sub(10).max(first);
    let end = row.saturating_add(11).min(first + rows.len());
    let read = |y: u64| rows.trimmed_row(y - first).expect("one of its rows");
    let lines: Vec<_> = (start..end).map(|y| split_line_cells(y, &read(y), rows.columns() as usize)).collect();
    let _ = document.set(copied::document(DocumentBuilder::default().with_source_origin(start as usize), rows, start - first..end - first)?);
    let target = usize::try_from(row - start).map_err(|_| "Invalid line-split row")?;
    let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
    for candidate in nfm_picker_sources::line_split::split(&lines, target, &[]) {
        let cell = |x: usize| CellPosition { x: x as u32, y: candidate.row };
        let range = CellRange { start: cell(candidate.columns.start), end: cell(candidate.columns.end.saturating_sub(1)) };
        publisher.add_item(candidate.text.as_bytes(), range);
    }
    publisher.complete();
    Ok(())
}

/// Owned snapshots retain original indices and scrollback cell ranges.
pub(super) enum Snapshot {
    Streaming(Arc<Items>),
    /// Rows of a copy as the session daemon found them, and the cells of each.
    Copied(Arc<Rows>, HashMap<usize, CellRange>),
    Structured(Arc<StructuredStreamingSnapshot>),
    FileSystem(
        Arc<nfm_file_system::walker::PublishedSnapshot>,
        config::FileLayout,
    ),
    /// The folders a picker of workspaces lists after its rows, each a
    /// path on a line. Their rows are numbered from `FOLDER_ROWS`.
    /// With how many times they have been given, which is their version,
    /// and the numbers of the daemon that found them, for them.
    Folders(Arc<Items>, u64, Option<Arc<Numbers>>),
}
#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub node_index: usize,
    pub range: Option<CellRange>,
}
macro_rules! delegate_snapshot {
    ($self:ident, $method:ident $(, $arg:expr)*) => {
        match $self {
            Snapshot::Streaming(s) => ItemsSource::$method(s.as_ref(), $($arg),*),
            Snapshot::Copied(s, _) => ItemsSource::$method(s.as_ref(), $($arg),*),
            Snapshot::Structured(s) => ItemsSource::$method(s.as_ref(), $($arg),*),
            Snapshot::FileSystem(s, _) => ItemsSource::$method(s.as_ref(), $($arg),*),
            Snapshot::Folders(s, ..) =>ItemsSource::$method(s.as_ref(), $($arg),*),
        }
    };
}
/// The titles of the groups of the rows of a picker of workspaces, by the
/// number of the group: see `PickerSource::rows`.
const WORKSPACE_GROUPS: [&str; 4] = ["Attached", "Detached", "Machines", "Actions"];
/// What a picker of workspaces calls the folders it lists after its rows.
const FOLDERS_GROUP: &str = "Folders";
/// The search of rows that were found and put in order by a search
/// somewhere else, for what is typed: every row, in the order given.
struct AsGiven;
impl nfm_search_core::store::SearchPlan for AsGiven {
    fn fuzzy_query(&self) -> &str {
        ""
    }
}
impl ItemsSource for Snapshot {
    type Item = Candidate;
    fn version(&self) -> u64 {
        if let Self::Folders(_, version, _) = self {
            return *version;
        }
        delegate_snapshot!(self, version)
    }
    fn len(&self) -> usize {
        delegate_snapshot!(self, len)
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn get_string<'a>(
        &'a self,
        index: usize,
        stack: &'a mut [u8],
        heap: &'a mut Vec<u8>,
    ) -> &'a [u8] {
        delegate_snapshot!(self, get_string, index, stack, heap)
    }
    fn get_string_lossy(&self, index: usize, out: &mut Vec<u8>) -> String {
        delegate_snapshot!(self, get_string_lossy, index, out)
    }
    fn item(&self, index: usize) -> Option<Candidate> {
        // These have the daemon's numbers.
        if let Self::Copied(rows, ranges) = self {
            return rows.row(index).map(|row| Candidate { node_index: row.index, range: ranges.get(&index).copied() });
        }
        if index >= self.len() {
            return None;
        }
        Some(Candidate {
            node_index: match self {
                Self::Folders(..) => FOLDER_ROWS + index,
                _ => index,
            },
            range: match self {
                Self::Streaming(s) => Some(*s.payload(index)),
                _ => None,
            },
        })
    }
    fn create_search_plan(&self, query: &str) -> Box<dyn nfm_search_core::store::SearchPlan + '_> {
        match self {
            // The daemon found them for what is typed. They stay as it gave
            // them until it gives others: see `FolderRows::set`.
            Self::Folders(..) => Box::new(AsGiven),
            _ => delegate_snapshot!(self, create_search_plan, query),
        }
    }
    fn has_groups(&self) -> bool {
        match self {
            Self::Folders(..) => true,
            _ => delegate_snapshot!(self, has_groups),
        }
    }
    fn group(&self, index: usize) -> Option<u32> {
        match self {
            Self::Folders(..) => Some(0),
            _ => delegate_snapshot!(self, group, index),
        }
    }
    fn group_title(&self, group: u32) -> Option<String> {
        match self {
            Self::Folders(..) => Some(FOLDERS_GROUP.into()),
            _ => delegate_snapshot!(self, group_title, group),
        }
    }
    fn header(&self, query: &str) -> Option<String> {
        match self {
            // The workspace picker's rows are under the titles of their
            // groups, which say what they are; the columns need no names.
            Self::Structured(rows) if rows.has_groups() => None,
            _ => delegate_snapshot!(self, header, query),
        }
    }
    fn display_text(&self, index: usize, query: &str) -> Option<String> {
        delegate_snapshot!(self, display_text, index, query)
    }
    fn completions(
        &self,
        input: &str,
        cursor: usize,
    ) -> Vec<nfm_search_core::store::SearchCompletion> {
        delegate_snapshot!(self, completions, input, cursor)
    }
    fn effective_query(&self, input: &str) -> String {
        delegate_snapshot!(self, effective_query, input)
    }
    fn row_template(&self) -> Option<&nfm_search_core::row::RowTemplate> {
        match self {
            Self::FileSystem(_, layout) => file_row_template(*layout),
            _ => delegate_snapshot!(self, row_template),
        }
    }
    fn row_fields(&self, index: usize) -> Option<nfm_search_core::row::RowFields> {
        match self {
            Self::FileSystem(s, layout) => {
                file_row_template(*layout)?;
                let (name, dir) = s.name_and_directory(index)?;
                let icon =
                    nfm_picker_sources::devicon::lookup_entry(&name, s.is_dir(index)).reference();
                Some(nfm_search_core::row::RowFields {
                    values: vec![name, dir, icon],
                })
            }
            _ => delegate_snapshot!(self, row_fields, index),
        }
    }
}

/// The card template for a FileSystem layout: field 0 is the name, field 1
/// its parent directory and field 2 its file-type icon. `Path` draws plain
/// one-line results.
fn file_row_template(
    layout: config::FileLayout,
) -> Option<&'static nfm_search_core::row::RowTemplate> {
    use std::sync::OnceLock;
    static NAME_DIR: OnceLock<nfm_search_core::row::RowTemplate> = OnceLock::new();
    static NAME_OVER_DIR: OnceLock<nfm_search_core::row::RowTemplate> = OnceLock::new();
    let (cell, spec) = match layout {
        config::FileLayout::Path => return None,
        config::FileLayout::NameDir => (&NAME_DIR, "name|dir:muted"),
        config::FileLayout::NameOverDir => (&NAME_OVER_DIR, "name:title;dir:muted"),
    };
    Some(cell.get_or_init(|| {
        nfm_search_core::row::RowTemplate::parse(spec, Some("icon"), |field| match field {
            "name" => Some(0),
            "dir" => Some(1),
            "icon" => Some(2),
            _ => None,
        })
        .expect("built-in file row template")
    }))
}

#[cfg(test)]
mod file_layout_tests {
    use super::*;
    #[test]
    fn file_layouts_choose_card_templates() {
        assert!(file_row_template(config::FileLayout::Path).is_none());
        let one = file_row_template(config::FileLayout::NameDir).unwrap();
        assert_eq!(one.lines.len(), 1);
        assert_eq!(one.max_field(), Some(2));
        let two = file_row_template(config::FileLayout::NameOverDir).unwrap();
        assert_eq!(two.lines.len(), 2);
        for template in [one, two] {
            assert_eq!(template.leading.as_ref().map(|slot| slot.field), Some(2));
        }
    }
}
pub(super) enum Provider {
    Streaming(Arc<SnapshotStore<Items>>),
    Structured(Arc<StructuredStreamingSnapshot>),
    StructuredStream(Arc<SnapshotStore<StructuredStreamingSnapshot>>),
    FileSystem(
        Arc<nfm_file_system::walker_search_store::FileSystemSearchStore>,
        config::FileLayout,
    ),
    /// The folders a picker of workspaces lists after its rows.
    Folders(Arc<FolderRows>),
}

impl SearchSnapshotProvider<Snapshot> for Provider {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        match self {
            Self::Streaming(s) => s.snapshot().map(|s| Arc::new(Snapshot::Streaming(s))),
            Self::Structured(s) => Some(Arc::new(Snapshot::Structured(s.clone()))),
            Self::StructuredStream(s) => s.snapshot().map(|s| Arc::new(Snapshot::Structured(s))),
            Self::FileSystem(s, layout) => s
                .snapshot()
                .map(|s| Arc::new(Snapshot::FileSystem(s, *layout))),
            Self::Folders(s) => s.snapshot(),
        }
    }
    fn snapshot_version(&self) -> u64 {
        match self {
            Self::Streaming(s) => s.snapshot_version(),
            Self::Structured(s) => s.version(),
            Self::StructuredStream(s) => s.snapshot_version(),
            Self::FileSystem(s, _) => s.snapshot_version(),
            Self::Folders(s) => s.version(),
        }
    }
    fn is_done(&self) -> bool {
        match self {
            Self::Streaming(s) => s.is_done(),
            Self::Structured(..) => true,
            Self::StructuredStream(s) => s.is_done(),
            Self::FileSystem(s, _) => s.is_done(),
            Self::Folders(s) => s.done.load(Ordering::Acquire),
        }
    }
    fn is_append_only(&self) -> bool {
        // Structured rows realign as column widths grow, so re-search them.
        // Folders are given again whole.
        !matches!(self, Self::Structured(..) | Self::StructuredStream(_) | Self::Folders(_))
    }
    fn subscribe_updates(&self, wake: crossbeam_channel::Sender<()>) -> bool {
        match self {
            Self::Streaming(s) => s.subscribe_updates(wake),
            Self::Structured(..) => true,
            Self::StructuredStream(s) => s.subscribe_updates(wake),
            Self::FileSystem(s, _) => s.subscribe_updates(wake),
            Self::Folders(s) => s.subscribe(wake),
        }
    }
}
#[cfg(test)]
mod grouped_rows_tests {
    use super::*;
    use crate::actions::{AppAction, Entry};
    #[test]
    fn a_picker_of_workspaces_has_its_folders_from_the_start_and_lists_those_of_a_place() {
        let rows = vec![Entry {
            id: "one".into(),
            label: String::new(),
            shortcut: None,
            cells: vec!["one".into(), "detached".into()],
            action: AppAction::AttachSession("one".into()),
        }];
        let mut options =
            config::Options { source: config::Source::Workspaces(rows), ..Default::default() };
        let ctx = egui::Context::default();
        let (mut source, _) =
            PickerSource::start(None, ctx, &mut options);
        // Its rows and its folders are two members from the start.
        let members = source.members().expect("a picker of workspaces has members");
        assert_eq!(members.len(), 2);
        assert!(!members[1].is_done());
        // None are looked for in a place with no roots: it has all it lists.
        let place = crate::session::Place::Remote("vm".into());
        let folders = source.list_folders(place.clone()).expect("it lists folders");
        folders.set(&[], true);
        assert!(members[1].is_done());
        // Telling it the place again makes it no other picker.
        assert_eq!(source.members().unwrap().len(), 2);
        // Those it is given are folders of the place it was told.
        folders.set(&["/home/me/src".into()], true);
        let entry = source.entry(FOLDER_ROWS).expect("a folder's row");
        assert!(
            matches!(&entry.action, AppAction::CreateWorkspaceIn(at, path)
                if *at == place && path == "/home/me/src"),
            "{:?}",
            entry.action
        );
        // A command palette is of its rows alone.
        let mut options =
            config::Options { source: config::Source::CommandPalette(vec![]), ..Default::default() };
        let ctx = egui::Context::default();
        let (mut palette, _) =
            PickerSource::start(None, ctx, &mut options);
        assert!(palette.members().is_none() && palette.list_folders(place).is_none());
    }
    #[test]
    fn a_folders_row_shows_what_is_said_to_be_in_it_and_a_row_of_the_pickers_own_nothing() {
        let rows = FolderRows::default();
        let wanted = || false;
        // The daemon's answer 7: its rows 40 and 12, in that order.
        rows.found(7, &[(40, "C:/src".into()), (12, "C:/gone".into())], true);
        let first = rows.snapshot().unwrap();
        // Nobody says yet, as before a daemon is connected to.
        assert_eq!(rows.preview(Some(&first), FOLDER_ROWS, &wanted), Ok(None));
        let inside: Inside = Arc::new(|serial, row, cancelled| match (row, cancelled()) {
            (_, true) => Err("Preview cancelled".into()),
            (12, _) => Err("there is no such folder".into()),
            (row, _) => Ok(format!("row {row} of answer {serial}")),
        });
        rows.say_inside_with(Some(inside));
        assert_eq!(rows.preview(Some(&first), FOLDER_ROWS, &wanted), Ok(Some("row 40 of answer 7".into())));
        assert_eq!(rows.preview(Some(&first), FOLDER_ROWS + 1, &wanted), Err("there is no such folder".into()));
        assert!(rows.preview(Some(&first), FOLDER_ROWS, &|| true).is_err());
        // A row is asked about by the numbers of the folders it was
        // selected in, whatever has been found since.
        rows.found(8, &[(3, "C:/other".into())], true);
        assert_eq!(rows.preview(Some(&first), FOLDER_ROWS, &wanted), Ok(Some("row 40 of answer 7".into())));
        let second = rows.snapshot().unwrap();
        assert_eq!(rows.preview(Some(&second), FOLDER_ROWS, &wanted), Ok(Some("row 3 of answer 8".into())));
        // One past those of its answer, and one of no rows that are known.
        assert!(rows.preview(Some(&second), FOLDER_ROWS + 1, &wanted).is_err());
        assert!(rows.preview(None, FOLDER_ROWS, &wanted).is_err());
        // A workspace's row, or a session's, is the window's to show.
        assert_eq!(rows.preview(Some(&second), 2, &wanted), Ok(None));
        // Folders no daemon numbered have nothing to be asked about by.
        rows.set(&["C:/src".into()], true);
        assert_eq!(rows.preview(Some(&rows.snapshot().unwrap()), FOLDER_ROWS, &wanted), Ok(None));
        rows.say_inside_with(None);
        assert_eq!(rows.preview(Some(&second), FOLDER_ROWS, &wanted), Ok(None));
    }

    #[test]
    fn the_folders_a_picker_of_workspaces_lists_are_rows_past_its_own() {
        let rows = Arc::new(FolderRows::default());
        let provider = Provider::Folders(rows.clone());
        // None have been given yet.
        assert!(provider.snapshot().is_none() && !provider.is_done());
        let given = |folders: &[&str], done| {
            let folders: Vec<String> = folders.iter().map(|folder| folder.to_string()).collect();
            rows.set(&folders, done);
        };
        given(&["C:/src/one/beta/inner", "C:/src/one/beta", "C:/src/two/gamma"], false);
        // Each lot takes the place of the last, so they are searched again.
        assert!(!provider.is_append_only() && !provider.is_done());
        let folders = provider.snapshot().unwrap();
        let output = nfm_search_core::search::search(folders.clone(), "", || false).unwrap();
        assert_eq!(output.results.len(), 3);
        // They were found for what is typed, by the daemon. They stay as it
        // gave them, in its order, whatever is typed until it gives others.
        let output = nfm_search_core::search::search(folders.clone(), "gam", || false).unwrap();
        let found: Vec<_> = output.results.iter().map(|result| folders.row_text(result.node_index, "gam")).collect();
        assert_eq!(found, ["C:/src/one/beta/inner", "C:/src/one/beta", "C:/src/two/gamma"]);
        // They are a group of their own, with its title.
        assert_eq!(folders.group(1), Some(0));
        assert_eq!(folders.group_title(0).as_deref(), Some("Folders"));
        // Each is known by a number no row of the picker's own has.
        assert_eq!(folders.item(2).unwrap().node_index, FOLDER_ROWS + 2);
        assert_eq!(rows.folder(2).as_deref(), Some("C:/src/two/gamma"));
        // Given again, they are another version of the rows.
        let was = provider.snapshot_version();
        given(&["C:/src/two/gamma"], true);
        assert!(provider.snapshot_version() > was && provider.is_done());
        assert_eq!(provider.snapshot().unwrap().version(), provider.snapshot_version());
        assert_eq!(provider.snapshot().unwrap().len(), 1);
        assert_eq!(rows.folder(2), None);
    }
    #[test]
    fn a_windows_workspaces_are_found_before_sessions_and_those_before_remotes() {
        let row = |cells: [&str; 2], action| Entry {
            id: String::new(),
            label: String::new(),
            shortcut: None,
            cells: cells.iter().map(|cell| cell.to_string()).collect(),
            action,
        };
        // In the order that how well each matches would give them.
        let remote = crate::session::Place::Remote("pub".into());
        let entries = [
            row(["pub", "connected"], AppAction::PlacePage(remote)),
            row(["a pub of sorts", "detached"], AppAction::AttachSession("a".into())),
            row(["the long way to a p u b", ""], AppAction::SelectWorkspaceId(1)),
        ];
        let rows = |workspaces: bool| -> Arc<Snapshot> {
            let Session::Structured { snapshot } = PickerSource::rows(&entries, workspaces) else {
                panic!("rows are structured");
            };
            Arc::new(Snapshot::Structured(snapshot))
        };
        let snapshot = rows(true);
        let output = nfm_search_core::search::search(snapshot.clone(), "pub", || false).unwrap();
        let title = |row| snapshot.group(row).and_then(|group| snapshot.group_title(group));
        let found: Vec<_> =
            output.results.iter().map(|result| (result.node_index, title(result.node_index))).collect();
        let titled = |row, title: &str| (row, Some(title.to_owned()));
        assert_eq!(found, [titled(2, "Attached"), titled(1, "Detached"), titled(0, "Machines")]);
        // The titles say what the rows are: the columns have no names over them.
        assert_eq!(snapshot.header(""), None);
        // The rows of a command palette are in no groups, and keep their names.
        let palette = rows(false);
        assert!(!palette.has_groups() && palette.group(0).is_none());
        assert!(palette.header("").is_some());
    }
}

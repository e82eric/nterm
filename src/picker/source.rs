use super::{Items, command, config};
use crate::ghostty_ffi::{self, SnapshotCell, SnapshotCellRange};
use crate::terminal::HeldCopies;
use nfm_egui::copy_mode::TextRow;
use nfm_picker_sources::structured::{
    StructuredSchema, StructuredStreamingSnapshot, StructuredStreamingStore,
};
use nfm_search_core::fuzzy_search_session::SearchSnapshotProvider;
use nfm_search_core::search::SearchResult;
use nfm_search_core::snapshot_store::SnapshotStore;
use nfm_search_core::store::ItemsSource;
use nfm_search_core::store::PublishingStreamingItemStoreWithPayload;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;

type DocumentItems = nfm_egui::styled_document::DocumentItems<SnapshotCellRange>;
fn complete_document_source(store: &SnapshotStore<DocumentItems>) {
    if store.snapshot().is_none() {
        let document = nfm_egui::styled_document::DocumentBuilder::default().finish();
        store.publish(nfm_egui::styled_document::DocumentItemStore::new(document).snapshot());
    }
    store.complete();
}
enum Session {
    Streaming,
    Document {
        store: Arc<SnapshotStore<nfm_egui::styled_document::DocumentItems<SnapshotCellRange>>>,
    },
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
        if let Self::FileSystem { scan, .. } = self {
            scan.cancel();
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
            publisher.add_item(folder.as_bytes(), SnapshotCellRange::default());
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

/// How often a scrollback picker waiting for the pane's terminal looks
/// whether it has closed.
const WAIT_STEP: std::time::Duration = std::time::Duration::from_millis(20);

pub(super) struct Runtime {
    session: Session,
    store: Arc<SnapshotStore<Items>>,
    cancelled: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    document: Arc<std::sync::OnceLock<Arc<nfm_egui::styled_document::StyledDocument>>>,
    logical_origin: ghostty_ffi::SnapshotLogicalPosition,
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
    pub(super) fn document(
        &self,
    ) -> Arc<std::sync::OnceLock<Arc<nfm_egui::styled_document::StyledDocument>>> {
        self.runtime().document.clone()
    }
    pub(super) fn logical_range(
        &self,
        range: SnapshotCellRange,
    ) -> Option<ghostty_ffi::SnapshotLogicalRange> {
        let runtime = self.runtime();
        let document = runtime.document.get()?;
        let convert = |cell: SnapshotCell| {
            let position = document.source_position(cell.y as usize, cell.x)?;
            Some(ghostty_ffi::SnapshotLogicalPosition {
                line: runtime
                    .logical_origin
                    .line
                    .checked_add(position.line as u64)?,
                byte: (position.byte as u64).checked_add(if position.line == 0 {
                    runtime.logical_origin.byte
                } else {
                    0
                })?,
            })
        };
        Some(ghostty_ffi::SnapshotLogicalRange {
            start: convert(range.start)?,
            end: convert(range.end)?,
        })
    }
    pub(super) fn split_line(
        copies: HeldCopies,
        generation: u64,
        row: u64,
        total_rows: u64,
        columns: usize,
    ) -> Result<Self, String> {
        let start = row.saturating_sub(10);
        let end = row.saturating_add(11).min(total_rows);
        let mut lines = Vec::new();
        let mut document = nfm_egui::styled_document::DocumentBuilder::default()
            .with_source_origin(start as usize);
        let origin = copies
            .logical_position(generation, SnapshotCell { x: 0, y: start })
            .ok_or("Unable to locate line-split document")?;
        for y in start..end {
            let (text, styles, _) =
                read_styled_row(copies, generation, y).ok_or("Unable to read line-split snapshot")?;
            document.push_row(&text.text, &text.columns, text.wraps_to_next, &styles)?;
            lines.push(split_line_cells(y, &text, columns));
        }
        let target = usize::try_from(row - start).map_err(|_| "Invalid line-split row")?;
        let mut source =
            Self::split_candidates(nfm_picker_sources::line_split::split(&lines, target, &[]));
        let _ = source.runtime().document.set(document.finish());
        if let Self::Scrollback(runtime) = &mut source {
            runtime.logical_origin = origin;
        }
        Ok(source)
    }

    pub(super) fn split_candidates(
        candidates: Vec<nfm_picker_sources::line_split::Candidate>,
    ) -> Self {
        let store = Arc::new(SnapshotStore::new());
        let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
        for candidate in candidates {
            let range = SnapshotCellRange {
                start: SnapshotCell {
                    x: candidate.columns.start as u32,
                    y: candidate.row,
                },
                end: SnapshotCell {
                    x: candidate.columns.end.saturating_sub(1) as u32,
                    y: candidate.row,
                },
            };
            publisher.add_item(candidate.text.as_bytes(), range);
        }
        publisher.complete();
        Self::Scrollback(Runtime {
            session: Session::Streaming,
            store,
            cancelled: Arc::new(AtomicBool::new(false)),
            reader: None,
            document: Default::default(),
            logical_origin: Default::default(),
        })
    }
    pub(super) fn start(
        copies: Option<HeldCopies>,
        terminal: Option<std::sync::mpsc::Receiver<Result<super::TerminalCopy, String>>>,
        ctx: egui::Context,
        options: &mut config::Options,
        prompt_patterns: &crate::config::prompts::Patterns,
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
            crate::picker::config::Source::Scrollback { .. } => Session::Document {
                store: Arc::new(SnapshotStore::new_append_only()),
            },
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
        let document = Arc::new(std::sync::OnceLock::new());
        let reader = if let (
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
        } else if let crate::picker::config::Source::Scrollback {
            regex,
            unique,
            prompts,
        } = &options.source
            && let Some(terminal) = terminal
        {
            let Session::Document {
                store: document_items,
            } = &session
            else {
                unreachable!()
            };
            let document_items = document_items.clone();
            let regex = regex.clone();
            let prompts = prompts.then(|| prompt_patterns.clone());
            let mut seen = unique.then(std::collections::HashSet::new);
            let (cancelled, error) = (cancelled.clone(), error.clone());
            let failure_error = error.clone();
            let failure_ctx = ctx.clone();
            let failure_store = document_items.clone();
            let loaded_document = document.clone();
            crate::worker::spawn(
                "picker scrollback worker",
                move || {
                    // The pane's terminal, which may come after the picker
                    // opens. Waited for a little at a time: the picker holds
                    // where it is given until it closes, and waits for this
                    // to end as it does.
                    let copy = loop {
                        match terminal.recv_timeout(WAIT_STEP) {
                            Ok(copy) => break copy,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !cancelled.load(Ordering::Acquire) => {}
                            // Closed.
                            Err(_) => {
                                complete_document_source(&document_items);
                                return;
                            }
                        }
                    };
                    let super::TerminalCopy { generation, rows } = match copy {
                        Ok(copy) => copy,
                        Err(message) => {
                            *error.lock().unwrap() = Some(message);
                            complete_document_source(&document_items);
                            crate::app::wake(&ctx);
                            return;
                        }
                    };
                    // Export the document once. Subsequent search and preview
                    // reads use Rust storage without holding terminal locks.
                    let mut builder = nfm_egui::styled_document::DocumentBuilder::default();
                    // OSC 133 marks for each row, kept for listing prompts.
                    let mut row_prompts = Vec::new();
                    for row in 0..rows {
                        if cancelled.load(Ordering::Acquire) {
                            complete_document_source(&document_items);
                            return;
                        }
                        let captured = copies
                            .and_then(|copies| read_styled_row(copies, generation, row))
                            .ok_or_else(|| "Unable to read scrollback snapshot".to_owned())
                            .and_then(|(text, styles, prompt)| {
                                if prompts.is_some() {
                                    row_prompts.push(prompt);
                                }
                                builder.push_row(
                                    &text.text,
                                    &text.columns,
                                    text.wraps_to_next,
                                    &styles,
                                )
                            });
                        if let Err(message) = captured {
                            *error.lock().unwrap() = Some(message);
                            complete_document_source(&document_items);
                            crate::app::wake(&ctx);
                            return;
                        }
                    }
                    let document = builder.finish();
                    let _ = loaded_document.set(document.clone());
                    let mut publisher =
                        nfm_egui::styled_document::DocumentItemStore::new(document.clone());
                    let read = |row| {
                        if cancelled.load(Ordering::Acquire) {
                            return None;
                        }
                        let result = document.source_row(row as usize);
                        if result.is_none() && error.lock().unwrap().is_none() {
                            crate::error_log::error(
                                "picker",
                                "Unable to read scrollback snapshot",
                                "The terminal snapshot could not be read",
                            );
                            *error.lock().unwrap() =
                                Some("Unable to read scrollback snapshot".into());
                        }
                        result
                    };
                    let mut bottom = rows;
                    let mut batch = 0;
                    while bottom > 0 && !cancelled.load(Ordering::Acquire) {
                        let end = bottom - 1;
                        let mut start = end;
                        let Some(last) = read(end) else {
                            break;
                        };
                        let mut lines = vec![(end, last)];
                        while start > 0 {
                            let Some(previous) = read(start - 1) else {
                                break;
                            };
                            if !previous.wraps_to_next {
                                break;
                            }
                            start -= 1;
                            lines.push((start, previous));
                        }
                        if cancelled.load(Ordering::Acquire) {
                            break;
                        }
                        lines.reverse();
                        let items = match &prompts {
                            Some(patterns) => prompt_item(&lines, &row_prompts, patterns)
                                .filter(|(text, _)| {
                                    seen.as_mut().is_none_or(|seen| seen.insert(text.clone()))
                                })
                                .into_iter()
                                .collect(),
                            None => newest_logical_items(&lines, &regex, &mut seen),
                        };
                        for (text, range) in items {
                            if cancelled.load(Ordering::Acquire) {
                                break;
                            }
                            let offset = document
                                .source_byte_offset(range.start.y as usize, range.start.x)
                                .expect("captured candidate position");
                            publisher
                                .add(offset, text.len(), range)
                                .expect("captured candidate range");
                            batch += 1;
                            if batch >= 128 {
                                document_items.publish(publisher.snapshot());
                                batch = 0;
                                crate::app::wake(&ctx);
                            }
                        }
                        bottom = start;
                    }
                    document_items.publish(publisher.snapshot());
                    document_items.complete();
                    crate::app::wake(&ctx);
                },
                move |message| {
                    crate::error_log::error("picker", "Scrollback worker failed", &message);
                    *failure_error
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(message);
                    complete_document_source(&failure_store);
                    crate::app::wake(&failure_ctx);
                },
            )
        } else {
            if let crate::picker::config::Source::Items(items) = &options.source {
                let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
                for item in &items.values {
                    publisher.add_item(item.text.as_bytes(), SnapshotCellRange::default());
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
            reader,
            document,
            logical_origin: Default::default(),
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

    pub(super) fn stop_scrollback_reader(&mut self) {
        if let Self::Scrollback(runtime) = self {
            runtime.cancelled.store(true, Ordering::Release);
            if let Some(reader) = runtime.reader.take() {
                let _ = reader.join();
            }
        }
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
            Session::Document { store } => Provider::Document(store.clone()),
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
        result: &SearchResult,
    ) -> Option<std::borrow::Cow<'_, crate::actions::Entry>> {
        use std::borrow::Cow;
        let Self::CommandPalette { runtime, entries, .. } = self else { return None };
        if let Some(entry) = entries.get(result.node_index) {
            return Some(Cow::Borrowed(entry));
        }
        // A folder the picker lists after its rows, by where it is among
        // those found.
        let Session::Folders { store, place, .. } = &runtime.session else { return None };
        let folder = store.folder(result.node_index.checked_sub(FOLDER_ROWS)?)?;
        Some(Cow::Owned(folder_entry(place.clone()?, folder)))
    }
    pub(super) fn accepted_value(&self, result: &SearchResult) -> String {
        let value = match self {
            Self::CommandPalette { .. } => self.entry(result).map(|entry| entry.id.clone()),
            Self::Items { values, .. } => values.get(result.node_index as usize).cloned(),
            Self::Command {
                values: Some(values),
                ..
            } => values.lock().unwrap().get(&result.node_index).cloned(),
            _ => None,
        };
        value.unwrap_or_else(|| result.path.clone())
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
        result: &SearchResult,
    ) -> Option<crate::actions::AppAction> {
        self.entry(result).map(|entry| entry.action.clone())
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
    #[cfg(test)]
    fn test_runtime(store: Arc<SnapshotStore<Items>>) -> Runtime {
        Runtime {
            store,
            session: Session::Streaming,
            cancelled: Arc::new(AtomicBool::new(false)),
            reader: None,
            document: Default::default(),
            logical_origin: Default::default(),
        }
    }
    #[cfg(test)]
    pub(super) fn test_scrollback(store: Arc<SnapshotStore<Items>>) -> Self {
        Self::Scrollback(Self::test_runtime(store))
    }
    /// An items picker whose rows a test publishes to `store` as it goes,
    /// as they come from a program that is still writing them.
    #[cfg(test)]
    pub(super) fn test_items(store: Arc<SnapshotStore<Items>>) -> Self {
        Self::Items { runtime: Self::test_runtime(store), values: Vec::new() }
    }
}

impl Drop for PickerSource {
    fn drop(&mut self) {
        let join_reader = matches!(self, Self::Scrollback(_));
        let runtime = match self {
            Self::FileSystem(runtime)
            | Self::Scrollback(runtime)
            | Self::Items { runtime, .. }
            | Self::CommandPalette { runtime, .. }
            | Self::Command { runtime, .. } => runtime,
        };
        runtime.cancelled.store(true, Ordering::Release);
        runtime.session.stop();
        // Native snapshot pages must outlive their scrollback reader.
        // Command readers access only Rust-owned storage.
        if let Some(reader) = runtime.reader.take() {
            if join_reader {
                let _ = reader.join();
            }
        }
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

fn read_styled_row(
    copies: HeldCopies,
    generation: u64,
    row: u64,
) -> Option<(
    TextRow,
    Vec<nfm_egui::styled_document::ColumnStyleRun>,
    ghostty_ffi::RowPrompt,
)> {
    use nfm_egui::styled_document::{ColumnStyleRun, Style};
    // The native row reader caches its snapshot anchor. A UI-thread line split
    // may read while the original scrollback source is still publishing rows.
    static ROW_READ: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _read = ROW_READ.lock().unwrap_or_else(|error| error.into_inner());
    let data = copies.row(generation, row, true)?;
    let mut text = TextRow {
        text: String::from_utf8(data.text).ok()?,
        columns: data.columns,
        wraps_to_next: data.wraps_to_next,
    };
    trim_trailing_spaces(&mut text);
    let color = |value: u32| {
        (value != u32::MAX)
            .then(|| egui::Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8))
    };
    let styles = data
        .style_runs
        .iter()
        .map(|run| ColumnStyleRun {
            columns: run.start..run.end,
            style: Style {
                foreground: color(run.foreground),
                background: color(run.background),
                underline_color: color(run.underline_color),
                flags: run.flags,
                underline: run.underline != 0,
            },
        })
        .collect();
    Some((text, styles, data.prompt))
}

/// Drops the spaces that end a row which does not wrap into the next one.
/// Programs such as cargo on Windows clear a line by writing spaces up to the
/// terminal width; kept, they wrap a preview narrower than the terminal into
/// a blank second row. `push_row` restores trailing cells that have a
/// background, so only unstyled blanks are lost.
fn trim_trailing_spaces(row: &mut TextRow) {
    if row.wraps_to_next {
        return;
    }
    let len = row.text.trim_end_matches(' ').len();
    row.text.truncate(len);
    row.columns.truncate(len);
}

pub(super) fn logical_items(
    rows: &[(u64, TextRow)],
    regex: &regex::Regex,
) -> Vec<(String, SnapshotCellRange)> {
    let mut text = String::new();
    let mut points = Vec::new();
    for (y, row) in rows {
        if row.text.len() != row.columns.len() {
            return Vec::new();
        }
        text.push_str(&row.text);
        points.extend(row.columns.iter().map(|&x| SnapshotCell { x, y: *y }));
    }
    regex
        .find_iter(&text)
        .filter(|matched| !matched.as_str().trim().is_empty())
        .map(|matched| {
            (
                matched.as_str().to_owned(),
                SnapshotCellRange {
                    start: points[matched.start()],
                    end: points[matched.end() - 1],
                },
            )
        })
        .collect()
}

pub(super) fn newest_logical_items(
    rows: &[(u64, TextRow)],
    regex: &regex::Regex,
    seen: &mut Option<std::collections::HashSet<String>>,
) -> Vec<(String, SnapshotCellRange)> {
    logical_items(rows, regex)
        .into_iter()
        .rev()
        .filter(|(text, _)| seen.as_mut().is_none_or(|seen| seen.insert(text.clone())))
        .collect()
}

/// The command typed at a prompt in a logical line, with its cells. A line is
/// a prompt when OSC 133 marks it or a prompt pattern matches; `row_prompts`
/// holds the marks by snapshot row.
pub(super) fn prompt_item(
    rows: &[(u64, TextRow)],
    row_prompts: &[ghostty_ffi::RowPrompt],
    patterns: &crate::config::prompts::Patterns,
) -> Option<(String, SnapshotCellRange)> {
    let mut text = String::new();
    let mut points = Vec::new();
    for (y, row) in rows {
        if row.text.len() != row.columns.len() {
            return None;
        }
        text.push_str(&row.text);
        points.extend(row.columns.iter().map(|&x| SnapshotCell { x, y: *y }));
    }
    let line_rows: Vec<_> = rows
        .iter()
        .map(|(y, row)| crate::config::prompts::LineRow {
            columns: &row.columns,
            prompt: row_prompts.get(*y as usize).copied().unwrap_or_default(),
        })
        .collect();
    let start = crate::config::prompts::command_start(patterns, &text, &line_rows)?;
    let typed = &text[start..];
    let command = typed.trim();
    if command.is_empty() {
        return None;
    }
    let begin = start + (typed.len() - typed.trim_start().len());
    Some((
        command.to_owned(),
        SnapshotCellRange {
            start: points[begin],
            end: points[begin + command.len() - 1],
        },
    ))
}

#[cfg(test)]
pub(super) fn logical_item(rows: &[(u64, TextRow)]) -> Option<(String, SnapshotCellRange)> {
    let crate::picker::config::Source::Scrollback { regex, .. } =
        crate::picker::config::Options::default().source
    else {
        unreachable!()
    };
    logical_items(rows, &regex).into_iter().next()
}

/// Owned snapshots retain original indices and scrollback cell ranges.
pub(super) enum Snapshot {
    Streaming(Arc<Items>),
    Document(Arc<nfm_egui::styled_document::DocumentItems<SnapshotCellRange>>),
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
    pub range: Option<SnapshotCellRange>,
}
macro_rules! delegate_snapshot {
    ($self:ident, $method:ident $(, $arg:expr)*) => {
        match $self {
            Snapshot::Streaming(s) => ItemsSource::$method(s.as_ref(), $($arg),*),
            Snapshot::Document(s) => ItemsSource::$method(s.as_ref(), $($arg),*),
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
                Self::Document(s) => Some(*s.payload(index)),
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
    Document(Arc<SnapshotStore<nfm_egui::styled_document::DocumentItems<SnapshotCellRange>>>),
    Structured(Arc<StructuredStreamingSnapshot>),
    StructuredStream(Arc<SnapshotStore<StructuredStreamingSnapshot>>),
    FileSystem(
        Arc<nfm_file_system::walker_search_store::FileSystemSearchStore>,
        config::FileLayout,
    ),
    /// The folders a picker of workspaces lists after its rows.
    Folders(Arc<FolderRows>),
}

#[cfg(test)]
mod document_source_tests {
    use super::*;
    #[test]
    fn prompt_items_use_osc_input_marks_then_patterns() {
        let patterns = crate::config::prompts::Patterns::compile(&[r"^\d+:\d+>\s*".into()]).unwrap();
        let row = |text: &str, wraps_to_next| TextRow {
            text: text.into(),
            columns: (0..text.len() as u32).collect(),
            wraps_to_next,
        };
        let marked = |input_column| ghostty_ffi::RowPrompt {
            primary: true,
            marked: true,
            input_column,
        };
        // Rows 0-1: a wrapped command at a custom prompt only OSC 133 finds.
        // Row 2: a debugger prompt found by its pattern. Row 3: a marked
        // prompt with nothing typed.
        let prompts = [
            marked(Some(3)),
            Default::default(),
            Default::default(),
            marked(None),
        ];
        let item = |rows: &[(u64, TextRow)]| prompt_item(rows, &prompts, &patterns);
        let (text, range) = item(&[(0, row("λ git log", true)), (1, row(" -3", false))]).unwrap();
        assert_eq!(text, "git log -3");
        assert_eq!(
            (range.start, range.end),
            (SnapshotCell { x: 3, y: 0 }, SnapshotCell { x: 2, y: 1 },)
        );
        assert_eq!(item(&[(2, row("0:000> k", false))]).unwrap().0, "k");
        assert!(item(&[(3, row("PS C:\\> ", false))]).is_none());
        assert!(item(&[(2, row("plain output", false))]).is_none());
    }
    #[test]
    fn failed_document_load_publishes_an_empty_completed_source() {
        let store = SnapshotStore::<DocumentItems>::new_append_only();
        complete_document_source(&store);
        assert!(store.is_done());
        assert!(store.snapshot().unwrap().is_empty());
    }
    #[test]
    fn windowed_document_positions_include_logical_origin_and_utf8_bytes() {
        let mut source = PickerSource::test_scrollback(Arc::new(SnapshotStore::new()));
        let mut builder =
            nfm_egui::styled_document::DocumentBuilder::default().with_source_origin(40);
        builder.push_row("a界", &[0, 1, 1, 1], true, &[]).unwrap();
        builder.push_row("bc", &[0, 1], false, &[]).unwrap();
        builder.push_row("next", &[0, 1, 2, 3], false, &[]).unwrap();
        assert!(source.document().set(builder.finish()).is_ok());
        if let PickerSource::Scrollback(runtime) = &mut source {
            runtime.logical_origin = ghostty_ffi::SnapshotLogicalPosition { line: 12, byte: 7 };
        }
        let range = source
            .logical_range(SnapshotCellRange {
                start: SnapshotCell { x: 1, y: 41 },
                end: SnapshotCell { x: 2, y: 42 },
            })
            .unwrap();
        assert_eq!((range.start.line, range.start.byte), (12, 12));
        assert_eq!((range.end.line, range.end.byte), (13, 2));
    }

    #[test]
    fn rows_ending_a_line_drop_trailing_spaces_but_wrapped_rows_keep_them() {
        let row = |text: &str, wraps_to_next| TextRow {
            text: text.into(),
            columns: (0..text.len() as u32).collect(),
            wraps_to_next,
        };
        let mut padded = row("Compiling x   ", false);
        trim_trailing_spaces(&mut padded);
        assert_eq!(padded.text, "Compiling x");
        assert_eq!(padded.columns, (0..11).collect::<Vec<_>>());
        // A space before a soft wrap separates words of one logical line.
        let mut wrapped = row("word ", true);
        trim_trailing_spaces(&mut wrapped);
        assert_eq!(wrapped.text, "word ");
        let mut blank = row("   ", false);
        trim_trailing_spaces(&mut blank);
        assert!(blank.text.is_empty() && blank.columns.is_empty());
    }

    #[test]
    fn document_source_reuses_text_and_returns_original_terminal_ranges() {
        let mut builder = nfm_egui::styled_document::DocumentBuilder::default();
        builder.push_row("abc", &[0, 1, 2], true, &[]).unwrap();
        builder.push_row("def", &[0, 1, 2], false, &[]).unwrap();
        let document = builder.finish();
        let rows = (0..2)
            .map(|y| (y, document.source_row(y as usize).unwrap()))
            .collect::<Vec<_>>();
        let matches = logical_items(&rows, &regex::Regex::new("bcde").unwrap());
        let mut items = nfm_egui::styled_document::DocumentItemStore::new(document.clone());
        let (text, range) = &matches[0];
        items
            .add(
                document
                    .source_byte_offset(range.start.y as usize, range.start.x)
                    .unwrap(),
                text.len(),
                *range,
            )
            .unwrap();
        let store = Arc::new(SnapshotStore::new_append_only());
        store.publish(items.snapshot());
        store.complete();
        let provider = Provider::Document(store);
        let snapshot = provider.snapshot().unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot.get_string_lossy(0, &mut Vec::new()), "bcde");
        let candidate = snapshot.item(0).unwrap();
        assert_eq!(candidate.range, Some(*range));
        assert_eq!(range.start, SnapshotCell { x: 1, y: 0 });
        assert_eq!(range.end, SnapshotCell { x: 1, y: 1 });
        assert!(provider.is_append_only());
        assert!(provider.is_done());
    }
}
impl SearchSnapshotProvider<Snapshot> for Provider {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        match self {
            Self::Streaming(s) => s.snapshot().map(|s| Arc::new(Snapshot::Streaming(s))),
            Self::Document(s) => s.snapshot().map(|s| Arc::new(Snapshot::Document(s))),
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
            Self::Document(s) => s.snapshot_version(),
            Self::Structured(s) => s.version(),
            Self::StructuredStream(s) => s.snapshot_version(),
            Self::FileSystem(s, _) => s.snapshot_version(),
            Self::Folders(s) => s.version(),
        }
    }
    fn is_done(&self) -> bool {
        match self {
            Self::Streaming(s) => s.is_done(),
            Self::Document(s) => s.is_done(),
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
            Self::Document(s) => s.subscribe_updates(wake),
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
        let patterns = crate::config::prompts::Patterns::none();
        let ctx = egui::Context::default();
        let (mut source, _) =
            PickerSource::start(None, None, ctx, &mut options, &patterns);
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
        let row = SearchResult { node_index: FOLDER_ROWS, score: 0, path: String::new() };
        let entry = source.entry(&row).expect("a folder's row");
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
            PickerSource::start(None, None, ctx, &mut options, &patterns);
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
        let found: Vec<_> = output.results.iter().map(|result| result.path.clone()).collect();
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

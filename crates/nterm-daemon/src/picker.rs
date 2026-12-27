//! Pickers the daemon runs for programs in its shells. A program asks for
//! one by name; the daemon has what it lists and searches it, on its own
//! machine, and the UI attached to the program's pane shows the rows it is
//! sent and says what is typed and chosen. The UI is sent nothing but what
//! to show: what was chosen goes from here to the program.
//!
//! A program's first message is `Control::Pick`. What it says after that,
//! and is answered, is JSON in `Frame::Shell`:
//!
//! - `{"type":"open","request_id":ID,"picker":NAME,"params":{...}}` asks
//!   for a picker, and is answered
//!   `{"type":"opened","request_id":ID,"rows":BOOL}` once a UI has been
//!   asked to show it. `rows` says whether the picker takes the program's
//!   rows: `items` does, as does a picker of nterm-daemon.lua that has no
//!   rows of its own;
//! - `{"type":"items","request_id":ID,"sequence":N,"items":[{"id":..,
//!   "text":..,"value":..}]}` gives such a picker rows, and is answered
//!   `{"type":"ack","request_id":ID,"sequence":N}`; rows given to a picker
//!   that takes none end it with an error `bad_request`;
//!   `{"type":"end_items","request_id":ID}` says there are no more, and is
//!   answered `{"type":"input_complete","request_id":ID}`. Until then the
//!   picker shows it is still loading; given no rows, it is empty. A row
//!   may have `"columns":[..]`, what it shows in each column of a picker
//!   whose file names columns;
//!   a picker `prompt` has no rows and takes none: it asks for a line of
//!   text, and what is typed is what is chosen;
//! - a row given with `"asks":true` is one whose program says what shows
//!   for it, where the picker has previews (`opened` then has
//!   `"previews":true`). When the UI rests on it the program is sent
//!   `{"type":"preview","request_id":ID,"preview":N,"id":ROW}`, and answers
//!   when it can with `{"type":"previewed","request_id":ID,"preview":N,
//!   "text":..,"name":..,"extension":..,"syntax":..,"line":N}`, or with
//!   `"error"` in place of `text`. Only the answer to the last asked is
//!   passed on: there is nothing to say to stop an earlier one;
//! - `"resume":N` in `open` asks for no new picker: the one the daemon kept
//!   as `N`, shown again with the rows it had and what was typed (see
//!   `Kept`). It is answered `opened` with `"rows":false` and `"resumed":N`,
//!   or an error `not_kept`;
//! - `{"type":"cancel"}`, or leaving, ends it;
//! - `{"type":"float","request_id":ID,"command":LINE,"cwd":FOLDER}`, in
//!   place of `open`, asks for no picker: a float beside the program's
//!   pane, running `command`. It is answered
//!   `{"type":"floated","request_id":ID,"pane":N}` once it runs, and a
//!   result `exited` with its `code` when what it ran has ended. `cancel`,
//!   or leaving, ends what it runs;
//! - `{"type":"result","request_id":ID,"status":...}` is how it ended:
//!   `accepted` with `selected` and `query`, `cancelled` with `query`,
//!   `exited` with `code` (a float's), or `error` with `code` and
//!   `message`. Accepted or cancelled, `kept` is what the daemon keeps the
//!   picker as, to be asked for again with `resume`, where it keeps it.

use crate::configured::{Configured, Defined};
use crate::previewing::{Previewer, Shows};
use crate::log::log;
use nfm_file_system::{
    walker::{FileWalkerScan, PublishedSnapshot, ScanOptions, ScanRoot, start_scan},
    walker_search_store::FileSystemSearchStore,
};
use nfm_picker_sources::{
    command::{self, CommandSourceOptions, CommandSpec},
    file::{self, FileSourceOptions},
    records::{StreamControl, StreamSink, StreamValues},
};
use nfm_search_core::{
    fuzzy_search_session::{FuzzySearchSession, FuzzySearchUpdate, SearchSnapshotProvider},
    search::SearchSortMode,
    snapshot_store::SnapshotStore,
    store::{
        ItemsSource, PublishingStreamingItemStoreWithPayload, SearchPlan, StreamingItemSnapshotWithPayload,
    },
};
use crate::previewing::PaneStep;
use crate::copying::listing::Copied;
use nfm_copy_mode::copy_mode::CellRange;
use nterm_session::held::HeldRows;
use nterm_session::protocol::{Control, CopyLists, Frame, PaneId, PickerBinding, PickerPrompt, PickerRow, PickerSaid, PreviewKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender},
    },
};

/// Encoded frames on their way to a UI or a program, as `server` has them.
type Outbox = Sender<Vec<u8>>;

/// The most rows a UI is answered with, whatever it asks for.
const MOST_ROWS: usize = 1000;
/// How many of the answers a picker has sent it can still say the rows of:
/// a row is chosen from an answer the UI was shown, not always the last.
const KEPT_ANSWERS: usize = 8;
/// The largest request a program can make.
const MAX_REQUEST: usize = 1 << 20;
/// The most rows a program can give a picker: more are left out and counted.
const MOST_GIVEN: usize = 100_000;
/// The most characters of the name a program gives a picker of its rows.
const MOST_LABEL: usize = 64;
/// The most characters of what a program has a picker that asks for text
/// open with, and show while nothing is typed.
const MOST_TYPED: usize = 4096;
/// The most lines a picker reads of a file or of what a command prints.
const MOST_LINES: usize = 1_000_000;

/// A search runs on as many threads as it is let, and the daemon's first
/// work is its shells: searches are left all the processors but two, so
/// that a shell's output is passed on while one runs.
/// Done when the first picker is opened: a daemon that runs none has no
/// such threads.
fn limit_search_threads() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = processors.saturating_sub(2).max(1);
        // Refused only if something has searched already, which nothing has.
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|n| format!("picker search {n}"))
            .build_global();
    });
}

/// What a program asks for.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Said {
    Open {
        #[serde(default)]
        request_id: Value,
        picker: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
        /// The picker to show again in place of a new one: what the result
        /// of one the program had said it was `kept` as.
        #[serde(default)]
        resume: Option<u32>,
    },
    Items {
        #[serde(default)]
        request_id: Value,
        #[serde(default)]
        sequence: Value,
        items: Vec<Item>,
    },
    EndItems {
        #[serde(default)]
        request_id: Value,
    },
    /// A float beside the program's pane, running `command`: no picker.
    Float {
        #[serde(default)]
        request_id: Value,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
    /// What shows for the row the program was asked of with `preview`.
    Previewed {
        preview: u64,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        extension: Option<String>,
        #[serde(default)]
        syntax: Option<String>,
        #[serde(default)]
        line: Option<u64>,
        #[serde(default)]
        error: Option<String>,
    },
    Cancel,
    #[serde(other)]
    Other,
}
impl Said {
    /// What a program's message asks for, if it is understood.
    fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_REQUEST { None } else { serde_json::from_slice(bytes).ok() }
    }
}

/// One of the rows a program gives a picker of its own rows.
#[derive(Deserialize)]
struct Item {
    /// The program's name for it, which it is told of the one chosen.
    #[serde(default)]
    id: Option<String>,
    /// What the row shows, and is searched by.
    text: String,
    /// What the program is given when it is chosen: `text` when there is
    /// none.
    #[serde(default)]
    value: Option<Value>,
    /// What a preview of the machine's file may show for it, such as
    /// PowerShell's tooltip for a completion: its function is given it as
    /// `item.description`.
    #[serde(default)]
    description: Option<String>,
    /// Whether the program says what shows for it, when it is asked: see
    /// `Said::Previewed`.
    #[serde(default)]
    asks: bool,
    /// What it shows in each of the picker's columns, in their order, for
    /// a picker whose file names columns.
    #[serde(default)]
    columns: Option<Vec<String>>,
}

/// A picker the daemon has: what it lists.
struct Definition {
    label: String,
    lists: Lists,
    query: String,
    sort: SearchSortMode,
    /// Whether its rows have previews, and if so whether it opens showing
    /// the one of the selected row.
    preview: Option<bool>,
    /// Whether it is shown at the pane's cursor.
    /// The layout of the window's it asks to be laid out by: see
    /// `Control::PickerOpen`.
    layout: Option<String>,
    at_cursor: bool,
    /// What says what shows for a row, for a picker of the machine's file.
    resolves: Option<Resolves>,
}
/// The function of the machine's file that gives a picker its rows: where
/// it is, and what the picker was opened with. See `previewing::produce`.
struct Produces {
    file: PathBuf,
    name: String,
    params: BTreeMap<String, String>,
    /// What a picker that is a function was called with.
    context: Option<serde_json::Value>,
}
/// What a picker's rows are.
enum Lists {
    /// The files or the folders a walk finds.
    Walk(ScanOptions),
    /// The lines of a file: of what was typed at a shell, the newest first.
    File(FileSourceOptions),
    /// The lines a command prints, as a search of files does.
    Command(CommandSourceOptions),
    /// The lines a command prints, each split into columns of these names
    /// at `delimiter`.
    Table { command: CommandSourceOptions, names: Vec<String>, delimiter: String },
    /// Rows that are written in the file of the pickers.
    Fixed(Vec<crate::configured::Item>),
    /// What the program that asked gives, as `items`: in columns of these
    /// names, where the picker's file names some.
    Given(Option<Vec<String>>),
    /// What a function of the picker's file gives, in such columns.
    Produced { columns: Option<Vec<String>>, by: Produces },
    /// Nothing: the picker asks for a line of text, and what is typed is
    /// what is chosen.
    Typed(PickerPrompt),
    /// What a copy of a pane's rows has, which the copy says.
    Copied { copied: Receiver<Copied>, lists: CopyLists, regex: regex::Regex },
}


/// The most of a file that is sent as its preview.
const MOST_PREVIEW: usize = 256 * 1024;
/// The rows of a copy on each side of the selected one that are.
const PREVIEWED_ROWS: u64 = 250;
/// How many rows of a copy are found before any show.
const FIRST_ROWS: u32 = 128;
/// The most entries of a folder that are.
const MOST_LISTED: usize = 1000;
/// The most of a picture that is: one larger is not sent.
const MOST_PICTURE: u64 = 10 * 1024 * 1024;
/// The files that are pictures, by how their names end.
const PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff"];

/// What shows for a row: the start of a file, or what is in a folder.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    text: String,
    /// The file's name, for one shown as it is.
    name: Option<String>,
    truncated: bool,
    error: Option<String>,
    /// The file itself, where it is a picture, in place of `text`.
    picture: Option<Vec<u8>>,
}
impl Shown {
    fn of(path: &Path) -> Self {
        let shown = if path.is_dir() { Self::folder(path) } else { Self::file(path) };
        shown.unwrap_or_else(|error| Self { error: Some(error.to_string()), ..Default::default() })
    }

    fn file(path: &Path) -> std::io::Result<Self> {
        use std::io::Read;
        let file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        // A picture is sent as it is, for the UI to draw.
        let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase());
        if extension.is_some_and(|extension| PICTURES.contains(&extension.as_str())) {
            if size > MOST_PICTURE {
                return Ok(Self { text: format!("A picture too large to show: {size} bytes"), ..Default::default() });
            }
            let mut bytes = Vec::new();
            (&file).take(MOST_PICTURE).read_to_end(&mut bytes)?;
            if !bytes.is_empty() {
                return Ok(Self { picture: Some(bytes), ..Default::default() });
            }
            return Ok(Self { text: "An empty file".into(), ..Default::default() });
        }
        let mut bytes = Vec::new();
        file.take(MOST_PREVIEW as u64).read_to_end(&mut bytes)?;
        // A file with a zero byte near its start is not one to read as text.
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            return Ok(Self { text: format!("Not text: {size} bytes"), ..Default::default() });
        }
        let truncated = size > bytes.len() as u64;
        if truncated {
            // Not half a line, nor half a character.
            let whole = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
            bytes.truncate(whole);
        }
        Ok(Self {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()),
            truncated,
            error: None,
            picture: None,
        })
    }

    /// Folders first, each with a `\` after it, then files, by name.
    fn folder(path: &Path) -> std::io::Result<Self> {
        let mut entries = Vec::new();
        let mut truncated = false;
        for entry in std::fs::read_dir(path)? {
            if entries.len() == MOST_LISTED {
                truncated = true;
                break;
            }
            let entry = entry?;
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            entries.push((!folder, entry.file_name().to_string_lossy().into_owned()));
        }
        entries.sort_by(|a, b| (a.0, a.1.to_lowercase()).cmp(&(b.0, b.1.to_lowercase())));
        let lines: Vec<String> = entries
            .into_iter()
            .map(|(file, name)| if file { name } else { format!("{name}{}", std::path::MAIN_SEPARATOR) })
            .collect();
        let text = if lines.is_empty() { "Empty folder".to_owned() } else { lines.join("\n") };
        Ok(Self { text, truncated, ..Default::default() })
    }
}

/// `path` with a `~` it starts with, alone or before a separator, taken to
/// be this machine's home folder.
pub(crate) fn in_home(path: PathBuf) -> Result<PathBuf, String> {
    let Some(text) = path.to_str() else { return Ok(path) };
    let rest = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => rest.trim_start_matches(['/', '\\']),
        _ => return Ok(path),
    };
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    let home = PathBuf::from(home.ok_or("there is no home folder to read ~ as")?);
    Ok(if rest.is_empty() { home } else { home.join(rest) })
}

/// Whether a picker opened with `params` is shown at the pane's cursor:
/// its `position` is `cursor`.
fn at_cursor(params: &BTreeMap<String, String>) -> bool {
    params.get("position").is_some_and(|position| position == "cursor")
}

/// The layout a picker opened with `params` asks to be laid out by: its
/// `position`, where that is no position a picker has of itself. The
/// window showing it has the layouts, and looks the name up.
fn layout(params: &BTreeMap<String, String>) -> Option<String> {
    let name = params.get("position").map(|name| name.trim()).filter(|name| !name.is_empty())?;
    let position = ["top", "center", "bottom", "cursor", "fullpane"].iter().any(|position| name.eq_ignore_ascii_case(position));
    (!position).then(|| name.chars().take(MOST_LABEL).collect())
}

/// The pickers the daemon has of its own. `items` is what the program that
/// asked gives after it, called `label`. `prompt` has no rows: it asks for a
/// line of text, with `prompt` before it and `placeholder` while there is
/// none, and the program is given what is typed. Each starts with `query`,
/// and is shown at the pane's cursor when `position` is `cursor`. Any other
/// is the machine's file's to say: see `configured`.
fn define(name: &str, params: &BTreeMap<String, String>) -> Result<Definition, String> {
    let given = |name: &str| params.get(name).map(|text| text.trim()).filter(|text| !text.is_empty());
    // One line, whatever is in it.
    let line = |text: &str, most: usize| -> String {
        text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(most).collect()
    };
    let query = params.get("query").cloned().unwrap_or_default();
    let (label, lists, query) = match name {
        "items" => (given("label").unwrap_or("Items").chars().take(MOST_LABEL).collect(), Lists::Given(None), query),
        "prompt" => {
            let asks = PickerPrompt {
                prompt: given("prompt").map(|prompt| line(prompt, MOST_LABEL)),
                placeholder: line(given("placeholder").unwrap_or_default(), MOST_TYPED),
            };
            ("Prompt".to_owned(), Lists::Typed(asks), line(&query, MOST_TYPED))
        }
        _ => return Err(format!("no picker named {name}")),
    };
    Ok(Definition {
        label,
        lists,
        query,
        sort: SearchSortMode::Score,
        preview: None,
        at_cursor: at_cursor(params),
        layout: layout(params),
        resolves: None,
    })
}

/// The folders `roots` and those under them, no more than `depth` levels
/// down or all of them with 0, each as its whole path: what a UI asks for
/// to start a workspace in (see `Control::FoldersAsk`). A root that starts
/// with `~` is in this machine's home folder. With `drives`, this machine's
/// drives after them, to that many levels: the walk lists a folder under
/// two of them once.
fn search_of_folders(roots: &[String], depth: i32, drives: Option<u32>) -> Result<Definition, String> {
    if roots.is_empty() && drives.is_none() {
        return Err("no folders to look under were given".into());
    }
    let mut whole = Vec::with_capacity(roots.len());
    for root in roots {
        // Spelled as the folders found under it are: `E:/src` would list
        // `E:/src\nterm`, and `E:/` what is in it as `E:/\src`.
        let root = match cfg!(windows) {
            true => root.replace('/', "\\"),
            false => root.clone(),
        };
        let root = in_home(PathBuf::from(root))?;
        if root.is_relative() || !root.is_dir() {
            return Err(format!("{} is not a folder", root.display()));
        }
        whole.push(ScanRoot { path: root, depth: ScanRoot::levels(depth) });
    }
    // A drive is not looked at first: one that does not answer holds up
    // its own part of the walk and no more.
    if let Some(levels) = drives {
        whole.extend(ScanRoot::all(nfm_file_system::default_roots(), Some(levels)));
    }
    Ok(Definition {
        label: "Directories".into(),
        lists: Lists::Walk(ScanOptions {
            roots: whole,
            directories_only: true,
            files_only: false,
            relative: false,
        }),
        query: String::new(),
        sort: SearchSortMode::Score,
        preview: Some(false),
        at_cursor: false,
        layout: None,
        resolves: None,
    })
}

/// The names of the pickers the daemon has of its own. The file of the
/// machine's pickers has none of these names: see `configured`.
pub(crate) const BUILT_IN: [&str; 2] = ["items", "prompt"];

/// What is given for `{name}`, where `text` is that and no more.
fn given<'a>(text: &'a str, params: &'a BTreeMap<String, String>) -> Result<&'a str, String> {
    match text.strip_prefix('{').and_then(|text| text.strip_suffix('}')) {
        Some(name) => {
            params.get(name).map(String::as_str).ok_or_else(|| format!("it was not opened with {name}"))
        }
        None => Ok(text),
    }
}

/// A picker of the machine's file, opened with `params`. They fill what
/// the file leaves to be given, as `{name}`, and say where: they are never
/// which program is run, and each is one argument whole, whatever is in it.
fn configured(
    name: &str,
    defined: Defined,
    file: Option<PathBuf>,
    params: &BTreeMap<String, String>,
) -> Result<Definition, String> {
    use crate::configured::{Lists as Of, Position, Sort};
    let cwd = params.get("cwd").map(PathBuf::from);
    if let Some(cwd) = cwd.as_ref().filter(|cwd| cwd.is_relative() || !cwd.is_dir()) {
        return Err(format!("{} is not a folder", cwd.display()));
    }
    let Defined { presentation, lists, preview: resolved, action: acts, keys, context } = defined;
    let mut preview = None;
    let lists = match lists {
        Of::Command { args, cwd: folder, line_continuation, success_exit_codes, unique, columns, delimiter, .. } => {
            let mut filled = Vec::with_capacity(args.len());
            for argument in &args {
                let argument = given(argument, params)?;
                if argument.contains('\0') {
                    return Err("an argument has a NUL in it".into());
                }
                filled.push(argument.to_owned());
            }
            let mut command = CommandSpec::new(filled.remove(0));
            command.arguments = filled;
            // Where it was opened, or where the file says, in that order.
            command.working_directory = cwd.or(folder.map(PathBuf::from));
            if let Some(folder) = command.working_directory.as_ref().filter(|folder| !folder.is_dir()) {
                return Err(format!("{} is not a folder", folder.display()));
            }
            command.output_limit = 16 * 1024;
            let mut options = CommandSourceOptions::new(command);
            options.line_continuation = line_continuation;
            options.unique = unique.unwrap_or(false);
            if let Some(codes) = success_exit_codes {
                options.success_exit_codes = codes;
            }
            // With columns, each line is split into them and they show
            // lined up, under their names.
            match columns {
                None if delimiter.is_some() => return Err("delimiter is for a picker with columns".into()),
                None => Lists::Command(options),
                Some(names) => {
                    if names.is_empty() || names.len() > 32 {
                        return Err("it has from 1 to 32 columns".into());
                    }
                    if options.line_continuation.is_some() || options.unique {
                        return Err("columns do not go with line_continuation or unique".into());
                    }
                    nfm_picker_sources::structured::StructuredSchema::new(names.clone())
                        .map_err(|error| format!("columns: {error}"))?;
                    let delimiter = delimiter.unwrap_or_else(|| "\t".to_owned());
                    if delimiter.is_empty() {
                        return Err("delimiter is empty".into());
                    }
                    Lists::Table { command: options, names, delimiter }
                }
            }
        }
        Of::File { path, reverse, line_continuation, unique, .. } => {
            let mut path = PathBuf::from(given(&path, params)?);
            if path.is_relative() {
                path = cwd.ok_or_else(|| format!("{} is not a whole path", path.display()))?.join(path);
            }
            if !path.is_file() {
                return Err(format!("{} is not a file", path.display()));
            }
            let mut options = FileSourceOptions::new(path);
            options.reverse = reverse;
            options.line_continuation = line_continuation;
            options.unique = unique.unwrap_or(false);
            Lists::File(options)
        }
        Of::Items { items: Some(items), .. } => Lists::Fixed(items),
        // None written: a function of the file gives them, or the program
        // that opens it does, in the columns the file names, if it names
        // any.
        Of::Items { items: None, columns, produced, .. } => {
            if let Some(names) = &columns {
                if names.is_empty() || names.len() > 32 {
                    return Err("it has from 1 to 32 columns".into());
                }
                nfm_picker_sources::structured::StructuredSchema::new(names.clone())
                    .map_err(|error| format!("columns: {error}"))?;
            }
            match produced {
                false => Lists::Given(columns),
                true => {
                    let file = file.clone().ok_or("the file its function is in is not known")?;
                    let by = Produces { file, name: name.to_owned(), params: params.clone(), context: context.clone() };
                    Lists::Produced { columns, by }
                }
            }
        }
        Of::FileSystem { roots, max_depth, files_only, directories_only, relative, .. } => {
            let mut roots: Vec<PathBuf> = match params.get("roots") {
                Some(roots) => serde_json::from_str::<Vec<String>>(roots)
                    .map_err(|error| format!("roots is not a list of folders: {error}"))?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
                None => roots.into_iter().map(PathBuf::from).collect(),
            };
            if roots.is_empty() {
                roots.push(cwd.ok_or("it has no roots, and was opened with no cwd")?);
            }
            if let Some(root) = roots.iter().find(|root| root.is_relative() || !root.is_dir()) {
                return Err(format!("{} is not a folder", root.display()));
            }
            if max_depth.is_some_and(|depth| depth < 0) {
                return Err("max_depth is less than nothing".into());
            }
            // Its rows are files and folders: they show as those of the
            // daemon's own pickers of them do.
            // Whether it opens showing them is the file's to say, as of
            // any picker of the file.
            preview = Some(presentation.preview_visible);
            Lists::Walk(ScanOptions {
                roots: ScanRoot::all(roots, max_depth.and_then(ScanRoot::levels)),
                directories_only,
                files_only,
                relative,
            })
        }
    };
    // Where the file says what shows for a row, every row has a preview,
    // and it is the file's and not the daemon's own.
    let resolves = match file {
        Some(file) if resolved || acts || !keys.is_empty() => {
            if resolved {
                // The file says whether it opens showing them: what a
                // window would do with a picker of its own does not.
                preview = Some(presentation.preview_visible);
            }
            Some(Resolves { file, name: name.to_owned(), params: params.clone(), preview: resolved, action: acts, keys, context })
        }
        _ => None,
    };
    Ok(Definition {
        label: name.chars().take(MOST_LABEL).collect(),
        lists,
        query: params.get("query").cloned().or(presentation.initial_query).unwrap_or_default(),
        sort: match presentation.sort {
            Sort::Score => SearchSortMode::Score,
            Sort::SourceOrder => SearchSortMode::SourceOrder,
        },
        preview,
        at_cursor: presentation.position == Position::Cursor || at_cursor(params),
        // What it is opened with says more of this one time than the file.
        layout: layout(params).or(presentation.layout.map(|name| name.chars().take(MOST_LABEL).collect())),
        resolves,
    })
}

/// Rows that are lines of text: of a file, or what a program gave.
type Lines = StreamingItemSnapshotWithPayload<()>;
/// Rows of columns: see `Lists::Table`.
type Table = nfm_picker_sources::structured::StructuredStreamingSnapshot;

/// What a copy of a pane's rows has, each with its cells there.
type Copies = StreamingItemSnapshotWithPayload<CellRange>;

/// What a picker lists so far, as it is searched.
enum Listed {
    /// What a walk has found: the folders the walk was given, which are
    /// entries of it too, and what is in them.
    Files(Arc<PublishedSnapshot>),
    Lines(Arc<Lines>),
    /// Lines split into columns, which show lined up under their names.
    Table(Arc<Table>),
    Copied(Arc<Copies>),
}
impl Listed {
    /// The cells of a row, of a copy.
    fn range(&self, index: usize) -> Option<CellRange> {
        match self {
            Self::Copied(items) => Some(*items.payload(index)),
            _ => None,
        }
    }
}
impl ItemsSource for Listed {
    type Item = String;
    fn version(&self) -> u64 {
        match self {
            Self::Files(found) => found.version(),
            Self::Lines(lines) => lines.version(),
            Self::Table(table) => table.version(),
            Self::Copied(items) => items.version(),
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Files(found) => found.len(),
            Self::Lines(lines) => lines.len(),
            Self::Table(table) => table.len(),
            Self::Copied(items) => items.len(),
        }
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn get_string<'a>(
        &'a self,
        index: usize,
        stack_buffer: &'a mut [u8],
        heap_buffer: &'a mut Vec<u8>,
    ) -> &'a [u8] {
        match self {
            Self::Files(found) => found.get_string(index, stack_buffer, heap_buffer),
            Self::Lines(lines) => lines.get_string(index, stack_buffer, heap_buffer),
            Self::Table(table) => table.get_string(index, stack_buffer, heap_buffer),
            Self::Copied(items) => items.get_string(index, stack_buffer, heap_buffer),
        }
    }
    fn get_string_lossy(&self, node_index: usize, out: &mut Vec<u8>) -> String {
        match self {
            Self::Files(found) => found.get_string_lossy(node_index, out),
            Self::Lines(lines) => lines.get_string_lossy(node_index, out),
            Self::Table(table) => table.get_string_lossy(node_index, out),
            Self::Copied(items) => items.get_string_lossy(node_index, out),
        }
    }
    /// What a row is: the whole path of a file, and for a line what it
    /// shows.
    fn item(&self, node_index: usize) -> Option<String> {
        match self {
            Self::Files(found) => Some(found.absolute_path(node_index)?.to_string_lossy().into_owned()),
            Self::Lines(lines) => {
                (node_index < lines.len()).then(|| lines.get_string_lossy(node_index, &mut Vec::new()))
            }
            Self::Table(table) => (node_index < table.len()).then(|| table.value(node_index)),
            Self::Copied(items) => {
                (node_index < items.len()).then(|| items.get_string_lossy(node_index, &mut Vec::new()))
            }
        }
    }
    // A table's rows show lined up under its columns' names, and it reads
    // a query its own way: a column may be named in it.
    fn header(&self, query: &str) -> Option<String> {
        match self {
            Self::Table(table) => ItemsSource::header(&**table, query),
            _ => None,
        }
    }
    fn display_text(&self, node_index: usize, query: &str) -> Option<String> {
        match self {
            Self::Table(table) => ItemsSource::display_text(&**table, node_index, query),
            _ => None,
        }
    }
    fn effective_query(&self, input: &str) -> String {
        match self {
            Self::Files(found) => found.effective_query(input),
            Self::Lines(lines) => lines.effective_query(input),
            Self::Table(table) => table.effective_query(input),
            Self::Copied(items) => items.effective_query(input),
        }
    }
    fn create_search_plan(&self, query: &str) -> Box<dyn SearchPlan + '_> {
        match self {
            Self::Files(found) => found.create_search_plan(query),
            Self::Lines(lines) => lines.create_search_plan(query),
            Self::Table(table) => table.create_search_plan(query),
            Self::Copied(items) => items.create_search_plan(query),
        }
    }
}
/// Where what a picker lists is added to, as what a search of `Listed`
/// reads.
enum Found {
    Walk(Arc<FileSystemSearchStore>),
    Lines(Arc<SnapshotStore<Lines>>),
    Table(Arc<SnapshotStore<Table>>),
    Copied(Arc<SnapshotStore<Copies>>),
}
impl SearchSnapshotProvider<Listed> for Found {
    fn snapshot(&self) -> Option<Arc<Listed>> {
        Some(Arc::new(match self {
            Self::Walk(store) => Listed::Files(SearchSnapshotProvider::snapshot(&**store)?),
            Self::Lines(store) => Listed::Lines(SearchSnapshotProvider::snapshot(&**store)?),
            Self::Table(store) => Listed::Table(SearchSnapshotProvider::snapshot(&**store)?),
            Self::Copied(store) => Listed::Copied(SearchSnapshotProvider::snapshot(&**store)?),
        }))
    }
    fn snapshot_version(&self) -> u64 {
        match self {
            Self::Walk(store) => SearchSnapshotProvider::snapshot_version(&**store),
            Self::Lines(store) => SearchSnapshotProvider::snapshot_version(&**store),
            Self::Table(store) => SearchSnapshotProvider::snapshot_version(&**store),
            Self::Copied(store) => SearchSnapshotProvider::snapshot_version(&**store),
        }
    }
    fn is_done(&self) -> bool {
        match self {
            Self::Walk(store) => SearchSnapshotProvider::is_done(&**store),
            Self::Lines(store) => SearchSnapshotProvider::is_done(&**store),
            Self::Table(store) => SearchSnapshotProvider::is_done(&**store),
            Self::Copied(store) => SearchSnapshotProvider::is_done(&**store),
        }
    }
    fn subscribe_updates(&self, wake: crossbeam_channel::Sender<()>) -> bool {
        match self {
            Self::Walk(store) => store.subscribe_updates(wake),
            Self::Lines(store) => store.subscribe_updates(wake),
            Self::Table(store) => store.subscribe_updates(wake),
            Self::Copied(store) => store.subscribe_updates(wake),
        }
    }
    fn skipped_items(&self) -> usize {
        match self {
            Self::Walk(store) => store.skipped_items(),
            Self::Lines(store) => store.skipped_items(),
            Self::Table(store) => store.skipped_items(),
            Self::Copied(store) => store.skipped_items(),
        }
    }
}


/// When a UI is sent what was found. An answer to a query not yet answered
/// goes at once. More found for a query already answered, as while a walk
/// goes on, goes only once the UI has said it took the last it was sent:
/// until then the newest waits, in place of any that waited before it. So
/// no more is queued for a UI than it takes, however slowly it does.
struct Flow<T> {
    /// Counts what was sent, from one.
    serial: u64,
    /// The revision last asked for.
    asked: Option<u64>,
    /// Whether that one has been answered.
    answered: bool,
    /// The serial of what was sent and not yet said to be taken.
    unseen: Option<u64>,
    waiting: Option<T>,
}
impl<T> Flow<T> {
    fn new() -> Self {
        Self { serial: 0, asked: None, answered: false, unseen: None, waiting: None }
    }
    fn asked(&mut self, revision: u64) {
        self.asked = Some(revision);
        self.answered = false;
        self.waiting = None;
    }
    /// What was found for `revision`: to send now with the serial given, or
    /// nothing to send yet, or ever for a query that is no longer the one.
    fn found(&mut self, revision: u64, what: T) -> Option<(u64, T)> {
        if self.asked != Some(revision) {
            return None;
        }
        if self.answered && self.unseen.is_some() {
            self.waiting = Some(what);
            return None;
        }
        self.answered = true;
        Some(self.send(what))
    }
    /// The UI took what was sent with `serial`.
    fn seen(&mut self, serial: u64) -> Option<(u64, T)> {
        if self.unseen != Some(serial) {
            return None;
        }
        self.unseen = None;
        let waiting = self.waiting.take()?;
        Some(self.send(waiting))
    }
    fn send(&mut self, what: T) -> (u64, T) {
        self.serial += 1;
        self.unseen = Some(self.serial);
        (self.serial, what)
    }
}


/// What was found for a query, before it has a serial.
#[derive(Clone)]
struct Answer {
    update: Arc<FuzzySearchUpdate>,
    source: Arc<Listed>,
}

/// What a picker lists, and how that is added to and stopped.
enum Source {
    Walk { store: Arc<FileSystemSearchStore>, scan: FileWalkerScan },
    /// Lines read as they come, of a file or of what a command prints, on
    /// a thread that stops when `cancelled`.
    /// `whole` has, by row, what a row is where that is not what it shows:
    /// a command of several lines, which shows as one.
    Read { store: Arc<SnapshotStore<Lines>>, cancelled: Arc<AtomicBool>, whole: StreamValues },
    /// Lines a command prints, split into columns. `whole` has each line
    /// as it was printed, which is what its row is.
    Table { store: Arc<SnapshotStore<Table>>, cancelled: Arc<AtomicBool>, whole: StreamValues },
    /// What the program gives.
    Given(Arc<Feed>),
    /// What a copy of a pane's rows has, and its rows once the copy has said
    /// them.
    Copied { store: Arc<SnapshotStore<Copies>>, rows: Arc<OnceLock<Arc<HeldRows>>>, cancelled: Arc<AtomicBool> },
}
/// The rows a program has given.
struct Given {
    /// Where they are added, until the program says it has no more.
    adding: Option<Adding>,
    /// By row: the program's name for it, what it is, what it said of it,
    /// and whether it is asked what shows for it.
    rows: Vec<(String, Value, Option<String>, bool)>,
}
/// The rows a program gives a picker, and where they are put. The program's
/// connection has it as the picker does, so what it gives is put there
/// without the picker being looked for.
/// Where a program's rows are added: as lines, or in so many columns.
enum Adding {
    Lines(PublishingStreamingItemStoreWithPayload<()>),
    Table(Box<nfm_picker_sources::structured::StructuredStreamingStore>, usize),
}
/// What a program's rows are searched as: lines, or rows of columns where
/// the picker's file names some.
enum Fed {
    Lines(Arc<SnapshotStore<Lines>>),
    Table(Arc<SnapshotStore<Table>>),
}
struct Feed {
    store: Fed,
    given: Mutex<Given>,
    /// The way to the program that gives the rows, and its name for what
    /// it asked: it is asked what shows for a row that `asks`. None for
    /// rows no program gives. Another's when the picker is brought back
    /// for it: see `Kept`.
    program: Mutex<Option<(Outbox, Value)>>,
    /// The most rows it takes: more are left out and counted.
    most: usize,
    /// Set to stop the function that gives the rows, where one does: see
    /// `Lists::Produced`. None for rows no function gives.
    producing: Option<Arc<AtomicBool>>,
}
impl Feed {
    /// Where rows that are given are put and searched: in columns of the
    /// names `columns`, or as lines with none. The names were looked at
    /// when the picker was defined: were they no columns after all, the
    /// rows are lines.
    fn stores(columns: Option<Vec<String>>) -> (Fed, Adding) {
        use nfm_picker_sources::structured::{StructuredSchema, StructuredStreamingStore};
        let schema = columns.and_then(|names| Some((names.len(), StructuredSchema::new(names).ok()?)));
        match schema {
            Some((count, schema)) => {
                let adding = Adding::Table(Box::new(StructuredStreamingStore::new(schema)), count);
                (Fed::Table(Arc::new(SnapshotStore::new_append_only())), adding)
            }
            None => {
                let store = Arc::new(SnapshotStore::new_append_only());
                let adding = Adding::Lines(PublishingStreamingItemStoreWithPayload::new(store.clone()));
                (Fed::Lines(store), adding)
            }
        }
    }

    /// How many rows it has.
    fn len(&self) -> usize {
        self.given.lock().unwrap().rows.len()
    }

    /// Rows are given. They are not taken once all are said to have been,
    /// or the picker has ended. False when they were not all taken: for
    /// that, or because there are more than it takes.
    fn add(&self, items: Vec<Item>) -> bool {
        let mut given = self.given.lock().unwrap();
        let Given { adding: Some(adding), rows } = &mut *given else { return false };
        let mut left_out = 0;
        for item in items {
            if rows.len() >= self.most {
                left_out += 1;
                continue;
            }
            // A row is one line, whatever is in what it shows.
            let line = |text: &str| -> String {
                text.chars().map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c }).collect()
            };
            match adding {
                Adding::Lines(lines) => {
                    lines.add_item(line(&item.text).as_bytes(), ());
                }
                // What it shows in each column: a row given none is its
                // text, in the first. More than there are columns are left.
                Adding::Table(table, count) => {
                    let mut fields: Vec<String> = match &item.columns {
                        Some(columns) => columns.iter().map(|column| line(column)).collect(),
                        None => vec![line(&item.text)],
                    };
                    fields.resize(*count, String::new());
                    if table.add_record(&csv::StringRecord::from(fields)).is_err() {
                        left_out += 1;
                        continue;
                    }
                }
            }
            let id = item.id.unwrap_or_else(|| rows.len().to_string());
            rows.push((id, item.value.unwrap_or(Value::String(item.text)), item.description, item.asks));
        }
        match (adding, &self.store) {
            (Adding::Lines(lines), _) => lines.publish(),
            (Adding::Table(table, _), Fed::Table(store)) => store.publish(table.snapshot()),
            (Adding::Table(..), Fed::Lines(_)) => {}
        }
        if left_out > 0 {
            match &self.store {
                Fed::Lines(store) => store.add_skipped(left_out),
                Fed::Table(store) => store.add_skipped(left_out),
            }
        }
        left_out == 0
    }

    /// The program has given all its rows.
    fn complete(&self) {
        match (self.given.lock().unwrap().adding.take(), &self.store) {
            (Some(Adding::Lines(mut lines)), _) => lines.complete(),
            // Given none, it is a table of none.
            (Some(Adding::Table(mut table, _)), Fed::Table(store)) => {
                store.publish(table.snapshot());
                store.complete();
            }
            _ => {}
        }
    }
}
/// The picker a program has open.
pub(crate) struct Mine {
    pub(crate) number: u32,
    /// Where its rows are put, if it is a picker of the program's own rows.
    feed: Option<Arc<Feed>>,
}
/// What came of the message of a program that has no picker yet.
pub(crate) enum Opening {
    /// It asked for one, which is open.
    Opened(Mine),
    /// It has not asked for one.
    NotYet,
    /// It asked for a float instead, which the session has to add: see
    /// `Said::Float`.
    Float { request_id: Value, command: Option<String>, cwd: Option<String> },
    /// The conversation is over: it was refused one, or is done.
    Over,
}
impl Source {
    fn found(&self) -> Found {
        match self {
            Self::Walk { store, .. } => Found::Walk(store.clone()),
            Self::Read { store, .. } => Found::Lines(store.clone()),
            Self::Given(feed) => match &feed.store {
                Fed::Lines(store) => Found::Lines(store.clone()),
                Fed::Table(store) => Found::Table(store.clone()),
            },
            Self::Table { store, .. } => Found::Table(store.clone()),
            Self::Copied { store, .. } => Found::Copied(store.clone()),
        }
    }
    fn skipped(&self) -> usize {
        self.found().skipped_items()
    }
    /// Whether it has all the rows it will have.
    fn done(&self) -> bool {
        self.found().is_done()
    }
    /// About how much its rows take, in bytes: what they show, counted
    /// from some of them, and what each is where that is kept apart. It is
    /// to tell a list that is small from one that is not, and no more.
    fn size(&self) -> usize {
        // What is kept of a row besides what it shows, at the least.
        const EACH: usize = 64;
        const COUNTED: usize = 1024;
        let shown = self.found().snapshot().map_or(0, |rows| {
            let count = rows.len();
            let step = (count / COUNTED).max(1);
            let mut buffer = Vec::new();
            let (mut counted, mut bytes) = (0, 0);
            for index in (0..count).step_by(step) {
                bytes += rows.get_string_lossy(index, &mut buffer).len();
                counted += 1;
            }
            if counted == 0 { 0 } else { count.saturating_mul(bytes / counted + EACH) }
        });
        let kept = match self {
            Self::Walk { .. } | Self::Copied { .. } => 0,
            Self::Read { whole, .. } | Self::Table { whole, .. } => {
                whole.lock().unwrap().values().map(|line| line.len() + EACH).sum()
            }
            Self::Given(feed) => {
                let given = feed.given.lock().unwrap();
                let of = |(id, value, description, _): &(String, Value, Option<String>, bool)| {
                    let value = match value {
                        Value::String(value) => value.len(),
                        other => other.to_string().len(),
                    };
                    id.len() + value + description.as_ref().map_or(0, String::len) + EACH
                };
                given.rows.iter().map(of).sum()
            }
        };
        shown.saturating_add(kept)
    }
    fn stop(&self) {
        match self {
            Self::Walk { scan, .. } => scan.cancel(),
            Self::Read { cancelled, .. } | Self::Table { cancelled, .. } | Self::Copied { cancelled, .. } => {
                cancelled.store(true, Ordering::Release)
            }
            Self::Given(feed) => {
                feed.given.lock().unwrap().adding = None;
                if let Some(stopped) = &feed.producing {
                    stopped.store(true, Ordering::Release);
                }
            }
        }
    }
    /// Whether its rows are for the one time: a function of the machine's file
    /// gave them, which is run each time, or they are of a copy, which goes. Such
    /// a picker is not kept.
    fn passes(&self) -> bool {
        match self {
            Self::Given(feed) => feed.producing.is_some(),
            Self::Copied { .. } => true,
            _ => false,
        }
    }
}

/// A row of a picker: what a program is told of the one chosen.
struct Row {
    id: String,
    text: String,
    value: Value,
    /// What the program that gave it said of it.
    description: Option<String>,
    /// Whether that program says what shows for it.
    asks: bool,
}

struct Picker {
    number: u32,
    /// The pane it is over: none for a search of folders a UI asked for.
    pane: Option<PaneId>,
    /// The UI that shows it: its client number and the way to it.
    ui: u64,
    ui_outbox: Outbox,
    /// Who asked for it, and is told how it ended.
    asker: Asker,
    /// Does what is done with a row of it: see `carry_out`.
    carries: Option<Carries>,
    body: Body,
}
/// What a picker is of.
enum Body {
    /// Rows, which are listed and searched, and one of them chosen.
    Rows(Arc<Listing>),
    /// A line of text, which is asked for: nothing is listed, and what is
    /// typed is what is chosen.
    Text,
}
/// The rows of a picker that has them: what lists them, how they are
/// searched, and what shows for one.
struct Listing {
    /// The picker's number, the UI that shows it and the way to it, and
    /// the pane it is over, if any.
    number: u32,
    ui: u64,
    pane: Option<PaneId>,
    ui_outbox: Outbox,
    /// The pickers under way, of which its own is one: its thread ends it.
    open: std::sync::Weak<Open>,
    /// Does what a function of the picker's asked for: see `carry_out`.
    carries: Option<Carries>,
    /// The number it was first open with, which it is kept by: its own
    /// unless it is one brought back.
    id: u32,
    /// How it was opened, to be opened so again if it is kept.
    opened: Opened,
    /// The row the selection was last said to be on: the one chosen, or
    /// the one it was closed on.
    left_on: Mutex<Option<u64>>,
    source: Arc<Source>,
    sort: SearchSortMode,
    /// The way to the thread that reads previews, once one was asked for.
    previews: Mutex<Option<std::sync::mpsc::Sender<(u64, Wanted)>>>,
    /// The function of the machine's file that says what shows for a row.
    resolves: Option<Resolves>,
    /// The preview the UI last asked for, by its number for it: what is
    /// being found for one before it is stopped. The most there is once
    /// the picker has ended.
    wanted: Arc<AtomicU64>,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    search: Option<FuzzySearchSession<Listed, Found>>,
    /// The revision of each query the search was given, in order: the
    /// search counts them from none, and says which it found for.
    revisions: Vec<u64>,
    rows: usize,
    flow: Option<Flow<Answer>>,
    /// What the last answers sent were of, by serial.
    sent: VecDeque<(u64, Arc<Listed>)>,
    query: String,
    /// What the search last found for that query.
    last: Option<Answer>,
}

/// How a picker of rows is shown: what its UI is told as it opens.
#[derive(Clone)]
struct Opened {
    label: String,
    /// What was typed as it opened.
    query: String,
    preview: Option<bool>,
    at_cursor: bool,
    layout: Option<String>,
    /// The row the selection starts on, of one brought back: the row it
    /// was left on.
    row: Option<u64>,
}

/// The pickers under way, by number, and the one kept for each pane.
#[derive(Default)]
struct Open {
    pickers: Mutex<HashMap<u32, Arc<Picker>>>,
    kept: Mutex<HashMap<PaneId, Kept>>,
}

/// The last picker of rows that ended over a pane, kept to be shown again
/// as it was: the rows it listed, and what was typed. One is kept only if
/// it had listed all its rows when it ended, and they are not more than
/// `MOST_KEPT`; one that is not kept leaves the one before it kept. A
/// picker that asks for text is not kept, and nor is one over no pane.
///
/// It is brought back for whoever asked for it first, as only they know
/// what to do with a row of it: a UI with `Control::PickerResume`, a
/// program with `resume` in its `open`.
struct Kept {
    /// The number it was first open with: see `Listing::id`.
    id: u32,
    whose: Whose,
    opened: Opened,
    sort: SearchSortMode,
    resolves: Option<Resolves>,
    source: Arc<Source>,
}
/// Who asked for a picker that is kept: see `Asker`.
#[derive(Clone, Copy, PartialEq)]
enum Whose {
    Program,
    Ui,
    Following,
}

/// The most a kept picker's rows may take, as near as is counted: see
/// `Source::size`.
const MOST_KEPT: usize = 1 << 30;

/// Who asked for a picker.
enum Asker {
    /// A program in the pane's shell: the way to it, and its name for what
    /// it asked.
    Program { to: Outbox, request_id: Value },
    /// The UI that shows it, as when its user asked with a key.
    Ui,
    /// A function of the daemon's file, of a picker that is over: see
    /// `PaneStep::Picker`. Nobody is told the row chosen. The daemon does
    /// what the picker's file says is done with it, or pastes it at the
    /// pane's shell when the file says nothing.
    Following,
}

/// How a picker ended.
enum Outcome {
    Accepted(Row),
    Cancelled(&'static str),
    Error { code: &'static str, message: String },
    /// The picker's own file did what is done with the row chosen.
    Acted,
}

/// What the thread that finds a picker's previews is asked for.
enum Wanted {
    /// A file or a folder.
    File(PathBuf),
    /// What the picker's file says shows for a row: what the row shows as,
    /// what it is, and what the program that gave it said of it.
    Row { text: String, value: String, description: Option<String> },
    /// A row to do what the picker's file says is done with one.
    Act { text: String, value: String, description: Option<String> },
    /// A row one of the picker's own keys was pressed on, and which key.
    Key { key: usize, text: String, value: String, description: Option<String> },
}

/// Where the function is that says what shows for a row of a picker of the
/// machine's file, and what the picker was opened with: see `previewing`.
#[derive(Clone)]
struct Resolves {
    file: PathBuf,
    name: String,
    params: BTreeMap<String, String>,
    /// Whether the file says what shows for a row, and what is done with
    /// the one chosen.
    preview: bool,
    action: bool,
    keys: Vec<PickerBinding>,
    /// What a picker that is a function was called with.
    context: Option<serde_json::Value>,
}

/// To a UI: there is nothing to show for the row, and why.
fn said(picker: u32, request: u64, error: String) -> Control {
    Control::PickerPreviewed {
        picker,
        request,
        text: String::new(),
        name: None,
        truncated: false,
        line: None,
        syntax: None,
        extension: None,
        error: Some(error),
    }
}

/// To a UI: `text` shows for the row, as the file called `name` or plain.
fn text_of(picker: u32, request: u64, text: String, name: Option<String>) -> Control {
    Control::PickerPreviewed {
        picker,
        request,
        text,
        name,
        truncated: false,
        line: None,
        syntax: None,
        extension: None,
        error: None,
    }
}

/// The pickers under way.
/// Carries out what a picker's function asked for: the steps, for the UI
/// that shows the picker and the pane the picker is over, when it is over
/// one. What a step is, and how it is done, is not the pickers' to know.
pub(crate) type Carries = Arc<dyn Fn(u64, Option<PaneId>, Vec<PaneStep>) + Send + Sync>;

/// Have the daemon do `steps`, which a function of a picker asked for: the
/// picker is one UI `ui` shows, over pane `pane` if over any. Nothing is
/// done where no daemon carries them out.
fn carry_out(carries: &Option<Carries>, ui: u64, pane: Option<PaneId>, steps: Vec<PaneStep>) {
    if let Some(carries) = carries {
        carries(ui, pane, steps);
    }
}

pub(crate) struct Pickers {
    next: AtomicU32,
    open: Arc<Open>,
    /// How the daemon carries out what a picker's function asks for.
    /// Without one nothing is done.
    carries: std::sync::OnceLock<Carries>,
    /// The pickers of the file of the machine the daemon is on.
    configured: Configured,
}

/// Where a program's picker is to be shown.
pub(crate) struct Showing {
    pub pane: PaneId,
    pub ui: u64,
    pub ui_outbox: Outbox,
    pub program: Outbox,
}

pub(crate) fn reply(to: &Outbox, value: Value) {
    let _ = to.send(Frame::Shell { channel: 0, bytes: value.to_string().into_bytes() }.encode());
}
pub(crate) fn result(to: &Outbox, request_id: &Value, status: &str, extra: Value) {
    let mut value = json!({"type": "result", "request_id": request_id, "status": status});
    if let (Some(to), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
        to.extend(extra.clone());
    }
    reply(to, value);
}

impl Pickers {
    pub(crate) fn new(file: Option<PathBuf>) -> Self {
        Self {
            next: AtomicU32::default(),
            open: Arc::default(),
            carries: std::sync::OnceLock::new(),
            configured: Configured::new(file),
        }
    }

    /// What the machine's file says of its prompts: see `Configured::prompts`.
    pub(crate) fn prompts(&self) -> crate::configured::Prompts {
        self.configured.prompts()
    }

    /// What the pickers' functions ask for is carried out by `carries`.
    pub(crate) fn carried_by(&self, carries: Carries) {
        let _ = self.carries.set(carries);
    }

    /// The picker called `name`, opened with `params`: one of the daemon's
    /// own, or one of the machine's file.
    fn define(
        &self,
        name: &str,
        params: &BTreeMap<String, String>,
        at_cursor: &dyn Fn() -> nterm_session::protocol::AtCursor,
    ) -> Result<Definition, String> {
        if BUILT_IN.contains(&name) {
            return define(name, params);
        }
        // What a picker that is a function is told of the pane: what is at
        // the shell's cursor, which is this daemon's to read, and what was
        // at a window's own cursor over what it copies from, which the
        // window gave.
        let context = || {
            let at = at_cursor();
            let given = |name: &str| params.get(name).cloned().unwrap_or_default();
            json!({
                "line": at.line,
                "line_before_cursor": at.before,
                "cursor_column": at.column,
                "recent_lines": at.recent,
                "cwd": params.get("cwd"),
                "copy_line": given("copy_line"),
                "copy_line_before_cursor": given("copy_line_before_cursor"),
            })
        };
        match self.configured.picker_for(name, &context)? {
            Some(defined) => configured(name, defined, self.configured.file(), params).map_err(|why| format!("{name}: {why}")),
            None => Err(format!("no picker named {name}")),
        }
    }

    /// The message of a program that has no picker yet: one is opened when
    /// it asks for it.
    pub(crate) fn opening(&self, bytes: &[u8], showing: impl FnOnce() -> Result<Showing, String>, program: &Outbox, at_cursor: &dyn Fn() -> nterm_session::protocol::AtCursor) -> Opening {
        match Said::read(bytes) {
            Some(Said::Open { request_id, picker, params, resume }) => {
                let refuse = |code: &'static str, message: String| {
                    log(format_args!("picker {picker} refused: {message}"));
                    result(program, &request_id, "error", json!({"code": code, "message": message}));
                    Opening::Over
                };
                // One it had, shown again as it was left: it gives no rows,
                // and is asked what shows for those that `asks` as the
                // program that gave them was.
                if let Some(id) = resume {
                    let showing = match showing() {
                        Ok(showing) => showing,
                        Err(message) => return refuse("no_window", message),
                    };
                    let mine = |kept: &Kept| kept.id == id && kept.whose == Whose::Program;
                    let Some(kept) = self.kept(showing.pane, mine) else {
                        return refuse("not_kept", format!("picker {id} is not kept to be shown again"));
                    };
                    if let Source::Given(feed) = &*kept.source {
                        *feed.program.lock().unwrap() = Some((showing.program.clone(), request_id.clone()));
                    }
                    let previews = kept.opened.preview.is_some() && matches!(*kept.source, Source::Given(_));
                    let reply_to = request_id.clone();
                    let asker = Asker::Program { to: showing.program, request_id };
                    let number = self.bring_back(kept, asker, None, showing.pane, showing.ui, showing.ui_outbox);
                    reply(program, json!({"type": "opened", "request_id": reply_to, "rows": false, "previews": previews, "resumed": id}));
                    return Opening::Opened(Mine { number, feed: None });
                }
                let definition = match self.define(&picker, &params, at_cursor) {
                    Ok(definition) => definition,
                    Err(message) => return refuse("bad_request", message),
                };
                let showing = match showing() {
                    Ok(showing) => showing,
                    Err(message) => return refuse("no_window", message),
                };
                let id = request_id.clone();
                let asker = Asker::Program { to: showing.program, request_id };
                let previews = definition.preview.is_some();
                let (number, feed) = self.open(definition, asker, None, Some(showing.pane), showing.ui, showing.ui_outbox);
                // Whether it takes rows, so the program knows whether to
                // send them: its own stdin may hold none for it. And whether
                // it will be asked what shows for those that `asks`.
                let previews = previews && feed.is_some();
                reply(program, json!({"type": "opened", "request_id": id, "rows": feed.is_some(), "previews": previews}));
                Opening::Opened(Mine { number, feed })
            }
            Some(Said::Float { request_id, command, cwd }) => Opening::Float { request_id, command, cwd },
            // It is done before it has asked for one.
            Some(Said::Cancel) => Opening::Over,
            // Anything else is left unanswered: what is not understood, and
            // rows, which it has no picker to give to yet.
            _ => Opening::NotYet,
        }
    }

    /// Whether a program's message says it is done.
    pub(crate) fn cancels(bytes: &[u8]) -> bool {
        matches!(Said::read(bytes), Some(Said::Cancel))
    }

    /// The message of a program that has the picker `mine` open. Returns
    /// false when the conversation is over.
    pub(crate) fn said(&self, bytes: &[u8], mine: &Mine, program: &Outbox) -> bool {
        match Said::read(bytes) {
            Some(Said::Cancel) => {
                self.end(mine.number, Outcome::Cancelled("cancelled"), true);
                false
            }
            // Each lot of rows is answered, so that a program sends no more
            // at a time than are taken. Rows for a picker that takes none
            // end it: what the program meant them for would be lost.
            Some(Said::Items { request_id, sequence, items }) => match &mine.feed {
                Some(feed) => {
                    feed.add(items);
                    reply(program, json!({"type": "ack", "request_id": request_id, "sequence": sequence}));
                    true
                }
                None => {
                    let message = "this picker takes no rows".to_owned();
                    self.end(mine.number, Outcome::Error { code: "bad_request", message }, true);
                    false
                }
            },
            Some(Said::EndItems { request_id }) => {
                if let Some(feed) = &mine.feed {
                    feed.complete();
                }
                reply(program, json!({"type": "input_complete", "request_id": request_id}));
                true
            }
            Some(Said::Previewed { preview, text, name, extension, syntax, line, error }) => {
                let picker = self.open.pickers.lock().unwrap().get(&mine.number).cloned();
                if let Some(Body::Rows(listing)) = picker.as_ref().map(|picker| &picker.body) {
                    listing.told(Control::PickerPreviewed {
                        picker: mine.number,
                        request: preview,
                        text: text.unwrap_or_default(),
                        name,
                        truncated: false,
                        line: line.filter(|line| *line > 0),
                        syntax,
                        extension,
                        error,
                    });
                }
                true
            }
            // Not understood, or a second picker asked for: left unanswered,
            // as a message from a newer program would be.
            _ => true,
        }
    }

    fn open(&self, definition: Definition, asker: Asker, ask: Option<u64>, pane: Option<PaneId>, ui: u64, ui_outbox: Outbox) -> (u32, Option<Arc<Feed>>) {
        limit_search_threads();
        let number = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let of = match &definition.lists {
            Lists::Walk(scan) => format!("under {:?}", scan.roots),
            Lists::File(file) => format!("of {}", file.path.display()),
            Lists::Command(command) | Lists::Table { command, .. } => format!(
                "of what {} prints in {}",
                command.command.program.display(),
                command.command.working_directory.as_deref().unwrap_or(Path::new(".")).display()
            ),
            Lists::Given(_) => "of what its program gives".to_owned(),
            Lists::Produced { by, .. } => format!("of what a function of {} gives", by.file.display()),
            Lists::Typed(_) => "of no rows, asking for text".to_owned(),
            Lists::Fixed(rows) => format!("of {} rows", rows.len()),
            Lists::Copied { .. } => "of a copy of the rows".to_owned(),
        };
        let over = pane.map(|pane| format!("pane {pane}")).unwrap_or_else(|| "no pane".to_owned());
        log(format_args!("picker {number}: {} {of} for {over}", definition.label));
        // What reads a file or runs a command, begun once the picker is one
        // of those open: it may fail at once, and that ends the picker.
        let mut begin: Option<Box<dyn FnOnce()>> = None;
        let mut prompt = None;
        // Where a program puts rows of its own, which it is handed.
        let mut feed = None;
        let source = 'listed: {
            Some(match definition.lists {
                // Nothing is listed.
                Lists::Typed(asks) => {
                    prompt = Some(asks);
                    break 'listed None;
                }
                Lists::Walk(scan) => {
                    let store = Arc::new(FileSystemSearchStore::new_append_only());
                    let scan = start_scan(scan, store.clone());
                    Source::Walk { store, scan }
                }
                Lists::File(options) => {
                    let (source, sink, control) = self.read(number);
                    begin = Some(Box::new(move || {
                        let failed = control.failed.clone();
                        if let Err(message) = file::start(options, sink, control) {
                            failed(&message);
                        }
                    }));
                    source
                }
                Lists::Command(command) => {
                    let (source, sink, control) = self.read(number);
                    begin = Some(Box::new(move || {
                        let failed = control.failed.clone();
                        if let Err(message) = command::start(command, sink, control) {
                            failed(&message);
                        }
                    }));
                    source
                }
                Lists::Table { command, names, delimiter } => {
                    use nfm_picker_sources::structured::{StructuredSchema, StructuredStreamingStore};
                    let store: Arc<SnapshotStore<Table>> = Arc::new(SnapshotStore::new_append_only());
                    let cancelled = Arc::new(AtomicBool::new(false));
                    let whole = StreamValues::default();
                    let (open, to, stop, lines) = (self.open.clone(), store.clone(), cancelled.clone(), whole.clone());
                    begin = Some(Box::new(move || {
                        let read = move || {
                            // The names were looked at when the picker was defined.
                            let Ok(schema) = StructuredSchema::new(names.clone()) else { return };
                            let mut rows = StructuredStreamingStore::new(schema);
                            // A line is a row: its columns, and the line as it
                            // was printed, which is what the row is.
                            let add = |rows: &mut StructuredStreamingStore, line: &[u8]| {
                                let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned();
                                if line.is_empty() || rows.len() >= MOST_LINES {
                                    return;
                                }
                                let mut fields: Vec<&str> = line.splitn(names.len(), delimiter.as_str()).collect();
                                fields.resize(names.len(), "");
                                if rows.add_record(&csv::StringRecord::from(fields)).is_ok() {
                                    lines.lock().unwrap().insert(rows.len() - 1, line);
                                }
                            };
                            let mut pending = Vec::new();
                            let output = nfm_preview_command::run_streaming(
                                &command.command,
                                || stop.load(Ordering::Acquire),
                                |stream, bytes| {
                                    if stream != nfm_preview_command::Stream::Stdout {
                                        return true;
                                    }
                                    pending.extend_from_slice(bytes);
                                    let mut start = 0;
                                    while let Some(end) = pending[start..].iter().position(|&byte| byte == b'\n') {
                                        add(&mut rows, &pending[start..start + end]);
                                        start += end + 1;
                                    }
                                    pending.drain(..start);
                                    if start > 0 {
                                        to.publish(rows.snapshot());
                                    }
                                    rows.len() < MOST_LINES
                                },
                            );
                            let stopped = stop.load(Ordering::Acquire);
                            if !stopped {
                                add(&mut rows, &std::mem::take(&mut pending));
                            }
                            to.publish(rows.snapshot());
                            to.complete();
                            let failed = match output {
                                _ if stopped || rows.len() >= MOST_LINES => None,
                                Ok(output) if output.status.code().is_some_and(|code| command.success_exit_codes.contains(&code)) => None,
                                Ok(output) => Some(format!(
                                    "{} ended with {}: {}",
                                    command.command.program.display(),
                                    output.status,
                                    String::from_utf8_lossy(&output.stderr).trim()
                                )),
                                Err(message) => Some(message),
                            };
                            if let Some(message) = failed {
                                log(format_args!("picker {number}: what it lists was not read: {message}"));
                                // As of lines: with rows it goes on with those.
                                if rows.len() == 0 {
                                    end(&open, number, Outcome::Error { code: "source_failed", message }, true);
                                }
                            }
                        };
                        let _ = std::thread::Builder::new().name(format!("picker {number} table")).spawn(read);
                    }));
                    Source::Table { store, cancelled, whole }
                }
                Lists::Fixed(items) => {
                    let store = Arc::new(SnapshotStore::new_append_only());
                    let mut adding = PublishingStreamingItemStoreWithPayload::new(store.clone());
                    let mut rows = Vec::with_capacity(items.len());
                    for item in items {
                        // A row is one line, whatever is in what it shows.
                        let shows: String =
                            item.text.chars().map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c }).collect();
                        adding.add_item(shows.as_bytes(), ());
                        rows.push((rows.len().to_string(), Value::String(item.value), None, false));
                    }
                    adding.publish();
                    adding.complete();
                    let store = Fed::Lines(store);
                    let given = Mutex::new(Given { adding: None, rows });
                    Source::Given(Arc::new(Feed { store, given, program: Mutex::new(None), most: MOST_GIVEN, producing: None }))
                }
                Lists::Copied { copied, lists, regex } => {
                    let store = Arc::new(SnapshotStore::new_append_only());
                    let (rows, cancelled) = (Arc::new(OnceLock::new()), Arc::new(AtomicBool::new(false)));
                    let (open, to, known, stop) = (self.open.clone(), store.clone(), rows.clone(), cancelled.clone());
                    let list = move || {
                        // It is gone, or could not be made.
                        let Ok(copied) = copied.recv() else { return end(&open, number, Outcome::Cancelled("no_copy"), true) };
                        let _ = known.set(copied.rows.clone());
                        let mut adding = PublishingStreamingItemStoreWithPayload::new(to);
                        copied.list(&lists, &regex, |text, range| {
                            // The first can be shown before the others are found.
                            if adding.add_item(text.as_bytes(), range) + 1 == FIRST_ROWS {
                                adding.publish();
                            }
                            !stop.load(Ordering::Acquire)
                        });
                        adding.complete();
                    };
                    begin = Some(Box::new(move || {
                        let _ = std::thread::Builder::new().name(format!("picker {number} rows")).spawn(list);
                    }));
                    Source::Copied { store, rows, cancelled }
                }
                Lists::Given(columns) => {
                    let (store, adding) = Feed::stores(columns);
                    let program = match &asker {
                        Asker::Program { to, request_id } => Some((to.clone(), request_id.clone())),
                        _ => None,
                    };
                    let program = Mutex::new(program);
                    let given = Mutex::new(Given { adding: Some(adding), rows: Vec::new() });
                    let given = Arc::new(Feed { store, given, program, most: MOST_GIVEN, producing: None });
                    feed = Some(given.clone());
                    Source::Given(given)
                }
                // As rows a program gives, but no program is handed where
                // they are put: the file's function is, on its own thread.
                Lists::Produced { columns, by } => {
                    let (store, adding) = Feed::stores(columns);
                    let stopped = Arc::new(AtomicBool::new(false));
                    let given = Mutex::new(Given { adding: Some(adding), rows: Vec::new() });
                    let program = Mutex::new(None);
                    let given = Arc::new(Feed { store, given, program, most: MOST_LINES, producing: Some(stopped.clone()) });
                    let (open, to) = (self.open.clone(), given.clone());
                    begin = Some(Box::new(move || {
                        let _ = std::thread::Builder::new()
                            .name(format!("picker {number} items"))
                            .spawn(move || produce(&open, number, &to, &by, stopped));
                    }));
                    Source::Given(given)
                }
            })
        };
        let opened = Opened {
            label: definition.label,
            query: definition.query,
            preview: definition.preview,
            at_cursor: definition.at_cursor,
            layout: definition.layout,
            row: None,
        };
        let rows = source.map(|source| (Arc::new(source), definition.sort, definition.resolves));
        self.show(number, number, opened, rows, prompt, asker, ask, pane, ui, ui_outbox);
        if let Some(begin) = begin {
            begin();
        }
        (number, feed)
    }

    /// Have the UI `ui` show picker `number`, which is one of those open
    /// from now: of `rows`, or asking for text with `prompt`. `id` is the
    /// number it was first open with, another when it is one brought back.
    #[allow(clippy::too_many_arguments)]
    fn show(
        &self,
        number: u32,
        id: u32,
        opened: Opened,
        rows: Option<(Arc<Source>, SearchSortMode, Option<Resolves>)>,
        prompt: Option<PickerPrompt>,
        asker: Asker,
        ask: Option<u64>,
        pane: Option<PaneId>,
        ui: u64,
        ui_outbox: Outbox,
    ) {
        let keys = match &rows {
            Some((_, _, Some(resolves))) => resolves.keys.clone(),
            _ => Vec::new(),
        };
        let carries = self.carries.get().cloned();
        let follows = matches!(asker, Asker::Following);
        let told = opened.clone();
        let body = match rows {
            Some((source, sort, resolves)) => Body::Rows(Arc::new(Listing {
                number,
                ui,
                pane,
                ui_outbox: ui_outbox.clone(),
                open: Arc::downgrade(&self.open),
                carries: carries.clone(),
                id,
                left_on: Mutex::new(opened.row),
                opened,
                source,
                sort,
                previews: Mutex::default(),
                resolves,
                wanted: Arc::default(),
                state: Mutex::new(State { flow: Some(Flow::new()), ..Default::default() }),
            })),
            None => Body::Text,
        };
        let picker = Arc::new(Picker { number, pane, ui, ui_outbox, asker, carries, body });
        self.open.pickers.lock().unwrap().insert(number, picker.clone());
        picker.tell_ui(Control::PickerOpen {
            picker: number,
            pane: picker.pane,
            label: told.label,
            query: told.query,
            preview: told.preview,
            at_cursor: told.at_cursor,
            layout: told.layout,
            keys,
            ask,
            follows,
            prompt,
            resumes: (id != number).then_some(id),
            row: told.row,
        });
    }

    /// Take the picker kept for `pane`, if `wanted` says it is the one to
    /// bring back: it is left kept if not.
    fn kept(&self, pane: PaneId, wanted: impl FnOnce(&Kept) -> bool) -> Option<Kept> {
        let mut kept = self.open.kept.lock().unwrap();
        if !wanted(kept.get(&pane)?) {
            return None;
        }
        kept.remove(&pane)
    }

    /// Show again the picker `kept` over `pane`, with the rows it had and
    /// what was typed, for `asker`. Returns its number, a new one.
    fn bring_back(&self, kept: Kept, asker: Asker, ask: Option<u64>, pane: PaneId, ui: u64, ui_outbox: Outbox) -> u32 {
        let number = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        log(format_args!("picker {number}: {} again, as picker {} left it, for pane {pane}", kept.opened.label, kept.id));
        let rows = Some((kept.source, kept.sort, kept.resolves));
        self.show(number, kept.id, kept.opened, rows, None, asker, ask, Some(pane), ui, ui_outbox);
        number
    }

    /// The UI `ui` asks for the picker kept for `pane` to be shown again,
    /// with its own number `ask` for it: see `Control::PickerResume`.
    /// `shows` is whether it is the UI that shows the pane.
    pub(crate) fn resumed(&self, ui: u64, ui_outbox: &Outbox, ask: u64, pane: PaneId, shows: bool) {
        let refuse = |message: String| {
            log(format_args!("no picker was brought back for pane {pane}: {message}"));
            let _ = ui_outbox.send(Frame::Control(Control::PickerRefused { ask, message }).encode());
        };
        if !shows {
            return refuse(format!("pane {pane} is not shown here"));
        }
        let Some(kept) = self.kept(pane, |kept| kept.whose != Whose::Program) else {
            let programs = self.open.kept.lock().unwrap().contains_key(&pane);
            return refuse(if programs {
                "The last picker here was a program's, which is the one to bring it back".to_owned()
            } else {
                "There is no picker to bring back here".to_owned()
            });
        };
        let asker = if kept.whose == Whose::Following { Asker::Following } else { Asker::Ui };
        self.bring_back(kept, asker, Some(ask), pane, ui, ui_outbox.clone());
    }

    /// The pane has gone: the picker kept for it is not.
    pub(crate) fn forget(&self, pane: PaneId) {
        self.open.kept.lock().unwrap().remove(&pane);
    }

    /// A picker of lines that are read as they come, of a file or of what a
    /// command prints: what it lists, where the lines are put, and how the
    /// reading is stopped and says it failed.
    fn read(&self, number: u32) -> (Source, StreamSink<()>, StreamControl) {
        let store = Arc::new(SnapshotStore::new_append_only());
        let cancelled = Arc::new(AtomicBool::new(false));
        let whole = StreamValues::default();
        let sink = StreamSink {
            store: store.clone(),
            payload: (),
            values: Some(whole.clone()),
            error: Arc::default(),
        };
        let (open, listed) = (self.open.clone(), store.clone());
        let failed = move |message: &str| {
            log(format_args!("picker {number}: what it lists was not read: {message}"));
            // With rows it goes on with those it has: a search that could
            // not read one file has still found what is in the rest. With
            // none there is nothing to choose, and it ends saying why.
            if listed.snapshot().is_none_or(|rows| rows.is_empty()) {
                let outcome = Outcome::Error { code: "source_failed", message: message.to_owned() };
                end(&open, number, outcome, true);
            }
        };
        let (most, stop) = (store.clone(), cancelled.clone());
        let changed = move || {
            if most.snapshot().is_some_and(|rows| rows.len() >= MOST_LINES) {
                stop.store(true, Ordering::Release);
            }
        };
        let control = StreamControl {
            cancelled: cancelled.clone(),
            changed: Arc::new(changed),
            failed: Arc::new(failed),
        };
        (Source::Read { store, cancelled, whole }, sink, control)
    }

    /// The UI `ui` asks for a picker over `pane` for itself, with its own
    /// number `ask` for it. `shows` is whether it is the UI that shows the
    /// pane. It is told the picker is open as the UI of any picker is, with
    /// its number, or that it is refused.
    pub(crate) fn asked(
        &self,
        ui: u64,
        ui_outbox: &Outbox,
        ask: u64,
        pane: PaneId,
        name: &str,
        params: &BTreeMap<String, String>,
        shows: bool,
        at_cursor: &dyn Fn() -> nterm_session::protocol::AtCursor,
    ) {
        let definition = if shows { self.define(name, params, at_cursor) } else { Err(format!("pane {pane} is not shown here")) };
        let definition = match definition {
            // It has no program to give it rows, or to give the text to.
            Ok(Definition { lists: Lists::Given(_) | Lists::Typed(_), .. }) => {
                Err(format!("{name} is a picker for a program"))
            }
            other => other,
        };
        match definition {
            Ok(definition) => {
                self.open(definition, Asker::Ui, Some(ask), Some(pane), ui, ui_outbox.clone());
            }
            Err(message) => {
                log(format_args!("picker {name} refused: {message}"));
                let refused = Control::PickerRefused { ask, message };
                let _ = ui_outbox.send(Frame::Control(refused).encode());
            }
        }
    }

    /// The UI `ui` asks for a picker of what its copy of the rows of `pane` has,
    /// with its own number `ask` for it. `copied` has the copy, or none: see
    /// `Control::CopyPickerAsk`.
    pub(crate) fn of_copy(
        &self,
        ui: u64,
        ui_outbox: &Outbox,
        ask: u64,
        pane: PaneId,
        lists: CopyLists,
        copied: Option<Receiver<Copied>>,
    ) {
        let copied = copied.ok_or_else(|| "The copy of the rows is gone".to_owned());
        let of = copied.and_then(|copied| Ok((copied, regex::Regex::new(&lists.regex).map_err(|error| error.to_string())?)));
        match of {
            Ok((copied, regex)) => {
                let definition = Definition {
                    label: "scrollback".into(),
                    sort: if lists.source_order { SearchSortMode::SourceOrder } else { SearchSortMode::Score },
                    lists: Lists::Copied { copied, lists, regex },
                    query: String::new(),
                    preview: None,
                    layout: None,
                    at_cursor: false,
                    resolves: None,
                };
                self.open(definition, Asker::Ui, Some(ask), Some(pane), ui, ui_outbox.clone());
            }
            Err(message) => {
                let _ = ui_outbox.send(Frame::Control(Control::PickerRefused { ask, message }).encode());
            }
        }
    }

    /// A function of the daemon's file asks for the picker `name` over
    /// `pane`, which UI `ui` shows, of a picker there that is over: see
    /// `Asker::Following`. The UI is told it is open. Why not, when it is
    /// not opened.
    pub(crate) fn following(
        &self,
        ui: u64,
        ui_outbox: &Outbox,
        pane: PaneId,
        name: &str,
        params: &BTreeMap<String, String>,
        at_cursor: &dyn Fn() -> nterm_session::protocol::AtCursor,
    ) -> Result<(), String> {
        let definition = match self.define(name, params, at_cursor)? {
            Definition { lists: Lists::Given(_) | Lists::Typed(_), .. } => {
                return Err(format!("{name} is a picker for a program"));
            }
            definition => definition,
        };
        self.open(definition, Asker::Following, None, Some(pane), ui, ui_outbox.clone());
        Ok(())
    }

    /// The UI `ui` asks for a search of folders over no pane, with its own
    /// number `ask` for it: see `Control::FoldersAsk`. It lists whole
    /// paths, and it ends when the UI closes it or goes.
    pub(crate) fn folders(
        &self,
        ui: u64,
        ui_outbox: &Outbox,
        ask: u64,
        roots: &[String],
        depth: i32,
        drives: Option<u32>,
    ) {
        match search_of_folders(roots, depth, drives) {
            Ok(definition) => {
                self.open(definition, Asker::Ui, Some(ask), None, ui, ui_outbox.clone());
            }
            Err(message) => {
                log(format_args!("a search of folders was refused: {message}"));
                let _ = ui_outbox.send(Frame::Control(Control::PickerRefused { ask, message }).encode());
            }
        }
    }

    /// The picker `number`, if UI `ui` is the one that shows it.
    fn shown_by(&self, number: u32, ui: u64) -> Option<Arc<Picker>> {
        self.open.pickers.lock().unwrap().get(&number).filter(|picker| picker.ui == ui).cloned()
    }

    /// What the UI `ui` said of the picker `number`. Nothing is done with
    /// it for a picker that has ended, or that another UI shows.
    pub(crate) fn from_ui(&self, ui: u64, number: u32, said: &PickerSaid) {
        let Some(picker) = self.shown_by(number, ui) else { return };
        // The row it is left on, to start on if it is kept and brought back.
        if let (
            Body::Rows(listing),
            PickerSaid::Accept { row, .. } | PickerSaid::Key { row, .. } | PickerSaid::Close { row: Some(row), .. },
        ) = (&picker.body, said)
        {
            *listing.left_on.lock().unwrap() = Some(*row);
        }
        match (&picker.body, said) {
            (Body::Rows(listing), PickerSaid::Query { revision, query, rows }) => {
                listing.query(*revision, query.clone(), *rows as usize);
            }
            (Body::Rows(listing), PickerSaid::Seen { serial }) => listing.seen(*serial),
            (Body::Rows(listing), PickerSaid::Accept { serial, row }) => {
                // Where its file says what is done with a row, and a UI
                // asked for it, that is done: a program that asked is
                // given the row.
                let acts = listing.resolves.as_ref().is_some_and(|resolves| resolves.action);
                if acts && matches!(picker.asker, Asker::Ui | Asker::Following) && listing.act(*serial, *row) {
                    return;
                }
                let outcome = listing.chosen(*serial, *row);
                self.end(number, outcome, false);
            }
            (Body::Rows(listing), PickerSaid::Key { serial, row, key }) => listing.key(*serial, *row, *key),
            (Body::Rows(listing), PickerSaid::Preview { request, serial, row }) => {
                listing.preview(*request, *serial, *row);
            }
            // What was typed is what is chosen, of a picker that asks for
            // text: its program is given it, as it is a row.
            (Body::Text, PickerSaid::Submit { text }) => {
                let row = Row {
                    id: "0".to_owned(),
                    text: text.clone(),
                    value: Value::String(text.clone()),
                    description: None,
                    asks: false,
                };
                self.end(number, Outcome::Accepted(row), false);
            }
            (_, PickerSaid::Close { refused, .. }) => {
                let outcome = match refused {
                    Some(message) => Outcome::Error { code: "refused", message: message.clone() },
                    None => Outcome::Cancelled("picker_closed"),
                };
                self.end(number, outcome, false);
            }
            // What a UI says of rows is nothing to a picker that asks for
            // text, and what was typed is nothing to one of rows.
            (
                Body::Text,
                PickerSaid::Query { .. }
                | PickerSaid::Seen { .. }
                | PickerSaid::Accept { .. }
                | PickerSaid::Key { .. }
                | PickerSaid::Preview { .. },
            )
            | (Body::Rows(_), PickerSaid::Submit { .. }) => {}
        }
    }

    /// End every picker `which` picks: its UI has left its pane or gone, or
    /// its pane's shell has ended. The UI is told unless it has gone.
    pub(crate) fn end_where(&self, which: impl Fn(Option<PaneId>, u64) -> bool, tell_ui: bool) {
        let ended: Vec<u32> = {
            let open = self.open.pickers.lock().unwrap();
            open.values().filter(|p| which(p.pane, p.ui)).map(|p| p.number).collect()
        };
        for number in ended {
            self.end(number, Outcome::Cancelled("window_left"), tell_ui);
        }
    }

    /// The program that asked for `number` has gone.
    pub(crate) fn program_gone(&self, number: u32) {
        self.end(number, Outcome::Cancelled("program_left"), true);
    }

    fn end(&self, number: u32, outcome: Outcome, tell_ui: bool) {
        end(&self.open, number, outcome, tell_ui);
    }
}

/// Run the function `by` that gives picker `number` its rows, which are
/// put in `feed` as it gives them: to its end, on the thread this is
/// called on. It is over when the function is, when the picker has ended,
/// which sets `stopped`, or when it has given more rows than a picker
/// takes. A function that fails having given no rows ends the picker, as a
/// command that does.
///
/// The picker is told of its rows each time the function gives some, so
/// one that gives many gives them a list at a time.
fn produce(open: &Open, number: u32, feed: &Arc<Feed>, by: &Produces, stopped: Arc<AtomicBool>) {
    use mlua::LuaSerdeExt;
    // What the function calls with a row, which has `text`, or a list of rows.
    let take = {
        let (feed, stopped) = (feed.clone(), stopped.clone());
        move |lua: &mlua::Lua, given: mlua::Value| -> mlua::Result<()> {
            let one = match &given {
                mlua::Value::Table(row) => row.contains_key("text")?,
                _ => return Err(mlua::Error::RuntimeError("emit takes a row, or a list of rows".into())),
            };
            let rows: Vec<Item> = if one { vec![lua.from_value(given)?] } else { lua.from_value(given)? };
            if rows.is_empty() {
                return Ok(());
            }
            // No program is there to be asked what shows for a row.
            let rows = rows.into_iter().map(|row| Item { asks: false, ..row }).collect();
            // Not all taken: the picker has ended, or has all it takes.
            // There is no use in more.
            if !feed.add(rows) {
                stopped.store(true, Ordering::Release);
                return Err(mlua::Error::RuntimeError("the picker takes no more rows".into()));
            }
            Ok(())
        }
    };
    let ran = crate::previewing::produce(&by.file, &by.name, &by.params, by.context.as_ref(), stopped.clone(), take);
    let rows = feed.len();
    match ran {
        // Stopped, which is how it was to end: it has what it was given.
        Err(_) if stopped.load(Ordering::Acquire) => {
            log(format_args!("picker {number}: the function that gives its rows was stopped, with {rows} given"));
        }
        Err(message) => {
            log(format_args!("picker {number}: the function that gives its rows failed, with {rows} given: {message}"));
            if rows == 0 {
                return end(open, number, Outcome::Error { code: "source_failed", message }, true);
            }
        }
        Ok(()) => log(format_args!("picker {number}: the function that gives its rows is over, with {rows} given")),
    }
    feed.complete();
}

/// End picker `number` of those `open`, if it is still one of them: its
/// program is told how, and its UI unless that is what ended it.
fn end(open: &Open, number: u32, outcome: Outcome, tell_ui: bool) {
    let Some(picker) = open.pickers.lock().unwrap().remove(&number) else { return };
    // The number it is kept as, if it is: see `Kept`.
    let mut kept = None;
    let query = match &picker.body {
        Body::Rows(listing) => {
            // Asked before it is stopped, which leaves it with what it has.
            let done = listing.source.done();
            listing.source.stop();
            listing.wanted.store(u64::MAX, Ordering::Release);
            let mut state = listing.state.lock().unwrap();
            let searched = state.search.is_some();
            if let Some(search) = state.search.take() {
                search.stop();
            }
            state.flow = None;
            state.last = None;
            state.sent.clear();
            let query = std::mem::take(&mut state.query);
            drop(state);
            // One that went wrong is not kept, unless it is one brought
            // back that the UI would not show: it is kept as it was.
            let ended = match &outcome {
                Outcome::Error { code, .. } => *code == "refused" && listing.id != number,
                _ => true,
            };
            if let Some(pane) = picker.pane
                && ended
                && done
                && !listing.source.passes()
                && listing.source.size() <= MOST_KEPT
            {
                let whose = match &picker.asker {
                    Asker::Program { .. } => Whose::Program,
                    Asker::Ui => Whose::Ui,
                    Asker::Following => Whose::Following,
                };
                // Opened and closed with nothing asked, it is as it opened.
                let typed = if searched { query.clone() } else { listing.opened.query.clone() };
                let keeping = Kept {
                    id: listing.id,
                    whose,
                    opened: Opened { query: typed, row: *listing.left_on.lock().unwrap(), ..listing.opened.clone() },
                    sort: listing.sort,
                    resolves: listing.resolves.clone(),
                    source: listing.source.clone(),
                };
                open.kept.lock().unwrap().insert(pane, keeping);
                kept = Some(listing.id);
            }
            query
        }
        // What was typed is all there was to find with.
        Body::Text => match &outcome {
            Outcome::Accepted(row) => row.text.clone(),
            _ => String::new(),
        },
    };
    let how = match &outcome {
        Outcome::Accepted(_) => "accepted".to_owned(),
        Outcome::Acted => "accepted, and its file acted on the row".to_owned(),
        Outcome::Cancelled(reason) => format!("cancelled ({reason})"),
        Outcome::Error { message, .. } => format!("failed: {message}"),
    };
    let keeps = kept.map(|id| format!(", kept as {id}")).unwrap_or_default();
    log(format_args!("picker {number}: {how}{keeps}"));
    let message = match &outcome {
        Outcome::Error { message, .. } => Some(message.clone()),
        _ => None,
    };
    match (&picker.asker, outcome) {
        // The UI asked for it itself: it is told what the row it chose is,
        // and knows of any other end as the UI of any picker does.
        (Asker::Ui, Outcome::Accepted(row)) => {
            let value = match row.value {
                Value::String(value) => value,
                other => other.to_string(),
            };
            picker.tell_ui(Control::PickerChosen { picker: number, text: row.text, value, query });
        }
        (Asker::Ui, _) => {}
        // The daemon's own: the row is pasted at the pane's shell, as a UI
        // does with the row of one it asked for.
        (Asker::Following, Outcome::Accepted(row)) => {
            let text = match row.value {
                Value::String(value) => value,
                other => other.to_string(),
            };
            carry_out(&picker.carries, picker.ui, picker.pane, vec![PaneStep::Paste { text }]);
        }
        (Asker::Following, _) => {}
        // A program is given the row, and does with it what it will.
        (Asker::Program { .. }, Outcome::Acted) => {}
        (Asker::Program { to, request_id }, outcome) => {
            match outcome {
                // With what it is kept as, where it is: the program can
                // ask for it to be shown again.
                Outcome::Accepted(row) => result(
                    to,
                    request_id,
                    "accepted",
                    json!({"selected": [{"id": row.id, "text": row.text, "value": row.value}], "query": query, "kept": kept}),
                ),
                Outcome::Cancelled(reason) => {
                    result(to, request_id, "cancelled", json!({"reason": reason, "query": query, "kept": kept}))
                }
                Outcome::Acted => {}
                Outcome::Error { code, message } => {
                    result(to, request_id, "error", json!({"code": code, "message": message}))
                }
            }
            // Write what was queued for the program, then close its
            // connection.
            let _ = to.send(Vec::new());
        }
    }
    if tell_ui {
        picker.tell_ui(Control::PickerClosed { picker: number, message });
    }
}

impl Picker {
    fn tell_ui(&self, control: Control) {
        let _ = self.ui_outbox.send(Frame::Control(control).encode());
    }
}

impl Listing {
    fn tell_ui(&self, control: Control) {
        let _ = self.ui_outbox.send(Frame::Control(control).encode());
    }

    /// The picker's program says what shows for a row it was asked of. The
    /// UI is told only of the row it last asked for: another has been
    /// rested on since, or the picker has ended, when it is not that one.
    fn told(&self, previewed: Control) {
        let Control::PickerPreviewed { request, .. } = &previewed else { return };
        if self.wanted.load(Ordering::Acquire) == *request {
            self.tell_ui(previewed);
        }
    }

    fn query(self: &Arc<Self>, revision: u64, query: String, rows: usize) {
        let mut state = self.state.lock().unwrap();
        let Some(flow) = &mut state.flow else { return };
        flow.asked(revision);
        state.rows = rows.clamp(1, MOST_ROWS);
        if state.search.is_some() && state.query == query {
            // Asked for again, as when the UI has room for more rows. The
            // search finds nothing new for a query it has, and counts it
            // as the same one: what it last found is the answer.
            if let Some(last) = state.revisions.last_mut() {
                *last = revision;
            }
            let found = state.last.clone().and_then(|last| state.flow.as_mut()?.found(revision, last));
            if let Some((serial, answer)) = found {
                self.send(&mut state, serial, revision, answer);
            }
            return;
        }
        state.query = query.clone();
        state.revisions.push(revision);
        state.last = None;
        if let Some(search) = &state.search {
            search.set_query(query);
            return;
        }
        let listing = Arc::downgrade(self);
        let search = FuzzySearchSession::new_with_snapshot_observer(
            u64::from(self.number),
            Arc::new(self.source.found()),
            query,
            self.sort,
            move |update, source| {
                if let Some(listing) = listing.upgrade() {
                    listing.found(Answer { update: Arc::new(update), source });
                }
            },
        );
        search.start();
        state.search = Some(search);
    }

    /// The search found something, for the query it was given the
    /// `generation`th time.
    fn found(&self, answer: Answer) {
        let mut state = self.state.lock().unwrap();
        let Some(revision) = state.revisions.get(answer.update.generation as usize).copied() else {
            return;
        };
        // Only of the query the search has now: an answer to one before it
        // is not what that is asked for again with.
        if answer.update.generation as usize + 1 == state.revisions.len() {
            state.last = Some(answer.clone());
        }
        let Some(flow) = &mut state.flow else { return };
        if let Some((serial, answer)) = flow.found(revision, answer) {
            self.send(&mut state, serial, revision, answer);
        }
    }

    fn seen(&self, serial: u64) {
        let mut state = self.state.lock().unwrap();
        let Some(flow) = &mut state.flow else { return };
        let Some(revision) = flow.asked else { return };
        if let Some((serial, answer)) = flow.seen(serial) {
            self.send(&mut state, serial, revision, answer);
        }
    }

    fn send(&self, state: &mut State, serial: u64, revision: u64, answer: Answer) {
        let Answer { update, source } = answer;
        let rows = update
            .results
            .iter()
            .take(state.rows)
            .map(|result| PickerRow {
                index: result.node_index as u64,
                text: source.row_text(result.node_index, &update.query),
                range: source.range(result.node_index),
            })
            .collect();
        state.sent.push_back((serial, source.clone()));
        while state.sent.len() > KEPT_ANSWERS {
            state.sent.pop_front();
        }
        self.tell_ui(Control::PickerRows {
            picker: self.number,
            serial,
            revision,
            matched_against: source.effective_query(&update.query),
            query: update.query.clone(),
            header: source.header(&update.query),
            rows,
            matched: update.matched as u64,
            total: update.total as u64,
            skipped: self.source.skipped() as u64,
            done: update.source_done,
            version: update.source_version,
            append_only: true,
        });
    }

    /// Row `row` of those sent with `serial`.
    fn row(&self, serial: u64, row: u64) -> Option<Row> {
        let (index, text, shown) = {
            let state = self.state.lock().unwrap();
            let source = state.sent.iter().find(|(sent, _)| *sent == serial).map(|(_, source)| source)?;
            let index = usize::try_from(row).ok().filter(|index| *index < source.len())?;
            (index, source.get_string_lossy(index, &mut Vec::new()), source.item(index)?)
        };
        Some(match &*self.source {
            Source::Walk { .. } | Source::Copied { .. } => Row { id: row.to_string(), text, value: Value::String(shown), description: None, asks: false },
            Source::Read { whole, .. } | Source::Table { whole, .. } => {
                let whole = whole.lock().unwrap().get(&index).cloned();
                Row { id: row.to_string(), text, value: Value::String(whole.unwrap_or(shown)), description: None, asks: false }
            }
            Source::Given(feed) => {
                let (id, value, description, asks) = feed.given.lock().unwrap().rows.get(index)?.clone();
                Row { id, text, value, description, asks }
            }
        })
    }

    /// The cells of row `row` of those sent with `serial`, of a copy.
    fn range(&self, serial: u64, row: u64) -> Option<CellRange> {
        let state = self.state.lock().unwrap();
        let (_, source) = state.sent.iter().find(|(sent, _)| *sent == serial)?;
        usize::try_from(row).ok().filter(|row| *row < source.len()).and_then(|row| source.range(row))
    }

    /// The UI asks what shows for a row. It is found on a thread of the
    /// picker's own, so that a slow folder or program holds up nothing else
    /// the UI says, and only the last asked for is. Where the picker's file
    /// says what shows, its function is run; otherwise only a row that is a
    /// file or a folder has anything to show.
    fn preview(&self, request: u64, serial: u64, row: u64) {
        let found = self.row(serial, row);
        // A row whose program says what shows for it: the program is asked,
        // and answers when it can. Nothing here waits for it.
        if let (Source::Given(feed), Some(Row { id, asks: true, .. })) = (&*self.source, &found)
            && let Some((program, request_id)) = &*feed.program.lock().unwrap()
        {
            // What is being found for a row before this one is stopped.
            self.wanted.store(request, Ordering::Release);
            reply(program, json!({"type": "preview", "request_id": request_id, "preview": request, "id": id}));
            return;
        }
        if let Source::Copied { rows, .. } = &*self.source
            && let (Some(range), Some(rows)) = (self.range(serial, row), rows.get())
        {
            let bytes = rows.around(range.start.y, PREVIEWED_ROWS).encode();
            let previewed = Frame::Previewed { picker: self.number, request, kind: PreviewKind::Rows, line: None, bytes };
            let _ = self.ui_outbox.send(previewed.encode());
            return;
        }
        let wanted = match (&self.resolves, &*self.source, found) {
            (Some(resolves), _, Some(Row { text, value, description, .. })) if resolves.preview => {
                let value = match value {
                    Value::String(value) => value,
                    other => other.to_string(),
                };
                Some(Wanted::Row { text, value, description })
            }
            // A file or a folder.
            (_, Source::Walk { .. }, Some(Row { value: Value::String(path), .. })) => {
                Some(Wanted::File(PathBuf::from(path)))
            }
            _ => None,
        };
        let Some(wanted) = wanted else {
            let error = format!("row {row} of answer {serial} is not one the picker can show");
            return self.tell_ui(said(self.number, request, error));
        };
        // What is being found for a row before this one is stopped.
        self.wanted.store(request, Ordering::Release);
        self.ask(request, wanted);
    }

    /// Give the thread that runs the picker's file, and reads what shows
    /// for its rows, something to do. It is started by the first.
    fn ask(&self, request: u64, wanted: Wanted) {
        let mut previews = self.previews.lock().unwrap();
        let asked = previews.get_or_insert_with(|| {
            let (asked, asking) = std::sync::mpsc::channel::<(u64, Wanted)>();
            let (number, ui) = (self.number, self.ui_outbox.clone());
            let (resolves, latest) = (self.resolves.clone(), self.wanted.clone());
            let files = matches!(*self.source, Source::Walk { .. });
            let open = self.open.clone();
            // What the picker's function asks for is the daemon's to carry
            // out, once the picker is over when it is to be: another picker
            // it asked for is opened in its place.
            let (carries, shown_by, over) = (self.carries.clone(), self.ui, self.pane);
            let read = move || {
                // The picker's Lua, made when a row is first rested on or
                // acted on.
                let make = || match &resolves {
                    Some(resolves) => {
                        let made = Previewer::called(
                            &resolves.file,
                            &resolves.name,
                            resolves.params.clone(),
                            files,
                            latest.clone(),
                            resolves.context.as_ref(),
                        );
                        if let Err(error) = &made {
                            log(format_args!("picker {number}: its file cannot be run: {error}"));
                        }
                        made
                    }
                    None => Err("the picker is not one of the machine's file".to_owned()),
                };
                let mut previewer: Option<Result<Previewer, String>> = None;
                let mut waiting = std::collections::VecDeque::new();
                loop {
                    if waiting.is_empty() {
                        let Ok(first) = asking.recv() else { break };
                        waiting.push_back(first);
                    }
                    // Of the previews asked for only the last is found. A
                    // row to act on is never passed over.
                    while let Ok(newer) = asking.try_recv() {
                        if !matches!(waiting.back(), Some((_, Wanted::Act { .. } | Wanted::Key { .. }))) {
                            waiting.pop_back();
                        }
                        waiting.push_back(newer);
                    }
                    let Some((request, wanted)) = waiting.pop_front() else { continue };
                    let previewed = match (wanted, &resolves) {
                        (Wanted::Act { text, value, description }, _) => {
                            let acted = match previewer.get_or_insert_with(&make) {
                                Ok(previewer) => previewer.act(&text, &value, description.as_deref(), None),
                                Err(error) => Err(error.clone()),
                            };
                            // The picker is over: a row was chosen. What
                            // its function asked for is done then.
                            let (outcome, steps) = match acted {
                                Ok(acted) => (Outcome::Acted, acted.steps),
                                Err(message) => (Outcome::Error { code: "action_failed", message }, Vec::new()),
                            };
                            if let Some(open) = open.upgrade() {
                                end(&open, number, outcome, true);
                            }
                            carry_out(&carries, shown_by, over, steps);
                            break;
                        }
                        (Wanted::Key { key, text, value, description }, _) => {
                            let acted = match previewer.get_or_insert_with(&make) {
                                Ok(previewer) => previewer.act(&text, &value, description.as_deref(), Some(key)),
                                Err(error) => Err(error.clone()),
                            };
                            // A key leaves the picker open, unless its
                            // function closed it or asked for another.
                            let (steps, ends) = match acted {
                                Ok(acted) => {
                                    let another = acted.steps.iter().any(|step| matches!(step, PaneStep::Picker { .. }));
                                    (acted.steps, acted.close || another)
                                }
                                Err(message) => {
                                    let title = Some("The picker's key failed".to_owned());
                                    (vec![PaneStep::Toast { title, message, duration_ms: Some(6000) }], false)
                                }
                            };
                            if ends {
                                if let Some(open) = open.upgrade() {
                                    end(&open, number, Outcome::Cancelled("closed_by_key"), true);
                                }
                                carry_out(&carries, shown_by, over, steps);
                                break;
                            }
                            carry_out(&carries, shown_by, over, steps);
                            continue;
                        }
                        (Wanted::Row { text, value, description }, Some(_)) => {
                            let previewer = previewer.get_or_insert_with(&make);
                            let shows = match previewer {
                                Ok(previewer) => previewer.resolve(request, &text, &value, description.as_deref()),
                                Err(error) => Some(Err(error.clone())),
                            };
                            // Stopped for another row: that one is next.
                            let Some(shows) = shows else { continue };
                            match shows {
                                Ok(Shows::Nothing) => Frame::Control(text_of(number, request, String::new(), None)),
                                Ok(Shows::Text { text, name, extension, syntax, line }) => {
                                    Frame::Control(Control::PickerPreviewed {
                                        picker: number,
                                        request,
                                        text,
                                        name,
                                        truncated: false,
                                        line,
                                        syntax,
                                        extension,
                                        error: None,
                                    })
                                }
                                Ok(Shows::Ansi { bytes, line }) => {
                                    Frame::Previewed { picker: number, request, kind: PreviewKind::Ansi, line, bytes }
                                }
                                Ok(Shows::Image { bytes }) => Frame::Previewed {
                                    picker: number,
                                    request,
                                    kind: PreviewKind::Image,
                                    line: None,
                                    bytes,
                                },
                                Err(error) => Frame::Control(said(number, request, error)),
                            }
                        }
                        (Wanted::File(path), _) => {
                            let shown = Shown::of(&path);
                            match shown.picture {
                                Some(bytes) => Frame::Previewed {
                                    picker: number,
                                    request,
                                    kind: PreviewKind::Image,
                                    line: None,
                                    bytes,
                                },
                                None => Frame::Control(Control::PickerPreviewed {
                                    picker: number,
                                    request,
                                    text: shown.text,
                                    name: shown.name,
                                    truncated: shown.truncated,
                                    line: None,
                                    syntax: None,
                                    extension: None,
                                    error: shown.error,
                                }),
                            }
                        }
                        (Wanted::Row { .. }, None) => continue,
                    };
                    if ui.send(previewed.encode()).is_err() {
                        break;
                    }
                }
            };
            let _ = std::thread::Builder::new().name(format!("picker {number} previews")).spawn(read);
            asked
        });
        let _ = asked.send((request, wanted));
    }

    /// The UI chose a row of a picker whose file says what is done with
    /// one: the file's function is run for it, on the picker's own thread,
    /// which then ends the picker. False for a row there is not.
    fn act(&self, serial: u64, row: u64) -> bool {
        let Some(Row { text, value, description, .. }) = self.row(serial, row) else { return false };
        let value = match value {
            Value::String(value) => value,
            other => other.to_string(),
        };
        // No preview is wanted of a picker a row was chosen of.
        self.wanted.store(u64::MAX, Ordering::Release);
        self.ask(0, Wanted::Act { text, value, description });
        true
    }

    /// The UI pressed one of the picker's own keys on a row: the function
    /// the file has for it is run, on the picker's own thread.
    fn key(&self, serial: u64, row: u64, key: u32) {
        let has = self.resolves.as_ref().is_some_and(|resolves| (key as usize) < resolves.keys.len());
        let Some(Row { text, value, description, .. }) = self.row(serial, row).filter(|_| has) else { return };
        let value = match value {
            Value::String(value) => value,
            other => other.to_string(),
        };
        self.ask(0, Wanted::Key { key: key as usize, text, value, description });
    }

    /// The row the UI chose, of those sent with `serial`.
    fn chosen(&self, serial: u64, row: u64) -> Outcome {
        match self.row(serial, row) {
            Some(row) => Outcome::Accepted(row),
            None => Outcome::Error {
                code: "no_such_row",
                message: format!("row {row} of answer {serial} is not one the picker has"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_from_a_tilde_is_in_the_home_folder() {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap());
        let read = |path: &str| in_home(PathBuf::from(path)).unwrap();
        assert_eq!(read("~"), home);
        assert_eq!(read("~/src"), home.join("src"));
        assert_eq!(read("~\\src"), home.join("src"));
        // A tilde that is part of a name is left alone.
        assert_eq!(read("~src"), PathBuf::from("~src"));
        assert_eq!(read("C:/src/~"), PathBuf::from("C:/src/~"));
    }

    #[test]
    fn a_query_is_answered_at_once_and_more_waits_to_be_taken() {
        let mut flow = Flow::new();
        // Nothing was asked: nothing found is for anything.
        assert_eq!(flow.found(0, "early"), None);
        flow.asked(0);
        assert_eq!(flow.found(0, "first"), Some((1, "first")));
        // More for the same query waits, the newest in place of the rest.
        assert_eq!(flow.found(0, "second"), None);
        assert_eq!(flow.found(0, "third"), None);
        // Taking something else changes nothing.
        assert_eq!(flow.seen(7), None);
        assert_eq!(flow.seen(1), Some((2, "third")));
        assert_eq!(flow.seen(2), None);
        // With nothing sent and not taken, more goes at once.
        assert_eq!(flow.found(0, "fourth"), Some((3, "fourth")));
    }

    #[test]
    fn a_new_query_does_not_wait_and_an_old_one_is_not_answered() {
        let mut flow = Flow::new();
        flow.asked(0);
        assert_eq!(flow.found(0, "first"), Some((1, "first")));
        assert_eq!(flow.found(0, "waits"), None);
        flow.asked(1);
        // What waited was for the query before, and is not sent.
        assert_eq!(flow.seen(1), None);
        assert_eq!(flow.found(0, "late"), None);
        assert_eq!(flow.found(1, "new"), Some((2, "new")));
        // The first answer to a query goes whether the last was taken or not.
        flow.asked(2);
        assert_eq!(flow.found(2, "newer"), Some((3, "newer")));
        assert_eq!(flow.found(2, "more"), None);
        assert_eq!(flow.seen(3), Some((4, "more")));
    }

    fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn a_ui_searches_folders_under_roots_and_is_given_whole_paths() {
        let here = std::env::temp_dir();
        let root = here.to_string_lossy().into_owned();
        let folders = search_of_folders(&[root.clone(), "~".into()], 2, None).unwrap();
        let Lists::Walk(scan) = &folders.lists else { panic!("not a walk") };
        let home = in_home(PathBuf::from("~")).unwrap();
        let under = ScanRoot::all([here.clone(), home], Some(2));
        assert_eq!(scan.roots, under);
        assert_eq!((scan.directories_only, scan.files_only, scan.relative), (true, false, false));
        assert_eq!((folders.preview, folders.at_cursor), (Some(false), false));
        for roots in [vec![], vec![".".to_owned()], vec![r"Z:\no\such\folder\anywhere".to_owned()]] {
            assert!(search_of_folders(&roots, 0, None).is_err(), "{roots:?} was taken");
        }
        // The machine's drives are after the roots, to their own depth, and
        // can be asked for alone.
        let drives = ScanRoot::all(nfm_file_system::default_roots(), Some(1));
        assert!(!drives.is_empty());
        let both = search_of_folders(&[root.clone(), "~".into()], 2, Some(1)).unwrap();
        let Lists::Walk(scan) = &both.lists else { panic!("not a walk") };
        assert_eq!(scan.roots, [under, drives].concat());
        let alone = search_of_folders(&[], 0, Some(0)).unwrap();
        let Lists::Walk(scan) = &alone.lists else { panic!("not a walk") };
        assert_eq!(scan.roots, ScanRoot::all(nfm_file_system::default_roots(), Some(0)));
        // No depth is every level.
        let all = search_of_folders(&[root.clone()], 0, None).unwrap();
        let Lists::Walk(scan) = &all.lists else { panic!("not a walk") };
        assert_eq!(scan.roots[0].depth, None);
    }

    #[test]
    fn the_daemon_has_a_picker_of_what_its_program_gives_and_no_other() {
        let items = define("items", &params(&[("query", "git"), ("position", "cursor")])).unwrap();
        assert!(matches!(items.lists, Lists::Given(None)) && matches!(items.sort, SearchSortMode::Score));
        assert_eq!((items.label.as_str(), items.query.as_str(), items.preview, items.at_cursor), ("Items", "git", None, true));
        // A position that is none a picker has of itself names a layout,
        // which the window has.
        assert_eq!(items.layout, None);
        let laid = define("items", &params(&[("position", "lsp_full")])).unwrap();
        assert_eq!((laid.at_cursor, laid.layout.as_deref()), (false, Some("lsp_full")));
        for position in ["Center", "FullPane", "top", " "] {
            assert_eq!(define("items", &params(&[("position", position)])).unwrap().layout, None, "{position:?}");
        }
        let long = "x".repeat(MOST_LABEL + 10);
        assert_eq!(define("items", &params(&[("label", " Completions ")])).unwrap().label, "Completions");
        assert_eq!(define("items", &params(&[("label", &long)])).unwrap().label.len(), MOST_LABEL);
        // Files, folders, the lines of a file and what a program prints are
        // the machine's file's to say: the daemon has none of its own.
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        for name in ["files", "directories", "history", "ripgrep"] {
            let asked = define(name, &params(&[("cwd", &cwd), ("pattern", "fn main")]));
            assert_eq!(asked.err(), Some(format!("no picker named {name}")));
        }
    }

    #[test]
    fn a_row_shows_as_the_start_of_its_file_or_what_is_in_its_folder() {
        let root = std::env::temp_dir().join(format!("nterm-shown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("b.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("A.txt"), "caf\u{e9}").unwrap();
        std::fs::write(root.join("data.bin"), [1u8, 0, 2, 3]).unwrap();
        // Lines of ten bytes, to past the most that is sent.
        let long = "123456789\n".repeat(MOST_PREVIEW / 10 + 5);
        std::fs::write(root.join("long.log"), format!("{long}tail with no end")).unwrap();

        let file = Shown::of(&root.join("b.rs"));
        let whole = Shown { text: "fn main() {}\n".into(), name: Some("b.rs".into()), ..Default::default() };
        assert_eq!(file, whole);
        assert_eq!(Shown::of(&root.join("A.txt")).text, "caf\u{e9}");

        // Cut at the end of a line, and said to be cut.
        let cut = Shown::of(&root.join("long.log"));
        assert!(cut.truncated && cut.text.len() <= MOST_PREVIEW);
        assert!(cut.text.ends_with("123456789\n") && cut.text.len() > MOST_PREVIEW - 10);

        let binary = Shown::of(&root.join("data.bin"));
        assert_eq!((binary.text.as_str(), &binary.name), ("Not text: 4 bytes", &None));

        // Folders first, then files, neither by the case of its name.
        let folder = Shown::of(&root);
        assert_eq!(folder.text, format!("sub{}\nA.txt\nb.rs\ndata.bin\nlong.log", std::path::MAIN_SEPARATOR));
        assert_eq!((&folder.name, folder.truncated), (&None, false));
        assert_eq!(Shown::of(&root.join("sub")).text, "Empty folder");

        // A picture is the file itself, whatever the case of its name, and
        // one too large to send, or with nothing in it, says so.
        std::fs::write(root.join("Dot.PNG"), [137u8, 80, 78, 71, 0, 1]).unwrap();
        let picture = Shown::of(&root.join("Dot.PNG"));
        assert_eq!((picture.picture.as_deref(), picture.text.as_str()), (Some(&[137u8, 80, 78, 71, 0, 1][..]), ""));
        let large = std::fs::File::create(root.join("large.jpg")).unwrap();
        large.set_len(MOST_PICTURE + 1).unwrap();
        let large = Shown::of(&root.join("large.jpg"));
        assert!(large.picture.is_none() && large.text.starts_with("A picture too large to show"), "{}", large.text);
        std::fs::write(root.join("none.gif"), []).unwrap();
        assert_eq!(Shown::of(&root.join("none.gif")).text, "An empty file");
        let missing = Shown::of(&root.join("none.txt"));
        assert!(missing.error.is_some() && missing.text.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the function that is the `items` of picker `P`, of a file of
    /// `text`, gives a picker that takes `most` rows: where they were put,
    /// once the function is over. With `stop`, the picker ends that long
    /// after the function is begun.
    fn produced(test: &str, text: &str, most: usize, columns: Option<Vec<String>>, stop: Option<u64>) -> Source {
        let folder = std::env::temp_dir().join(format!("nterm-produced-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        let file = folder.join(crate::configured::FILE);
        std::fs::write(&file, text).unwrap();
        let params = [("word".to_owned(), "given".to_owned()), ("cwd".to_owned(), folder.to_string_lossy().into_owned())];
        let by = Produces { file, name: "P".into(), params: params.into_iter().collect(), context: None };
        let (store, adding) = Feed::stores(columns);
        let stopped = Arc::new(AtomicBool::new(false));
        let given = Mutex::new(Given { adding: Some(adding), rows: Vec::new() });
        let feed = Feed { store, given, program: Mutex::new(None), most, producing: Some(stopped.clone()) };
        let source = Arc::new(Source::Given(Arc::new(feed)));
        let Source::Given(feed) = &*source else { unreachable!() };
        std::thread::scope(|scope| {
            if let Some(after) = stop {
                let source = source.clone();
                scope.spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(after));
                    source.stop();
                });
            }
            produce(&Open::default(), 1, feed, &by, stopped.clone());
        });
        let _ = std::fs::remove_dir_all(&folder);
        Arc::try_unwrap(source).ok().expect("nothing else has it once the function is over")
    }
    /// What the rows of such a picker show, and what each is.
    fn rows(source: &Source) -> Vec<(String, Value)> {
        let Source::Given(feed) = source else { unreachable!() };
        let shown = source.found().snapshot();
        let given = feed.given.lock().unwrap();
        let row = |(index, (_, value, _, asks)): (usize, &(String, Value, Option<String>, bool))| {
            assert!(!asks, "no program is there to ask");
            (shown.as_ref().unwrap().get_string_lossy(index, &mut Vec::new()), value.clone())
        };
        given.rows.iter().enumerate().map(row).collect()
    }
    fn picker(items: &str) -> String {
        format!(r#"return {{ pickers = {{ P = {{ type = "Items", items = function(params, emit) {items} end }} }} }}"#)
    }

    #[test]
    fn a_function_of_the_file_gives_a_picker_its_rows_a_row_or_a_list_at_a_time() {
        let text = picker(
            r#"emit({ { text = "first" }, { text = "second", value = { n = 2 } } })
               emit({ text = params.word, asks = true })
               emit({})
               for _, entry in ipairs(preview.directory_items(params.cwd)) do
                 if entry.is_directory then emit({ text = entry.name, value = "a folder" }) end
               end"#,
        );
        let source = produced("rows", &text, 100, None, None);
        assert!(source.done() && source.skipped() == 0);
        let wanted: Vec<(String, Value)> = vec![
            ("first".into(), "first".into()),
            ("second".into(), json!({"n": 2})),
            ("given".into(), "given".into()),
            ("inner".into(), "a folder".into()),
        ];
        assert_eq!(rows(&source), wanted);

        // In the columns the picker names, lined up.
        let text = picker(r#"emit({ { text = "a", columns = { "Function", "main" } }, { text = "plain" } })"#);
        let source = produced("columns", &text, 100, Some(vec!["Kind".into(), "Name".into()]), None);
        assert!(source.done());
        let shown: Vec<String> = rows(&source).into_iter().map(|(shown, _)| shown).collect();
        assert_eq!(shown, ["Function,main", "plain,"]);

        // Rows it returns are rows too, as a function of a window's picker gives them.
        let text = picker(r#"emit({ text = "given" }) return { { text = "returned" }, { text = "too" } }"#);
        let source = produced("returned", &text, 100, None, None);
        assert!(source.done());
        assert_eq!(rows(&source).len(), 3);
    }

    #[test]
    fn a_function_that_gives_rows_runs_for_as_long_as_it_takes_and_is_stopped_with_its_picker() {
        // Longer than the file may take to say what its pickers are.
        let text = picker(r#"local began = os.clock() while os.clock() - began < 0.6 do end emit({ text = "late" })"#);
        let source = produced("long", &text, 100, None, None);
        assert!(source.done());
        assert_eq!(rows(&source).len(), 1);

        // One that never ends, and gives nothing, ends when its picker does:
        // as does one that goes on giving, whatever it does with being told.
        let source = produced("endless", &picker("while true do end"), 100, None, Some(100));
        assert!(!source.done() && rows(&source).is_empty());
        let text = picker(r#"while true do pcall(emit, { text = "more" }) end"#);
        let source = produced("giving", &text, usize::MAX, None, Some(100));
        assert!(!source.done());

        // More rows than a picker takes stop it too: the picker has those
        // it takes, and says that there were more.
        let source = produced("full", &text, 2500, None, None);
        assert!(source.done() && source.skipped() > 0, "{} left out", source.skipped());
        assert_eq!(rows(&source).len(), 2500);
    }

    #[test]
    fn a_function_that_fails_leaves_the_rows_it_gave() {
        // With none given the picker is ended, and is not one that lists nothing.
        let source = produced("fails", &picker(r#"error("no such thing", 0)"#), 100, None, None);
        assert!(!source.done());
        let source = produced("wrong", &picker(r#"emit("text")"#), 100, None, None);
        assert!(!source.done());
        let source = produced("after", &picker(r#"emit({ text = "one" }) error("no more", 0)"#), 100, None, None);
        assert!(source.done());
        assert_eq!(rows(&source).len(), 1);
    }
}

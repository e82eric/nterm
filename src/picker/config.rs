use crate::config::keybindings::same_mods;
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Deserialize)]
pub(crate) enum EnterAction {
    #[default]
    Navigate,
    SendInput,
    /// Enter only closes the picker, as in the messages picker.
    #[serde(skip)]
    Close,
}

/// How a FileSystem picker draws each path. Search and the selected value
/// always use the full path.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) enum FileLayout {
    /// The path on one line.
    #[default]
    Path,
    /// The name, then its parent directory in muted text, on one line.
    NameDir,
    /// The name above its parent directory.
    NameOverDir,
}

impl std::str::FromStr for FileLayout {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, String> {
        match value {
            "Path" => Ok(Self::Path),
            "NameDir" => Ok(Self::NameDir),
            "NameOverDir" => Ok(Self::NameOverDir),
            _ => Err(format!(
                "invalid picker layout: {value} (expected Path, NameDir or NameOverDir)"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub(crate) enum Position {
    Top,
    Center,
    #[default]
    Bottom,
    Cursor,
    FullPane,
}

impl Position {
    /// The position `name` is, of the five there are.
    fn named(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }
}

/// The cells a layout leaves free at each edge of the pane, or of the
/// workspace for a picker over that: rows above and below, columns at the
/// sides. Written as one number for all four, or a table of those it has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "PaddingSaid")]
pub(crate) struct Padding {
    pub(crate) top: u16,
    pub(crate) bottom: u16,
    pub(crate) left: u16,
    pub(crate) right: u16,
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "a number of cells, or a table of top, bottom, left and right")]
enum PaddingSaid {
    All(u16),
    Sides(Sides),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Sides {
    top: u16,
    bottom: u16,
    left: u16,
    right: u16,
}

impl From<PaddingSaid> for Padding {
    fn from(said: PaddingSaid) -> Self {
        match said {
            PaddingSaid::All(cells) => Self { top: cells, bottom: cells, left: cells, right: cells },
            PaddingSaid::Sides(Sides { top, bottom, left, right }) => Self { top, bottom, left, right },
        }
    }
}

impl Padding {
    /// The columns and rows a page is left at the least, however much
    /// padding is asked for in however small a pane.
    const LEAST: egui::Vec2 = egui::vec2(20.0, 6.0);

    /// What is left of `bounds` inside it, each cell being `cell` in size.
    /// Padding that would leave too little is made smaller, each side by
    /// the same part.
    pub(crate) fn within(self, bounds: egui::Rect, cell: egui::Vec2) -> egui::Rect {
        let fit = |before: u16, after: u16, cell: f32, whole: f32, least: f32| {
            let (before, after) = (f32::from(before) * cell, f32::from(after) * cell);
            let room = (whole - least * cell).max(0.0);
            let part = if before + after > room { room / (before + after) } else { 1.0 };
            (before * part, after * part)
        };
        let (left, right) = fit(self.left, self.right, cell.x, bounds.width(), Self::LEAST.x);
        let (top, bottom) = fit(self.top, self.bottom, cell.y, bounds.height(), Self::LEAST.y);
        egui::Rect::from_min_max(
            bounds.min + egui::vec2(left, top),
            bounds.max - egui::vec2(right, bottom),
        )
    }
}

/// How many rows a layout gives the preview: a number, or `"Fill"` for all
/// the height the results leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged, expecting = "a number of rows, or \"Fill\"")]
pub(crate) enum PreviewRows {
    Rows(usize),
    Fill(Fill),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) enum Fill {
    #[serde(alias = "fill")]
    Fill,
}

/// One of `picker_layouts`: where a picker goes and how big it is, under a
/// name a picker gives as its `position`. What it leaves unsaid is as the
/// picker itself has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Layout {
    pub(crate) position: Option<Position>,
    pub(crate) padding: Option<Padding>,
    pub(crate) result_rows: Option<usize>,
    pub(crate) preview_rows: Option<PreviewRows>,
}

impl Layout {
    /// Whether the preview takes all the height the results leave.
    pub(crate) fn fills(&self) -> bool {
        matches!(self.preview_rows, Some(PreviewRows::Fill(_)))
    }

    /// The rows it gives the preview, if it says a number of them.
    pub(crate) fn preview_rows(&self) -> Option<usize> {
        match self.preview_rows {
            Some(PreviewRows::Rows(rows)) => Some(rows),
            _ => None,
        }
    }
}

/// `picker_layouts`: the layouts there are, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Layouts(std::rc::Rc<BTreeMap<String, Layout>>);

impl Layouts {
    /// Those of a configuration, each one checked.
    pub(crate) fn new(layouts: BTreeMap<String, Layout>) -> Result<Self, String> {
        for (name, layout) in &layouts {
            if name.trim().is_empty() || Position::named(name).is_some() || name.eq_ignore_ascii_case("cursor") {
                return Err(format!("picker_layouts: {name:?} cannot name a layout"));
            }
            for (field, rows) in [("result_rows", layout.result_rows), ("preview_rows", layout.preview_rows())] {
                if rows.is_some_and(|rows| !(1..=256).contains(&rows)) {
                    return Err(format!("picker_layouts.{name}.{field} must be between 1 and 256"));
                }
            }
        }
        Ok(Self(std::rc::Rc::new(layouts)))
    }

    pub(crate) fn named(&self, name: &str) -> Option<Layout> {
        self.0.get(name).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub(crate) enum Scope {
    #[default]
    Pane,
    Workspace,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BuiltinPresentation {
    pub(crate) position: Option<Position>,
    pub(crate) preview_visible: Option<bool>,
    pub(crate) result_rows: Option<usize>,
    pub(crate) preview_rows: Option<usize>,
    pub(crate) preview_line_numbers: Option<LineNumbers>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BuiltinPickers {
    pub(crate) line_break: BuiltinPresentation,
}

impl BuiltinPickers {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (name, value, max) in [
            ("result_rows", self.line_break.result_rows, 256),
            ("preview_rows", self.line_break.preview_rows, 12),
        ] {
            if value.is_some_and(|value| value == 0 || value > max) {
                return Err(format!(
                    "builtin_pickers.line_break.{name} must be between 1 and {max}"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
pub(crate) enum Sort {
    #[default]
    #[serde(alias = "score")]
    Score,
    #[serde(rename = "Source", alias = "SourceOrder", alias = "source")]
    SourceOrder,
}

impl Sort {
    pub(super) fn mode(self) -> nfm_search_core::search::SearchSortMode {
        match self {
            Self::Score => nfm_search_core::search::SearchSortMode::Score,
            Self::SourceOrder => nfm_search_core::search::SearchSortMode::SourceOrder,
        }
    }
}

/// How a preview numbers its lines in a gutter: `line_numbers` in a
/// `preview` table. Numbers count logical lines; wrapped rows are blank.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) enum LineNumbers {
    #[default]
    Off,
    /// One-based line numbers.
    Absolute,
    /// Distance from the copy cursor's line while the preview is focused,
    /// absolute numbers otherwise.
    Relative,
    /// Relative numbers with the cursor line's own number, like Vim's
    /// `number` and `relativenumber` together.
    Hybrid,
}

impl LineNumbers {
    pub(crate) fn style(self) -> nfm_egui::PreviewLineNumbers {
        match self {
            Self::Off => nfm_egui::PreviewLineNumbers::Off,
            Self::Absolute => nfm_egui::PreviewLineNumbers::Absolute,
            Self::Relative => nfm_egui::PreviewLineNumbers::Relative,
            Self::Hybrid => nfm_egui::PreviewLineNumbers::Hybrid,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(crate) enum Preview {
    /// Room for whoever shows the picker to draw in, which the picker
    /// leaves empty: see `Picker::previewed`. Not one a configuration names.
    #[serde(skip)]
    Host,
    Text {
        #[serde(default)]
        line_numbers: Option<LineNumbers>,
        text: String,
        /// Wrap at the preview width without inserting hard line breaks.
        #[serde(default)]
        wrap: bool,
    },
    Ansi {
        #[serde(default)]
        line_numbers: Option<LineNumbers>,
        text: String,
    },
    Dynamic {
        #[serde(default)]
        line_numbers: Option<LineNumbers>,
        #[serde(skip)]
        resolve: Option<std::rc::Rc<crate::lua_callbacks::PreviewResolver>>,
        #[serde(default)]
        max_bytes: Option<usize>,
        #[serde(default)]
        max_scrollback_lines: Option<usize>,
    },
    Scrollback {
        #[serde(default)]
        line_numbers: Option<LineNumbers>,
        #[serde(default = "default_preview_rows")]
        rows: usize,
    },
    Command {
        #[serde(default)]
        line_numbers: Option<LineNumbers>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        max_bytes: Option<usize>,
        #[serde(default)]
        max_scrollback_lines: Option<usize>,
    },
}

fn default_preview_rows() -> usize {
    12
}
fn default_result_rows() -> usize {
    super::RESULT_ROWS
}
pub(crate) fn file_syntax(value: &str) -> nfm_preview_file::SyntaxChoice {
    match value {
        "Auto" => nfm_preview_file::SyntaxChoice::Auto,
        "PlainText" => nfm_preview_file::SyntaxChoice::PlainText,
        name => nfm_preview_file::SyntaxChoice::Named(name.into()),
    }
}

impl Preview {
    /// The preview's `line_numbers`, or `None` when unset.
    pub(crate) fn line_numbers(&self) -> Option<LineNumbers> {
        match self {
            Self::Text { line_numbers, .. }
            | Self::Ansi { line_numbers, .. }
            | Self::Dynamic { line_numbers, .. }
            | Self::Scrollback { line_numbers, .. }
            | Self::Command { line_numbers, .. } => *line_numbers,
            Self::Host => None,
        }
    }

    /// `None` for a preview that has no lines of its own to number.
    fn line_numbers_mut(&mut self) -> Option<&mut Option<LineNumbers>> {
        match self {
            Self::Text { line_numbers, .. }
            | Self::Ansi { line_numbers, .. }
            | Self::Dynamic { line_numbers, .. }
            | Self::Scrollback { line_numbers, .. }
            | Self::Command { line_numbers, .. } => Some(line_numbers),
            Self::Host => None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        if let Self::Dynamic {
            resolve,
            max_bytes,
            max_scrollback_lines,
            ..
        } = self
        {
            validate_preview_limits(*max_bytes, *max_scrollback_lines)?;
            if max_bytes.is_some_and(|bytes| bytes > 256 * 1024 * 1024) {
                return Err("Dynamic preview max_bytes must not exceed 256 MiB".into());
            }
            if resolve.is_none() {
                return Err("Dynamic preview requires a resolve function".into());
            }
        }
        if let Self::Scrollback { rows, .. } = self {
            if !(1..=12).contains(rows) {
                return Err("scrollback preview rows must be between 1 and 12".into());
            }
        }
        if let Self::Command {
            args,
            cwd,
            max_bytes,
            max_scrollback_lines,
            ..
        } = self
        {
            validate_preview_limits(*max_bytes, *max_scrollback_lines)?;
            if args.first().is_none_or(String::is_empty) {
                return Err("preview command requires an executable".into());
            }
            if args.iter().any(|arg| arg.contains('\0'))
                || cwd.as_ref().is_some_and(|cwd| cwd.contains('\0'))
            {
                return Err("preview command contains NUL".into());
            }
        }
        Ok(())
    }

    pub(crate) fn set_resolver(
        &mut self,
        value: std::rc::Rc<crate::lua_callbacks::PreviewResolver>,
    ) {
        if let Self::Dynamic { resolve, .. } = self {
            *resolve = Some(value);
        }
    }
}

/// `picker_pipe`: the pickers a program in a shell asks the session daemon
/// for, which the window shows over the pane.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PipePolicy {
    /// Whether they are shown. Off, the daemon is told each is refused.
    pub enabled: bool,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PickerDefaults {
    pub(crate) unique: bool,
    pub(crate) preview_max_bytes: Option<usize>,
    pub(crate) preview_max_scrollback_lines: Option<usize>,
    /// `line_numbers` for previews that do not set it.
    pub(crate) preview_line_numbers: Option<LineNumbers>,
}

fn validate_preview_limits(bytes: Option<usize>, lines: Option<usize>) -> Result<(), String> {
    if bytes.is_some_and(|value| value == 0 || value.checked_mul(2).is_none()) {
        return Err("max_bytes must be positive and fit after newline normalization".into());
    }
    if lines == Some(0) {
        return Err("max_scrollback_lines must be positive".into());
    }
    Ok(())
}

impl PickerDefaults {
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_preview_limits(self.preview_max_bytes, self.preview_max_scrollback_lines)
    }
}

/// Shared picker settings; Lua definitions give them flat, beside the rest.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PickerPresentation {
    pub(crate) scope: Scope,
    pub(crate) position: Position,
    pub(crate) result_rows: usize,
    pub(crate) sort: Sort,
    pub(crate) initial_query: Option<String>,
    #[serde(skip)]
    pub(crate) keys: Vec<PickerKey>,
    pub(crate) preview: Option<Preview>,
    pub(crate) preview_visible: bool,
    /// The name its `position` gave, where that is none of the five: one
    /// of `picker_layouts`.
    #[serde(skip)]
    pub(crate) layout_name: Option<String>,
    /// The layout of that name, once it is looked up: see `lay_out`.
    #[serde(skip)]
    pub(crate) layout: Option<Layout>,
}

impl PickerPresentation {
    /// Take `layout`, the one its `position` named: where it goes and how
    /// many rows of results it has are the layout's where it says them.
    pub(crate) fn lay_out(&mut self, layout: Layout) {
        self.position = layout.position.unwrap_or(self.position);
        self.result_rows = layout.result_rows.unwrap_or(self.result_rows);
        self.layout = Some(layout);
    }
}

impl Default for PickerPresentation {
    fn default() -> Self {
        Self {
            scope: Scope::Pane,
            position: Position::default(),
            result_rows: default_result_rows(),
            sort: Sort::default(),
            initial_query: None,
            keys: Vec::new(),
            preview: None,
            preview_visible: true,
            layout_name: None,
            layout: None,
        }
    }
}

pub(crate) struct Definition {
    pub(crate) presentation: PickerPresentation,
    pub(crate) source: DefinitionSource,
}

impl<'de> Deserialize<'de> for Definition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut source = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        // Extract common fields before strict source deserialization. Keeping the
        // residual map preserves unknown-field and cross-source validation.
        let mut common = serde_json::Map::new();
        for field in [
            "scope",
            "position",
            "result_rows",
            "sort",
            "initial_query",
            "keys",
            "preview",
            "preview_visible",
        ] {
            if let Some(value) = source.remove(field) {
                common.insert(field.into(), value);
            }
        }
        if source.get("type").and_then(serde_json::Value::as_str) == Some("Factory")
            && !common.is_empty()
        {
            return Err(D::Error::custom(
                "Factory does not accept presentation fields",
            ));
        }
        if !common.contains_key("preview_visible")
            && matches!(
                source.get("type").and_then(serde_json::Value::as_str),
                Some("Themes" | "ErrorLog" | "CommandPalette" | "Argument")
            )
        {
            common.insert("preview_visible".into(), false.into());
        }
        if !common.contains_key("scope")
            && source.get("type").and_then(serde_json::Value::as_str) == Some("CommandPalette")
        {
            common.insert("scope".into(), "Workspace".into());
        }
        // A position that is none of the five names a layout.
        let layout_name = match common.get("position") {
            Some(serde_json::Value::String(name)) if Position::named(name).is_none() => {
                let name = name.clone();
                common.remove("position");
                Some(name)
            }
            _ => None,
        };
        let mut presentation: PickerPresentation =
            serde_json::from_value(common.into()).map_err(D::Error::custom)?;
        presentation.layout_name = layout_name;
        let source = serde_json::from_value(source.into()).map_err(D::Error::custom)?;
        Ok(Self {
            presentation,
            source,
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(crate) enum DefinitionSource {
    CommandPalette {},
    Themes {},
    ErrorLog {},
    Factory {
        #[serde(skip)]
        factory: Option<std::rc::Rc<crate::config::PickerFactory>>,
    },
    Scrollback {
        #[serde(default)]
        regex: Option<String>,
        #[serde(default)]
        unique: Option<bool>,
        /// List the commands at prompts, found by OSC 133 marks and the
        /// configured prompt patterns, instead of matching `regex`.
        #[serde(default)]
        prompts: bool,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
    Items {
        #[serde(default)]
        items: Vec<crate::picker::wire::Item>,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
        #[serde(skip)]
        provider: Option<std::rc::Rc<crate::lua_callbacks::ItemsProvider>>,
    },
    Command {
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        line_continuation: Option<String>,
        #[serde(default)]
        success_exit_codes: Option<Vec<i32>>,
        #[serde(default)]
        unique: Option<bool>,
        #[serde(default)]
        columns: Option<Vec<String>>,
        #[serde(default)]
        delimiter: Option<String>,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
    /// The lines of a text file, newest first with `reverse`.
    File {
        path: String,
        #[serde(default)]
        reverse: bool,
        #[serde(default)]
        line_continuation: Option<String>,
        #[serde(default)]
        unique: Option<bool>,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
    /// Nothing to pick from: the query box takes text as typed, and Enter
    /// runs `action` with it as the item.
    Argument {
        /// Shown before the text in place of `>`.
        #[serde(default)]
        prompt: Option<String>,
        /// Shown muted while nothing is typed.
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(skip)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
    /// Nothing to pick from: a program runs, and what it prints is shown as
    /// it prints it, to read. An argument that is `{name}` is the parameter
    /// of that name the page was opened with.
    Output {
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        /// The page's height in rows.
        #[serde(default)]
        rows: Option<usize>,
        /// How the text is shown: `Text` as a terminal shows it, or
        /// `Markdown`.
        #[serde(default)]
        format: Option<String>,
        /// Says what to show for each line the program prints, in place of
        /// the line.
        #[serde(skip)]
        line: Option<std::rc::Rc<crate::lua_callbacks::LineFilter>>,
    },
    /// One of the pickers the session daemon has, run by the daemon where
    /// the pane's shell is: `picker` is its name there, and the parameters
    /// the picker is opened with are the ones it is given.
    Daemon {
        picker: String,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
    FileSystem {
        #[serde(default)]
        roots: Vec<String>,
        #[serde(default)]
        max_depth: Option<i32>,
        #[serde(default)]
        files_only: bool,
        #[serde(default)]
        directories_only: bool,
        #[serde(default)]
        relative: bool,
        #[serde(default)]
        layout: FileLayout,
        #[serde(default)]
        enter_action: Option<EnterAction>,
        #[serde(skip)]
        callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    },
}

pub(crate) type PickerKey = KeyBinding<std::rc::Rc<crate::lua_callbacks::Callback>>;

impl Definition {
    pub(crate) fn factory(factory: std::rc::Rc<crate::config::PickerFactory>) -> Self {
        Self {
            presentation: PickerPresentation::default(),
            source: DefinitionSource::Factory {
                factory: Some(factory),
            },
        }
    }

    /// Resolve one definition without constructing or compiling shortcut bindings.
    pub(crate) fn resolve(
        self,
        name: &str,
        defaults: PickerDefaults,
    ) -> Result<PickerEntry, String> {
        defaults.validate()?;
        if name.trim().is_empty() {
            return Err("picker names must not be empty".into());
        }
        if let DefinitionSource::Factory { factory } = self.source {
            return Ok(PickerEntry::Factory(
                factory.ok_or("missing picker factory")?,
                defaults,
            ));
        }
        let mut definition = self;
        if let Some(layout) = &definition.presentation.layout_name
            && definition.presentation.layout.is_none()
        {
            return Err(format!(
                "pickers.{name}.position: {layout:?} is not Top, Center, Bottom, Cursor or FullPane, and picker_layouts has none of that name"
            ));
        }
        let layout = definition.presentation.layout;
        let result_rows = definition.presentation.result_rows;
        if !(1..=256).contains(&result_rows) {
            return Err(format!(
                "pickers.{name}.result_rows must be between 1 and 256"
            ));
        }
        let (callback, enter_action) = definition.acceptance();
        let position = definition.presentation.position;
        let scope = definition.presentation.scope;
        let sort = definition.presentation.sort;
        let initial_query = definition.presentation.initial_query.take();
        let mut preview = definition.presentation.preview.take();
        let preview_visible = definition.presentation.preview_visible
            && !matches!(
                definition.source,
                DefinitionSource::Themes { .. } | DefinitionSource::ErrorLog { .. }
            );
        if let Some(
            Preview::Command {
                max_bytes,
                max_scrollback_lines,
                ..
            }
            | Preview::Dynamic {
                max_bytes,
                max_scrollback_lines,
                ..
            },
        ) = &mut preview
        {
            *max_bytes = Some(
                max_bytes
                    .or(defaults.preview_max_bytes)
                    .unwrap_or(10 * 1024 * 1024),
            );
            *max_scrollback_lines = Some(
                max_scrollback_lines
                    .or(defaults.preview_max_scrollback_lines)
                    .unwrap_or(8192),
            );
        }
        if let Some(line_numbers) = preview.as_mut().and_then(Preview::line_numbers_mut) {
            *line_numbers = line_numbers.or(defaults.preview_line_numbers);
        }
        if let Some(preview) = &preview {
            preview
                .validate()
                .map_err(|error| format!("pickers.{name}.preview: {error}"))?;
        }
        let local_keys = definition
            .keys_mut()
            .map(|keys| std::mem::take(keys))
            .unwrap_or_default();
        let (source, enter_action) = match definition.source {
            DefinitionSource::Argument {
                prompt,
                placeholder,
                ..
            } => {
                let Some(callback) = callback else {
                    return Err(format!(
                        "pickers.{name}: Argument requires an action, which receives the text as the item"
                    ));
                };
                for (field, value) in [("prompt", &prompt), ("placeholder", &placeholder)] {
                    if value
                        .as_ref()
                        .is_some_and(|text| text.len() > 256 || text.chars().any(char::is_control))
                    {
                        return Err(format!(
                            "pickers.{name}.{field} must be at most 256 bytes without control characters"
                        ));
                    }
                }
                // Nothing to pick from: it opens a prompt, not a picker.
                let mut params = BTreeMap::new();
                if let Some(query) = initial_query {
                    params.insert("query".into(), query);
                }
                return Ok(PickerEntry::Prompt(PromptOptions {
                    scope,
                    position,
                    action: PromptAction::Lua(callback),
                    params,
                    prompt,
                    placeholder,
                }));
            }
            DefinitionSource::Output {
                args,
                cwd,
                rows,
                format,
                line,
            } => {
                if args.is_empty()
                    || args[0].trim().is_empty()
                    || (args[0].starts_with('{') && args[0].ends_with('}'))
                {
                    return Err(format!("pickers.{name}.args requires an executable"));
                }
                if let Some(index) = args.iter().position(|arg| arg.contains('\0')) {
                    return Err(format!("pickers.{name}.args[{index}] contains NUL"));
                }
                if cwd.as_ref().is_some_and(|value| value.contains('\0')) {
                    return Err(format!("pickers.{name}.cwd contains NUL"));
                }
                if rows.is_some_and(|rows| !(1..=256).contains(&rows)) {
                    return Err(format!("pickers.{name}.rows must be between 1 and 256"));
                }
                let format = match format.as_deref() {
                    None | Some("Text") => nfm_output::Format::Text,
                    Some("Markdown") => nfm_output::Format::Markdown,
                    Some(other) => {
                        return Err(format!(
                            "pickers.{name}.format must be Text or Markdown, not {other}"
                        ));
                    }
                };
                // Nothing to pick from: it opens an output page, not a picker.
                return Ok(PickerEntry::Output(OutputOptions {
                    scope,
                    position,
                    args,
                    cwd,
                    rows: rows.unwrap_or(DEFAULT_OUTPUT_ROWS),
                    format,
                    line,
                    params: BTreeMap::new(),
                }));
            }
            DefinitionSource::Themes { .. } => (Source::Themes, EnterAction::Navigate),
            DefinitionSource::ErrorLog { .. } => (Source::ErrorLog, EnterAction::Navigate),
            DefinitionSource::CommandPalette { .. } => {
                (Source::CommandPalette(Vec::new()), EnterAction::SendInput)
            }
            DefinitionSource::Factory { .. } => unreachable!(),
            DefinitionSource::Scrollback {
                regex,
                unique,
                prompts,
                ..
            } => {
                if prompts && regex.is_some() {
                    return Err(format!("pickers.{name}: prompts and regex are exclusive"));
                }
                let regex = Regex::new(&regex.unwrap_or_else(default_regex))
                    .map_err(|error| format!("pickers.{name}.regex: {error}"))?;
                if regex.is_match("") {
                    return Err(format!("pickers.{name}.regex must not match empty text"));
                }
                (
                    Source::Scrollback {
                        regex,
                        unique: unique.unwrap_or(defaults.unique),
                        prompts,
                    },
                    enter_action.unwrap_or(EnterAction::Navigate),
                )
            }
            DefinitionSource::Items {
                items, provider, ..
            } => {
                crate::picker::wire::validate_items(&items)?;
                if callback.is_none() && matches!(enter_action, Some(EnterAction::Navigate)) {
                    return Err(format!(
                        "pickers.{name}: Items only supports enter_action SendInput"
                    ));
                }
                (
                    Source::Items(ItemsOptions {
                        values: items,
                        provider,
                    }),
                    EnterAction::SendInput,
                )
            }
            DefinitionSource::Command {
                args,
                cwd,
                line_continuation,
                unique,
                success_exit_codes,
                columns,
                delimiter,
                ..
            } => {
                if args.is_empty()
                    || args[0].trim().is_empty()
                    || (args[0].starts_with('{') && args[0].ends_with('}'))
                {
                    return Err(format!("pickers.{name}.args requires an executable"));
                }
                if let Some(index) = args.iter().position(|arg| arg.contains('\0')) {
                    return Err(format!("pickers.{name}.args[{index}] contains NUL"));
                }
                if cwd.as_ref().is_some_and(|value| value.contains('\0')) {
                    return Err(format!("pickers.{name}.cwd contains NUL"));
                }
                if line_continuation
                    .as_ref()
                    .is_some_and(|value| value.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')))
                {
                    return Err(format!(
                        "pickers.{name}.line_continuation cannot contain NUL or a newline; use a literal continuation marker"
                    ));
                }
                if callback.is_none() && matches!(enter_action, Some(EnterAction::Navigate)) {
                    return Err(format!(
                        "pickers.{name}: Command only supports enter_action SendInput"
                    ));
                }
                if success_exit_codes.as_ref().is_some_and(|codes| {
                    codes.is_empty() || codes.len() > 16 || codes.iter().any(|code| *code < 0)
                }) {
                    return Err(format!(
                        "pickers.{name}.success_exit_codes must contain 1 to 16 nonnegative exit codes"
                    ));
                }
                let columns = match (columns, delimiter) {
                    (None, None) => None,
                    (None, Some(_)) => {
                        return Err(format!("pickers.{name}.delimiter requires columns"));
                    }
                    (Some(names), delimiter) => {
                        if names.len() > 32 {
                            return Err(format!(
                                "pickers.{name}.columns allows at most 32 columns"
                            ));
                        }
                        nfm_picker_sources::structured::StructuredSchema::new(names.clone())
                            .map_err(|error| format!("pickers.{name}.columns: {error}"))?;
                        let delimiter = delimiter.unwrap_or_else(|| "\t".into());
                        if delimiter.is_empty()
                            || delimiter.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n'))
                        {
                            return Err(format!(
                                "pickers.{name}.delimiter must be nonempty without NUL or newlines"
                            ));
                        }
                        // Structured rows are parsed per line and not deduplicated.
                        if line_continuation.as_ref().is_some_and(|v| !v.is_empty())
                            || unique == Some(true)
                        {
                            return Err(format!(
                                "pickers.{name}.columns cannot be combined with line_continuation or unique"
                            ));
                        }
                        Some(CommandColumns { names, delimiter })
                    }
                };
                (
                    Source::Command(CommandOptions {
                        args,
                        cwd,
                        line_continuation: line_continuation.filter(|value| !value.is_empty()),
                        unique: columns.is_none() && unique.unwrap_or(defaults.unique),
                        success_exit_codes,
                        columns,
                    }),
                    EnterAction::SendInput,
                )
            }
            DefinitionSource::File {
                path,
                reverse,
                line_continuation,
                unique,
                ..
            } => {
                if path.trim().is_empty() || path.contains('\0') {
                    return Err(format!("pickers.{name}.path must be a nonempty path"));
                }
                if line_continuation
                    .as_ref()
                    .is_some_and(|value| value.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')))
                {
                    return Err(format!(
                        "pickers.{name}.line_continuation cannot contain NUL or a newline; use a literal continuation marker"
                    ));
                }
                if callback.is_none() && matches!(enter_action, Some(EnterAction::Navigate)) {
                    return Err(format!(
                        "pickers.{name}: File only supports enter_action SendInput"
                    ));
                }
                (
                    Source::TextFile(TextFileOptions {
                        path,
                        reverse,
                        line_continuation: line_continuation.filter(|value| !value.is_empty()),
                        unique: unique.unwrap_or(defaults.unique),
                    }),
                    EnterAction::SendInput,
                )
            }
            DefinitionSource::Daemon { picker, .. } => {
                if picker.trim().is_empty() {
                    return Err(format!("pickers.{name}.picker must name a picker of the session daemon"));
                }
                if callback.is_none() && matches!(enter_action, Some(EnterAction::Navigate)) {
                    return Err(format!(
                        "pickers.{name}: Daemon only supports enter_action SendInput"
                    ));
                }
                (Source::Daemon(picker), EnterAction::SendInput)
            }
            DefinitionSource::FileSystem {
                roots,
                max_depth,
                files_only,
                directories_only,
                relative,
                layout,
                ..
            } => {
                if callback.is_none() && matches!(enter_action, Some(EnterAction::Navigate)) {
                    return Err(format!(
                        "pickers.{name}: FileSystem only supports enter_action SendInput"
                    ));
                }
                if files_only && directories_only {
                    return Err(format!(
                        "pickers.{name}: files_only and directories_only cannot both be true"
                    ));
                }
                if max_depth.is_some_and(|depth| depth < 0) {
                    return Err(format!("pickers.{name}.max_depth must be nonnegative"));
                }
                if roots
                    .iter()
                    .any(|root| root.trim().is_empty() || root.contains('\0'))
                {
                    return Err(format!("pickers.{name}.roots must contain nonempty paths"));
                }
                (
                    Source::FileSystem(FileOptions {
                        roots: roots.into_iter().map(std::path::PathBuf::from).collect(),
                        max_depth: max_depth.unwrap_or(i32::MAX),
                        files_only,
                        directories_only,
                        relative,
                        layout,
                    }),
                    EnterAction::SendInput,
                )
            }
        };
        // A file streams through the command picker's source.
        let label = matches!(source, Source::TextFile(_)).then_some("FILE PICKER");
        let mut options = Options {
            height: None,
            accept: None,
            scope,
            position,
            layout,
            result_rows,
            sort,
            callback,
            keys: local_keys,
            source,
            enter_action,
            params: BTreeMap::new(),
            preview: None,
            preview_visible,
            label,
        };
        if let Some(query) = initial_query {
            options.params.insert("query".into(), query);
        }
        if matches!(&preview, Some(Preview::Scrollback { .. }))
            && !matches!(&options.source, Source::Scrollback { .. })
        {
            return Err(format!(
                "pickers.{name}.preview: Scrollback requires a scrollback picker"
            ));
        }
        options.preview = preview;
        Ok(PickerEntry::Static(options))
    }

    pub(crate) fn keys_mut(&mut self) -> Option<&mut Vec<PickerKey>> {
        if matches!(self.source, DefinitionSource::Factory { .. }) {
            None
        } else {
            Some(&mut self.presentation.keys)
        }
    }

    pub(crate) fn set_preview_resolver(
        &mut self,
        value: std::rc::Rc<crate::lua_callbacks::PreviewResolver>,
    ) {
        if let Some(preview) = &mut self.presentation.preview {
            preview.set_resolver(value);
        }
    }

    pub(crate) fn set_items_provider(
        &mut self,
        value: std::rc::Rc<crate::lua_callbacks::ItemsProvider>,
    ) {
        if let DefinitionSource::Items { provider, .. } = &mut self.source {
            *provider = Some(value);
        }
    }
    pub(crate) fn set_line_filter(&mut self, value: std::rc::Rc<crate::lua_callbacks::LineFilter>) {
        if let DefinitionSource::Output { line, .. } = &mut self.source {
            *line = Some(value);
        }
    }
    pub(crate) fn set_callback(&mut self, value: std::rc::Rc<crate::lua_callbacks::Callback>) {
        match &mut self.source {
            DefinitionSource::Scrollback { callback, .. }
            | DefinitionSource::FileSystem { callback, .. }
            | DefinitionSource::Command { callback, .. }
            | DefinitionSource::File { callback, .. }
            | DefinitionSource::Argument { callback, .. }
            | DefinitionSource::Daemon { callback, .. }
            | DefinitionSource::Items { callback, .. } => *callback = Some(value),
            DefinitionSource::Factory { .. }
            | DefinitionSource::Output { .. }
            | DefinitionSource::ErrorLog { .. }
            | DefinitionSource::Themes { .. }
            | DefinitionSource::CommandPalette { .. } => {}
        }
    }

    fn acceptance(
        &self,
    ) -> (
        Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
        Option<EnterAction>,
    ) {
        match &self.source {
            DefinitionSource::Scrollback {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::Items {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::Command {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::File {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::Argument {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::Daemon {
                callback,
                enter_action,
                ..
            }
            | DefinitionSource::FileSystem {
                callback,
                enter_action,
                ..
            } => (callback.clone(), *enter_action),
            DefinitionSource::Factory { .. }
            | DefinitionSource::Output { .. }
            | DefinitionSource::ErrorLog { .. }
            | DefinitionSource::Themes { .. }
            | DefinitionSource::CommandPalette { .. } => (None, None),
        }
    }

    #[cfg(test)]
    pub(crate) fn callback(&self) -> Option<&std::rc::Rc<crate::lua_callbacks::Callback>> {
        match &self.source {
            DefinitionSource::Scrollback { callback, .. }
            | DefinitionSource::FileSystem { callback, .. }
            | DefinitionSource::Command { callback, .. }
            | DefinitionSource::File { callback, .. }
            | DefinitionSource::Argument { callback, .. }
            | DefinitionSource::Daemon { callback, .. }
            | DefinitionSource::Items { callback, .. } => callback.as_ref(),
            DefinitionSource::Factory { .. }
            | DefinitionSource::Output { .. }
            | DefinitionSource::ErrorLog { .. }
            | DefinitionSource::Themes { .. }
            | DefinitionSource::CommandPalette { .. } => None,
        }
    }
}
fn default_regex() -> String {
    r"\S(?:[^\r\n]*\S)?".into()
}

pub(crate) use crate::config::keybindings::{BindingTrigger, KeyBinding};

#[derive(Clone)]
pub(crate) enum BindingTarget {
    Action(crate::actions::AppAction),
    Picker(String),
    /// `action = "None"`: remove the default binding on this chord.
    Unbind,
}

/// A key table from `key_tables`: its keys, and the modifier that makes
/// its move keys go as far as they can.
#[derive(Clone, Default)]
pub(crate) struct KeyTable {
    pub(crate) keys: Vec<KeyBinding>,
    /// `far`: unset keeps the built-in table's, `NONE` turns it off.
    pub(crate) far: Option<egui::Modifiers>,
}

/// The modifier a key table adds to its keys' actions. Held with a key
/// that is not bound with it, the key runs its own action changed: with
/// `far`, a `Move*` action becomes its `Far` version.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TableModifiers {
    pub(crate) far: Option<egui::Modifiers>,
}

/// A compiled key table.
#[derive(Clone, Default)]
struct CompiledTable {
    bindings: Vec<Binding>,
    modifiers: TableModifiers,
}

impl CompiledTable {
    fn find(
        &self,
        key: egui::Key,
        physical: Option<egui::Key>,
        mods: egui::Modifiers,
    ) -> Option<&Binding> {
        self.bindings.iter().find(|binding| {
            (binding.trigger == BindingTrigger::Key(key)
                || physical.is_some_and(|key| binding.trigger == BindingTrigger::Key(key)))
                && same_mods(binding.mods, mods)
        })
    }

    /// What `key` with `mods` runs: its own binding, or else the table's
    /// `far` modifier applied to the binding without it.
    fn resolve(
        &self,
        key: egui::Key,
        physical: Option<egui::Key>,
        mods: egui::Modifiers,
    ) -> Option<crate::actions::AppAction> {
        match self.find(key, physical, mods) {
            Some(binding) => Some(binding.action.clone()),
            None => self.derived(key, physical, mods),
        }
    }

    /// What the table's `far` modifier in `mods` makes of the action `key`
    /// runs without it.
    fn derived(
        &self,
        key: egui::Key,
        physical: Option<egui::Key>,
        mods: egui::Modifiers,
    ) -> Option<crate::actions::AppAction> {
        use crate::config::keybindings::{holds, without};
        let far = self.modifiers.far.filter(|far| holds(mods, *far))?;
        let crate::actions::AppAction::Workspace(action) = self.find(key, physical, without(mods, far))?.action
        else {
            return None;
        };
        Some(crate::actions::AppAction::Workspace(action.far()?))
    }

    /// Fails when a key bound with the table's `far` modifier hides what
    /// that modifier would make of the key, so it is never silently lost.
    fn check_modifiers(&self, name: &str) -> Result<(), String> {
        use crate::config::keybindings::modifiers_name;
        for binding in &self.bindings {
            let BindingTrigger::Key(key) = binding.trigger else {
                continue;
            };
            if let Some(action) = self.derived(key, None, binding.mods)
                && action != binding.action
            {
                return Err(format!(
                    "key table {name:?}: {key:?} with {} is bound, so far = {:?} never applies to {key:?}; unbind it with action = \"None\" or pick another far",
                    modifiers_name(binding.mods),
                    modifiers_name(self.modifiers.far.unwrap_or_default()),
                ));
            }
        }
        Ok(())
    }
}

/// Application shortcuts from `keys`. They are merged over the default
/// bindings by chord unless `disable_default_keys` is set.
#[derive(Clone, Default)]
pub(crate) struct Keys {
    pub(crate) bindings: Vec<KeyBinding>,
    pub(crate) disable_defaults: bool,
    /// `key_tables`: named sets of keys that `EnterKeyTable:<name>` makes
    /// the only active keys.
    pub(crate) tables: BTreeMap<String, KeyTable>,
}

impl From<Option<Vec<KeyBinding>>> for Keys {
    fn from(bindings: Option<Vec<KeyBinding>>) -> Self {
        Self {
            bindings: bindings.unwrap_or_default(),
            ..Default::default()
        }
    }
}

/// What the keys pressed this frame do while a key table is active.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct TableInput {
    /// The last action a table key ran.
    pub(crate) action: Option<crate::actions::AppAction>,
    /// Escape was pressed without being bound in the table.
    pub(crate) exit: bool,
}

pub(crate) const BUILTIN_NAMES: [&str; 5] =
    ["themes", "command_palette", "lines", "words", "prompts"];

pub(crate) fn builtin_defaults(name: &str) -> serde_json::Value {
    match name {
        "themes" => {
            serde_json::json!({"type":"Themes", "position":"Cursor", "sort":"Score", "preview_visible":false})
        }
        "command_palette" => {
            serde_json::json!({"type":"CommandPalette", "scope":"Workspace", "position":"Center", "preview_visible":false})
        }
        "lines" => {
            serde_json::json!({"type":"Scrollback", "enter_action":"Navigate", "preview":{"type":"Scrollback", "rows":12}})
        }
        "words" => {
            serde_json::json!({"type":"Scrollback", "regex":"\\S+", "enter_action":"SendInput", "unique":true, "preview_visible":false, "preview":{"type":"Scrollback", "rows":12}})
        }
        "prompts" => {
            serde_json::json!({"type":"Scrollback", "prompts":true, "enter_action":"Navigate", "preview_visible":true, "preview":{"type":"Scrollback", "rows":12}})
        }
        _ => unreachable!("validated builtin picker name"),
    }
}

#[derive(Clone)]
pub(crate) struct Options {
    pub(crate) scope: Scope,
    pub(crate) result_rows: usize,
    pub(crate) position: Position,
    /// The layout its `position` named. `position` and `result_rows` have
    /// what it says of them already; its padding and the preview's rows
    /// are read from it.
    pub(crate) layout: Option<Layout>,
    pub(crate) sort: Sort,
    pub(crate) callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    pub(crate) keys: Vec<PickerKey>,
    pub(crate) source: Source,
    pub(crate) enter_action: EnterAction,
    pub(crate) params: BTreeMap<String, String>,
    pub(crate) preview: Option<Preview>,
    pub(crate) preview_visible: bool,
    /// The header label, in place of the one named for the source.
    pub(crate) label: Option<&'static str>,
    /// The part of its bounds' height the picker takes, the preview getting
    /// what the results leave. Without it the preview has a set number of
    /// rows.
    pub(crate) height: Option<f32>,
    /// An action of the app's made from the value accepted, in place of
    /// the Enter action. See `AppAccept`.
    pub(crate) accept: Option<AppAccept>,
}

/// Makes the action a picker runs when Enter accepts a row, from the row's
/// value. It is given `None` when Enter is pressed with nothing typed and the
/// selection where it started: taking what is offered, not choosing a row.
pub(crate) type AppAccept = std::rc::Rc<dyn Fn(Option<String>) -> crate::actions::AppAction>;

/// The name in an argument that is `{name}`: letters, digits and `_` between
/// the braces. Anything else in braces is an argument as written, such as a
/// JSON object.
pub(crate) fn parameter_name(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix('{')?.strip_suffix('}')?;
    let named = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    named.then_some(name)
}

/// What a prompt does with the text typed.
#[derive(Clone)]
pub(crate) enum PromptAction {
    /// A Lua action, run with the text as its item. The prompt stays unless
    /// the action closes it.
    Lua(std::rc::Rc<crate::lua_callbacks::Callback>),
    /// An action of the app's, made from the text. The prompt closes.
    App(std::rc::Rc<dyn Fn(String) -> crate::actions::AppAction>),
}

/// What an `Argument` definition opens: a prompt for a line of text.
#[derive(Clone)]
pub(crate) struct PromptOptions {
    pub(crate) scope: Scope,
    pub(crate) position: Position,
    pub(crate) action: PromptAction,
    /// Handed to the action. `query` is the text the prompt opens with.
    pub(crate) params: BTreeMap<String, String>,
    /// Shown before the text in place of `>`.
    pub(crate) prompt: Option<String>,
    /// Shown muted while nothing is typed.
    pub(crate) placeholder: Option<String>,
}

/// The rows an output page takes when its definition does not say.
const DEFAULT_OUTPUT_ROWS: usize = 24;

/// What an `Output` definition opens: a page showing what a program prints.
#[derive(Clone)]
pub(crate) struct OutputOptions {
    pub(crate) scope: Scope,
    pub(crate) position: Position,
    /// The program and its arguments. One that is `{name}` is the parameter
    /// of that name.
    pub(crate) args: Vec<String>,
    /// Where it runs, unless a `cwd` parameter says.
    pub(crate) cwd: Option<String>,
    pub(crate) rows: usize,
    /// How the text is shown.
    pub(crate) format: nfm_output::Format,
    /// What to show for each line the program prints; the line itself
    /// without one.
    pub(crate) line: Option<std::rc::Rc<crate::lua_callbacks::LineFilter>>,
    pub(crate) params: BTreeMap<String, String>,
}

/// What a definition opens.
#[derive(Clone)]
pub(crate) enum PageOptions {
    Picker(Options),
    Prompt(PromptOptions),
    Output(OutputOptions),
}
impl PageOptions {
    /// Add the parameters a request opened it with.
    pub(crate) fn with_request(self, params: BTreeMap<String, String>) -> Result<Self, String> {
        match self {
            Self::Picker(options) => options.with_request(params).map(Self::Picker),
            Self::Prompt(mut options) => {
                options.params.extend(params);
                Ok(Self::Prompt(options))
            }
            Self::Output(mut options) => {
                options.params.extend(params);
                Ok(Self::Output(options))
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum Source {
    Themes,
    ErrorLog,
    CommandPalette(Vec<crate::actions::Entry>),
    Workspaces(Vec<crate::actions::Entry>),
    /// With `prompts`, lists commands at prompts instead of `regex` matches.
    Scrollback {
        regex: Regex,
        unique: bool,
        prompts: bool,
    },
    FileSystem(FileOptions),
    Items(ItemsOptions),
    Command(CommandOptions),
    TextFile(TextFileOptions),
    /// A picker the session daemon runs, by its name there.
    Daemon(String),
}

impl Source {
    /// Whether a picker of it opens over the window and not in a pane: it
    /// is about no pane.
    pub(crate) fn opens_on_window(&self) -> bool {
        matches!(self, Self::CommandPalette(_) | Self::Themes | Self::ErrorLog)
    }
    /// Whether a picker of it in a pane reads its rows from the pane's
    /// terminal, frozen, history included: a scrollback picker.
    pub(crate) fn reads_terminal(&self) -> bool {
        matches!(self, Self::Scrollback { .. })
    }
}

/// What opens the picker called `name`.
fn opening(name: &str, entry: &PickerEntry) -> crate::actions::AppAction {
    use crate::actions::AppAction;
    match entry {
        PickerEntry::Static(options) if options.source.opens_on_window() => AppAction::OpenWindowPicker(name.to_owned()),
        _ => AppAction::OpenPicker(name.to_owned()),
    }
}

#[derive(Clone)]
pub(crate) struct ItemsOptions {
    pub(crate) values: Vec<crate::picker::wire::Item>,
    pub(crate) provider: Option<std::rc::Rc<crate::lua_callbacks::ItemsProvider>>,
}

#[derive(Clone)]
pub(crate) struct CommandOptions {
    pub(crate) args: Vec<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) line_continuation: Option<String>,
    pub(crate) unique: bool,
    pub(crate) success_exit_codes: Option<Vec<i32>>,
    /// Split each output line into these columns for a structured picker.
    pub(crate) columns: Option<CommandColumns>,
}

#[derive(Clone)]
pub(crate) struct TextFileOptions {
    /// A path, or `{name}` for a request parameter. Relative paths resolve
    /// against the `cwd` parameter.
    pub(crate) path: String,
    pub(crate) reverse: bool,
    pub(crate) line_continuation: Option<String>,
    pub(crate) unique: bool,
}

#[derive(Clone)]
pub(crate) struct CommandColumns {
    pub(crate) names: Vec<String>,
    pub(crate) delimiter: String,
}

#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))] // Reserved for NFM's future Linux backend.
pub(crate) struct FileOptions {
    pub(crate) roots: Vec<std::path::PathBuf>,
    pub(crate) max_depth: i32,
    pub(crate) files_only: bool,
    pub(crate) directories_only: bool,
    /// Show paths relative to their root. With several roots the same
    /// relative path can come from more than one of them.
    pub(crate) relative: bool,
    pub(crate) layout: FileLayout,
}

impl Options {
    /// Commands and previews run relative to the shell's directory (`pwd`)
    /// unless the request or the command definition chooses one.
    pub(crate) fn default_cwd(&mut self, pwd: Option<String>) {
        if self.params.contains_key("cwd") {
            return;
        }
        let cwd = match &self.source {
            Source::Command(command) if command.cwd.is_some() => command.cwd.clone(),
            _ => pwd,
        };
        if let Some(cwd) = cwd {
            self.params.insert("cwd".into(), cwd);
        }
    }
    pub(crate) fn with_request(mut self, params: BTreeMap<String, String>) -> Result<Self, String> {
        if let Source::Items(items) = &mut self.source {
            if params.contains_key("items") {
                items.values = crate::picker::wire::items(&params)?;
                items.provider = None;
            }
        }
        if let Source::FileSystem(files) = &mut self.source {
            if let Some(roots) = params.get("roots") {
                let roots: Vec<String> = serde_json::from_str(roots)
                    .map_err(|e| format!("invalid picker roots: {e}"))?;
                if roots.len() > 32
                    || roots
                        .iter()
                        .any(|root| root.is_empty() || root.contains('\0'))
                {
                    return Err("invalid picker roots".into());
                }
                files.roots = roots.into_iter().map(std::path::PathBuf::from).collect();
            }
            if let Some(relative) = params.get("relative") {
                files.relative = relative
                    .parse()
                    .map_err(|_| format!("invalid picker relative: {relative}"))?;
            }
            if let Some(layout) = params.get("layout") {
                files.layout = layout.parse()?;
            }
        }
        self.params.extend(params);
        Ok(self)
    }
}
impl Default for Options {
    fn default() -> Self {
        Self {
            height: None,
            accept: None,
            scope: Scope::Pane,
            result_rows: default_result_rows(),
            position: Position::Bottom,
            layout: None,
            sort: Sort::default(),
            callback: None,
            keys: Vec::new(),
            source: Source::Scrollback {
                regex: Regex::new(&default_regex()).unwrap(),
                unique: false,
                prompts: false,
            },
            enter_action: EnterAction::Navigate,
            params: BTreeMap::new(),
            preview: None,
            preview_visible: true,
            label: None,
        }
    }
}

type Binding = KeyBinding<crate::actions::AppAction>;

#[derive(Clone)]
pub(crate) enum PickerEntry {
    Static(Options),
    /// An `Argument` definition, which opens a prompt.
    Prompt(PromptOptions),
    /// An `Output` definition, which opens an output page.
    Output(OutputOptions),
    Factory(std::rc::Rc<crate::config::PickerFactory>, PickerDefaults),
}

impl PickerEntry {
    /// What the entry opens; a factory is asked, with `context`.
    pub(crate) fn open(
        &self,
        context: &crate::config::PickerContext,
    ) -> Result<PageOptions, String> {
        match self {
            Self::Static(options) => Ok(PageOptions::Picker(options.clone())),
            Self::Prompt(options) => Ok(PageOptions::Prompt(options.clone())),
            Self::Output(options) => Ok(PageOptions::Output(options.clone())),
            Self::Factory(factory, defaults) => factory.resolve(context, *defaults),
        }
    }
    /// The options of an entry that opens a picker, for tests of those.
    #[cfg(test)]
    pub(crate) fn resolve(
        &self,
        context: &crate::config::PickerContext,
    ) -> Result<Options, String> {
        match self.open(context)? {
            PageOptions::Picker(options) => Ok(options),
            PageOptions::Prompt(_) => Err("the entry opens a prompt".into()),
            PageOptions::Output(_) => Err("the entry opens an output page".into()),
        }
    }

    pub(crate) fn needs_context(&self) -> bool {
        matches!(self, Self::Factory(..))
    }
}

/// The status bar's text without `status_bar.font_size`, in points.
pub(crate) const STATUS_FONT_SIZE: f32 = 13.0;

#[derive(Clone)]
pub(crate) struct Bindings {
    pub(crate) workspace_appearance: crate::terminal::workspace::Appearance,
    pub(crate) default_layout: crate::terminal::workspace::Layout,
    /// `workspaces.new_roots`: where a new workspace's directory is picked
    /// from. Empty for no picking.
    pub(crate) new_workspace_roots: Vec<std::path::PathBuf>,
    /// `workspaces.new_depth`: how many levels of folders inside them.
    pub(crate) new_workspace_depth: i32,
    /// `workspaces.actions`: the pickers the picker of workspaces has a
    /// row for, each shown as a page on top of it.
    pub(crate) workspace_actions: Vec<String>,
    pub(crate) pipe_policy: PipePolicy,
    pub(crate) builtin_pickers: BuiltinPickers,
    /// `picker_layouts`, for a picker of a session daemon that names one.
    pub(crate) layouts: Layouts,
    pub(crate) cursor_scroll_padding: u32,
    /// `status_bar.font_size`: the size of the status bar's text, in points.
    /// The bar and what is in it grow with it.
    pub(crate) status_font_size: f32,
    pub(crate) quick_selects: crate::config::quick_selects::Definitions,
    bindings: Vec<Binding>,
    key_tables: BTreeMap<String, CompiledTable>,
    model: std::rc::Rc<crate::config::model::Model>,
}

impl Bindings {
    pub(crate) fn with_workspaces(
        mut self,
        workspaces: crate::terminal::workspace::Config,
    ) -> Result<Self, String> {
        workspaces.appearance.validate()?;
        self.workspace_appearance = workspaces.appearance;
        self.default_layout = workspaces.default_layout;
        // The folders are this machine's: a remote's are its entry's.
        self.new_workspace_roots = workspaces.new_roots;
        self.new_workspace_depth = workspaces.new_depth.max(1);
        // Each is a page of the window's own, which has no terminal: a
        // picker that needs a pane says so when its row is chosen.
        for name in &workspaces.actions {
            if self.named(name).is_none() {
                return Err(format!("workspaces.actions: there is no picker called {name}"));
            }
        }
        self.workspace_actions = workspaces.actions;
        Ok(self)
    }

    pub(crate) fn with_quick_selects(
        mut self,
        quick_selects: crate::config::quick_selects::Definitions,
    ) -> Result<Self, String> {
        for binding in &self.bindings {
            if let crate::actions::AppAction::OpenQuickSelect(Some(name)) = &binding.action {
                if !quick_selects.named.contains_key(name) {
                    return Err(format!("unknown quick select {name:?} in key binding"));
                }
            }
        }
        self.quick_selects = quick_selects;
        Ok(self)
    }

    pub(crate) fn with_pipe_policy(mut self, policy: PipePolicy) -> Self {
        self.pipe_policy = policy;
        self
    }
    pub(crate) fn compile(
        definitions: Option<BTreeMap<String, Definition>>,
        keys: impl Into<Keys>,
    ) -> Result<Self, String> {
        Self::compile_with_defaults(definitions, keys, PickerDefaults::default())
    }

    pub(crate) fn compile_with_defaults(
        definitions: Option<BTreeMap<String, Definition>>,
        keys: impl Into<Keys>,
        defaults: PickerDefaults,
    ) -> Result<Self, String> {
        Self::compile_with_actions(definitions, keys, defaults, BTreeMap::new())
    }

    pub(crate) fn compile_with_actions(
        definitions: Option<BTreeMap<String, Definition>>,
        keys: impl Into<Keys>,
        defaults: PickerDefaults,
        actions: BTreeMap<String, std::rc::Rc<crate::actions::LuaAction>>,
    ) -> Result<Self, String> {
        let keys = keys.into();
        let model = std::rc::Rc::new(crate::config::model::Model::compile(
            definitions,
            defaults,
            actions,
        )?);
        let compiled = &model.pickers;
        let actions = &model.actions;
        // TODO(picker-defaults): the default Ctrl+Shift+F and Ctrl+Shift+P
        // bindings prefer custom pickers named `lines` and `commands` over
        // the built-ins. This existed for the removed implicit default
        // pickers; now it only rebinds a default shortcut when a user happens
        // to use one of those names. Always bind `builtin.*` here instead and
        // let users rebind through `keys`.
        let default_keys = || {
            let mut keys = crate::actions::default_bindings();
            {
                keys.push(KeyBinding {
                    trigger: BindingTrigger::Key(egui::Key::F),
                    description: String::new(),
                    mods: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                    action: BindingTarget::Picker(
                        if compiled.contains_key("lines") {
                            "lines"
                        } else {
                            "builtin.lines"
                        }
                        .into(),
                    ),
                });
            }
            let legacy_commands = compiled.get("commands").is_some_and(|entry| {
                matches!(
                    entry,
                    PickerEntry::Static(Options {
                        source: Source::CommandPalette(_),
                        ..
                    })
                )
            });
            {
                keys.push(KeyBinding {
                    trigger: BindingTrigger::Key(egui::Key::P),
                    description: String::new(),
                    mods: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                    action: BindingTarget::Picker(
                        if legacy_commands {
                            "commands"
                        } else {
                            "builtin.command_palette"
                        }
                        .into(),
                    ),
                });
            }
            keys
        };
        let same_chord =
            |a: &KeyBinding, b: &KeyBinding| a.trigger == b.trigger && same_mods(a.mods, b.mods);
        let check_chords = |bindings: &[KeyBinding], context: &str| {
            for (index, binding) in bindings.iter().enumerate() {
                let BindingTrigger::Key(key) = binding.trigger else {
                    return Err(format!("{context} require a keyboard trigger"));
                };
                if bindings[..index]
                    .iter()
                    .any(|earlier| same_chord(earlier, binding))
                {
                    return Err(format!(
                        "duplicate key binding {}{}",
                        crate::actions::shortcut_label(key, binding.mods),
                        if context == "application bindings" {
                            String::new()
                        } else {
                            format!(" in {context}")
                        }
                    ));
                }
            }
            Ok(())
        };
        // User bindings come first so the palette lists their shortcuts first.
        // A user binding on a default's chord replaces that default, and
        // `action = "None"` there removes it.
        let merge =
            |user: &[KeyBinding], defaults: Vec<KeyBinding>| {
                let mut merged = user.to_vec();
                if !keys.disable_defaults {
                    merged.extend(defaults.into_iter().filter(|default| {
                        !user.iter().any(|binding| same_chord(binding, default))
                    }));
                }
                merged
            };
        check_chords(&keys.bindings, "application bindings")?;
        let mut default_tables = if keys.disable_defaults {
            BTreeMap::new()
        } else {
            crate::terminal::workspace_ui::default_key_tables()
        };
        let mut tables = BTreeMap::new();
        for (name, table) in &keys.tables {
            if name.trim().is_empty() {
                return Err("key table names must not be empty".into());
            }
            check_chords(&table.keys, &format!("key table {name:?}"))?;
            let defaults = default_tables.remove(name).unwrap_or_default();
            // Modifiers left unset keep the built-in table's.
            let merged = KeyTable {
                keys: merge(&table.keys, defaults.keys),
                far: table.far.or(defaults.far),
            };
            tables.insert(name.clone(), merged);
        }
        tables.extend(default_tables);
        // Each binding's target as an action, or `None` when it unbinds.
        let resolve = |binding: KeyBinding| -> Result<Option<Binding>, String> {
            let action = match binding.action {
                BindingTarget::Unbind => return Ok(None),
                BindingTarget::Action(action) => {
                    match &action {
                        crate::actions::AppAction::Lua(name) if !actions.contains_key(name) => {
                            return Err(format!("unknown action {name:?} in key binding"));
                        }
                        crate::actions::AppAction::EnterKeyTable(name)
                            if !tables.contains_key(name) =>
                        {
                            return Err(format!("unknown key table {name:?} in key binding"));
                        }
                        _ => {}
                    }
                    action
                }
                BindingTarget::Picker(name) => {
                    let Some(entry) = compiled.get(&name) else {
                        return Err(format!("unknown picker {name:?} in key binding"));
                    };
                    opening(&name, entry)
                }
            };
            Ok(Some(Binding {
                action,
                trigger: binding.trigger,
                mods: binding.mods,
                description: binding.description,
            }))
        };
        let mut bindings: Vec<Binding> = Vec::new();
        for binding in merge(&keys.bindings, default_keys()) {
            bindings.extend(resolve(binding)?);
        }
        let mut key_tables = BTreeMap::new();
        for (name, table) in &tables {
            let mut bindings = Vec::new();
            for binding in table.keys.iter().cloned() {
                bindings.extend(resolve(binding)?);
            }
            // `NONE` turns a modifier off.
            let set = |mods: Option<egui::Modifiers>| {
                mods.filter(|mods| !same_mods(*mods, egui::Modifiers::NONE))
            };
            let compiled_table = CompiledTable {
                bindings,
                modifiers: TableModifiers {
                    far: set(table.far),
                },
            };
            compiled_table.check_modifiers(name)?;
            key_tables.insert(name.clone(), compiled_table);
        }
        Ok(Self {
            bindings,
            key_tables,
            workspace_appearance: Default::default(),
            default_layout: Default::default(),
            // As a configuration that says nothing of them has: see
            // `terminal::workspace::Config`.
            new_workspace_roots: vec![crate::session::HOME_ROOT.into()],
            new_workspace_depth: 1,
            workspace_actions: Vec::new(),
            pipe_policy: PipePolicy::default(),
            model,
            builtin_pickers: BuiltinPickers::default(),
            layouts: Layouts::default(),
            cursor_scroll_padding: nfm_egui::copy_mode::SCROLL_PADDING_ROWS,
            status_font_size: STATUS_FONT_SIZE,
            quick_selects: Default::default(),
        })
    }

    pub(crate) fn with_cursor_scroll_padding(mut self, rows: u32) -> Self {
        self.cursor_scroll_padding = rows;
        self
    }

    pub(crate) fn with_status_font_size(mut self, points: f32) -> Self {
        self.status_font_size = points;
        self
    }

    /// How much bigger than at the default size the status bar is drawn.
    pub(crate) fn status_scale(&self) -> f32 {
        self.status_font_size / STATUS_FONT_SIZE
    }

    pub(crate) fn with_builtin_pickers(mut self, builtins: BuiltinPickers) -> Self {
        self.builtin_pickers = builtins;
        self
    }

    pub(crate) fn with_layouts(mut self, layouts: Layouts) -> Self {
        self.layouts = layouts;
        self
    }

    pub(crate) fn named(&self, name: &str) -> Option<PickerEntry> {
        self.model.picker(name)
    }

    pub(crate) fn lua_action(&self, name: &str) -> Option<std::rc::Rc<crate::actions::LuaAction>> {
        self.model.action(name)
    }

    /// What `OpenQuickSelect(name)` opens: a `quick_selects` entry, or the
    /// built-in quick select without a name.
    pub(crate) fn quick_select(
        &self,
        name: Option<&str>,
    ) -> Result<std::rc::Rc<crate::config::quick_selects::Definition>, String> {
        match name {
            Some(name) => self
                .quick_selects
                .get(name)
                .cloned()
                .ok_or_else(|| format!("No quick select named {name:?}")),
            None => Ok(self.quick_selects.default.clone()),
        }
    }

    pub(crate) fn lua_actions(&self) -> impl Iterator<Item = (&str, &crate::actions::LuaAction)> {
        self.model
            .actions
            .iter()
            .map(|(name, action)| (name.as_str(), action.as_ref()))
    }

    pub(crate) fn has_themes_picker(&self) -> bool {
        self.model.pickers.values().any(|entry| {
            matches!(entry, PickerEntry::Static(options) if matches!(options.source, Source::Themes))
        })
    }

    pub(crate) fn has_error_log_picker(&self) -> bool {
        self.model.pickers.values().any(|entry| {
            matches!(entry, PickerEntry::Static(options) if matches!(options.source, Source::ErrorLog))
        })
    }

    pub(crate) fn palette_entries(&self) -> impl Iterator<Item = (&str, crate::actions::AppAction, Option<String>)> {
        self.model
            .pickers
            .iter()
            .filter(|(_, entry)| match entry {
                PickerEntry::Factory(..) | PickerEntry::Prompt(_) => true,
                // It is opened with what to run it on, by another page.
                PickerEntry::Output(_) => false,
                PickerEntry::Static(options) => match &options.source {
                    Source::CommandPalette(_) => false,
                    Source::Themes | Source::ErrorLog => true,
                    Source::Items(items) => !items.values.is_empty() || items.provider.is_some(),
                    Source::Command(command) => command.args.iter().all(|arg| {
                        parameter_name(arg).is_none_or(|name| options.params.contains_key(name))
                    }),
                    Source::TextFile(file) => file
                        .path
                        .strip_prefix('{')
                        .and_then(|path| path.strip_suffix('}'))
                        .is_none_or(|name| options.params.contains_key(name)),
                    _ => true,
                },
            })
            .map(|(name, entry)| {
                let action = opening(name, entry);
                let shortcut = self.shortcut_for(&action);
                (name.as_str(), action, shortcut)
            })
    }

    pub(crate) fn shortcut_for(&self, action: &crate::actions::AppAction) -> Option<String> {
        let text = self
            .bindings
            .iter()
            .filter(|binding| binding.action == *action)
            .map(|binding| binding.trigger.label(binding.mods))
            .collect::<Vec<_>>()
            .join(", ");
        (!text.is_empty()).then_some(text)
    }

    #[cfg(test)]
    pub(crate) fn consume(
        &self,
        events: &mut Vec<egui::Event>,
    ) -> (Option<crate::actions::AppAction>, bool) {
        self.consume_when(events, |_, _| true)
    }

    pub(crate) fn consume_when(
        &self,
        events: &mut Vec<egui::Event>,
        allows: impl Fn(&crate::actions::AppAction, egui::Modifiers) -> bool,
    ) -> (Option<crate::actions::AppAction>, bool) {
        let mut incoming = std::mem::take(events).into_iter().peekable();
        let mut open = None;
        let mut consumed = false;
        while let Some(event) = incoming.next() {
            let binding = if let egui::Event::Key {
                key,
                physical_key,
                modifiers,
                ..
            } = &event
            {
                self.bindings.iter().find(|binding| {
                    (binding.trigger == BindingTrigger::Key(*key)
                        || physical_key
                            .is_some_and(|key| binding.trigger == BindingTrigger::Key(key)))
                        && same_mods(binding.mods, *modifiers)
                        && allows(&binding.action, binding.mods)
                })
            } else {
                None
            };
            if let Some(binding) = binding {
                let egui::Event::Key {
                    pressed, repeat, ..
                } = event
                else {
                    unreachable!()
                };
                consumed = true;
                if pressed && (!repeat || binding.action.allows_key_repeat()) {
                    open = Some(binding.action.clone());
                }
                if pressed && matches!(incoming.peek(), Some(egui::Event::Text(_))) {
                    incoming.next();
                }
            } else {
                events.push(event);
            }
        }
        (open, consumed)
    }

    /// The configured `key_tables`, by name.
    pub(crate) fn key_table_names(&self) -> impl Iterator<Item = &str> {
        self.key_tables.keys().map(String::as_str)
    }

    /// Whether key table `name` has any move keys, so the pane they move is
    /// worth marking while it is active.
    pub(crate) fn key_table_moves(&self, name: &str) -> bool {
        self.key_table_has(
            name,
            crate::terminal::workspace_ui::WorkspaceAction::is_move,
        )
    }

    fn key_table_has(
        &self,
        name: &str,
        kind: fn(crate::terminal::workspace_ui::WorkspaceAction) -> bool,
    ) -> bool {
        self.key_tables.get(name).is_some_and(|table| {
            table.bindings.iter().any(|binding| {
                matches!(binding.action, crate::actions::AppAction::Workspace(action) if kind(action))
            })
        })
    }

    /// The keys in key table `name` and the actions they run, for hints:
    /// its bindings, then its keys with its `far` modifier added, which run
    /// the `Far` versions of their actions.
    pub(crate) fn key_table_keys(
        &self,
        name: &str,
    ) -> Vec<(egui::Key, egui::Modifiers, crate::actions::AppAction)> {
        let Some(table) = self.key_tables.get(name) else {
            return Vec::new();
        };
        let mut keys: Vec<_> = table
            .bindings
            .iter()
            .filter_map(|binding| match binding.trigger {
                BindingTrigger::Key(key) => Some((key, binding.mods, binding.action.clone())),
                BindingTrigger::DoubleClick => None,
            })
            .collect();
        if let Some(far) = table.modifiers.far {
            let derived: Vec<_> = keys
                .iter()
                .filter_map(|(key, mods, _)| {
                    let mods = *mods | far;
                    let bound = table.find(*key, None, mods).is_some();
                    let action = table.derived(*key, None, mods)?;
                    (!bound).then_some((*key, mods, action))
                })
                .collect();
            keys.extend(derived);
        }
        keys
    }

    /// Handles this frame's keys while key table `name` is active. Its keys
    /// run their actions, changed by the table's `far` modifier when
    /// held; Escape, unless the table binds it, asks to
    /// leave. Every key and typed text is consumed either way, so nothing
    /// reaches the terminal while the table is active. Pointer events are
    /// kept.
    pub(crate) fn consume_table(&self, name: &str, events: &mut Vec<egui::Event>) -> TableInput {
        let empty = CompiledTable::default();
        let table = self.key_tables.get(name).unwrap_or(&empty);
        let mut input = TableInput::default();
        events.retain(|event| match event {
            egui::Event::Key {
                key,
                physical_key,
                modifiers,
                pressed,
                repeat,
                ..
            } => {
                match table.resolve(*key, *physical_key, *modifiers) {
                    Some(action) if *pressed && (!repeat || action.allows_key_repeat()) => {
                        input.action = Some(action);
                    }
                    None if *pressed && *key == egui::Key::Escape => input.exit = true,
                    _ => {}
                }
                false
            }
            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut => {
                false
            }
            _ => true,
        });
        input
    }
}

impl Default for Bindings {
    fn default() -> Self {
        Self::compile(None, None).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use crate::actions::{ActionContext, AppAction};
    use crate::terminal::workspace_ui::WorkspaceAction;

    /// With no configuration found, or one that does not load, the home
    /// folder is where a new workspace's folder is looked for.
    #[test]
    fn with_no_configuration_the_home_folder_is_the_root_of_new_workspaces() {
        assert_eq!(super::Bindings::default().new_workspace_roots, [std::path::PathBuf::from(crate::session::HOME_ROOT)]);
    }

    #[test]
    fn held_workspace_navigation_repeats_but_creation_does_not() {
        let bindings = super::Bindings::default();
        let mods = egui::Modifiers::CTRL | egui::Modifiers::ALT;
        for (key, repeat, expected) in [
            (
                egui::Key::J,
                false,
                Some(AppAction::Workspace(WorkspaceAction::FocusDown)),
            ),
            (
                egui::Key::J,
                true,
                Some(AppAction::Workspace(WorkspaceAction::FocusDown)),
            ),
            (
                egui::Key::J,
                true,
                Some(AppAction::Workspace(WorkspaceAction::FocusDown)),
            ),
            (egui::Key::C, true, None),
            (
                egui::Key::C,
                false,
                Some(AppAction::Workspace(WorkspaceAction::CreatePane)),
            ),
        ] {
            let mut events = vec![key_event(key, mods, true, repeat)];
            assert_eq!(
                bindings.consume_when(&mut events, |a, m| ActionContext::default().allows(a, m)),
                (expected, true)
            );
            assert!(events.is_empty());
        }
        let mut events = vec![key_event(egui::Key::J, mods, false, false)];
        assert_eq!(bindings.consume(&mut events), (None, true));
    }

    #[test]
    fn picker_scope_defaults_and_overrides_are_strict() {
        for (value, expected) in [
            (
                serde_json::json!({"type":"CommandPalette"}),
                super::Scope::Workspace,
            ),
            (
                serde_json::json!({"type":"CommandPalette","scope":"Pane"}),
                super::Scope::Pane,
            ),
            (
                serde_json::json!({"type":"Items","items":[]}),
                super::Scope::Pane,
            ),
            (
                serde_json::json!({"type":"Items","items":[],"scope":"Workspace"}),
                super::Scope::Workspace,
            ),
        ] {
            let definition: super::Definition = serde_json::from_value(value).unwrap();
            let options = definition
                .resolve("scope-test", Default::default())
                .unwrap()
                .resolve(&Default::default())
                .unwrap();
            assert_eq!(options.scope, expected);
        }
        assert!(
            serde_json::from_value::<super::Definition>(
                serde_json::json!({"type":"CommandPalette","scope":"Window"})
            )
            .is_err()
        );
        let defaults = super::Bindings::default()
            .named("builtin.command_palette")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert_eq!(defaults.scope, super::Scope::Workspace);
        assert_eq!(defaults.position, super::Position::Center);
    }

    fn key_event(
        key: egui::Key,
        modifiers: egui::Modifiers,
        pressed: bool,
        repeat: bool,
    ) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            modifiers,
            pressed,
            repeat,
        }
    }

    #[test]
    fn omitted_keys_preserve_the_original_action_bindings() {
        let bindings = Bindings::default();
        let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        for (key, mods, expected) in [
            (egui::Key::N, ctrl_shift, AppAction::NewWindow),
            (egui::Key::E, ctrl_shift, AppAction::ToggleFloatingPane),
            (
                egui::Key::W,
                ctrl_shift,
                AppAction::Workspace(crate::terminal::workspace_ui::WorkspaceAction::ClosePane),
            ),
            (egui::Key::Slash, ctrl_shift, AppAction::OpenSearch),
            (egui::Key::M, ctrl_shift, AppAction::EnterCopyMode),
            (
                egui::Key::Space,
                egui::Modifiers::ALT,
                AppAction::OpenQuickSelect(None),
            ),
            (egui::Key::ArrowUp, ctrl_shift, AppAction::PreviousCommand),
            (egui::Key::ArrowDown, ctrl_shift, AppAction::NextCommand),
            (
                egui::Key::ArrowUp,
                egui::Modifiers::CTRL,
                AppAction::ScrollLineUp,
            ),
            (
                egui::Key::ArrowDown,
                egui::Modifiers::CTRL,
                AppAction::ScrollLineDown,
            ),
        ] {
            let mut events = vec![key_event(key, mods, true, false)];
            assert_eq!(bindings.consume(&mut events), (Some(expected), true));
            assert!(events.is_empty());
        }
        let mut events = vec![
            egui::Event::Key {
                key: egui::Key::Questionmark,
                physical_key: Some(egui::Key::Slash),
                modifiers: ctrl_shift,
                pressed: true,
                repeat: false,
            },
            egui::Event::Text("?".into()),
        ];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::OpenSearch), true)
        );
        assert!(events.is_empty());
    }

    #[test]
    fn action_rebinding_overrides_defaults_by_chord_and_updates_palette_shortcuts() {
        let keys = serde_json::from_value(serde_json::json!([
            { "key": "k", "mods": "CTRL", "action": "ToggleFloatingPane" },
            { "key": "k", "mods": "ALT", "action": "ToggleFloatingPane" },
            { "key": "e", "mods": "CTRL|SHIFT", "picker": "builtin.lines" },
            { "key": "x", "mods": "CTRL|SHIFT", "action": "ExitCopyMode" },
            { "key": "/", "mods": "CTRL|SHIFT", "action": "None" }
        ]))
        .unwrap();
        let bindings = Bindings::compile(None, Some(keys)).unwrap();
        let mut events = vec![key_event(egui::Key::K, egui::Modifiers::CTRL, true, false)];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::ToggleFloatingPane), true)
        );
        let mut events = vec![key_event(
            egui::Key::E,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::OpenPicker("builtin.lines".into())), true)
        );
        // Defaults on other chords remain.
        let mut events = vec![key_event(
            egui::Key::N,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::NewWindow), true)
        );
        // "None" removes the default and passes the key through.
        let mut events = vec![key_event(
            egui::Key::Slash,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(bindings.consume(&mut events), (None, false));
        assert_eq!(events.len(), 1);
        let catalog = crate::actions::catalog(&bindings, true);
        assert_eq!(
            catalog
                .iter()
                .find(|entry| entry.action == AppAction::ToggleFloatingPane)
                .unwrap()
                .shortcut
                .as_deref(),
            Some("Ctrl+K, Alt+K")
        );
        assert_eq!(
            catalog
                .iter()
                .find(|entry| entry.action == AppAction::OpenSearch)
                .unwrap()
                .shortcut,
            None
        );
        assert_eq!(
            catalog
                .iter()
                .find(|entry| entry.action == AppAction::ExitCopyMode)
                .unwrap()
                .shortcut
                .as_deref(),
            Some("Ctrl+Shift+X")
        );
    }

    #[test]
    fn disabled_default_keys_leave_only_user_bindings() {
        let keys: Vec<KeyBinding> = serde_json::from_value(serde_json::json!([
            { "key": "x", "mods": "CTRL|SHIFT", "action": "NewWindow" }
        ]))
        .unwrap();
        let bindings = Bindings::compile(
            None,
            Keys {
                bindings: keys,
                disable_defaults: true,
                ..Default::default()
            },
        )
        .unwrap();
        let catalog = crate::actions::catalog(&bindings, false);
        assert!(
            catalog
                .iter()
                .all(|entry| { entry.action == AppAction::NewWindow || entry.shortcut.is_none() })
        );
        let mut events = vec![key_event(
            egui::Key::X,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::NewWindow), true)
        );
        for (key, mods) in [
            (egui::Key::N, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            (egui::Key::M, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            (egui::Key::Space, egui::Modifiers::ALT),
            (egui::Key::F, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
        ] {
            let mut events = vec![key_event(key, mods, true, false)];
            assert_eq!(bindings.consume(&mut events), (None, false));
            assert_eq!(events.len(), 1);
        }
    }

    #[test]
    fn explicit_empty_keys_keep_the_defaults() {
        let bindings = Bindings::compile(None, Some(Vec::new())).unwrap();
        let mut events = vec![key_event(
            egui::Key::M,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::EnterCopyMode), true)
        );
    }

    #[test]
    fn duplicate_user_bindings_are_rejected_but_may_reuse_default_chords() {
        let duplicate: Vec<KeyBinding> = serde_json::from_value(serde_json::json!([
            { "key": "m", "mods": "CTRL|SHIFT", "action": "NewWindow" },
            { "key": "m", "mods": "CTRL|SHIFT", "action": "None" }
        ]))
        .unwrap();
        assert!(Bindings::compile(None, Some(duplicate)).is_err());
        let rebound: Vec<KeyBinding> = serde_json::from_value(serde_json::json!([
            { "key": "m", "mods": "CTRL|SHIFT", "action": "NewWindow" }
        ]))
        .unwrap();
        let bindings = Bindings::compile(None, Some(rebound)).unwrap();
        let mut events = vec![key_event(
            egui::Key::M,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            bindings.consume(&mut events),
            (Some(AppAction::NewWindow), true)
        );
    }

    #[test]
    fn explicit_empty_keys_with_disabled_defaults_leave_every_action_unbound() {
        let bindings = Bindings::compile(
            None,
            Keys {
                bindings: Vec::new(),
                disable_defaults: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            crate::actions::catalog(&bindings, false)
                .iter()
                .all(|entry| entry.shortcut.is_none())
        );
        for (key, mods) in [
            (egui::Key::N, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            (egui::Key::M, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            (egui::Key::Space, egui::Modifiers::ALT),
        ] {
            let mut events = vec![key_event(key, mods, true, false)];
            assert_eq!(bindings.consume(&mut events), (None, false));
            assert_eq!(events.len(), 1);
        }
    }

    #[test]
    fn actions_consume_paired_text_repeats_and_releases_without_retriggering() {
        let bindings = Bindings::default();
        for (pressed, repeat) in [(true, false), (true, true), (false, false)] {
            let mut events = vec![key_event(
                egui::Key::N,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                pressed,
                repeat,
            )];
            if pressed {
                events.push(egui::Event::Text("N".into()));
            }
            events.push(egui::Event::Paste("unrelated".into()));
            assert_eq!(
                bindings.consume(&mut events),
                ((pressed && !repeat).then_some(AppAction::NewWindow), true)
            );
            assert_eq!(events, vec![egui::Event::Paste("unrelated".into())]);
        }
    }

    #[test]
    fn scoped_actions_preserve_modal_query_input() {
        let keys =
            serde_json::from_value(serde_json::json!([{ "key": "s", "action": "OpenSearch" }]))
                .unwrap();
        let bindings = Bindings::compile(None, Some(keys)).unwrap();
        let original = vec![
            key_event(egui::Key::S, egui::Modifiers::NONE, true, false),
            egui::Event::Text("s".into()),
        ];
        for context in [
            ActionContext {
                picker: true,
                ..Default::default()
            },
            ActionContext {
                quick_select: true,
                ..Default::default()
            },
            ActionContext {
                palette: true,
                ..Default::default()
            },
        ] {
            let mut events = original.clone();
            assert_eq!(
                bindings.consume_when(&mut events, |action, mods| context.allows(action, mods)),
                (None, false)
            );
            assert_eq!(events, original);
        }
        let search = ActionContext {
            search: true,
            ..Default::default()
        };
        let mut events = original.clone();
        assert_eq!(
            bindings.consume_when(&mut events, |action, mods| search.allows(action, mods)),
            (None, false)
        );
        assert_eq!(events, original);
        let defaults = Bindings::default();
        let mut events = vec![key_event(
            egui::Key::Slash,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            false,
        )];
        assert_eq!(
            defaults.consume_when(&mut events, |action, mods| search.allows(action, mods)),
            (Some(AppAction::OpenSearch), true)
        );
        assert!(events.is_empty());
        assert!(!search.allows(&AppAction::NewWindow, egui::Modifiers::NONE));
        assert!(search.allows(&AppAction::NewWindow, egui::Modifiers::CTRL));
        assert!(
            !ActionContext {
                palette: true,
                ..Default::default()
            }
            .allows(&AppAction::NewWindow, egui::Modifiers::CTRL)
        );
        assert!(
            ActionContext {
                quick_select: true,
                ..Default::default()
            }
            .allows(&AppAction::OpenQuickSelect(None), egui::Modifiers::ALT)
        );
        assert!(!ActionContext::default().allows(&AppAction::ExitCopyMode, egui::Modifiers::CTRL));
        assert!(
            ActionContext {
                copying: true,
                ..Default::default()
            }
            .allows(&AppAction::ExitCopyMode, egui::Modifiers::CTRL)
        );
    }

    #[test]
    fn every_picker_accepts_sort_and_defaults_to_score() {
        for kind in [
            "CommandPalette",
            "Scrollback",
            "Items",
            "Command",
            "FileSystem",
        ] {
            for sort in [
                None,
                Some("Source"),
                Some("SourceOrder"),
                Some("source"),
                Some("Score"),
            ] {
                let mut definition = serde_json::json!({ "type": kind });
                if kind == "Command" {
                    definition["args"] = serde_json::json!(["cmd"]);
                }
                if let Some(sort) = sort {
                    definition["sort"] = serde_json::json!(sort);
                }
                let definitions =
                    BTreeMap::from([("test".into(), serde_json::from_value(definition).unwrap())]);
                let bindings = Bindings::compile(Some(definitions), Some(Vec::new())).unwrap();
                let options = bindings
                    .named("test")
                    .unwrap()
                    .resolve(&Default::default())
                    .unwrap();
                assert_eq!(
                    matches!(options.sort, Sort::Score),
                    sort.is_none() || sort == Some("Score"),
                    "{kind}: {sort:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_targets_and_cross_target_duplicates_are_rejected() {
        for keys in [
            serde_json::json!([{ "key": "k", "action": "Missing" }]),
            serde_json::json!([{ "key": "k", "action": "OpenPicker" }]),
            serde_json::json!([{ "key": "k" }]),
            serde_json::json!([{ "key": "k", "action": "OpenSearch", "picker": "lines" }]),
            serde_json::json!([{ "key": "k", "action": "OpenSearch" }, { "key": "k", "picker": "lines" }]),
        ] {
            let result = serde_json::from_value(keys)
                .map_err(|error| error.to_string())
                .and_then(|keys| Bindings::compile(None, Some(keys)));
            assert!(result.is_err());
        }
    }

    #[test]
    fn configured_special_pickers_replace_only_matching_palette_builtins() {
        for themes in [false, true] {
            for errors in [false, true] {
                let mut definitions = serde_json::Map::new();
                // Detection uses picker type, not its name or position.
                if themes {
                    definitions.insert(
                        "appearance".into(),
                        serde_json::json!({
                            "type": "Themes", "position": "Cursor"
                        }),
                    );
                }
                if errors {
                    definitions.insert(
                        "diagnostics".into(),
                        serde_json::json!({
                            "type": "ErrorLog", "position": "Cursor"
                        }),
                    );
                }
                let bindings = Bindings::compile(
                    Some(serde_json::from_value(definitions.into()).unwrap()),
                    Some(Vec::new()),
                )
                .unwrap();
                let entries = crate::actions::catalog(&bindings, false);
                for (configured, builtin, name) in [
                    (themes, AppAction::OpenThemePicker, "appearance"),
                    (errors, AppAction::OpenErrorLog, "diagnostics"),
                ] {
                    assert_eq!(
                        entries.iter().any(|entry| entry.action == builtin),
                        builtin != AppAction::OpenThemePicker && !configured
                    );
                    assert_eq!(
                        entries
                            .iter()
                            .any(|entry| { entry.action == AppAction::OpenWindowPicker(name.into()) }),
                        configured
                    );
                }
            }
        }
    }

    #[test]
    fn the_palette_the_themes_and_the_messages_open_over_the_window() {
        let rows = Vec::new;
        for (source, over) in [
            (Source::CommandPalette(rows()), true),
            (Source::Themes, true),
            (Source::ErrorLog, true),
            (Source::Workspaces(rows()), false),
            (Source::Scrollback { regex: Regex::new("a").unwrap(), unique: false, prompts: false }, false),
            (Source::Items(ItemsOptions { values: Vec::new(), provider: None }), false),
        ] {
            assert_eq!(source.opens_on_window(), over);
        }
    }

    #[test]
    fn palettes_use_normal_bindings_and_exclude_all_palette_definitions() {
        let definitions = serde_json::from_value(serde_json::json!({
            "commands": { "type": "CommandPalette" },
            "alternate": { "type": "CommandPalette", "position": "Top", "initial_query": "floating" },
            "lines": { "type": "Scrollback" }
        })).unwrap();
        let keys = serde_json::from_value(serde_json::json!([
            { "key": "k", "mods": "CTRL|SHIFT", "picker": "alternate" }
        ]))
        .unwrap();
        let bindings = Bindings::compile(Some(definitions), Some(keys)).unwrap();
        assert!(
            bindings
                .palette_entries()
                .all(|(name, _, _)| name != "commands" && name != "alternate")
        );
        let mods = egui::Modifiers {
            ctrl: true,
            shift: true,
            command: true,
            ..Default::default()
        };
        for repeat in [false, true] {
            let mut events = vec![
                egui::Event::Key {
                    key: egui::Key::K,
                    physical_key: Some(egui::Key::K),
                    pressed: true,
                    repeat,
                    modifiers: mods,
                },
                egui::Event::Text("K".into()),
                egui::Event::Text("unrelated".into()),
            ];
            let (open, consumed) = bindings.consume(&mut events);
            assert!(consumed);
            assert_eq!(open.is_some(), !repeat);
            if let Some(entry) = open {
                let crate::actions::AppAction::OpenWindowPicker(name) = entry else {
                    panic!("expected picker action")
                };
                let options = bindings
                    .named(&name)
                    .unwrap()
                    .resolve(&Default::default())
                    .unwrap();
                assert!(matches!(options.source, Source::CommandPalette(_)));
                assert_eq!(
                    options.params.get("query").map(String::as_str),
                    Some("floating")
                );
            }
            assert!(matches!(&events[..], [egui::Event::Text(text)] if text == "unrelated"));
        }
        assert!(
            serde_json::from_str::<Definition>(
                r#"{"type":"CommandPalette","enter_action":"SendInput"}"#
            )
            .is_err()
        );
    }

    use super::*;

    #[test]
    fn shared_presentation_keeps_flat_schema_and_strict_source_validation() {
        for kind in [
            "Scrollback",
            "Items",
            "Command",
            "FileSystem",
            "Themes",
            "ErrorLog",
            "CommandPalette",
        ] {
            let mut value = serde_json::json!({"type":kind});
            if kind == "Command" {
                value["args"] = serde_json::json!(["cmd"]);
            }
            let defaults: Definition = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(defaults.presentation.result_rows, default_result_rows());
            assert_eq!(
                defaults.presentation.preview_visible,
                !matches!(kind, "Themes" | "ErrorLog" | "CommandPalette")
            );
            value["position"] = "FullPane".into();
            value["result_rows"] = 6.into();
            value["sort"] = "SourceOrder".into();
            value["initial_query"] = "needle".into();
            value["preview_visible"] = true.into();
            value["preview"] = serde_json::json!({"type":"Text", "text":"preview", "wrap":true});
            let definition: Definition = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(definition.presentation.position, Position::FullPane);
            assert_eq!(definition.presentation.result_rows, 6);
            assert_eq!(
                definition.presentation.initial_query.as_deref(),
                Some("needle")
            );
            assert!(matches!(
                definition.presentation.preview,
                Some(Preview::Text { wrap: true, .. })
            ));
            for (field, invalid) in [
                ("result_row", serde_json::json!(6)),
                ("presentation", serde_json::json!({"result_rows":6})),
                (
                    if kind == "Scrollback" {
                        "roots"
                    } else {
                        "regex"
                    },
                    serde_json::json!("unexpected"),
                ),
            ] {
                let mut invalid_value = value.clone();
                invalid_value[field] = invalid;
                assert!(
                    serde_json::from_value::<Definition>(invalid_value).is_err(),
                    "{kind}.{field}"
                );
            }
        }
        assert!(
            serde_json::from_value::<Definition>(
                serde_json::json!({"type":"Factory", "result_rows":6})
            )
            .is_err()
        );
    }

    #[test]
    fn every_picker_type_accepts_position_and_defaults_to_bottom() {
        for kind in [
            "Scrollback",
            "Items",
            "Command",
            "FileSystem",
            "CommandPalette",
        ] {
            for (name, expected) in [
                ("Top", Position::Top),
                ("Center", Position::Center),
                ("Bottom", Position::Bottom),
                ("FullPane", Position::FullPane),
                ("Cursor", Position::Cursor),
            ] {
                let source = if kind == "Command" {
                    format!(r#"{{"type":"{kind}","args":["cmd"],"position":"{name}"}}"#)
                } else {
                    format!(r#"{{"type":"{kind}","position":"{name}"}}"#)
                };
                let definition: Definition = serde_json::from_str(&source).unwrap();
                let bindings =
                    Bindings::compile(Some(BTreeMap::from([("picker".into(), definition)])), None)
                        .unwrap();
                let options = bindings
                    .named("picker")
                    .unwrap()
                    .resolve(&crate::config::PickerContext::default())
                    .unwrap();
                assert_eq!(options.position, expected);
            }
        }
        // Any other is the name of a layout, and there is none of it.
        let left = serde_json::from_str::<Definition>(r#"{"type":"Scrollback","position":"Left"}"#)
            .unwrap();
        assert_eq!(left.presentation.layout_name.as_deref(), Some("Left"));
        assert!(left.resolve("picker", PickerDefaults::default()).is_err());
        assert!(
            serde_json::from_str::<Definition>(r#"{"type":"Scrollback","position":5}"#).is_err()
        );
    }

    #[test]
    fn every_picker_type_accepts_preview_visibility() {
        for kind in [
            "Scrollback",
            "Items",
            "Command",
            "FileSystem",
            "CommandPalette",
        ] {
            for (field, expected) in [
                ("", kind != "CommandPalette"),
                (",\"preview_visible\":false", false),
                (",\"preview_visible\":true", true),
            ] {
                let args = if kind == "Command" {
                    ",\"args\":[\"cmd\"]"
                } else {
                    ""
                };
                let source = format!(
                    "{{\"type\":\"{kind}\",\"preview\":{{\"type\":\"Text\",\"text\":\"x\"}}{args}{field}}}"
                );
                let definition: Definition = serde_json::from_str(&source).unwrap();
                let bindings =
                    Bindings::compile(Some(BTreeMap::from([("picker".into(), definition)])), None)
                        .unwrap();
                let options = bindings
                    .named("picker")
                    .unwrap()
                    .resolve(&crate::config::PickerContext::default())
                    .unwrap();
                assert_eq!(options.preview_visible, expected, "{kind}");
            }
        }
    }

    #[test]
    fn default_binding_consumes_its_text_and_ignores_repeat() {
        let bindings = Bindings::default();
        for repeat in [false, true] {
            let mut events = vec![
                egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: Some(egui::Key::F),
                    pressed: true,
                    repeat,
                    modifiers: egui::Modifiers {
                        ctrl: true,
                        shift: true,
                        command: true,
                        ..Default::default()
                    },
                },
                egui::Event::Text("F".into()),
                egui::Event::Text("x".into()),
            ];
            let (open, consumed) = bindings.consume(&mut events);
            assert!(consumed);
            assert_eq!(open.is_some(), !repeat);
            assert!(matches!(&events[..], [egui::Event::Text(text)] if text == "x"));
        }
    }

    #[test]
    fn file_picker_resolves_and_validates_its_options() {
        let resolve = |definition: serde_json::Value| {
            let definitions =
                BTreeMap::from([("test".into(), serde_json::from_value(definition).unwrap())]);
            Bindings::compile(Some(definitions), Some(Vec::new()))
                .and_then(|bindings| bindings.named("test").unwrap().resolve(&Default::default()))
        };
        let options = resolve(serde_json::json!({
            "type": "File", "path": "{history}", "reverse": true,
            "line_continuation": "`", "unique": true,
        }))
        .unwrap();
        assert_eq!(options.label, Some("FILE PICKER"));
        let Source::TextFile(file) = options.source else {
            panic!("expected a file source");
        };
        assert!(file.reverse && file.unique);
        assert_eq!(file.line_continuation.as_deref(), Some("`"));
        for invalid in [
            serde_json::json!({ "type": "File", "path": "" }),
            serde_json::json!({ "type": "File", "path": "x", "line_continuation": "\n" }),
            serde_json::json!({ "type": "File", "path": "x", "enter_action": "Navigate" }),
        ] {
            assert!(resolve(invalid).is_err());
        }
    }

    #[test]
    fn default_cwd_prefers_request_then_command_then_shell() {
        let command = |cwd: Option<&str>| Options {
            source: Source::Command(CommandOptions {
                args: vec!["fd".into()],
                cwd: cwd.map(str::to_owned),
                line_continuation: None,
                unique: false,
                success_exit_codes: None,
                columns: None,
            }),
            ..Default::default()
        };
        let shell = Some("/home/user/project".to_owned());

        // The shell's directory fills in when nothing else chose one.
        let mut options = command(None);
        options.default_cwd(shell.clone());
        assert_eq!(options.params["cwd"], "/home/user/project");

        // A command definition's cwd wins over the shell's directory.
        let mut options = command(Some("/srv"));
        options.default_cwd(shell.clone());
        assert_eq!(options.params["cwd"], "/srv");

        // A cwd the picker was opened with is never replaced.
        let mut options = command(None);
        options.params.insert("cwd".into(), "/tmp".into());
        options.default_cwd(shell.clone());
        assert_eq!(options.params["cwd"], "/tmp");

        // Other pickers get it too, for previews.
        let mut options = Options::default();
        options.default_cwd(shell);
        assert_eq!(options.params["cwd"], "/home/user/project");

        // Without OSC 7 nothing is set and commands use the app's directory.
        let mut options = command(None);
        options.default_cwd(None);
        assert!(!options.params.contains_key("cwd"));
    }

    #[test]
    fn command_columns_are_validated() {
        let compile = |extra: &str| {
            let definition: Definition = serde_json::from_str(&format!(
                r#"{{"type":"Command","args":["git","log"]{extra}}}"#
            ))
            .unwrap();
            definition.resolve("log", PickerDefaults::default())
        };
        let Ok(PickerEntry::Static(options)) = compile(r#","columns":["Hash","Subject"]"#) else {
            panic!("columns should compile");
        };
        let Source::Command(command) = options.source else {
            panic!("expected a command");
        };
        let columns = command.columns.unwrap();
        assert_eq!(columns.names, ["Hash", "Subject"]);
        assert_eq!(columns.delimiter, "\t");
        for (extra, message) in [
            (r#","delimiter":",""#, "requires columns"),
            (r#","columns":[]"#, "at least one column"),
            (r#","columns":["A","a"]"#, "columns"),
            (r##","columns":["A"],"delimiter":"""##, "delimiter"),
            (r#","columns":["A"],"unique":true"#, "cannot be combined"),
            (
                r#","columns":["A"],"line_continuation":"`""#,
                "cannot be combined",
            ),
        ] {
            let Err(error) = compile(extra) else {
                panic!("{extra} should be rejected");
            };
            assert!(error.contains(message), "{extra}: {error}");
        }
    }

    #[test]
    fn active_key_tables_run_their_keys_and_swallow_the_rest() {
        let action = |name: &str| BindingTarget::Action(AppAction::from_name(name).unwrap());
        let binding = |key, mods, name: &str| KeyBinding {
            trigger: BindingTrigger::Key(key),
            mods,
            description: String::new(),
            action: action(name),
        };
        let bindings = super::Bindings::compile(
            None,
            Keys {
                tables: [(
                    "move".to_owned(),
                    super::KeyTable {
                        keys: vec![
                            binding(egui::Key::L, egui::Modifiers::NONE, "MoveRight"),
                            binding(egui::Key::C, egui::Modifiers::NONE, "CreatePane"),
                        ],
                        far: Some(egui::Modifiers::SHIFT),
                    },
                )]
                .into(),
                disable_defaults: true,
                ..Default::default()
            },
        )
        .unwrap();
        let none = egui::Modifiers::NONE;
        let step = AppAction::Workspace(WorkspaceAction::MoveRight);
        // A table key runs its action and repeats if the action repeats; the
        // text it would have typed is swallowed too.
        for repeat in [false, true] {
            let mut events = vec![
                key_event(egui::Key::L, none, true, repeat),
                egui::Event::Text("l".into()),
            ];
            let input = bindings.consume_table("move", &mut events);
            assert_eq!(input.action, Some(step.clone()));
            assert!(events.is_empty());
        }
        let mut events = vec![key_event(egui::Key::C, none, true, true)];
        assert_eq!(bindings.consume_table("move", &mut events).action, None);
        // Other keys and text never reach the terminal; pointer events do.
        let pointer = egui::Event::PointerMoved(egui::pos2(1.0, 2.0));
        let mut events = vec![
            key_event(egui::Key::X, none, true, false),
            egui::Event::Text("x".into()),
            // The far modifier only changes moves.
            key_event(egui::Key::C, egui::Modifiers::SHIFT, true, false),
            pointer.clone(),
        ];
        let input = bindings.consume_table("move", &mut events);
        assert_eq!(input, super::TableInput::default());
        assert_eq!(events, vec![pointer]);
        // The table's far modifier makes a move key its Far version.
        let far = AppAction::Workspace(WorkspaceAction::MoveFarRight);
        let shift = egui::Modifiers::SHIFT;
        let ctrl = egui::Modifiers::CTRL;
        for (mods, action) in [(none, Some(&step)), (shift, Some(&far)), (ctrl, None)] {
            let mut events = vec![key_event(egui::Key::L, mods, true, false)];
            let input = bindings.consume_table("move", &mut events);
            assert_eq!(input.action.as_ref(), action, "{mods:?}");
        }
        // Without a far modifier, other modifiers do nothing.
        let plain = super::Bindings::compile(
            None,
            Keys {
                tables: [(
                    "move".to_owned(),
                    super::KeyTable {
                        keys: vec![binding(egui::Key::L, none, "MoveRight")],
                        ..Default::default()
                    },
                )]
                .into(),
                disable_defaults: true,
                ..Default::default()
            },
        )
        .unwrap();
        for mods in [ctrl, shift] {
            let mut events = vec![key_event(egui::Key::L, mods, true, false)];
            assert_eq!(plain.consume_table("move", &mut events).action, None);
        }
        // Escape leaves unless the table binds it.
        let mut events = vec![key_event(egui::Key::Escape, none, true, false)];
        assert!(bindings.consume_table("move", &mut events).exit);
        let mut events = vec![key_event(egui::Key::Escape, none, false, false)];
        assert!(!bindings.consume_table("move", &mut events).exit);
    }
}

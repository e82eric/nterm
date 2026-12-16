pub(crate) mod keybindings;
pub(crate) mod model;
pub(crate) mod prompts;
pub(crate) mod quick_selects;

use mlua::{Lua, LuaSerdeExt};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct PickerContext {
    pub(crate) line: String,
    pub(crate) line_before_cursor: String,
    pub(crate) cursor_column: u32,
    pub(crate) recent_lines: Vec<String>,
    /// The shell's working directory from OSC 7, if it reported one.
    pub(crate) cwd: Option<String>,
    /// The line the copy-mode cursor is on, whole: the rows a long line
    /// wraps over, joined. Empty outside copy mode.
    pub(crate) copy_line: String,
    /// The part of `copy_line` before the cursor. The character the cursor
    /// is on comes after it.
    pub(crate) copy_line_before_cursor: String,
}

pub(crate) struct PickerFactory {
    lua: std::rc::Rc<Lua>,
    key: mlua::RegistryKey,
    name: String,
    builtin: Option<String>,
}

impl PickerFactory {
    pub(crate) fn resolve(
        &self,
        context: &PickerContext,
        defaults: crate::picker::config::PickerDefaults,
    ) -> Result<crate::picker::config::PageOptions, String> {
        let function: mlua::Function = self
            .lua
            .registry_value(&self.key)
            .map_err(|e| e.to_string())?;
        let argument = self.lua.create_table().map_err(|e| e.to_string())?;
        argument
            .set("line", context.line.as_str())
            .map_err(|e| e.to_string())?;
        argument
            .set("line_before_cursor", context.line_before_cursor.as_str())
            .map_err(|e| e.to_string())?;
        argument
            .set("cursor_column", context.cursor_column)
            .map_err(|e| e.to_string())?;
        argument
            .set("recent_lines", context.recent_lines.clone())
            .map_err(|e| e.to_string())?;
        argument
            .set("cwd", context.cwd.as_deref())
            .map_err(|e| e.to_string())?;
        argument
            .set("copy_line", context.copy_line.as_str())
            .map_err(|e| e.to_string())?;
        argument
            .set(
                "copy_line_before_cursor",
                context.copy_line_before_cursor.as_str(),
            )
            .map_err(|e| e.to_string())?;
        let table: mlua::Table = function
            .call(argument)
            .map_err(|e| format!("pickers.{}: {e}", self.name))?;
        self.lua
            .set_app_data(crate::preview_worker::FactoryContext(serde_json::json!({
                "line": context.line, "line_before_cursor": context.line_before_cursor,
                "cursor_column": context.cursor_column, "recent_lines": context.recent_lines,
                "cwd": context.cwd,
                "copy_line": context.copy_line,
                "copy_line_before_cursor": context.copy_line_before_cursor,
            })));
        let definition = if let Some(name) = &self.builtin {
            parse_builtin_table(&self.lua, name, &table)
        } else {
            parse_picker_table(&self.lua, &self.name, &table)
        };
        self.lua
            .remove_app_data::<crate::preview_worker::FactoryContext>();
        let definition = definition?;
        if matches!(
            definition.source,
            crate::picker::config::DefinitionSource::Factory { .. }
        ) {
            return Err(format!(
                "pickers.{}: factory must return a picker table",
                self.name
            ));
        }
        match definition.resolve(&self.name, defaults)? {
            crate::picker::config::PickerEntry::Static(options) => {
                Ok(crate::picker::config::PageOptions::Picker(options))
            }
            crate::picker::config::PickerEntry::Prompt(options) => {
                Ok(crate::picker::config::PageOptions::Prompt(options))
            }
            crate::picker::config::PickerEntry::Output(options) => {
                Ok(crate::picker::config::PageOptions::Output(options))
            }
            crate::picker::config::PickerEntry::Factory(..) => Err(format!(
                "pickers.{}: factory must return a picker table",
                self.name
            )),
        }
    }
}

fn parse_picker_table(
    lua: &std::rc::Rc<Lua>,
    name: &str,
    definition: &mlua::Table,
) -> Result<crate::picker::config::Definition, String> {
    // Strip callable fields from a copy: a factory may return the same table
    // on multiple invocations, and its action/provider must remain available.
    let copy = lua.create_table().map_err(|e| e.to_string())?;
    for pair in definition.clone().pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        copy.raw_set(key, value).map_err(|e| e.to_string())?;
    }
    let definition = &copy;
    if matches!(
        definition
            .raw_get::<_, mlua::Value>("type")
            .map_err(|e| e.to_string())?,
        mlua::Value::Nil
    ) {
        definition
            .raw_set("type", "Scrollback")
            .map_err(|e| e.to_string())?;
    }
    let local_keys = keybindings::parse_picker_keys(
        lua,
        name,
        definition
            .raw_get::<_, Option<mlua::Table>>("keys")
            .map_err(|e| e.to_string())?,
    )?;
    definition
        .raw_set("keys", mlua::Value::Nil)
        .map_err(|e| e.to_string())?;
    let mut callback = None;
    let action: mlua::Value = definition.raw_get("action").map_err(|e| e.to_string())?;
    if !matches!(action, mlua::Value::Nil) {
        if matches!(
            definition
                .raw_get::<_, String>("type")
                .map_err(|e| e.to_string())?
                .as_str(),
            "CommandPalette" | "Themes" | "ErrorLog"
        ) {
            return Err(format!(
                "pickers.{name}: CommandPalette, Themes, and ErrorLog use built-in actions"
            ));
        }
        let mlua::Value::Function(function) = action else {
            return Err(format!("pickers.{name}.action must be a function"));
        };
        let key = lua
            .create_registry_value(function)
            .map_err(|e| e.to_string())?;
        definition
            .raw_set("action", mlua::Value::Nil)
            .map_err(|e| e.to_string())?;
        callback = Some(std::rc::Rc::new(crate::lua_callbacks::Callback {
            lua: lua.clone(),
            key,
            name: name.into(),
        }));
    }
    let mut provider = None;
    if let mlua::Value::Function(function) = definition
        .raw_get::<_, mlua::Value>("items")
        .map_err(|e| e.to_string())?
    {
        if definition
            .raw_get::<_, String>("type")
            .map_err(|e| e.to_string())?
            != "Items"
        {
            return Err(format!("pickers.{name}.items requires type Items"));
        }
        let key = lua
            .create_registry_value(function)
            .map_err(|e| e.to_string())?;
        definition
            .raw_set("items", mlua::Value::Nil)
            .map_err(|e| e.to_string())?;
        provider = Some(std::rc::Rc::new(crate::lua_callbacks::ItemsProvider {
            lua: lua.clone(),
            key,
        }));
    }
    let mut line_filter = None;
    let line: mlua::Value = definition.raw_get("line").map_err(|e| e.to_string())?;
    if !matches!(line, mlua::Value::Nil) {
        let mlua::Value::Function(function) = line else {
            return Err(format!("pickers.{name}.line must be a function"));
        };
        if definition
            .raw_get::<_, String>("type")
            .map_err(|e| e.to_string())?
            != "Output"
        {
            return Err(format!("pickers.{name}.line requires type Output"));
        }
        let key = lua
            .create_registry_value(function)
            .map_err(|e| e.to_string())?;
        definition
            .raw_set("line", mlua::Value::Nil)
            .map_err(|e| e.to_string())?;
        line_filter = Some(std::rc::Rc::new(crate::lua_callbacks::LineFilter {
            lua: lua.clone(),
            key,
        }));
    }
    let mut preview_resolver = None;
    if let Some(preview) = definition
        .raw_get::<_, Option<mlua::Table>>("preview")
        .map_err(|e| e.to_string())?
    {
        let resolve: mlua::Value = preview.raw_get("resolve").map_err(|e| e.to_string())?;
        if !matches!(resolve, mlua::Value::Nil) {
            if preview
                .raw_get::<_, String>("type")
                .map_err(|e| e.to_string())?
                != "Dynamic"
            {
                return Err(format!(
                    "pickers.{name}.preview.resolve requires type Dynamic"
                ));
            }
            let mlua::Value::Function(function) = resolve else {
                return Err(format!("pickers.{name}.preview.resolve must be a function"));
            };
            let key = lua
                .create_registry_value(function)
                .map_err(|e| e.to_string())?;
            let copy_preview = lua.create_table().map_err(|e| e.to_string())?;
            for pair in preview.clone().pairs::<mlua::Value, mlua::Value>() {
                let (key, value) = pair.map_err(|e| e.to_string())?;
                copy_preview
                    .raw_set(key, value)
                    .map_err(|e| e.to_string())?;
            }
            copy_preview
                .raw_set("resolve", mlua::Value::Nil)
                .map_err(|e| e.to_string())?;
            definition
                .raw_set("preview", copy_preview)
                .map_err(|e| e.to_string())?;
            preview_resolver = Some(std::rc::Rc::new(crate::lua_callbacks::PreviewResolver {
                lua: lua.clone(),
                key,
                name: name.into(),
                // Every picker of the configuration uses its one pool.
                worker: lua
                    .app_data_ref::<std::sync::Arc<crate::preview_worker::Pool>>()
                    .map(|pool| {
                        pool.worker(
                            name.into(),
                            lua.app_data_ref::<crate::preview_worker::FactoryContext>()
                                .map(|context| context.clone()),
                        )
                    }),
            }));
        }
        for field in ["command", "file"] {
            if !matches!(
                preview
                    .raw_get::<_, mlua::Value>(field)
                    .map_err(|e| e.to_string())?,
                mlua::Value::Nil
            ) {
                return Err(format!(
                    "pickers.{name}.preview.{field} is no longer supported; use type='Dynamic' with resolve=function(item, params) instead"
                ));
            }
        }
    }
    let mut parsed: crate::picker::config::Definition = lua
        .from_value(mlua::Value::Table(definition.clone()))
        .map_err(|e| format!("pickers.{name}: {e}"))?;
    if let Some(keys) = parsed.keys_mut() {
        *keys = local_keys;
    }
    // A `position` that names one of `picker_layouts`. One that names
    // none is refused when the picker is made of it.
    if let Some(layout) = parsed.presentation.layout_name.as_deref().and_then(|layout| {
        lua.app_data_ref::<crate::picker::config::Layouts>()
            .and_then(|layouts| layouts.named(layout))
    }) {
        parsed.presentation.lay_out(layout);
    }
    if let Some(callback) = callback {
        parsed.set_callback(callback);
    }
    if let Some(provider) = provider {
        parsed.set_items_provider(provider);
    }
    if let Some(line) = line_filter {
        parsed.set_line_filter(line);
    }
    if let Some(resolve) = preview_resolver {
        parsed.set_preview_resolver(resolve);
    }
    Ok(parsed)
}

/// Merge `builtin_pickers.<name>` overrides onto the built-in defaults.
// TODO(picker-defaults): one of the two places built-in defaults are applied;
// see Model::compile. `line_break` is configured separately through
// BuiltinPickers because it only opens from another picker or copy mode.
fn parse_builtin_table(
    lua: &std::rc::Rc<Lua>,
    name: &str,
    overrides: &mlua::Table,
) -> Result<crate::picker::config::Definition, String> {
    let defaults = crate::picker::config::builtin_defaults(name);
    let mlua::Value::Table(base) = lua.to_value(&defaults).map_err(|e| e.to_string())? else {
        unreachable!("builtin defaults are a table")
    };
    let mut line_numbers = None;
    for pair in overrides.clone().pairs::<String, mlua::Value>() {
        let (field, value) = pair.map_err(|e| e.to_string())?;
        if field == "type" || field == "regex" || field == "prompts" {
            return Err(format!("builtin_pickers.{name}.{field} is built in"));
        }
        // The built-in picker's preview is not spelled out in the config,
        // so its `line_numbers` is set from beside it.
        if field == "preview_line_numbers" {
            line_numbers = Some(value);
            continue;
        }
        base.raw_set(field, value).map_err(|e| e.to_string())?;
    }
    if let Some(line_numbers) = line_numbers {
        let Some(preview) = base
            .get::<_, Option<mlua::Table>>("preview")
            .map_err(|e| e.to_string())?
        else {
            return Err(format!(
                "builtin_pickers.{name}.preview_line_numbers: {name} has no preview"
            ));
        };
        preview
            .raw_set("line_numbers", line_numbers)
            .map_err(|e| e.to_string())?;
    }
    parse_picker_table(lua, &format!("builtin.{name}"), &base)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AppConfig {
    font: FontConfig,
    terminal: TerminalConfig,
    colors: ColorConfig,
    theme_colors: std::collections::BTreeMap<String, crate::colors::UiOverrides>,
    floating: FloatingConfig,
    status_bar: StatusBarConfig,
    /// The other machines a workspace can be on, by name.
    remotes: std::collections::BTreeMap<String, RemoteConfig>,
    workspaces: crate::terminal::workspace::Config,
    picker_defaults: crate::picker::config::PickerDefaults,
    builtin_pickers: crate::picker::config::BuiltinPickers,
    /// Parsed before the pickers, which name them.
    #[serde(skip)]
    picker_layouts: crate::picker::config::Layouts,
    cursor_scroll_padding: Option<u32>,
    #[serde(skip)]
    quick_selects: quick_selects::Definitions,
    picker_pipe: crate::picker::config::PipePolicy,
    // TODO(picker-defaults): `None` used to select default custom pickers;
    // it now means the same as an empty table, so this can be a plain map.
    pickers: Option<std::collections::BTreeMap<String, crate::picker::config::Definition>>,
    /// Parsed separately because Lua actions need the interpreter.
    #[serde(skip)]
    keys: crate::picker::config::Keys,
    /// Use only `keys`, without the default bindings.
    disable_default_keys: bool,
    #[serde(skip)]
    actions: std::collections::BTreeMap<String, std::rc::Rc<crate::actions::LuaAction>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FontConfig {
    family: Option<String>,
    size: Option<f32>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TerminalConfig {
    scrollback_limit: Option<u64>,
    command: Option<String>,
    /// No longer used: every shell runs in the session daemon. Still read,
    /// so a configuration that sets it says so instead of failing to load.
    session_daemon: Option<bool>,
    /// Whether a program in a shell of this machine may read its clipboard
    /// (`nterm-daemon clipboard paste`). Without it, allowed. A remote's
    /// shells have their own: `remotes.NAME.clipboard_read`.
    clipboard_read: Option<Access>,
    /// Whether a web pane of this machine's daemon is shown: a page a
    /// program in a shell had the daemon show (`nterm-daemon show`).
    /// Without it, shown. A remote's have their own:
    /// `remotes.NAME.web_panes`.
    web_panes: Option<bool>,
}

/// What a setting that lets something be done, or not, says.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Access {
    Allow,
    Deny,
}

/// Read by hand, so that anything else is refused saying what it may be:
/// a derived enum says only "bad enum value", even of `true`.
impl<'de> Deserialize<'de> for Access {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = Access;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("clipboard_read to be \"allow\" or \"deny\"")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Access, E> {
                match value {
                    "allow" => Ok(Access::Allow),
                    "deny" => Ok(Access::Deny),
                    _ => Err(E::invalid_value(serde::de::Unexpected::Str(value), &self)),
                }
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// One of `remotes`: a machine whose nterm daemon a window can use.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RemoteConfig {
    /// What `ssh` is given. Without it, the remote's name.
    address: Option<String>,
    /// What a new shell there is started with.
    command: Option<String>,
    /// Where `nterm-daemon` is there, when its `PATH` does not have it.
    daemon: Option<String>,
    /// Where a new shell there starts. Without it, the home directory.
    directory: Option<String>,
    /// Which of the daemons there. Without it, the one called "default".
    session: Option<String>,
    /// The folders there a workspace can be started in: each folder inside
    /// one of these is listed on the remote's page of the picker of
    /// workspaces, found by its daemon. Without it, the home folder there.
    new_roots: Option<Vec<String>>,
    /// How many levels of folders inside them. Without it,
    /// `workspaces.new_depth`.
    new_depth: Option<i32>,
    /// Whether a program in a shell there may read this machine's
    /// clipboard. Without it, denied.
    clipboard_read: Option<Access>,
    /// Whether a web pane of a workspace there is shown here. Without it,
    /// not: its place says why.
    web_panes: Option<bool>,
}

impl RemoteConfig {
    /// The remote the configuration calls `name`. One it gives no address
    /// is reached by its name.
    fn named(self, name: &str) -> Result<crate::session::Remote, String> {
        if name == crate::session::LOCAL {
            return Err(format!("remotes.{name}: the name {name} is this machine's"));
        }
        let remote = crate::session::Remote {
            name: name.to_owned(),
            address: self.address.unwrap_or_else(|| name.to_owned()),
            command: self.command,
            daemon: self.daemon,
            directory: self.directory,
            session: self.session,
            new_roots: self.new_roots.unwrap_or_else(|| vec![crate::session::HOME_ROOT.into()]),
            new_depth: self.new_depth,
            clipboard_read: self.clipboard_read == Some(Access::Allow),
            web_panes: self.web_panes == Some(true),
        };
        if remote.new_roots.iter().any(|root| root.trim().is_empty() || root.contains('\0')) {
            return Err(format!("remotes.{name}.new_roots must contain nonempty paths"));
        }
        if remote.new_depth.is_some_and(|depth| depth < 1) {
            return Err(format!("remotes.{name}.new_depth must be at least 1"));
        }
        remote.check().map_err(|error| format!("remotes.{name}: {error}"))?;
        Ok(remote)
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ColorConfig {
    theme: Option<String>,
    ui: crate::colors::UiOverrides,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FloatingConfig {
    padding: Option<FloatingPadding>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct StatusBarConfig {
    /// The size of its text, in points. The bar grows with it.
    font_size: Option<f32>,
}

impl StatusBarConfig {
    fn font_size(&self) -> Result<f32, String> {
        let Some(size) = self.font_size else {
            return Ok(crate::picker::config::STATUS_FONT_SIZE);
        };
        if !size.is_finite() || !(6.0..=48.0).contains(&size) {
            return Err("status_bar.font_size must be between 6 and 48".into());
        }
        Ok(size)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct FloatingPadding {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    pub(crate) left: f32,
    pub(crate) right: f32,
}

impl FloatingPadding {
    fn validate(self) -> Result<Self, String> {
        for (name, value) in [
            ("top", self.top),
            ("bottom", self.bottom),
            ("left", self.left),
            ("right", self.right),
        ] {
            if !value.is_finite() || !(0.0..100.0).contains(&value) {
                return Err(format!("floating.padding.{name} must be between 0 and 100"));
            }
        }
        if self.top + self.bottom >= 95.0 || self.left + self.right >= 95.0 {
            return Err("floating.padding must leave at least 5% width and height".into());
        }
        Ok(self)
    }
}

impl AppConfig {
    /// Whether a program in a shell may read the clipboard: in one of this
    /// machine's, and in one of each remote's, by its name.
    fn clipboard_reads(&self) -> (bool, std::collections::BTreeMap<String, bool>) {
        let here = self.terminal.clipboard_read != Some(Access::Deny);
        let remotes = self.remotes.iter().map(|(name, remote)| (name.clone(), remote.clipboard_read == Some(Access::Allow)));
        (here, remotes.collect())
    }

    /// Whether a web pane is shown: one of this machine's daemon, and one
    /// of each remote's, by its name.
    fn web_panes(&self) -> (bool, std::collections::BTreeMap<String, bool>) {
        let here = self.terminal.web_panes != Some(false);
        let remotes = self.remotes.iter().map(|(name, remote)| (name.clone(), remote.web_panes == Some(true)));
        (here, remotes.collect())
    }

    fn parse(source: &str, path: &Path) -> Result<Self, String> {
        let lua = std::rc::Rc::new(Lua::new());
        crate::preview_worker::install_ui_api(&lua).map_err(|e| e.to_string())?;
        let modules = crate::preview_worker::module_path(path);
        crate::preview_worker::set_module_path(&lua, &modules).map_err(|e| e.to_string())?;
        // The preview resolvers run in this pool's Lua states, which run the
        // source again. It starts nothing until a preview is asked for.
        lua.set_app_data(crate::preview_worker::Pool::new(
            crate::preview_worker::ConfigSource(
                source.into(),
                format!("@{}", path.display()),
                modules,
            ),
        ));
        let nterm = lua.create_table().map_err(|error| error.to_string())?;
        crate::terminal::workspace_ui::install_lua_helpers(&lua, &nterm)
            .map_err(|e| e.to_string())?;
        nterm
            .set(
                "json_parse",
                lua.create_function(|lua, source: String| {
                    let value: serde_json::Value =
                        serde_json::from_str(&source).map_err(mlua::Error::external)?;
                    lua.to_value(&value)
                })
                .map_err(|error| error.to_string())?,
            )
            .map_err(|error| error.to_string())?;
        nterm
            .set(
                "json_encode_pretty",
                lua.create_function(|lua, value: mlua::Value| {
                    let json: serde_json::Value = lua.from_value(value)?;
                    serde_json::to_string_pretty(&json).map_err(mlua::Error::external)
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        lua.globals()
            .set("nterm", nterm)
            .map_err(|error| error.to_string())?;
        let name = format!("@{}", path.display());
        let value: mlua::Value = lua
            .load(source)
            .set_name(name)
            .eval()
            .map_err(|error| error.to_string())?;
        if !matches!(value, mlua::Value::Table(_)) {
            return Err("config must return a table".into());
        }
        let mut parsed_keys = None;
        let mut parsed_tables = std::collections::BTreeMap::new();
        let mut parsed_pickers = None;
        let mut parsed_layouts = crate::picker::config::Layouts::default();
        let mut actions = std::collections::BTreeMap::new();
        if let mlua::Value::Table(root) = &value {
            if let Some(keys) = root
                .get::<_, Option<mlua::Table>>("keys")
                .map_err(|e| e.to_string())?
            {
                parsed_keys = Some(keybindings::parse_application_keys(&lua, keys)?);
                root.raw_set("keys", mlua::Value::Nil)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(tables) = root
                .get::<_, Option<mlua::Table>>("key_tables")
                .map_err(|e| format!("key_tables: {e}"))?
            {
                for pair in tables.pairs::<String, mlua::Table>() {
                    let (name, table) = pair.map_err(|e| format!("key_tables: {e}"))?;
                    // Besides its list of keys, a table may name its `far`
                    // modifier.
                    for pair in table.clone().pairs::<mlua::Value, mlua::Value>() {
                        let (field, _) = pair.map_err(|e| format!("key_tables.{name}: {e}"))?;
                        if let mlua::Value::String(field) = field {
                            let field = field.to_str().unwrap_or_default();
                            if field != "far" {
                                return Err(format!("key_tables.{name}: unknown field {field}"));
                            }
                        }
                    }
                    let modifier = |field: &str| -> Result<Option<egui::Modifiers>, String> {
                        table
                            .get::<_, Option<String>>(field)
                            .map_err(|e| format!("key_tables.{name}.{field}: {e}"))?
                            .map(|value| keybindings::parse_table_modifier(&value))
                            .transpose()
                            .map_err(|e| format!("key_tables.{name}.{field}: {e}"))
                    };
                    let far = modifier("far")?;
                    let keys = keybindings::parse_application_keys(&lua, table)
                        .map_err(|e| format!("key_tables.{name}: {e}"))?;
                    parsed_tables.insert(name, crate::picker::config::KeyTable { keys, far });
                }
                root.raw_set("key_tables", mlua::Value::Nil)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(configured) = root
                .get::<_, Option<mlua::Table>>("actions")
                .map_err(|e| e.to_string())?
            {
                for pair in configured.pairs::<String, mlua::Value>() {
                    let (name, definition) = pair.map_err(|e| e.to_string())?;
                    if name.trim().is_empty()
                        || crate::actions::AppAction::from_name(&name).is_some()
                    {
                        return Err(format!("invalid or reserved action name {name:?}"));
                    }
                    let (label, callback) = match definition {
                        mlua::Value::Function(function) => (name.clone(), function),
                        mlua::Value::Table(table) => {
                            for field in table.clone().pairs::<String, mlua::Value>() {
                                let (field, _) = field.map_err(|e| e.to_string())?;
                                if field != "label" && field != "action" {
                                    return Err(format!("actions.{name}: unknown field {field}"));
                                }
                            }
                            (
                                table
                                    .get::<_, Option<String>>("label")
                                    .map_err(|e| e.to_string())?
                                    .unwrap_or(name.clone()),
                                table
                                    .get::<_, mlua::Function>("action")
                                    .map_err(|e| e.to_string())?,
                            )
                        }
                        _ => return Err(format!("actions.{name} must be a function or table")),
                    };
                    if label.trim().is_empty() {
                        return Err(format!("actions.{name}.label must not be empty"));
                    }
                    let key = lua
                        .create_registry_value(callback)
                        .map_err(|e| e.to_string())?;
                    actions.insert(
                        name.clone(),
                        std::rc::Rc::new(crate::actions::LuaAction {
                            label,
                            callback: std::rc::Rc::new(crate::lua_callbacks::Callback {
                                lua: lua.clone(),
                                key,
                                name,
                            }),
                        }),
                    );
                }
                root.raw_set("actions", mlua::Value::Nil)
                    .map_err(|e| e.to_string())?;
            }
            // Before the pickers, which name them.
            if let Some(layouts) = root
                .get::<_, Option<mlua::Value>>("picker_layouts")
                .map_err(|e| e.to_string())?
            {
                let layouts = lua
                    .from_value(layouts)
                    .map_err(|e| format!("picker_layouts: {e}"))
                    .and_then(crate::picker::config::Layouts::new)?;
                lua.set_app_data(layouts.clone());
                parsed_layouts = layouts;
                root.raw_set("picker_layouts", mlua::Value::Nil)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(pickers) = root
                .get::<_, Option<mlua::Table>>("pickers")
                .map_err(|e| e.to_string())?
            {
                let mut definitions = std::collections::BTreeMap::new();
                for pair in pickers.pairs::<String, mlua::Value>() {
                    let (name, value) = pair.map_err(|e| e.to_string())?;
                    let definition = match value {
                        mlua::Value::Table(table) => parse_picker_table(&lua, &name, &table)?,
                        mlua::Value::Function(function) => {
                            let key = lua
                                .create_registry_value(function)
                                .map_err(|e| e.to_string())?;
                            crate::picker::config::Definition::factory(std::rc::Rc::new(
                                PickerFactory {
                                    lua: lua.clone(),
                                    key,
                                    name: name.clone(),
                                    builtin: None,
                                },
                            ))
                        }
                        _ => return Err(format!("pickers.{name} must be a table or function")),
                    };
                    if name.starts_with("builtin.") {
                        return Err("custom picker names cannot start with builtin.".into());
                    }
                    definitions.insert(name, definition);
                }
                parsed_pickers = Some(definitions);
                root.raw_set("pickers", mlua::Value::Nil)
                    .map_err(|e| e.to_string())?;
            }
            if let Some(builtins) = root
                .get::<_, Option<mlua::Table>>("builtin_pickers")
                .map_err(|e| e.to_string())?
            {
                for pair in builtins.clone().pairs::<String, mlua::Value>() {
                    let (name, value) = pair.map_err(|e| e.to_string())?;
                    if name == "line_break" {
                        continue;
                    }
                    if !crate::picker::config::BUILTIN_NAMES.contains(&name.as_str()) {
                        return Err(format!("unknown builtin picker {name:?}"));
                    }
                    let definition = match value {
                        mlua::Value::Table(table) => parse_builtin_table(&lua, &name, &table)?,
                        mlua::Value::Function(function) => {
                            let key = lua
                                .create_registry_value(function)
                                .map_err(|e| e.to_string())?;
                            crate::picker::config::Definition::factory(std::rc::Rc::new(
                                PickerFactory {
                                    lua: lua.clone(),
                                    key,
                                    name: format!("builtin.{name}"),
                                    builtin: Some(name.clone()),
                                },
                            ))
                        }
                        _ => {
                            return Err(format!(
                                "builtin_pickers.{name} must be a table or function"
                            ));
                        }
                    };
                    // TODO(picker-defaults): built-in overrides share the
                    // custom `pickers` map under `builtin.*` keys, which is
                    // why custom names cannot start with `builtin.`, and
                    // Model::compile fills in defaults for whichever slots
                    // are still empty. Keep overrides in their own map and
                    // pass both to Model::compile instead.
                    parsed_pickers
                        .get_or_insert_with(Default::default)
                        .insert(format!("builtin.{name}"), definition);
                    builtins
                        .raw_set(name, mlua::Value::Nil)
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        let parsed_quick_selects = match &value {
            mlua::Value::Table(root) => quick_selects::parse(&lua, root)?,
            _ => Default::default(),
        };
        let mut config: Self = lua.from_value(value).map_err(|error| error.to_string())?;
        config.quick_selects = parsed_quick_selects;
        config.builtin_pickers.validate()?;
        config.workspaces.appearance.validate()?;
        config.picker_defaults.validate()?;
        // `line_break` is laid out apart from the pickers that resolve
        // `picker_defaults`, so it takes the default here.
        let line_break = &mut config.builtin_pickers.line_break;
        line_break.preview_line_numbers = line_break
            .preview_line_numbers
            .or(config.picker_defaults.preview_line_numbers);
        config.keys = crate::picker::config::Keys {
            bindings: parsed_keys.unwrap_or_default(),
            disable_defaults: config.disable_default_keys,
            tables: parsed_tables,
        };
        config.pickers = parsed_pickers;
        config.picker_layouts = parsed_layouts;
        config.actions = actions;
        Ok(config)
    }

    fn ghostty_args(&self) -> Result<Vec<String>, String> {
        let mut args = Vec::new();
        if let Some(family) = &self.font.family {
            validate_text("font.family", family)?;
            // Ghostty font-family is repeatable: clear existing configured
            // families so this setting replaces them instead of appending.
            args.push("--font-family=".into());
            args.push(format!("--font-family={family}"));
        }
        if let Some(size) = self.font.size {
            if !size.is_finite() || size <= 0.0 {
                return Err("font.size must be a finite positive number (points)".into());
            }
            args.push(format!("--font-size={size}"));
        }
        if let Some(limit) = self.terminal.scrollback_limit {
            args.push(format!("--scrollback-limit-bytes={limit}"));
        }
        if let Some(command) = &self.terminal.command {
            // nterm's own: see `session::SpawnSpec`. The library runs nothing.
            validate_text("terminal.command", command)?;
        }
        if let Some(theme) = &self.colors.theme {
            validate_text("colors.theme", theme)?;
            args.push(format!("--theme={theme}"));
        }
        Ok(args)
    }
}

fn validate_text(key: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err(format!("{key} must be a nonempty single-line string"));
    }
    Ok(())
}

fn default_paths() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(target_os = "windows"))]
    let home = std::env::var_os("HOME");
    let mut paths = Vec::new();
    if let Some(home) = home {
        paths.push(PathBuf::from(home).join("nterm.lua"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(directory) = exe.parent() {
            paths.push(directory.join("nterm.lua"));
        }
    }
    paths
}

fn read_config(
    explicit: Option<&Path>,
    defaults: &[PathBuf],
    mut read: impl FnMut(&Path) -> std::io::Result<String>,
) -> Result<Option<(PathBuf, String)>, String> {
    let paths: Vec<&Path> = match explicit {
        Some(path) => vec![path],
        None => defaults.iter().map(PathBuf::as_path).collect(),
    };
    for path in paths {
        match read(path) {
            Ok(source) => return Ok(Some((path.to_owned(), source))),
            Err(error) if explicit.is_none() && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    Ok(None)
}

#[derive(Clone)]
pub(crate) struct ReloadSource {
    path: Option<PathBuf>,
    cli_theme: bool,
    cli_font_family: bool,
    cli_font_size: bool,
}

pub(crate) struct ReloadedConfig {
    pub(crate) theme: Option<String>,
    pub(crate) font_family: Option<String>,
    pub(crate) font_size: Option<f32>,
    pub(crate) bindings: crate::picker::config::Bindings,
    pub(crate) padding: Option<FloatingPadding>,
    pub(crate) colors: crate::colors::ColorOverrides,
}

impl ReloadSource {
    pub(crate) fn reload(&self) -> Result<ReloadedConfig, String> {
        let (path, source) = read_config(self.path.as_deref(), &default_paths(), |path| {
            std::fs::read_to_string(path)
        })?
        .ok_or("No Lua configuration file found")?;
        let load = || {
            let config = AppConfig::parse(&source, &path)?;
            config.ghostty_args()?;
            let (here, remotes) = config.clipboard_reads();
            // From the next request on, as the rest takes effect now.
            crate::session::reload_clipboard_read(here, &remotes);
            let (here, remotes) = config.web_panes();
            crate::session::set_web_panes(here, &remotes);
            Ok(ReloadedConfig {
                font_family: if self.cli_font_family {
                    None
                } else {
                    config.font.family
                },
                font_size: if self.cli_font_size {
                    None
                } else {
                    config.font.size
                },
                theme: if self.cli_theme {
                    None
                } else {
                    config.colors.theme
                },
                bindings: crate::picker::config::Bindings::compile_with_actions(
                    config.pickers,
                    config.keys,
                    config.picker_defaults,
                    config.actions,
                )?
                .with_workspaces(config.workspaces)?
                .with_builtin_pickers(config.builtin_pickers)
                .with_layouts(config.picker_layouts)
                .with_pipe_policy(config.picker_pipe)
                .with_quick_selects(config.quick_selects)?
                .with_cursor_scroll_padding(
                    config
                        .cursor_scroll_padding
                        .unwrap_or(nfm_egui::copy_mode::SCROLL_PADDING_ROWS),
                )
                .with_status_font_size(config.status_bar.font_size()?),
                padding: config
                    .floating
                    .padding
                    .map(FloatingPadding::validate)
                    .transpose()?,
                colors: crate::colors::ColorOverrides {
                    global: config.colors.ui,
                    themes: config.theme_colors,
                },
            })
        };
        load().map_err(|error: String| format!("{}: {error}", path.display()))
    }
}

#[cfg(test)]
fn prepare(
    args: Vec<String>,
    issues: &mut Vec<String>,
) -> Result<
    (
        Vec<String>,
        crate::picker::config::Bindings,
        Option<FloatingPadding>,
        crate::colors::ColorOverrides,
    ),
    String,
> {
    prepare_with_reload(args, issues)
        .map(|(args, bindings, padding, colors, _)| (args, bindings, padding, colors))
}

pub(crate) fn prepare_with_reload(
    args: Vec<String>,
    issues: &mut Vec<String>,
) -> Result<
    (
        Vec<String>,
        crate::picker::config::Bindings,
        Option<FloatingPadding>,
        crate::colors::ColorOverrides,
        ReloadSource,
    ),
    String,
> {
    let mut incoming = args.into_iter();
    let program = incoming.next().unwrap_or_else(|| "nterm".into());
    let mut remaining = Vec::new();
    let mut explicit = None;
    while let Some(arg) = incoming.next() {
        // nterm is not started with a command. Said, not passed on: the
        // terminal library would take `-e` as a command of its own to run.
        if arg == "-e" || arg == "--" {
            return Err(format!(
                "{arg} is not taken: nterm is not started with a command. --command, or terminal.command in the configuration, says what every shell of this machine runs."
            ));
        }
        // Nor on another machine. Said before a name after it is read as
        // anything.
        if arg == "--remote" || arg.starts_with("--remote=") {
            return Err(
                "--remote is not taken: a window is not started on another machine. Each of `remotes` in the configuration has a row in the workspaces picker; Enter on it shows that machine's sessions and folders."
                    .into(),
            );
        }
        // nterm's own, like `--lua-config`: the terminal library is not shown it.
        let session = if arg == "--session" {
            Some(incoming.next().ok_or("--session requires a name")?)
        } else {
            arg.strip_prefix("--session=").map(str::to_owned)
        };
        if let Some(session) = session {
            if !nterm_session::is_session_name(&session) {
                return Err(format!("--session: {}", nterm_session::SESSION_NAME_RULE));
            }
            crate::session::choose(session);
            continue;
        }
        let path = if arg == "--lua-config" {
            Some(incoming.next().ok_or("--lua-config requires a path")?)
        } else {
            arg.strip_prefix("--lua-config=").map(str::to_owned)
        };
        if let Some(path) = path {
            if path.is_empty() {
                return Err("--lua-config requires a path".into());
            }
            explicit = Some(PathBuf::from(path));
        } else {
            remaining.push(arg);
        }
    }
    let mut prepared = vec![
        program,
        "--copy-on-select=none".into(),
        "--right-click-action=copy".into(),
        "--selection-clear-on-typing=false".into(),
    ];
    let mut pickers = crate::picker::config::Bindings::default();
    let mut floating_padding = None;
    let mut ui_colors = crate::colors::ColorOverrides::default();
    let mut reload_path = explicit.clone();
    let mut lua_command: Option<String> = None;
    let loaded = (|| {
        if let Some((path, source)) = read_config(explicit.as_deref(), &default_paths(), |path| {
            std::fs::read_to_string(path)
        })? {
            reload_path = Some(path.clone());
            let (options, bindings, padding, overrides) = AppConfig::parse(&source, &path)
                .and_then(|mut config| {
                    if config.terminal.session_daemon.is_some() {
                        issues.push(
                            "terminal.session_daemon is no longer used: every pane's shell runs in the session daemon. Remove it from the configuration.".into(),
                        );
                    }
                    let web_panes = config.web_panes();
                    let mut remotes = Vec::new();
                    for (name, known) in std::mem::take(&mut config.remotes) {
                        remotes.push(known.named(&name)?);
                    }
                    crate::session::set_remotes(remotes);
                    crate::session::set_web_panes(web_panes.0, &web_panes.1);
                    crate::session::set_clipboard_read(config.terminal.clipboard_read != Some(Access::Deny));
                    lua_command = config.terminal.command.clone();
                    Ok((
                        config.ghostty_args()?,
                        crate::picker::config::Bindings::compile_with_actions(
                            config.pickers,
                            config.keys,
                            config.picker_defaults,
                            config.actions,
                        )?
                        .with_workspaces(config.workspaces)?
                        .with_builtin_pickers(config.builtin_pickers)
                        .with_layouts(config.picker_layouts)
                        .with_pipe_policy(config.picker_pipe)
                        .with_quick_selects(config.quick_selects)?
                        .with_cursor_scroll_padding(
                            config
                                .cursor_scroll_padding
                                .unwrap_or(nfm_egui::copy_mode::SCROLL_PADDING_ROWS),
                        )
                        .with_status_font_size(config.status_bar.font_size()?),
                        config
                            .floating
                            .padding
                            .map(FloatingPadding::validate)
                            .transpose()?,
                        crate::colors::ColorOverrides {
                            global: config.colors.ui,
                            themes: config.theme_colors,
                        },
                    ))
                })
                .map_err(|error| format!("{}: {error}", path.display()))?;
            return Ok(Some((options, bindings, padding, overrides)));
        }
        Ok::<_, String>(None)
    })();
    match loaded {
        Ok(Some((options, bindings, padding, overrides))) => {
            prepared.extend(options);
            pickers = bindings;
            floating_padding = padding;
            ui_colors = overrides;
        }
        Ok(None) => {}
        Err(error) => issues.push(format!("Lua configuration was not loaded. Using defaults for Lua settings.\nFix the configuration and restart the app.\n\n{error}")),
    }

    // Ghostty loads its normal files first, then these arguments. Explicit
    // command-line values come last and override the Lua configuration.
    if prepared.iter().any(|arg| arg.starts_with("--font-family="))
        && remaining
            .iter()
            .any(|arg| arg == "--font-family" || arg.starts_with("--font-family="))
    {
        prepared.push("--font-family=".into());
    }
    let cli_theme = remaining
        .iter()
        .any(|arg| arg == "--theme" || arg.starts_with("--theme="));
    let cli_font_family = remaining
        .iter()
        .any(|arg| arg == "--font-family" || arg.starts_with("--font-family="));
    let cli_font_size = remaining
        .iter()
        .any(|arg| arg == "--font-size" || arg.starts_with("--font-size="));
    let (passed, usual) = commands(remaining);
    prepared.extend(passed);
    let usual = usual.or(lua_command).filter(|command| !command.trim().is_empty());
    crate::session::set_usual_command(usual);
    Ok((
        prepared,
        pickers,
        floating_padding,
        ui_colors,
        ReloadSource {
            path: reload_path,
            cli_theme,
            cli_font_family,
            cli_font_size,
        },
    ))
}

/// nterm's own arguments `args` without `--command`, which the terminal
/// library is not shown; and what every shell is started with, the last
/// `--command`, which is before the Lua `terminal.command`. See
/// `session::SpawnSpec`.
fn commands(args: Vec<String>) -> (Vec<String>, Option<String>) {
    let mut passed = Vec::new();
    let mut usual = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--command" {
            usual = args.next();
        } else if let Some(value) = arg.strip_prefix("--command=") {
            usual = Some(value.to_owned());
        } else {
            passed.push(arg);
        }
    }
    (passed, usual)
}

#[cfg(test)]
mod command_tests {
    use super::commands;

    #[test]
    fn the_commands_nterm_is_started_with_are_read_from_its_arguments() {
        let args = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(commands(Vec::new()), (Vec::new(), None));
        // The last `--command`; the rest is passed on.
        let both = args(&["--command=pwsh.exe", "--font-size=12", "--command", "cmd.exe /k"]);
        assert_eq!(commands(both), (args(&["--font-size=12"]), Some("cmd.exe /k".into())));
    }
}

#[cfg(test)]
fn prepare_args(args: Vec<String>) -> Result<Vec<String>, String> {
    let mut issues = Vec::new();
    let (args, _, _, _) = prepare(args, &mut issues)?;
    match issues.into_iter().next() {
        Some(error) => Err(error),
        None => Ok(args),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn copied_workspace_configuration_keeps_the_default_move_table() {
        let config = AppConfig::parse(
            include_str!("../nterm.workspaces.lua"),
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/nterm.workspaces.lua")),
        )
        .unwrap();
        let bindings = try_compile(config).unwrap();
        let enter = crate::actions::AppAction::EnterKeyTable("move".into());
        assert_eq!(bindings.shortcut_for(&enter).as_deref(), Some("Ctrl+Shift+R"));
        let mut events = vec![egui::Event::Key {
            key: egui::Key::ArrowLeft,
            physical_key: None,
            modifiers: egui::Modifiers::SHIFT,
            pressed: true,
            repeat: false,
        }];
        assert_eq!(
            bindings.consume_table("move", &mut events).action,
            crate::actions::AppAction::from_name("MoveFarLeft")
        );
    }

    #[test]
    fn workspace_configuration_compiles_helpers_and_appearance() {
        let config = parse(include_str!("../workspaces.example.lua")).unwrap();
        assert_eq!(config.workspaces.appearance.inner_gap, 10.0);
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        assert!(
            bindings
                .shortcut_for(&crate::actions::AppAction::Workspace(
                    crate::terminal::workspace_ui::WorkspaceAction::SetTile
                ))
                .is_some()
        );
        assert!(parse("return {workspaces={inner_gap=-1}}").is_err());
        assert!(parse("return {workspaces={inner_gapp=1}}").is_err());
        assert!(parse("return {workspaces={default_layout='sideways'}}").is_err());
        let config =
            parse("return {workspaces={default_layout='horizontal_grid',inner_gap=3}}").unwrap();
        assert_eq!(
            config.workspaces.default_layout,
            crate::terminal::workspace::Layout::HorizontalGrid
        );
        assert_eq!(config.workspaces.appearance.inner_gap, 3.0);
        // Where a new workspace's directory is picked from: the home folder,
        // unless roots are given, with or without a `workspaces` table.
        assert_eq!(config.workspaces.new_roots, [std::path::PathBuf::from("~")]);
        assert_eq!(parse("return {}").unwrap().workspaces.new_roots, [std::path::PathBuf::from("~")]);
        let config =
            parse("return {workspaces={new_roots={'C:/src','G:/src'},inner_gap=3}}").unwrap();
        assert_eq!(
            config.workspaces.new_roots,
            ["C:/src", "G:/src"].map(std::path::PathBuf::from)
        );
        assert_eq!(config.workspaces.appearance.inner_gap, 3.0);
        assert!(parse("return {workspaces={new_roots={''}}}").is_err());
        assert!(parse("return {workspaces={new_roots='C:/src'}}").is_err());
        // How many levels of folders inside the roots: one, unless more is asked for.
        assert_eq!(config.workspaces.new_depth, 1);
        let deep = parse("return {workspaces={new_roots={'C:/src'},new_depth=2}}").unwrap();
        assert_eq!(deep.workspaces.new_depth, 2);
        assert!(parse("return {workspaces={new_depth=0}}").is_err());
        // The pickers its picker has a row for, which have to be pickers.
        let compiled = |source: &str| {
            let config = parse(source).unwrap();
            crate::picker::config::Bindings::compile_with_actions(config.pickers, config.keys, config.picker_defaults, config.actions)
                .unwrap()
                .with_workspaces(config.workspaces)
        };
        let ask = "pickers={Ask={type='Argument',action=function(app) app:return_to_shell() end}}";
        let with = compiled(&format!("return {{{ask},workspaces={{actions={{'Ask'}}}}}}")).unwrap();
        assert_eq!(with.workspace_actions, ["Ask"]);
        let Err(why) = compiled("return {workspaces={actions={'Ask'}}}") else { panic!("no such picker") };
        assert!(why.contains("no picker called Ask"), "{why}");
        assert!(parse("return {workspaces={actions='Ask'}}").is_err());
        // There was once a `startup` function; it is refused like any unknown key.
        assert!(parse("return {startup=function() end}").is_err());
    }
    #[test]
    fn picker_local_keys_parse_validate_and_keep_lua_functions() {
        let mut config = parse("return { builtin_pickers = { lines = { keys = {{key='Enter',mods='CTRL',action=function(app,item) app:close_picker(); app:paste(item.value) end}} } } }").unwrap();
        let keys = config
            .pickers
            .as_mut()
            .unwrap()
            .get_mut("builtin.lines")
            .unwrap()
            .keys_mut()
            .unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(
            keys[0].trigger,
            keybindings::BindingTrigger::Key(egui::Key::Enter)
        );
        assert!(keys[0].mods.ctrl);
        assert_eq!(keys[0].description, "Run picker Lua action");
        let commands = keys[0]
            .action
            .call("line", "line", false, None, None, &Default::default())
            .unwrap();
        assert!(
            matches!(&commands[..], [crate::lua_callbacks::Command::ClosePicker, crate::lua_callbacks::Command::Paste(text)] if text == "line")
        );
        for binding in [
            "{key='Enter',action='Paste'}",
            "{key='UnknownKey',action=function() end}",
            "{key='Enter',mods='TYPO',action=function() end}",
            "{key='Enter',extra=true,action=function() end}",
        ] {
            assert!(parse(&format!("return {{pickers={{x={{keys={{{binding}}}}}}}}}")).is_err());
        }
        assert!(parse("return {pickers={x={keys={{key='Enter',action=function() end},{key='Enter',action=function() end}}}}}").is_err());
        let mut described = parse("return {pickers={x={keys={{key='Enter',description='Paste selected line',action=function() end}}}}}").unwrap();
        assert_eq!(
            described
                .pickers
                .as_mut()
                .unwrap()
                .get_mut("x")
                .unwrap()
                .keys_mut()
                .unwrap()[0]
                .description,
            "Paste selected line"
        );
    }
    #[test]
    fn reload_fonts_respect_cli_options() {
        let directory = std::env::temp_dir().join(format!(
            "ghostty-reload-font-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("nterm.lua");
        std::fs::write(&path, "return {font={family='Consolas', size=19}}").unwrap();
        for (tail, family, size) in [
            (vec![], Some("Consolas"), Some(19.0)),
            (vec!["--font-family=Other"], None, Some(19.0)),
            (vec!["--font-size", "23"], Some("Consolas"), None),
        ] {
            let mut args = vec!["ghostty".into(), format!("--lua-config={}", path.display())];
            args.extend(tail.into_iter().map(str::to_owned));
            let (_, _, _, _, reload) = super::prepare_with_reload(args, &mut Vec::new()).unwrap();
            let loaded = reload.reload().unwrap();
            assert_eq!(loaded.font_family.as_deref(), family);
            assert_eq!(loaded.font_size, size);
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn reload_validates_before_replacing_config_and_keeps_old_callbacks_alive() {
        let directory = std::env::temp_dir().join(format!(
            "ghostty-reload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("nterm.lua");
        std::fs::write(
            &path,
            "return { actions = { Old = function(app) app:paste('old') end } }",
        )
        .unwrap();
        let source = super::ReloadSource {
            path: Some(path.clone()),
            cli_theme: false,
            cli_font_family: false,
            cli_font_size: false,
        };
        let old = source.reload().unwrap();
        std::fs::write(&path, "return { font = { size = -1 } }").unwrap();
        assert!(source.reload().is_err());
        std::fs::write(&path, "return { colors = {theme = 'Gruvbox Dark'}, actions = { New = function(app) app:paste('new') end }, keys = {{key='r', mods='CTRL|SHIFT', action='ReloadConfig'}} }").unwrap();
        let new = source.reload().unwrap();
        assert!(new.bindings.lua_action("Old").is_none());
        assert!(new.bindings.lua_action("New").is_some());
        assert_eq!(new.theme.as_deref(), Some("Gruvbox Dark"));
        assert!(
            matches!(&old.bindings.lua_action("Old").unwrap().callback.call_action(String::new()).unwrap()[0], crate::lua_callbacks::Command::Paste(text) if text == "old")
        );
        let entry = crate::actions::catalog(&new.bindings, false)
            .into_iter()
            .find(|entry| entry.action == crate::actions::AppAction::ReloadConfig)
            .unwrap();
        assert_eq!(entry.label, "Reload configuration");
        assert_eq!(entry.shortcut.as_deref(), Some("Ctrl+Shift+R"));
        assert!(entry.action.is_global());
        std::fs::remove_file(&path).unwrap();
        assert!(source.reload().is_err());
        std::fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn theme_overrides_parse_and_validate_like_global_colors() {
        let config = parse(
            r##"return {
            colors = { ui = { warning = '#abcdef' } },
            theme_colors = { ['Gruvbox Dark'] = { accent = '#fabd2f' } }
        }"##,
        )
        .unwrap();
        let palette =
            config.theme_colors["Gruvbox Dark"].apply(crate::colors::UiPalette::default());
        assert_eq!(crate::colors::rgb(palette.accent), 0xfabd2f);
        assert!(
            parse(r##"return { theme_colors = { ['Gruvbox Dark'] = { accent = '#bad' } } }"##)
                .is_err()
        );
        assert!(
            parse(r##"return { theme_colors = { ['Gruvbox Dark'] = { unknown = '#fabd2f' } } }"##)
                .is_err()
        );
    }

    #[test]
    fn lua_ui_overrides_parse_and_invalid_colors_report_config_issue() {
        let config = parse(r##"return { colors = { theme = 'Gruvbox Dark', ui = { accent = '#123456', warning = 'abcdef' } } }"##).unwrap();
        let palette = config.colors.ui.apply(crate::colors::UiPalette::default());
        assert_eq!(crate::colors::rgb(palette.accent), 0x123456);
        assert_eq!(crate::colors::rgb(palette.warning), 0xabcdef);
        assert!(
            config
                .ghostty_args()
                .unwrap()
                .contains(&"--theme=Gruvbox Dark".to_owned())
        );
        assert!(parse(r##"return { colors = { ui = { accent = '#bad' } } }"##).is_err());
    }
    #[test]
    fn invalid_lua_config_starts_with_defaults_and_keeps_diagnostic() {
        let path =
            std::env::temp_dir().join(format!("ghostty-feedback-{}.lua", std::process::id()));
        for source in [
            "return {\nfont = { size =",
            "return { font = { size = 'large' } }",
            "return { colors = { ui = { accent = '#invalid' } } }",
        ] {
            std::fs::write(&path, source).unwrap();
            let mut issues = Vec::new();
            let result = super::prepare(
                vec!["ghostty".into(), format!("--lua-config={}", path.display())],
                &mut issues,
            );
            let (args, _, padding, overrides) = result.unwrap();
            assert_eq!(issues.len(), 1);
            assert!(issues[0].contains(&path.display().to_string()));
            assert!(!args.iter().any(|arg| arg.starts_with("--font-size=")));
            assert!(padding.is_none());
            assert!(overrides.global.accent.is_none());
            assert!(overrides.themes.is_empty());
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn session_daemon_is_reported_as_no_longer_used_and_the_rest_still_loads() {
        let path = std::env::temp_dir().join(format!("nterm-session-daemon-{}.lua", std::process::id()));
        for value in ["true", "false"] {
            let source = format!("return {{ terminal = {{ session_daemon = {value} }}, font = {{ size = 18 }} }}");
            std::fs::write(&path, source).unwrap();
            let mut issues = Vec::new();
            let (args, ..) = super::prepare(
                vec!["ghostty".into(), format!("--lua-config={}", path.display())],
                &mut issues,
            )
            .unwrap();
            assert_eq!(issues.len(), 1, "{issues:?}");
            assert!(issues[0].contains("terminal.session_daemon is no longer used"), "{issues:?}");
            assert!(args.iter().any(|arg| arg == "--font-size=18"), "{args:?}");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn clipboard_read_is_allow_or_deny() {
        let read = |value: &str| parse(&format!("return {{ terminal = {{ clipboard_read = {value} }} }}"));
        assert_eq!(read("'allow'").unwrap().terminal.clipboard_read, Some(Access::Allow));
        assert_eq!(read("'deny'").unwrap().terminal.clipboard_read, Some(Access::Deny));
        assert_eq!(parse("return {}").unwrap().terminal.clipboard_read, None);

        // What a reload applies: here unless denied, a remote only if allowed.
        let reads = |source: &str| parse(source).unwrap().clipboard_reads();
        assert_eq!(reads("return {}"), (true, Default::default()));
        let (here, remotes) = reads(
            "return { terminal = { clipboard_read = 'deny' }, remotes = { a = { clipboard_read = 'allow' }, b = {}, c = { clipboard_read = 'deny' } } }",
        );
        assert!(!here);
        assert_eq!(remotes, [("a".into(), true), ("b".into(), false), ("c".into(), false)].into());
        // Refused saying what it may be.
        for bad in ["'Allow'", "'ask'", "true", "1"] {
            let error = read(bad).err().unwrap_or_else(|| panic!("{bad} was taken"));
            assert!(error.contains(r#"clipboard_read to be "allow" or "deny""#), "{bad}: {error}");
        }
    }

    #[test]
    fn web_panes_are_shown_here_and_not_of_a_remote_unless_said() {
        let shown = |source: &str| parse(source).unwrap().web_panes();
        assert_eq!(shown("return {}"), (true, Default::default()));
        let (here, remotes) =
            shown("return { terminal = { web_panes = false }, remotes = { a = { web_panes = true }, b = {}, c = { web_panes = false } } }");
        assert!(!here);
        assert_eq!(remotes, [("a".into(), true), ("b".into(), false), ("c".into(), false)].into());
        assert!(parse("return { terminal = { web_panes = 'allow' } }").is_err());
    }

    #[test]
    fn missing_explicit_config_preserves_cli_and_reports_issue() {
        let path = std::env::temp_dir().join(format!("ghostty-missing-{}.lua", std::process::id()));
        let mut issues = Vec::new();
        let (args, _, padding, _) = super::prepare(
            vec![
                "ghostty".into(),
                format!("--lua-config={}", path.display()),
                "--font-size=18".into(),
            ],
            &mut issues,
        )
        .unwrap();
        assert_eq!(issues.len(), 1);
        assert!(issues[0].contains(&path.display().to_string()));
        assert!(issues[0].contains("Using defaults"));
        assert!(padding.is_none());
        // The library is shown the rest.
        assert!(args.ends_with(&["--font-size=18".into()]));
    }

    #[test]
    fn named_lua_actions_bind_and_appear_in_palette() {
        let config = parse(
            r#"return {
            actions = { Save = { label = 'Save selection', action = function(app)
                app:show_toast('Saved', app:get_selection_text(), 1500)
            end }, Unbound = function(app) app:show_toast('Hello', 'world') end },
            keys = {{key='s', mods='CTRL|SHIFT', action='Save'}}
        }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let catalog = crate::actions::catalog(&bindings, false);
        assert!(catalog.iter().any(|entry| entry.id == "action.Save"
            && entry.label == "Save selection"
            && entry.shortcut.as_deref() == Some("Ctrl+Shift+S")));
        assert!(
            catalog
                .iter()
                .any(|entry| entry.id == "action.Unbound" && entry.shortcut.is_none())
        );
        let commands = bindings
            .lua_action("Save")
            .unwrap()
            .callback
            .call_action("selected text".into())
            .unwrap();
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::ShowToast { title, message, duration_ms: 1500 } if title == "Saved" && message == "selected text")
        );
        assert_eq!(commands.len(), 1);
        for source in [
            "return {actions={NewWindow=function() end}}",
            "return {actions={bad={label='', action=function() end}}}",
            "return {actions={bad={action=function() end, typo=true}}}",
            "return {actions={bad='not a function'}}",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn save_snippet_preserves_json_and_reports_success_and_errors() {
        let directory = std::env::temp_dir().join(format!(
            "ghostty-snippet-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("snippets.json");
        std::fs::write(
            &path,
            r#"{"snippets":[{"input":"old","extra":42}],"metadata":{"keep":true},"empty":[]}"#,
        )
        .unwrap();
        let sample = include_str!("../nterm.lua");
        let begin = sample.find("local snippets_path = ").unwrap();
        let end = begin + sample[begin..].find('\n').unwrap();
        let source = format!(
            "{}local snippets_path = {}{}",
            &sample[..begin],
            serde_json::to_string(&path.to_string_lossy()).unwrap(),
            &sample[end..]
        );
        let config = parse(&source).unwrap();
        let callback = &config.actions["SaveSnippet"].callback;
        let commands = callback
            .call_action("echo café\nsecond line".into())
            .unwrap();
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::ShowToast { title, .. } if title == "Snippet saved")
        );
        assert_eq!(commands.len(), 1);
        let bytes = std::fs::read(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["snippets"][0]["extra"], 42);
        assert_eq!(saved["snippets"][1]["input"], "echo café\nsecond line");
        assert_eq!(saved["metadata"]["keep"], true);
        assert_eq!(saved["empty"], serde_json::json!([]));
        let commands = callback.call_action(String::new()).unwrap();
        assert_eq!(commands.len(), 1);
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::ShowToast { title, message, .. } if title == "Save snippet" && message == "Select some text first.")
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::write(&path, "invalid JSON").unwrap();
        let commands = callback.call_action("keep selection".into()).unwrap();
        assert_eq!(commands.len(), 1);
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::ShowToast { message, .. } if message.contains("Unable to parse"))
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "invalid JSON");
        // A file that is not there is made, with the one snippet.
        std::fs::remove_file(&path).unwrap();
        let commands = callback.call_action("first one".into()).unwrap();
        assert!(
            matches!(&commands[..], [crate::lua_callbacks::Command::ShowToast { title, .. }] if title == "Snippet saved"),
            "{commands:?}"
        );
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, serde_json::json!({ "snippets": [{ "input": "first one" }] }));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&directory).unwrap();

        // A folder that is not there is not made: that is said.
        let commands = callback.call_action("keep selection".into()).unwrap();
        assert!(
            matches!(&commands[..], [crate::lua_callbacks::Command::ShowToast { message, .. }] if message.contains("Unable to write")),
            "{commands:?}"
        );
        assert!(!directory.exists());
    }

    #[test]
    fn bundled_snippets_module_lists_the_file_and_types_one_for_the_word() {
        let directory = std::env::temp_dir().join(format!("nterm-snippets-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("snippets.json");
        std::fs::write(
            &path,
            r#"{"snippets":[{"input":"git status"},{"name":"no input"},"odd",{"input":"cargo test -p nterm"}]}"#,
        )
        .unwrap();
        let config = parse(&format!(
            r#"
            local snippets = require('nterm.snippets')
            local path = {path}
            -- Only what has text to type is a snippet.
            local inputs = assert(snippets.inputs(path))
            assert(#inputs == 2 and inputs[1] == 'git status' and inputs[2] == 'cargo test -p nterm')
            -- A file not there holds none.
            assert(#assert(snippets.inputs(path .. '.missing')) == 0)
            assert(not pcall(snippets.picker), 'the picker needs path')
            assert(not pcall(snippets.save, {{}}), 'save needs path')
            -- A snippet of lines: one row, and the preview has the lines.
            assert(snippets.row('a {{\r\n  b\n}}') == 'a {{ \u{{21B5}}   b \u{{21B5}} }}')
            local shown = snippets.preview().resolve({{ value = 'a {{\r\n  b\r}}' }})
            assert(shown.type == 'Text' and shown.text == 'a {{\n  b\n}}' and shown.syntax == 'PowerShell')
            return {{ pickers = {{
              Snippets = snippets.picker {{ path = path }},
              Elsewhere = snippets.picker {{ path = path, position = 'Center' }},
            }} }}
            "#,
            path = serde_json::to_string(&path.to_string_lossy()).unwrap()
        ))
        .unwrap();
        let bindings = compile(config);
        let options = bindings
            .named("Snippets")
            .unwrap()
            .resolve(&PickerContext {
                line_before_cursor: "PS C:\\src> cargo te".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(options.params["query"], "te");
        let crate::picker::config::Source::Items(items) = &options.source else { panic!("not items") };
        let provider = items.provider.clone().unwrap();
        let listed: Vec<_> = provider.read().unwrap().into_iter().map(|item| item.value).collect();
        assert_eq!(listed, ["git status", "cargo test -p nterm"]);
        // Read each time it opens: a snippet saved since is there.
        std::fs::write(&path, r#"{"snippets":[{"input":"new"}]}"#).unwrap();
        assert_eq!(provider.read().unwrap()[0].value, "new");
        // Lines are one row; what is typed is the snippet as it was saved.
        std::fs::write(&path, r#"{"snippets":[{"input":"Get-Command {\r\n $_\n}"}]}"#).unwrap();
        let lines = provider.read().unwrap().remove(0);
        assert_eq!(lines.text, "Get-Command { \u{21B5}  $_ \u{21B5} }");
        assert_eq!(lines.value, "Get-Command {\r\n $_\n}");
        // The preview is there, and hidden until it is asked for.
        assert!(options.preview.is_some());
        assert!(!options.preview_visible);
        // Enter types the snippet in place of the word.
        let commands = options
            .callback
            .unwrap()
            .call("cargo test -p nterm", "cargo test -p nterm", false, None, None, &Default::default())
            .unwrap();
        assert!(
            matches!(&commands[..], [crate::lua_callbacks::Command::ReplacePrompt { text, before: 2, after: 0 }] if text == "cargo test -p nterm"),
            "{commands:?}"
        );
        // A file that cannot be parsed is said when the picker reads it.
        std::fs::write(&path, "not json").unwrap();
        let error = provider.read().unwrap_err();
        assert!(error.to_string().contains("Unable to parse"), "{error}");
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(bindings.named("Elsewhere").is_some());
    }

    #[test]
    fn command_picker_exit_codes_are_configurable_and_validated() {
        let config = parse("return { pickers = { command = { type = 'Command', args = {'cmd.exe'}, success_exit_codes = {0, 1} } } }").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        let options = bindings
            .named("command")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert!(
            matches!(options.source, crate::picker::config::Source::Command(command) if command.success_exit_codes == Some(vec![0, 1]))
        );
        let config = parse("return { pickers = { command = { type = 'Command', args = {'cmd.exe'}, success_exit_codes = {-1} } } }").unwrap();
        assert!(
            crate::picker::config::Bindings::compile_with_defaults(
                config.pickers,
                config.keys,
                config.picker_defaults
            )
            .is_err()
        );
    }

    #[test]
    fn error_log_is_a_named_picker_with_cursor_position() {
        let config = parse("return { pickers = { errors = { type = 'ErrorLog', position = 'Cursor' } }, keys = { { key = 'h', mods = 'CTRL|SHIFT', picker = 'errors' } } }").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        let options = bindings
            .named("errors")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert!(matches!(
            options.source,
            crate::picker::config::Source::ErrorLog
        ));
        assert_eq!(options.position, crate::picker::config::Position::Cursor);
        assert!(
            parse(
                "return { pickers = { errors = { type = 'ErrorLog', action = function() end } } }"
            )
            .is_err()
        );
    }

    #[test]
    fn themes_is_a_named_picker_with_cursor_position() {
        let config = parse("return { pickers = { themes = { type = 'Themes', position = 'Cursor', initial_query = 'Rose Pine' } }, keys = { { key = 't', mods = 'CTRL|SHIFT', picker = 'themes' } } }").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        let options = bindings
            .named("themes")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert!(matches!(
            options.source,
            crate::picker::config::Source::Themes
        ));
        assert_eq!(options.position, crate::picker::config::Position::Cursor);
        assert_eq!(
            options.params.get("query").map(String::as_str),
            Some("Rose Pine")
        );
        assert!(
            parse("return { pickers = { themes = { type = 'Themes', action = function() end } } }")
                .is_err()
        );
    }

    #[test]
    fn text_preview_wrap_lua_options_validate() {
        for (field, expected) in [
            ("", false),
            (", wrap = false", false),
            (", wrap = true", true),
        ] {
            let config = parse(&"return {pickers={test={type='Items', items={{text='example', value='example'}}, preview={type='Text', text='long line'WRAP}}}}".replace("WRAP", field)).unwrap();
            let bindings = crate::picker::config::Bindings::compile_with_defaults(
                config.pickers,
                config.keys,
                config.picker_defaults,
            )
            .unwrap();
            let options = bindings
                .named("test")
                .unwrap()
                .resolve(&Default::default())
                .unwrap();
            assert!(
                matches!(options.preview, Some(crate::picker::config::Preview::Text { wrap, .. }) if wrap == expected)
            );
        }
        assert!(parse("return {pickers={test={type='Items', items={{text='example', value='example'}}, preview={type='Text', text='line', wrap='true'}}}}").is_err());
    }

    #[test]
    fn full_pane_lua_named_and_factory_pickers_accept_result_rows() {
        let config = parse("return {pickers={fixed={type='Items', items={{text='item',value='value'}}, position='FullPane', result_rows=5, preview={type='Text',text='preview',wrap=true}}, dynamic=function() return {type='Items',items={{text='item',value='value'}},position='FullPane',result_rows=9} end}}").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        for (name, rows) in [("fixed", 5), ("dynamic", 9)] {
            let options = bindings
                .named(name)
                .unwrap()
                .resolve(&Default::default())
                .unwrap();
            assert_eq!(options.position, crate::picker::config::Position::FullPane);
            assert_eq!(options.result_rows, rows);
        }
    }

    #[test]
    fn a_position_names_a_layout_which_says_where_a_picker_goes_and_how_big_it_is() {
        use crate::picker::config::{Fill, Layout, Padding, Position, PreviewRows};
        let config = parse(
            "local items = {{text='item',value='value'}}
            return {
              picker_layouts = {
                lsp_full = { position='Center', padding={top=5, bottom=5, left=4}, result_rows=10, preview_rows='Fill' },
                tight = { padding=1, preview_rows=20 },
              },
              pickers = {
                fixed = {type='Items', items=items, position='lsp_full', result_rows=3},
                dynamic = function() return {type='Items', items=items, position='tight', result_rows=3} end,
                plain = {type='Items', items=items, position='Top'},
                far = {type='Daemon', picker='Places', position='lsp_full'},
              },
              builtin_pickers = { lines = { position='tight' } },
            }",
        )
        .unwrap();
        let layouts = config.picker_layouts.clone();
        let bindings = compile(config).with_layouts(layouts);
        let options = |name: &str| bindings.named(name).unwrap().resolve(&Default::default()).unwrap();
        let full = Layout {
            position: Some(Position::Center),
            padding: Some(Padding { top: 5, bottom: 5, left: 4, right: 0 }),
            result_rows: Some(10),
            preview_rows: Some(PreviewRows::Fill(Fill::Fill)),
        };
        let tight = Layout {
            padding: Some(Padding { top: 1, bottom: 1, left: 1, right: 1 }),
            preview_rows: Some(PreviewRows::Rows(20)),
            ..Default::default()
        };
        assert_eq!((bindings.layouts.named("lsp_full"), bindings.layouts.named("tight")), (Some(full), Some(tight)));
        // What the layout says is the layout's; the rest is the picker's.
        let fixed = options("fixed");
        assert_eq!((fixed.position, fixed.result_rows, fixed.layout), (Position::Center, 10, Some(full)));
        let dynamic = options("dynamic");
        assert_eq!((dynamic.position, dynamic.result_rows, dynamic.layout), (Position::Bottom, 3, Some(tight)));
        let plain = options("plain");
        assert_eq!((plain.position, plain.layout), (Position::Top, None));
        assert_eq!(options("far").layout, Some(full));
        assert_eq!(options("builtin.lines").layout, Some(tight));

        // A name there is no layout of, where it is read and where a
        // function gives it.
        let unknown = parse("return {pickers={x={type='Items', items={{text='a',value='a'}}, position='nowhere'}}}").unwrap();
        assert!(try_compile(unknown).err().unwrap().contains("picker_layouts has none of that name"));
        let late = parse("return {pickers={x=function() return {type='Items', items={{text='a',value='a'}}, position='nowhere'} end}}").unwrap();
        let late = compile(late).named("x").unwrap().resolve(&Default::default());
        assert!(late.err().unwrap().contains("picker_layouts has none of that name"));
        for bad in [
            "picker_layouts = { Center = {} }",
            "picker_layouts = { cursor = {} }",
            "picker_layouts = { x = { result_rows = 0 } }",
            "picker_layouts = { x = { preview_rows = 257 } }",
            "picker_layouts = { x = { preview_rows = 'Most' } }",
            "picker_layouts = { x = { padding = { above = 1 } } }",
            "picker_layouts = { x = { padding = -1 } }",
            "picker_layouts = { x = { position = 'tight' } }",
            "picker_layouts = { x = { width = 80 } }",
        ] {
            assert!(parse(&format!("return {{ {bad} }}")).is_err(), "{bad} was taken");
        }
    }

    #[test]
    fn palette_is_a_named_picker_and_defers_picker_factories() {
        let config = parse("return { pickers = { commands = { type = 'CommandPalette', position = 'Center', preview_visible = false }, dynamic = function() error('factory must not run during catalog enumeration') end }, keys = { { key = 'k', mods = 'CTRL|SHIFT', picker = 'commands' } } }").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        let options = bindings
            .named("commands")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert!(matches!(
            options.source,
            crate::picker::config::Source::CommandPalette(_)
        ));
        assert_eq!(options.position, crate::picker::config::Position::Center);
        assert!(!options.preview_visible);
        let entries = crate::actions::catalog(&bindings, false);
        assert!(
            entries.iter().any(
                |entry| entry.action == crate::actions::AppAction::OpenPicker("dynamic".into())
            )
        );
        assert!(!entries.iter().any(|entry| entry.id == "picker.commands"));
        assert!(parse("return { command_palette = { key = 'k' } }").is_err());
    }
    #[test]
    fn picker_callbacks_survive_config_parsing() {
        let config = parse("return { pickers = { files = { type = 'FileSystem', action = function(app, item) app:paste(item.path) end } } }").unwrap();
        let callback = config.pickers.as_ref().unwrap()["files"]
            .callback()
            .unwrap();
        assert!(
            matches!(&callback.call("file.txt", "file.txt", true, None, None, &Default::default()).unwrap()[0], crate::lua_callbacks::Command::Paste(text) if text == "file.txt")
        );
        assert!(parse("return { pickers = { files = { action = 'invalid' } } }").is_err());
    }

    #[test]
    fn sample_completion_callback_sends_edit_sequence_then_pastes_value() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let callback = config.pickers.as_ref().unwrap()["PowerShellCompletion"]
            .callback()
            .unwrap();
        let params = std::collections::BTreeMap::from([
            ("replaceBefore".into(), "2".into()),
            ("replaceAfter".into(), "1".into()),
        ]);
        let commands = callback
            .call("shown", "inserted", false, None, None, &params)
            .unwrap();
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::SendText(text) if text == "\x08\x08\x1b[3~")
        );
        assert!(
            matches!(&commands[1], crate::lua_callbacks::Command::Paste(text) if text == "inserted")
        );
    }

    #[test]
    fn sample_codex_picker_uses_terminal_context_and_replaces_unicode_input() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let entry = bindings.named("CodexSuggestions").unwrap();
        let options = entry
            .resolve(&PickerContext {
                line: "PS # echo café trailing".into(),
                line_before_cursor: "PS # echo café".into(),
                recent_lines: vec!["previous command".into(), "previous output".into()],
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            options.sort,
            crate::picker::config::Sort::SourceOrder
        ));
        assert!(!options.preview_visible);
        let crate::picker::config::Source::Command(command) = options.source else {
            panic!("expected command");
        };
        assert_eq!(&command.args[..2], &["codex", "exec"]);
        let prompt = command.args.last().unwrap();
        assert!(prompt.contains("PS # echo café"));
        assert!(!prompt.contains("trailing"));
        assert!(prompt.contains("previous command\nprevious output"));
        let actions = options
            .callback
            .unwrap()
            .call(
                "echo done",
                "echo done",
                false,
                None,
                None,
                &Default::default(),
            )
            .unwrap();
        assert!(
            matches!(&actions[..], [crate::lua_callbacks::Command::ReturnToShell, crate::lua_callbacks::Command::ReplacePrompt { text, before: 10, after: 0 }] if text == "echo done")
        );
        assert!(
            entry
                .resolve(&PickerContext {
                    line_before_cursor: "PS > echo".into(),
                    recent_lines: vec!["output".into()],
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            entry
                .resolve(&PickerContext {
                    line_before_cursor: "PS # echo".into(),
                    ..Default::default()
                })
                .is_err()
        );
    }

    #[test]
    fn sample_ripgrep_callback_replaces_prompt_and_opens_match() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let callback = config.pickers.as_ref().unwrap()["Ripgrep"]
            .callback()
            .unwrap();
        let params = std::collections::BTreeMap::from([
            ("cursor".into(), "2".into()),
            ("length".into(), "4".into()),
        ]);
        let commands = callback
            .call(
                "C:\\it's here.txt:42:3:text",
                "C:\\it's here.txt:42:3:text",
                false,
                None,
                None,
                &params,
            )
            .unwrap();
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::SendText(text) if text == "\x08\x08\x1b[3~\x1b[3~")
        );
        assert!(
            matches!(&commands[1], crate::lua_callbacks::Command::SendText(text) if text == "nvim +42 'C:\\it''s here.txt'\r")
        );
    }
    #[test]
    fn sample_grep_asks_for_text_and_pushes_ripgrep_with_it() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let callback = config.pickers.as_ref().unwrap()["Grep"]
            .callback()
            .unwrap()
            .clone();
        let run = |text: &str| {
            callback
                .call(text, text, false, None, None, &Default::default())
                .unwrap()
        };
        let commands = run("fn main");
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::PushPicker { name, params } if name == "Ripgrep" && params["pattern"] == "fn main")
        );
        assert!(run("").is_empty());

        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        // It opens a prompt, not a picker.
        let Ok(crate::picker::config::PageOptions::Prompt(options)) = bindings
            .named("Grep")
            .unwrap()
            .open(&PickerContext::default())
        else {
            panic!("an Argument opens a prompt");
        };
        assert_eq!(options.prompt.as_deref(), Some("Grep:"));
        assert_eq!(
            options.placeholder.as_deref(),
            Some("<text>  Search the working directory")
        );
    }

    #[test]
    fn a_factory_is_given_the_line_under_the_copy_cursor() {
        let config = parse(
            "return { pickers = { Grep = function(context)
                local before = context.copy_line_before_cursor
                local after = context.copy_line:sub(#before + 1)
                local word = (before:match('(%S*)$') or '') .. (after:match('^(%S*)') or '')
                return { type = 'Argument', prompt = 'Grep:', initial_query = word,
                         action = function() end }
            end } }",
        )
        .unwrap();
        let bindings = try_compile(config).unwrap();
        let open = |line: &str, before: &str| {
            let context = PickerContext {
                copy_line: line.into(),
                copy_line_before_cursor: before.into(),
                ..Default::default()
            };
            match bindings.named("Grep").unwrap().open(&context) {
                Ok(crate::picker::config::PageOptions::Prompt(options)) => {
                    options.params.get("query").cloned()
                }
                _ => panic!("an Argument opens a prompt"),
            }
        };
        // The cursor is on the `é` of the second word.
        assert_eq!(
            open("see src/café.rs:12 here", "see src/caf").as_deref(),
            Some("src/café.rs:12")
        );
        // Outside copy mode both are empty, and so is the word.
        assert_eq!(open("", "").as_deref(), Some(""));
    }

    #[test]
    fn an_output_definition_opens_an_output_page_with_the_request_as_parameters() {
        let compile = |source: &str| {
            let config = parse(source).unwrap();
            crate::picker::config::Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )
        };
        let bindings = compile(
            "return { pickers = { Ping = { type = 'Output', args = { 'ping', '{host}' }, rows = 12, position = 'Center' } } }",
        )
        .unwrap();
        let options = bindings
            .named("Ping")
            .unwrap()
            .open(&PickerContext::default())
            .and_then(|options| options.with_request([("host".into(), "example".into())].into()));
        let Ok(crate::picker::config::PageOptions::Output(options)) = options else {
            panic!("an Output opens an output page");
        };
        assert_eq!(options.args, ["ping", "{host}"]);
        assert_eq!(options.rows, 12);
        assert_eq!(options.position, crate::picker::config::Position::Center);
        assert_eq!(options.params["host"], "example");
        assert!(options.line.is_none());
        assert_eq!(options.format, nfm_output::Format::Text);
        let bindings = compile(
            "return { pickers = { Notes = { type = 'Output', args = { 'cat', 'notes.md' }, format = 'Markdown' } } }",
        )
        .unwrap();
        let Ok(crate::picker::config::PageOptions::Output(notes)) =
            bindings.named("Notes").unwrap().open(&PickerContext::default())
        else {
            panic!("an Output opens an output page");
        };
        assert_eq!(notes.format, nfm_output::Format::Markdown);
        // A `line` function is the definition's, and only an Output has one.
        let bindings = compile(
            "return { pickers = { Ping = { type = 'Output', args = { 'ping' }, line = function(line) return line .. '!' end } } }",
        )
        .unwrap();
        let Ok(crate::picker::config::PageOptions::Output(with_line)) =
            bindings.named("Ping").unwrap().open(&PickerContext::default())
        else {
            panic!("an Output opens an output page");
        };
        assert_eq!(
            with_line.line.unwrap().text("pong").unwrap().as_deref(),
            Some("pong!")
        );
        assert!(
            parse("return { pickers = { X = { type = 'Items', items = {}, line = function() end } } }")
                .is_err_and(|error| error.contains("line requires type Output"))
        );
        assert!(
            parse("return { pickers = { X = { type = 'Output', args = { 'ping' }, line = 'x' } } }")
                .is_err_and(|error| error.contains("line must be a function"))
        );
        // It is opened by another page with what to run on, not from the palette.
        assert!(bindings.palette_entries().all(|(name, _, _)| name != "Ping"));

        for (source, error) in [
            ("{ type = 'Output', args = { '{program}' } }", "requires an executable"),
            ("{ type = 'Output', args = { 'ping' }, rows = 0 }", "rows must be"),
            (
                "{ type = 'Output', args = { 'ping' }, format = 'Html' }",
                "format must be Text or Markdown",
            ),
        ] {
            let result = compile(&format!("return {{ pickers = {{ Ping = {source} }} }}"));
            assert!(
                result.as_ref().is_err_and(|message| message.contains(error)),
                "{source}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn an_argument_picker_requires_an_action() {
        let compile = |source: &str| {
            let config = parse(source).unwrap();
            crate::picker::config::Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )
            .map(|_| ())
        };
        assert!(
            compile("return {pickers={x={type='Argument', action=function() end}}}").is_ok()
        );
        let error = compile("return {pickers={x={type='Argument'}}}").unwrap_err();
        assert!(error.contains("Argument requires an action"), "{error}");
        // A picker the session daemon runs is named, with or without an
        // action for the row chosen.
        assert!(compile("return {pickers={x={type='Daemon', picker='Ripgrep'}}}").is_ok());
        assert!(
            compile("return {pickers={x={type='Daemon', picker='files', position='Cursor', action=function() end}}}")
                .is_ok()
        );
        let error = compile("return {pickers={x={type='Daemon', picker=' '}}}").unwrap_err();
        assert!(error.contains("must name a picker of the session daemon"), "{error}");
        assert!(
            compile("return {pickers={x={type='Argument', prompt='a\\nb', action=function() end}}}")
                .is_err()
        );
    }

    use super::*;

    fn parse(source: &str) -> Result<AppConfig, String> {
        AppConfig::parse(source, Path::new("test-config.lua"))
    }

    fn try_compile(config: AppConfig) -> Result<crate::picker::config::Bindings, String> {
        crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
    }

    /// The action key `key` with `mods` runs in table `name`, if any.
    fn table_action(
        bindings: &crate::picker::config::Bindings,
        name: &str,
        key: egui::Key,
        mods: egui::Modifiers,
    ) -> Option<String> {
        let mut events = vec![egui::Event::Key {
            key,
            physical_key: Some(key),
            modifiers: mods,
            pressed: true,
            repeat: false,
        }];
        let action = bindings.consume_table(name, &mut events).action?;
        Some(match action {
            crate::actions::AppAction::Workspace(action) => action.name().into_owned(),
            other => format!("{other:?}"),
        })
    }

    #[test]
    fn default_move_table_merges_with_configured_tables() {
        use egui::{Key, Modifiers};
        let (none, shift) = (Modifiers::NONE, Modifiers::SHIFT);
        let action = |b: &_, key, mods| table_action(b, "move", key, mods);
        // With no config, Ctrl+Shift+R enters the built-in move table.
        let defaults = try_compile(parse("return {}").unwrap()).unwrap();
        assert_eq!(defaults.key_table_names().collect::<Vec<_>>(), ["move"]);
        let enter = |name: &str| crate::actions::AppAction::EnterKeyTable(name.into());
        assert_eq!(defaults.shortcut_for(&enter("move")).as_deref(), Some("Ctrl+Shift+R"));
        let alt = Modifiers::ALT;
        for (key, mods, expected) in [
            (Key::H, none, "MoveLeft"),
            (Key::L, shift, "MoveFarRight"),
            (Key::ArrowDown, none, "MoveDown"),
            (Key::ArrowUp, shift, "MoveFarUp"),
            (Key::K, alt, "FocusUp"),
            (Key::Enter, none, "ExitKeyTable"),
        ] {
            assert_eq!(action(&defaults, key, mods).as_deref(), Some(expected));
        }
        assert!(defaults.key_table_moves("move"));
        // A configured table of the same name adds keys, replaces the
        // defaults it shares a key with, and `None` removes a default.
        let merged = try_compile(
            parse(
                "return {key_tables={move={
                    {key='w', action='MoveUp'},
                    {key='h', action='MoveRight'},
                    {key='j', action='None'},
                }}}",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(action(&merged, Key::W, none).as_deref(), Some("MoveUp"));
        assert_eq!(action(&merged, Key::H, none).as_deref(), Some("MoveRight"));
        assert_eq!(action(&merged, Key::J, none), None);
        assert_eq!(action(&merged, Key::K, none).as_deref(), Some("MoveUp"));
        // The far modifier follows the key's own action, rebound or not.
        assert_eq!(action(&merged, Key::H, shift).as_deref(), Some("MoveFarRight"));
        // A table can set its far modifier; unset keeps the built-in
        // table's, and NONE turns it off.
        let ctrl = Modifiers::CTRL;
        let rebound = try_compile(parse("return {key_tables={move={far='CTRL|SHIFT'}}}").unwrap()).unwrap();
        assert_eq!(action(&rebound, Key::H, ctrl | shift).as_deref(), Some("MoveFarLeft"));
        assert_eq!(action(&rebound, Key::H, ctrl), None);
        assert_eq!(action(&rebound, Key::H, shift), None);
        let off = try_compile(parse("return {key_tables={move={far='NONE'}}}").unwrap()).unwrap();
        assert_eq!(action(&off, Key::H, shift), None);
        // Other names are new tables beside the default one.
        let added = try_compile(
            parse("return {key_tables={swap={{key='h', action='MoveLeft'}}}}").unwrap(),
        )
        .unwrap();
        assert_eq!(added.key_table_names().collect::<Vec<_>>(), ["move", "swap"]);
        assert_eq!(table_action(&added, "swap", Key::H, none).as_deref(), Some("MoveLeft"));
        // Only tables with move keys mark the pane those keys move.
        assert!(added.key_table_moves("swap"));
        assert!(!added.key_table_moves("missing"));
        // Without default keys there is no default table or shortcut.
        let bare = try_compile(parse("return {disable_default_keys=true}").unwrap()).unwrap();
        assert_eq!(bare.key_table_names().count(), 0);
        let only = try_compile(
            parse(
                "return {disable_default_keys=true, key_tables={move={{key='h', action='MoveLeft'}}}}",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(action(&only, Key::H, none).as_deref(), Some("MoveLeft"));
        assert_eq!(action(&only, Key::L, none), None);
        // Tables are checked like keys: unknown names, actions, duplicates.
        // An action that is no more is unknown: panes are not resized.
        for (source, message) in [
            (
                "return {keys={{key='r',mods='CTRL',action='EnterKeyTable:missing'}}}",
                "unknown key table \"missing\"",
            ),
            (
                "return {key_tables={t={{key='h',action='EnterKeyTable:other'}}}}",
                "unknown key table \"other\"",
            ),
            (
                "return {disable_default_keys=true, keys={{key='r',mods='CTRL',action='EnterKeyTable:move'}}}",
                "unknown key table \"move\"",
            ),
            (
                "return {key_tables={t={{key='h',action='MoveLeft'},{key='H',action='MoveRight'}}}}",
                "duplicate binding H",
            ),
            (
                "return {key_tables={t={{key='h',action='NoSuchAction'}}}}",
                "unknown action \"NoSuchAction\"",
            ),
            (
                "return {key_tables={t={{key='h',action='ResizeLeft'}}}}",
                "unknown action \"ResizeLeft\"",
            ),
            (
                "return {keys={{key='x',mods='CTRL|SHIFT',action='RemoveWorkspace'}}}",
                "unknown action \"RemoveWorkspace\"",
            ),
            (
                "return {key_tables={move={far='ALT'}}}",
                "\"move\": H with ALT is bound, so far = \"ALT\" never applies",
            ),
            (
                "return {key_tables={move={nudge='ALT'}}}",
                "key_tables.move: unknown field nudge",
            ),
            (
                "return {key_tables={move={far='HYPER'}}}",
                "key_tables.move.far: unknown modifier HYPER",
            ),
        ] {
            let error = parse(source).and_then(try_compile).err().unwrap();
            assert!(error.contains(message), "{source}: {error}");
        }
    }

    #[test]
    fn preview_line_numbers_come_from_the_preview_then_picker_defaults() {
        use super::PickerContext;
        use crate::picker::config::{Bindings, LineNumbers};
        let line_numbers = |source: &str, picker: &str| -> Result<Option<LineNumbers>, String> {
            let config = parse(source)?;
            let bindings = Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )?;
            let options = bindings
                .named(picker)
                .ok_or("missing picker")?
                .resolve(&PickerContext::default())?;
            Ok(options.preview.as_ref().and_then(|p| p.line_numbers()))
        };
        let custom = |preview: &str, defaults: &str| {
            format!(
                "return {{picker_defaults={{{defaults}}}, pickers={{x={{type='Items',items=nterm.json_parse('[]'),preview={{type='Text',text='{{item}}'{preview}}}}}}}}}"
            )
        };
        // Unset everywhere: no numbers.
        assert_eq!(line_numbers(&custom("", ""), "x"), Ok(None));
        // The preview's own setting.
        assert_eq!(
            line_numbers(&custom(",line_numbers='Relative'", ""), "x"),
            Ok(Some(LineNumbers::Relative))
        );
        // picker_defaults fills it in, and the preview's own wins.
        let defaults = "preview_line_numbers='Absolute'";
        assert_eq!(
            line_numbers(&custom("", defaults), "x"),
            Ok(Some(LineNumbers::Absolute))
        );
        assert_eq!(
            line_numbers(&custom(",line_numbers='Hybrid'", defaults), "x"),
            Ok(Some(LineNumbers::Hybrid))
        );
        // Built-in pickers take it from beside their preview.
        assert_eq!(
            line_numbers(
                "return {builtin_pickers={lines={preview_line_numbers='Hybrid'}}}",
                "builtin.lines"
            ),
            Ok(Some(LineNumbers::Hybrid))
        );
        assert_eq!(
            line_numbers(
                "return {picker_defaults={preview_line_numbers='Relative'}}",
                "builtin.lines"
            ),
            Ok(Some(LineNumbers::Relative))
        );
        // line_break has its own setting, defaulting to picker_defaults.
        let config = parse(
            "return {picker_defaults={preview_line_numbers='Relative'}, builtin_pickers={line_break={preview_visible=false}}}",
        )
        .unwrap();
        assert_eq!(
            config.builtin_pickers.line_break.preview_line_numbers,
            Some(LineNumbers::Relative)
        );
        let config = parse(
            "return {picker_defaults={preview_line_numbers='Relative'}, builtin_pickers={line_break={preview_line_numbers='Off'}}}",
        )
        .unwrap();
        assert_eq!(
            config.builtin_pickers.line_break.preview_line_numbers,
            Some(LineNumbers::Off)
        );
        // Unknown styles, and built-in pickers without a preview, are errors.
        for (source, message) in [
            (custom(",line_numbers='Sideways'", ""), "Sideways"),
            (
                "return {picker_defaults={preview_line_numbers='Sideways'}}".into(),
                "Sideways",
            ),
            (
                "return {builtin_pickers={themes={preview_line_numbers='Absolute'}}}".into(),
                "themes has no preview",
            ),
        ] {
            let error = line_numbers(&source, "x").unwrap_err();
            assert!(error.contains(message), "{source}: {error}");
        }
    }

    #[test]
    fn builtin_picker_overrides_are_partial_and_validated() {
        let config = parse("return { builtin_pickers = { line_break = { preview_visible = false, position = 'Center', result_rows = 5, preview_rows = 8 } } }").unwrap();
        let settings = config.builtin_pickers.line_break;
        assert_eq!(settings.preview_visible, Some(false));
        assert_eq!(
            settings.position,
            Some(crate::picker::config::Position::Center)
        );
        assert_eq!(settings.result_rows, Some(5));
        assert_eq!(settings.preview_rows, Some(8));
        let partial =
            parse("return { builtin_pickers = { line_break = { preview_visible = false } } }")
                .unwrap();
        assert!(partial.builtin_pickers.line_break.position.is_none());
        assert!(
            parse("return {}")
                .unwrap()
                .builtin_pickers
                .line_break
                .preview_visible
                .is_none()
        );
        for source in [
            "return { builtin_pickers = { unknown = {} } }",
            "return { builtin_pickers = { line_break = { source = 'Items' } } }",
            "return { builtin_pickers = { line_break = { result_rows = 0 } } }",
            "return { builtin_pickers = { line_break = { preview_rows = 13 } } }",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn builtin_picker_defaults_overrides_factories_and_namespaces() {
        let config = parse(r#"return {
            builtin_pickers = {
                themes = {position='Center'},
                lines = {preview_visible=false},
                words = function(context) return {initial_query=context.line_before_cursor, position='Cursor', action=function(app, item) app:replace_prompt(item.value, 2, 0) end} end,
            },
            pickers = {lines = {type='Items', items={{text='custom', value='custom'}}}},
            keys = {{key='f', mods='CTRL', builtin_picker='lines'}, {key='p', builtin_picker='command_palette'}, {key='w', builtin_picker='words'}},
        }"#).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let context = PickerContext {
            line_before_cursor: "ab".into(),
            ..Default::default()
        };
        let lines = bindings
            .named("builtin.lines")
            .unwrap()
            .resolve(&context)
            .unwrap();
        assert!(!lines.preview_visible);
        assert!(matches!(
            lines.source,
            crate::picker::config::Source::Scrollback { .. }
        ));
        assert!(matches!(
            bindings
                .named("lines")
                .unwrap()
                .resolve(&context)
                .unwrap()
                .source,
            crate::picker::config::Source::Items(_)
        ));
        let words = bindings
            .named("builtin.words")
            .unwrap()
            .resolve(&context)
            .unwrap();
        assert_eq!(words.params.get("query").map(String::as_str), Some("ab"));
        assert!(words.callback.is_some());
        assert!(matches!(
            words.enter_action,
            crate::picker::config::EnterAction::SendInput
        ));
        match words.source {
            crate::picker::config::Source::Scrollback {
                regex,
                unique,
                prompts,
            } => {
                assert_eq!(regex.as_str(), r"\S+");
                assert!(unique);
                assert!(!prompts);
            }
            _ => panic!("word source"),
        }
        assert_eq!(
            bindings
                .named("builtin.themes")
                .unwrap()
                .resolve(&context)
                .unwrap()
                .position,
            crate::picker::config::Position::Center
        );
        assert!(bindings.named("builtin.command_palette").is_some());
        for source in [
            "return {builtin_pickers={words={type='Items'}}}",
            "return {builtin_pickers={words={regex='.*'}}}",
            "return {pickers={['builtin.words']={}}}",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn alt_workspace_bindings_reach_application_dispatch() {
        let source=std::env::var_os("GHOSTTY_TEST_LUA_CONFIG")
            .map(|path|std::fs::read_to_string(path).unwrap())
            .unwrap_or_else(||r#"local keys=nterm.workspace_keys('ALT'); for _,b in ipairs(keys) do if b.action=='SetDeck' then b.key='d' elseif b.action=='SetGrid' then b.key='g' end end; return {keys=keys}"#.into());
        let config = parse(&source).unwrap();
        let mut bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        if let Some(path) = std::env::var_os("GHOSTTY_TEST_LUA_CONFIG") {
            let mut issues = Vec::new();
            let (_, loaded, _, _, _) = super::prepare_with_reload(
                vec![
                    "nterm".into(),
                    format!("--lua-config={}", std::path::Path::new(&path).display()),
                ],
                &mut issues,
            )
            .unwrap();
            assert!(issues.is_empty(), "startup config failed: {issues:?}");
            bindings = loaded;
        }
        for (key, name) in [
            (egui::Key::H, "FocusLeft"),
            (egui::Key::J, "FocusDown"),
            (egui::Key::K, "FocusUp"),
            (egui::Key::L, "FocusRight"),
            (egui::Key::D, "SetDeck"),
            (egui::Key::G, "SetGrid"),
            (egui::Key::T, "SetTile"),
            (egui::Key::M, "SetMonocle"),
            (egui::Key::C, "CreatePane"),
            (egui::Key::W, "WorkspacePicker"),
        ] {
            let expected = crate::actions::AppAction::Workspace(
                crate::terminal::workspace_ui::WorkspaceAction::parse(name).unwrap(),
            );
            let mut events = vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::ALT,
            }];
            assert_eq!(
                bindings.consume_when(&mut events, |action, mods| {
                    crate::actions::ActionContext::default().allows(action, mods)
                }),
                (Some(expected), true),
                "Alt+{}",
                key.name()
            );
            assert!(events.is_empty());
        }
    }

    #[test]
    fn config_file_compiles_and_resolves_builtin_pickers() {
        // This also permits validating a migrated user config without launching
        // the application or running command/item providers.
        let source = match std::env::var_os("GHOSTTY_TEST_LUA_CONFIG") {
            Some(path) => std::fs::read_to_string(path).unwrap(),
            None => include_str!("../nterm.lua").into(),
        };
        let config = parse(&source).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap()
        .with_workspaces(config.workspaces)
        .unwrap()
        .with_builtin_pickers(config.builtin_pickers)
        .with_pipe_policy(config.picker_pipe)
        .with_quick_selects(config.quick_selects)
        .unwrap()
        .with_cursor_scroll_padding(
            config
                .cursor_scroll_padding
                .unwrap_or(nfm_egui::copy_mode::SCROLL_PADDING_ROWS),
        );
        let context = PickerContext {
            line_before_cursor: "PS C:\\src> foo".into(),
            ..Default::default()
        };
        for name in crate::picker::config::BUILTIN_NAMES {
            bindings
                .named(&format!("builtin.{name}"))
                .unwrap()
                .resolve(&context)
                .unwrap();
        }
        assert!(
            !bindings
                .builtin_pickers
                .line_break
                .preview_visible
                .unwrap_or(true)
        );
    }

    #[test]
    fn sample_config_includes_floating_pane_shortcut() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        assert!(
            bindings
                .shortcut_for(&crate::actions::AppAction::ToggleFloatingPane)
                .is_some()
        );
    }
    #[test]
    fn named_pickers_compile_and_reject_bad_bindings_and_regexes() {
        let example = parse(include_str!("../nterm.lua")).unwrap();
        assert!(
            crate::picker::config::Bindings::compile_with_actions(
                example.pickers,
                example.keys,
                example.picker_defaults,
                example.actions
            )
            .is_ok()
        );
        let config = parse(r#"return {pickers = {paths = {type = 'Scrollback', regex = '\\S+', enter_action = 'SendInput'}}, keys = {{key = 'p', mods = 'CTRL|SHIFT', picker = 'paths'}}}"#).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let mut events = vec![egui::Event::Key {
            key: egui::Key::P,
            physical_key: Some(egui::Key::P),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        }];
        let (options, consumed) = bindings.consume(&mut events);
        assert!(consumed && events.is_empty());
        let crate::actions::AppAction::OpenPicker(name) = options.unwrap() else {
            panic!("expected picker action")
        };
        let options = bindings
            .named(&name)
            .unwrap()
            .resolve(&PickerContext::default())
            .unwrap();
        assert!(matches!(
            options.enter_action,
            crate::picker::config::EnterAction::SendInput
        ));
        let crate::picker::config::Source::Scrollback { regex, .. } = options.source else {
            panic!("expected scrollback")
        };
        assert_eq!(regex.find("x y").unwrap().as_str(), "x");
        for source in [
            "return {pickers={x={regex='['}}}",
            "return {pickers={x={regex='a*'}}}",
            "return {keys={{key='p', picker='missing'}}}",
            "return {keys={{key='f', mods='BAD', picker='lines'}}}",
            "return {keys={{key='p', action='UnknownAction'}}}",
            "return {keys={{key='p', action='OpenSearch', picker='lines'}}}",
            "return {keys={{key='p'}}}",
            "return {keys={{key='p', picker='lines'}, {key='p', picker='lines'}}}",
            "return {pickers={x={type='FileSystem', enter_action='Navigate'}}}",
            "return {pickers={x={type='FileSystem', files_only=true, directories_only=true}}}",
            "return {pickers={x={type='FileSystem', max_depth=-1}}}",
            "return {pickers={x={type='Command', args={'{program}'}}}}",
            "return {pickers={x={type='Command', args={'cmd'}, result_rows=0}}}",
            "return {pickers={x={type='Command', args={'cmd'}, result_rows=257}}}",
            "return {pickers={x={type='Command', args={'cmd'}, sort='Invalid'}}}",
        ] {
            let result = parse(source).and_then(|config| {
                crate::picker::config::Bindings::compile_with_actions(
                    config.pickers,
                    config.keys,
                    config.picker_defaults,
                    config.actions,
                )
            });
            assert!(result.is_err(), "{source}");
        }
        assert!(parse("return {pickers={x={type='Command'}}}").is_err());
        let files = parse("return {pickers={files={type='FileSystem', roots={'G:/src'}, max_depth=2, files_only=true}},keys={{key='o',mods='CTRL|SHIFT',picker='files'}}}").unwrap();
        assert!(
            crate::picker::config::Bindings::compile_with_actions(
                files.pickers,
                files.keys,
                files.picker_defaults,
                files.actions
            )
            .is_ok()
        );
        let history = parse(
            "return {pickers={history={type='Command', args={'history.exe'}, line_continuation='`'}}}",
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            history.pickers,
            history.keys,
            history.picker_defaults,
            history.actions,
        )
        .unwrap();
        let crate::picker::config::Source::Command(command) = bindings
            .named("history")
            .unwrap()
            .resolve(&PickerContext::default())
            .unwrap()
            .source
        else {
            panic!("expected command picker");
        };
        assert_eq!(command.line_continuation.as_deref(), Some("`"));
        assert!(parse("return {pickers={x={enter_action='Bad'}}}").is_err());
        let empty = parse("return {keys={}, disable_default_keys=true}").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            empty.pickers,
            empty.keys,
            empty.picker_defaults,
            empty.actions,
        )
        .unwrap();
        assert!(bindings.named("lines").is_none());
        assert!(bindings.named("commands").is_none());
        assert!(matches!(
            bindings
                .named("builtin.lines")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap()
                .preview,
            Some(crate::picker::config::Preview::Scrollback { rows: 12, .. })
        ));
        assert!(bindings.named("missing").is_none());
        // Without pickers or keys, the default shortcuts open the built-ins.
        let defaults = parse("return {}").unwrap();
        let default_bindings = crate::picker::config::Bindings::compile_with_actions(
            defaults.pickers,
            defaults.keys,
            defaults.picker_defaults,
            defaults.actions,
        )
        .unwrap();
        use crate::actions::AppAction;
        for (key, expected) in [
            (egui::Key::F, AppAction::OpenPicker("builtin.lines".into())),
            (egui::Key::P, AppAction::OpenWindowPicker("builtin.command_palette".into())),
        ] {
            let mut events = vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            }];
            let (open, _) = default_bindings.consume(&mut events);
            assert_eq!(open, Some(expected));
        }
        let mut events = vec![egui::Event::Key {
            key: egui::Key::F,
            physical_key: Some(egui::Key::F),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        }];
        let (open, consumed) = bindings.consume(&mut events);
        assert!(!consumed && open.is_none() && events.len() == 1);
    }

    #[test]
    fn ripgrep_parameters_resolve_to_command_picker() {
        let config = parse(include_str!("../nterm.lua")).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let params: std::collections::BTreeMap<String, String> = serde_json::from_str(r#"{"pattern":"ghostty","cwd":"C:\\src\\ghostty2","cursor":"0","length":"0"}"#).unwrap();
        let options = bindings
            .named("Ripgrep")
            .unwrap()
            .resolve(&PickerContext::default())
            .unwrap()
            .with_request(params)
            .unwrap();
        assert!(matches!(
            options.source,
            crate::picker::config::Source::Command(_)
        ));
        assert_eq!(options.params["pattern"], "ghostty");
    }

    #[test]
    fn filesystem_parameters_override_configured_roots() {
        let config = parse(
            r#"return { pickers = { files = { type = 'FileSystem', roots = { [[C:\default]] } } } }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let params: std::collections::BTreeMap<String, String> =
            serde_json::from_str(r#"{"roots":"[\"G:\\\\src\",\"C:\\\\src\"]"}"#).unwrap();
        let options = bindings
            .named("files")
            .unwrap()
            .resolve(&PickerContext::default())
            .unwrap()
            .with_request(params)
            .unwrap();
        let crate::picker::config::Source::FileSystem(files) = options.source else {
            panic!("expected filesystem picker");
        };
        assert_eq!(
            files.roots,
            [
                std::path::PathBuf::from(r"G:\src"),
                std::path::PathBuf::from(r"C:\src")
            ]
        );
    }

    #[test]
    fn filesystem_relative_is_configurable_and_overridable_per_request() {
        let config = parse(
            r#"return { pickers = {
                files = { type = 'FileSystem', roots = { '.' } },
                relative = { type = 'FileSystem', roots = { '.' }, relative = true },
            } }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let relative = |name: &str, params: &[(&str, &str)]| {
            let params = params
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            bindings
                .named(name)
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap()
                .with_request(params)
                .map(|options| match options.source {
                    crate::picker::config::Source::FileSystem(files) => files.relative,
                    _ => panic!("expected filesystem picker"),
                })
        };
        assert_eq!(relative("files", &[]), Ok(false));
        assert_eq!(relative("relative", &[]), Ok(true));
        assert_eq!(relative("files", &[("relative", "true")]), Ok(true));
        assert_eq!(relative("relative", &[("relative", "false")]), Ok(false));
        assert!(relative("files", &[("relative", "yes")]).is_err());
    }

    #[test]
    fn filesystem_layout_is_configurable_and_overridable_per_request() {
        use crate::picker::config::FileLayout;
        let config = parse(
            r#"return { pickers = {
                files = { type = 'FileSystem', roots = { '.' } },
                cards = { type = 'FileSystem', roots = { '.' }, layout = 'NameOverDir' },
            } }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let layout = |name: &str, params: &[(&str, &str)]| {
            let params = params
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            bindings
                .named(name)
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap()
                .with_request(params)
                .map(|options| match options.source {
                    crate::picker::config::Source::FileSystem(files) => files.layout,
                    _ => panic!("expected filesystem picker"),
                })
        };
        assert_eq!(layout("files", &[]), Ok(FileLayout::Path));
        assert_eq!(layout("cards", &[]), Ok(FileLayout::NameOverDir));
        assert_eq!(
            layout("files", &[("layout", "NameDir")]),
            Ok(FileLayout::NameDir)
        );
        assert!(layout("files", &[("layout", "Cards")]).is_err());
        assert!(parse("return {pickers={x={type='FileSystem', layout='Cards'}}}").is_err());
    }

    #[test]
    fn lua_items_provider_rereads_file_each_time() {
        let path =
            std::env::temp_dir().join(format!("nterm-picker-items-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"snippets":[{"input":"first"}]}"#).unwrap();
        let source = format!(
            r#"return {{ pickers = {{ snippets = {{ type = 'Items', items = function()
                local file = assert(io.open([[{}]], 'rb'))
                local data = nterm.json_parse(file:read('*a'))
                file:close()
                local items = {{}}
                for _, snippet in ipairs(data.snippets or {{}}) do
                    items[#items + 1] = {{ text = snippet.input, value = snippet.input }}
                end
                return items
            end }} }} }}"#,
            path.display()
        );
        let config = parse(&source).unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let options = bindings
            .named("snippets")
            .unwrap()
            .resolve(&PickerContext::default())
            .unwrap();
        let crate::picker::config::Source::Items(items) = options.source else {
            panic!("expected items picker");
        };
        let provider = items.provider.unwrap();
        assert_eq!(provider.read().unwrap()[0].value, "first");
        std::fs::write(&path, r#"{"snippets":[{"input":"second"}]}"#).unwrap();
        assert_eq!(provider.read().unwrap()[0].value, "second");
        std::fs::write(&path, r#"{"snippets":[]}"#).unwrap();
        assert!(provider.read().unwrap().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn picker_schemas_reject_fields_from_other_sources() {
        for source in [
            "return {pickers={x={type='FileSystem', regex='x'}}}",
            "return {pickers={x={roots={}}}}",
            "return {pickers={x={type='Scrollback', max_depth=1}}}",
            "return {pickers={x={type='Scrollback', files_only=false}}}",
            "return {pickers={x={type='Scrollback', directories_only=false}}}",
            "return {pickers={x={type='Scrollback', unknown=true}}}",
            "return {pickers={x={type='FileSystem', unknown=true}}}",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
        for kind in ["Scrollback", "FileSystem"] {
            let config = parse(&format!("return {{pickers={{x={{type='{kind}', enter_action='SendInput', action=function(app,item) app:paste(item.text) end}}}}}}" )).unwrap();
            assert!(config.pickers.as_ref().unwrap()["x"].callback().is_some());
            assert!(
                crate::picker::config::Bindings::compile_with_actions(
                    config.pickers,
                    config.keys,
                    config.picker_defaults,
                    config.actions
                )
                .is_ok()
            );
        }
        let config = parse("return {pickers={x={regex='x'}}}").unwrap();
        assert!(matches!(
            config.pickers.as_ref().unwrap()["x"].source,
            crate::picker::config::DefinitionSource::Scrollback { .. }
        ));
    }

    #[test]
    fn picker_preview_accepts_text_ansi_and_command_sources() {
        let config = parse(
            r#"return { pickers = {
            text = { type='Scrollback', preview={type='Text', text='{item}'} },
            ansi = { type='Items', preview={type='Ansi', text='\\27[31m{item}'} },
            command = { type='FileSystem', preview={type='Command', args={'cat', '{item}'}} },
        } }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        for name in ["text", "ansi", "command"] {
            let options = bindings
                .named(name)
                .unwrap()
                .resolve(&Default::default())
                .unwrap();
            assert!(options.preview.is_some());
        }
        let invalid = parse("return {pickers={x={preview={type='Command', args={''}}}}}").unwrap();
        assert!(
            crate::picker::config::Bindings::compile_with_actions(
                invalid.pickers,
                invalid.keys,
                invalid.picker_defaults,
                invalid.actions
            )
            .is_err()
        );
    }

    #[test]
    fn cursor_scroll_padding_accepts_overrides_and_rejects_invalid_values() {
        assert_eq!(parse("return {}").unwrap().cursor_scroll_padding, None);
        assert_eq!(
            crate::picker::config::Bindings::default().cursor_scroll_padding,
            2
        );
        for value in [0, 2, 5] {
            let config = parse(&format!("return {{ cursor_scroll_padding={value} }}")).unwrap();
            let bindings = crate::picker::config::Bindings::default()
                .with_cursor_scroll_padding(config.cursor_scroll_padding.unwrap());
            assert_eq!(bindings.cursor_scroll_padding, value);
        }
        for value in ["-1", "1.5", "'two'", "4294967296"] {
            assert!(parse(&format!("return {{ cursor_scroll_padding={value} }}")).is_err());
        }
    }

    #[test]
    fn quick_selects_compile_bind_and_appear_in_the_palette() {
        let bindings = |source: &str| {
            let config = parse(source)?;
            crate::picker::config::Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )?
            .with_quick_selects(config.quick_selects)
        };
        let compiled = bindings(
            r#"return {
                quick_selects = {
                    addresses = { patterns = { [[0x[0-9a-fA-F]+]] }, action = "Copy" },
                    hashes = { patterns = { [[\b[0-9a-f]{7,40}\b]], [[sha:(\w+)]] }, label = "Pick a hash", alphabet = "JKL" },
                    urls = { patterns = { [[https?://\S+]] }, action = function(app, item) app:paste("<" .. item.text .. ">") end },
                },
                quick_select_defaults = { alphabet = "fjdk", patterns = { [[\w+\.\w+]] } },
                keys = { { key = "a", mods = "ALT|SHIFT", quick_select = "addresses" } },
            }"#,
        )
        .unwrap();
        use nfm_egui::quick_select::Alphabet;
        let named = &compiled.quick_selects.named;
        let addresses = &named["addresses"];
        assert!(matches!(addresses.action, quick_selects::Accept::Copy));
        assert_eq!(addresses.label, "Quick select: addresses");
        // Without its own alphabet a quick select uses the default one.
        assert_eq!(addresses.alphabet, Alphabet::new("fjdk").unwrap());
        assert_eq!(named["hashes"].patterns.len(), 2);
        assert!(matches!(
            named["hashes"].action,
            quick_selects::Accept::Navigate
        ));
        assert_eq!(named["hashes"].alphabet, Alphabet::new("jkl").unwrap());
        let default = &compiled.quick_selects.default;
        assert!(default.patterns[0].is_match("main.rs"));
        assert!(!default.patterns[0].is_match("main"));
        // Linewise yanks keep hinting words with the default alphabet.
        let words = &compiled.quick_selects.words;
        assert!(words.patterns[0].is_match("main"));
        assert_eq!(words.alphabet, Alphabet::new("fjdk").unwrap());
        let quick_selects::Accept::Lua(callback) = &named["urls"].action else {
            panic!("urls action should be a Lua callback");
        };
        let url = "https://example.com";
        let commands = callback
            .call_with_selection(
                url,
                url,
                false,
                Some(1),
                None,
                &Default::default(),
                String::new(),
            )
            .unwrap();
        assert!(matches!(
            commands.as_slice(),
            [crate::lua_callbacks::Command::Paste(text)] if text == "<https://example.com>"
        ));
        // Without patterns the built-in quick select keeps hinting words.
        let plain = bindings("return { quick_select_defaults = { alphabet = 'ab' } }").unwrap();
        let default = &plain.quick_selects.default;
        assert!(std::rc::Rc::ptr_eq(default, &plain.quick_selects.words));
        assert_eq!(default.alphabet, Alphabet::new("ab").unwrap());
        let action = crate::actions::AppAction::OpenQuickSelect(Some("addresses".into()));
        assert!(compiled.shortcut_for(&action).is_some());
        let palette = crate::actions::catalog(&compiled, false);
        let entry = palette
            .iter()
            .find(|entry| entry.id == "quick_select.hashes")
            .unwrap();
        assert_eq!(entry.label, "Pick a hash");

        for (source, error) in [
            (
                "return { quick_selects = { bad = { patterns = { '[' } } } }",
                "quick_selects.bad.patterns[1]",
            ),
            (
                "return { quick_selects = { bad = { patterns = {} } } }",
                "quick_selects.bad.patterns must not be empty",
            ),
            (
                "return { quick_selects = { bad = { patterns = { 'x' }, action = 'Run' } } }",
                "Run",
            ),
            (
                "return { quick_selects = { bad = { patterns = { 'x' }, alphabet = 'aa' } } }",
                "quick_selects.bad.alphabet: alphabet repeats",
            ),
            (
                "return { quick_select_defaults = { patterns = {} } }",
                "quick_select_defaults.patterns must not be empty",
            ),
            (
                "return { quick_select_defaults = { alphabet = 'a1' } }",
                "quick_select_defaults.alphabet",
            ),
            (
                "return { keys = { { key = 'a', mods = 'ALT', quick_select = 'missing' } } }",
                "unknown quick select \"missing\"",
            ),
            (
                "return { quick_selects = { q = { patterns = { 'x' } } }, keys = { { key = 'a', mods = 'ALT', quick_select = 'q', action = 'ReloadConfig' } } }",
                "exactly one of",
            ),
        ] {
            let message = bindings(source).err().unwrap();
            assert!(message.contains(error), "{source}: {message}");
        }
    }

    #[test]
    fn the_status_bar_text_is_13_points_unless_given_a_size_it_can_be() {
        let size = |source: &str| parse(source).and_then(|config| config.status_bar.font_size());
        assert_eq!(size("return {}"), Ok(13.0));
        assert_eq!(size("return { status_bar = { font_size = 16 } }"), Ok(16.0));
        assert_eq!(size("return { status_bar = { font_size = 10.5 } }"), Ok(10.5));
        for wrong in ["0", "5", "49", "0/0", "1/0"] {
            let error = size(&format!("return {{ status_bar = {{ font_size = {wrong} }} }}")).unwrap_err();
            assert!(error.contains("between 6 and 48"), "{wrong}: {error}");
        }
        assert!(parse("return { status_bar = { size = 16 } }").is_err());
        assert!(parse("return { status_bar = { font_size = 'big' } }").is_err());
    }

    #[test]
    fn picker_pipe_is_off_unless_enabled_and_has_nothing_else() {
        assert!(!parse("return {}").unwrap().picker_pipe.enabled);
        assert!(parse("return { picker_pipe={enabled=true} }").unwrap().picker_pipe.enabled);
        // What the window's own pickers for programs took is gone with them.
        for gone in ["allow_stream=true", "allow_panes=true", "named={'files'}", "unknown=true"] {
            let error = parse(&format!("return {{ picker_pipe={{enabled=true,{gone}}} }}")).err();
            assert!(error.is_some(), "{gone} was taken");
        }
    }

    #[test]
    fn preview_limits_inherit_defaults_and_allow_static_and_factory_overrides() {
        for factory in [false, true] {
            for (fields, expected) in [
                ("", (123456, 456)),
                (",max_bytes=98765", (98765, 456)),
                (",max_scrollback_lines=789", (123456, 789)),
            ] {
                let definition = format!(
                    "{{type='Items',items={{{{text='one',value='one'}}}},preview={{type='Command',args={{'bat'}}{fields}}}}}"
                );
                let definition = if factory {
                    format!("function(context) return {definition} end")
                } else {
                    definition
                };
                let config = parse(&format!("return {{picker_defaults={{preview_max_bytes=123456,preview_max_scrollback_lines=456}},pickers={{x={definition}}}}}")).unwrap();
                let bindings = crate::picker::config::Bindings::compile_with_defaults(
                    config.pickers,
                    config.keys,
                    config.picker_defaults,
                )
                .unwrap();
                let options = bindings
                    .named("x")
                    .unwrap()
                    .resolve(&PickerContext::default())
                    .unwrap();
                let Some(crate::picker::config::Preview::Command {
                    max_bytes,
                    max_scrollback_lines,
                    ..
                }) = options.preview
                else {
                    panic!("missing command preview")
                };
                assert_eq!(
                    (max_bytes.unwrap(), max_scrollback_lines.unwrap()),
                    expected
                );
            }
        }
        for field in ["preview_max_bytes", "preview_max_scrollback_lines"] {
            assert!(parse(&format!("return {{ picker_defaults={{ {field}=0 }} }}")).is_err());
        }
        for field in ["max_bytes", "max_scrollback_lines"] {
            for value in ["0", "-1", "1.5"] {
                let config = parse(&format!(
                    "return {{pickers={{x={{type='Items',preview={{type='Command',args={{'bat'}},{field}={value}}}}}}}}}"
                ));
                if let Ok(config) = config {
                    assert!(
                        crate::picker::config::Bindings::compile_with_defaults(
                            config.pickers,
                            config.keys,
                            config.picker_defaults
                        )
                        .is_err()
                    );
                }
            }
        }
    }

    #[test]
    fn removed_preview_callbacks_report_worker_migration_at_load_time() {
        for (kind, field) in [("Command", "command"), ("File", "file")] {
            let preview =
                format!("{{type='{kind}', {field}=function() error('must not execute') end}}");
            for source in [
                format!("return {{pickers={{x={{preview={preview}}}}}}}"),
                format!("return {{builtin_pickers={{lines={{preview={preview}}}}}}}"),
            ] {
                let error = parse(&source).err().expect("removed callback accepted");
                assert!(error.contains(&format!("preview.{field}")), "{error}");
                assert!(
                    error.contains("Dynamic") && error.contains("resolve"),
                    "{error}"
                );
            }
        }
        let config = parse("return {pickers={x=function() return {preview={type='File',file=function() end}} end}}").unwrap();
        let bindings =
            crate::picker::config::Bindings::compile(config.pickers, config.keys).unwrap();
        assert!(
            bindings
                .named("x")
                .unwrap()
                .resolve(&PickerContext::default())
                .err()
                .unwrap()
                .contains("Dynamic")
        );
    }

    #[test]
    fn file_preview_configuration_is_rejected() {
        assert!(parse("return {pickers={x={preview={type='File'}}}}").is_err());
    }

    #[test]
    fn dynamic_preview_resolves_owned_text_command_and_empty_plans() {
        use crate::picker::config::{Bindings, Preview};
        use nfm_preview_file::resolved::{CommandOutput, PreviewPlan};
        for (result, kind) in [
            (
                "{type='Text',text='sample',name=item.value,syntax='ps1',center_line=7}",
                "File",
            ),
            (
                "{type='Command',args={'ffmpeg.exe','-i',item.value},output='Image'}",
                "Image",
            ),
            (
                "{type='Command',args={'cmd.exe','/c','echo text'},output='Text'}",
                "Text",
            ),
            (
                "{type='Command',args={'bat.exe',item.value},output='Ansi',center_line=2}",
                "Ansi",
            ),
            ("nil", "Empty"),
            (
                "{type='Text',lines={'fn main() {','}'},extension='.rs'}",
                "Snapshot",
            ),
            (
                "{type='Image',bytes=string.char(0,255,137,80)}",
                "ImageBytes",
            ),
        ] {
            let config = parse(&format!("return {{picker_defaults={{preview_max_bytes=2048}},pickers={{x={{type='Items',items=nterm.json_parse('[]'),preview={{type='Dynamic',resolve=function(item,params) assert(item.text=='display');return {result} end}}}}}}}}" )).unwrap();
            let defaults = config.picker_defaults;
            let bindings = Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                defaults,
                config.actions,
            )
            .unwrap();
            let options = bindings
                .named("x")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap();
            let Some(Preview::Dynamic {
                resolve: Some(resolve),
                max_bytes,
                ..
            }) = options.preview
            else {
                panic!()
            };
            assert_eq!(max_bytes, Some(2048));
            assert!(resolve.worker.is_some());
            let params =
                std::collections::BTreeMap::from([("cwd".into(), "C:/preview-root".into())]);
            match (
                kind,
                resolve
                    .call("display", "source.ps1", false, &params, 2048, 50)
                    .unwrap(),
            ) {
                ("File", Some(PreviewPlan::Text { request, .. })) => {
                    assert_eq!(request.name.as_deref(), Some("source.ps1"));
                    assert_eq!(request.center_line, Some(7));
                }
                (
                    "Image",
                    Some(PreviewPlan::Command {
                        command,
                        output: CommandOutput::Image,
                        ..
                    }),
                )
                | (
                    "Text",
                    Some(PreviewPlan::Command {
                        command,
                        output: CommandOutput::Text,
                        ..
                    }),
                )
                | (
                    "Ansi",
                    Some(PreviewPlan::Command {
                        command,
                        output: CommandOutput::Ansi,
                        ..
                    }),
                ) => {
                    assert_eq!(command.output_limit, 2048);
                    assert_eq!(command.working_directory, Some("C:/preview-root".into()));
                }
                ("Empty", None) => {}
                ("ImageBytes", Some(PreviewPlan::Image { bytes })) => {
                    assert_eq!(&*bytes, &[0, 255, 137, 80])
                }
                ("Snapshot", Some(PreviewPlan::Text { request, .. })) => {
                    assert_eq!(request.extension.as_deref(), Some(".rs"));
                    assert_eq!(
                        request.source.read(2048, &|| false).unwrap().text,
                        "fn main() {\n}"
                    );
                }
                _ => panic!("unexpected resolved preview for {kind}"),
            }
        }
        for preview in [
            "{type='Dynamic'}",
            "{type='Dynamic',resolve='oops'}",
            "{type='Text',text='',resolve=function() end}",
        ] {
            let result = parse(&format!("return {{pickers={{x={{preview={preview}}}}}}}"));
            assert!(
                result
                    .and_then(|config| Bindings::compile(config.pickers, config.keys))
                    .is_err()
            );
        }
        for result in [
            "{type='Unknown'}",
            "{type='Command',args={'x'},output='Bogus'}",
            "{type='Command',args={}}",
            "{type='Command',args={'x'},output='Image',center_line=1}",
            "{type='File',path='x',syntax='missing'}",
            "{type='File',path=''}",
            "{type='File',path='x',unknown=true}",
        ] {
            let config = parse(&format!("return {{pickers={{x={{preview={{type='Dynamic',resolve=function() return {result} end}}}}}}}}" )).unwrap();
            let bindings = Bindings::compile(config.pickers, config.keys).unwrap();
            let options = bindings
                .named("x")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap();
            let Some(Preview::Dynamic {
                resolve: Some(resolve),
                ..
            }) = options.preview
            else {
                panic!()
            };
            assert!(
                resolve
                    .call("x", "x", false, &Default::default(), 2048, 50)
                    .is_err(),
                "{result}"
            );
        }
    }

    #[test]
    fn preview_helpers_can_be_captured_during_config_loading_and_extended_sample_compiles() {
        let config = parse("local run = preview.run; return {pickers={x={type='Items',items={{text='x',value='x'}},preview={type='Dynamic',resolve=function(item) return {type='Text',text=run{args={'cmd.exe','/c','echo text'}}.stdout} end}}}}").unwrap();
        crate::picker::config::Bindings::compile(config.pickers, config.keys).unwrap();
        let config = parse(include_str!("../nterm.example.lua")).unwrap();
        crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap()
        .with_quick_selects(config.quick_selects)
        .unwrap();
    }
    #[test]
    fn lua_file_preview_samples_binary_files_and_preserves_utf8_boundaries() {
        // The part of the files module that reads a file, taken from its text:
        // read_text is local to it.
        let source = include_str!("../lua/nterm/files.lua");
        let start = source.find("local MOST =").unwrap();
        let end = source[start..]
            .find("local function folder(")
            .unwrap()
            + start;
        let lua = mlua::Lua::new();
        lua.globals()
            .set("preview", lua.create_table().unwrap())
            .unwrap();
        let reader: mlua::Function = lua
            .load(format!("{}\nreturn read_text", &source[start..end]))
            .eval()
            .unwrap();
        let root =
            std::env::temp_dir().join(format!("ghostty-lua-binary-sample-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let binary = root.join("large.dll");
        std::fs::File::create(&binary)
            .unwrap()
            .set_len(11 * 1024 * 1024)
            .unwrap();
        let (text, is_binary): (String, bool) = reader
            .call((binary.to_str().unwrap(), "large.dll"))
            .unwrap();
        assert!(is_binary);
        assert_eq!(
            text,
            format!("Binary file\nlarge.dll\n{} bytes", 11 * 1024 * 1024)
        );
        for (name, contents) in [
            ("boundary.txt", "a".repeat(4095) + "猫 text"),
            ("empty.txt", String::new()),
            ("normal.txt", "hello\nworld".into()),
        ] {
            let path = root.join(name);
            std::fs::write(&path, &contents).unwrap();
            let (text, is_binary): (String, bool) =
                reader.call((path.to_str().unwrap(), name)).unwrap();
            assert!(!is_binary, "{name}");
            assert_eq!(text, contents);
        }
        let large_text = root.join("large.txt");
        std::fs::write(&large_text, vec![b'a'; 10 * 1024 * 1024 + 1]).unwrap();
        let (text, binary): (String, bool) = reader
            .call((large_text.to_str().unwrap(), "large.txt"))
            .unwrap();
        assert!(!binary);
        assert!(text.starts_with("aaaa"));
        assert!(text.ends_with("[Preview truncated: file exceeds the 10 MiB text limit.]\n"));
        assert!(text.len() <= 10 * 1024 * 1024);
        std::fs::write(&large_text, "猫".repeat(4 * 1024 * 1024)).unwrap();
        let (text, binary): (String, bool) = reader
            .call((large_text.to_str().unwrap(), "large.txt"))
            .unwrap();
        assert!(!binary);
        assert!(text.starts_with("猫"));
        assert!(text.contains("Preview truncated:"));
        assert!(text.len() <= 10 * 1024 * 1024);
        // Parallel subprocess tests can retain inherited Windows file handles.
        if let Err(error) = std::fs::remove_dir_all(&root) {
            assert_eq!(error.raw_os_error(), Some(32), "fixture cleanup: {error}");
        }
    }
    #[cfg(windows)]
    #[test]
    fn lua_directory_items_preview_preserves_unicode_and_shell_characters() {
        // The parts of the files module that find and list a folder, taken
        // from its text: they are local to it.
        let source = include_str!("../lua/nterm/files.lua");
        let path_start = source.find("local function whole(").unwrap();
        let path_end = source.find("local function run(").unwrap();
        let start = source.find("local function folder(").unwrap();
        let end = source[start..]
            .find("-- What shows for a row of these")
            .unwrap()
            + start;
        let lua = mlua::Lua::new();
        let preview = lua.create_table().unwrap();
        preview
            .set(
                "directory_items",
                lua.create_function(|lua, path: String| {
                    let items = crate::preview_worker::directory_items(
                        std::path::Path::new(&path),
                        4096,
                        || false,
                    )
                    .map_err(mlua::Error::external)?;
                    match items {
                        Some(items) => lua.to_value(&items),
                        None => Ok(mlua::Value::Nil),
                    }
                })
                .unwrap(),
            )
            .unwrap();
        lua.globals().set("preview", preview).unwrap();
        let reader: mlua::Function = lua
            .load(format!(
                "{}\n{}\nreturn function(path, cwd) return folder(whole(path, cwd)) end",
                &source[path_start..path_end],
                &source[start..end]
            ))
            .eval()
            .unwrap();
        let root =
            std::env::temp_dir().join(format!("ghostty-cmd-dir-{} % ! &", std::process::id()));
        std::fs::create_dir_all(root.join("folder 猫 🚀")).unwrap();
        std::fs::write(root.join("file % ! & 猫.txt"), "").unwrap();
        let entries: String = reader
            .call((root.to_str().unwrap(), mlua::Value::Nil))
            .unwrap();
        assert!(entries.contains("file % ! & 猫.txt"));
        assert!(entries.contains("folder 猫 🚀"));
        assert!(entries.contains("folder 猫 🚀/"));
        assert!(crate::preview_worker::directory_items(&root, 1, || false).is_err());
        assert!(crate::preview_worker::directory_items(&root, 4096, || true).is_err());
        assert!(entries.contains("\n"));
        let entries: String = reader
            .call(("folder 猫 🚀", root.to_str().unwrap()))
            .unwrap();
        assert!(!entries.is_empty());
        let entries: Option<String> = reader
            .call(("file % ! & 猫.txt", root.to_str().unwrap()))
            .unwrap();
        assert!(entries.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn picker_defaults_unique_is_inherited_and_overridden_in_static_and_factory_pickers() {
        for (global, global_value) in [
            ("", false),
            ("picker_defaults={unique=false},", false),
            ("picker_defaults={unique=true},", true),
        ] {
            for (local, override_value) in [
                ("", None),
                (", unique=false", Some(false)),
                (", unique=true", Some(true)),
            ] {
                for kind in ["Scrollback", "Command"] {
                    for factory in [false, true] {
                        let args = if kind == "Command" {
                            ", args={'history.exe'}"
                        } else {
                            ""
                        };
                        let definition = format!("{{type='{kind}'{args}{local}}}");
                        let definition = if factory {
                            format!("function(context) return {definition} end")
                        } else {
                            definition
                        };
                        let config =
                            parse(&format!("return {{{global}pickers={{x={definition}}}}}"))
                                .unwrap();
                        let bindings = crate::picker::config::Bindings::compile_with_defaults(
                            config.pickers,
                            config.keys,
                            config.picker_defaults,
                        )
                        .unwrap();
                        let options = bindings
                            .named("x")
                            .unwrap()
                            .resolve(&PickerContext::default())
                            .unwrap();
                        let unique = match options.source {
                            crate::picker::config::Source::Scrollback { unique, .. } => unique,
                            crate::picker::config::Source::Command(options) => options.unique,
                            _ => unreachable!(),
                        };
                        assert_eq!(
                            unique,
                            override_value.unwrap_or(global_value),
                            "{global} {local} {kind} factory={factory}"
                        );
                    }
                }
            }
        }
        let config = parse("return {picker_defaults={unique=true}}").unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_defaults(
            config.pickers,
            config.keys,
            config.picker_defaults,
        )
        .unwrap();
        assert!(matches!(
            bindings
                .named("builtin.lines")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap()
                .source,
            crate::picker::config::Source::Scrollback { unique: true, .. }
        ));
        assert!(parse("return {picker_defaults={unique='yes'}}").is_err());
        assert!(parse("return {picker_defaults={unknown=true}}").is_err());
    }

    #[test]
    fn command_unique_accepts_lua_and_defaults_to_false() {
        for (field, expected) in [
            ("", false),
            (", unique=false", false),
            (", unique=true", true),
        ] {
            let config = parse(&format!("return {{pickers={{history={{type='Command', args={{'history.exe'}}, line_continuation='`'{field}}}}}}}"))
                .unwrap();
            let bindings = crate::picker::config::Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )
            .unwrap();
            let options = bindings
                .named("history")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap();
            let crate::picker::config::Source::Command(options) = options.source else {
                panic!("expected command");
            };
            assert_eq!(options.unique, expected);
        }
    }

    #[test]
    fn scrollback_unique_accepts_lua_and_defaults_to_false() {
        for (field, expected) in [
            ("", false),
            (", unique=false", false),
            (", unique=true", true),
        ] {
            let config = parse(&format!(
                "return {{pickers={{x={{type='Scrollback'{field}}}}}}}"
            ))
            .unwrap();
            let bindings = crate::picker::config::Bindings::compile_with_actions(
                config.pickers,
                config.keys,
                config.picker_defaults,
                config.actions,
            )
            .unwrap();
            let options = bindings
                .named("x")
                .unwrap()
                .resolve(&PickerContext::default())
                .unwrap();
            let crate::picker::config::Source::Scrollback { unique, .. } = options.source else {
                panic!("expected scrollback");
            };
            assert_eq!(unique, expected);
        }
        assert!(parse("return {pickers={x={type='Items', unique=true}}}").is_err());
    }

    #[test]
    fn styled_scrollback_preview_requires_scrollback_source() {
        let config = parse(
            "return {pickers={lines={type='Scrollback', preview={type='Scrollback', rows=8}}}}",
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let options = bindings
            .named("lines")
            .unwrap()
            .resolve(&Default::default())
            .unwrap();
        assert!(matches!(
            options.preview,
            Some(crate::picker::config::Preview::Scrollback { rows: 8, .. })
        ));
        for source in [
            "return {pickers={x={type='FileSystem', preview={type='Scrollback'}}}}",
            "return {pickers={x={type='Scrollback', preview={type='Scrollback', rows=0}}}}",
        ] {
            let config = parse(source).unwrap();
            assert!(
                crate::picker::config::Bindings::compile_with_actions(
                    config.pickers,
                    config.keys,
                    config.picker_defaults,
                    config.actions
                )
                .is_err()
            );
        }
    }

    #[test]
    fn function_picker_uses_cursor_context_and_validates_returned_schema() {
        let config = parse(
            r#"return {
            pickers = {
                dynamic = function(context)
                    if context.line_before_cursor == 'rg test' then
                        return { type = 'Command', args = {'rg', '{query}'},
                            initial_query = 'test', enter_action = 'SendInput' }
                    end
                    return { type = 'Scrollback', regex = 'word', initial_query = context.line }
                end,
            },
            keys = {{ key = 'p', mods = 'ALT', picker = 'dynamic' }},
        }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let entry = bindings.named("dynamic").unwrap();
        assert!(entry.needs_context());
        let command = entry
            .resolve(&PickerContext {
                line: "rg test".into(),
                line_before_cursor: "rg test".into(),
                cursor_column: 7,
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            command.source,
            crate::picker::config::Source::Command(_)
        ));
        assert_eq!(command.params["query"], "test");
        let scrollback = entry
            .resolve(&PickerContext {
                line: "other".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            scrollback.source,
            crate::picker::config::Source::Scrollback { .. }
        ));
        assert_eq!(scrollback.params["query"], "other");
        let config =
            parse("return {pickers={bad=function() return {type='FileSystem', regex='x'} end}}")
                .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        assert!(
            bindings
                .named("bad")
                .unwrap()
                .resolve(&PickerContext::default())
                .is_err()
        );
        let config = parse("local picker={type='Items', action=function() end}; return {pickers={reused=function() return picker end}}") .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let reused = bindings.named("reused").unwrap();
        for _ in 0..2 {
            assert!(
                reused
                    .resolve(&PickerContext::default())
                    .unwrap()
                    .callback
                    .is_some()
            );
        }
    }

    #[test]
    fn function_picker_ignores_text_after_cursor() {
        let config = parse(
            r#"return { pickers = { words = function(context)
            local before = context.line_before_cursor:match('(%S+)$') or ''
            return { type = 'Scrollback', regex = [[\S+]], initial_query = before,
                action = function(app, item)
                    app:replace_prompt(item.value, utf8.len(before) or 0, 0)
                end }
        end } }"#,
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        let options = bindings
            .named("words")
            .unwrap()
            .resolve(&PickerContext {
                line: "PS C:\\src> foobar ghost suggestion".into(),
                line_before_cursor: "PS C:\\src> foo".into(),
                cursor_column: 14,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(options.params["query"], "foo");
        let commands = options
            .callback
            .unwrap()
            .call(
                "replacement",
                "replacement",
                false,
                None,
                None,
                &Default::default(),
            )
            .unwrap();
        assert!(
            matches!(&commands[0], crate::lua_callbacks::Command::ReplacePrompt { text, before: 3, after: 0 } if text == "replacement")
        );
    }

    #[test]
    fn config_discovery_uses_first_file_and_only_falls_back_when_missing() {
        let explicit = Path::new("argument.lua");
        let defaults = vec![
            PathBuf::from("home/nterm.lua"),
            PathBuf::from("exe/nterm.lua"),
        ];
        let loaded = read_config(Some(explicit), &defaults, |path| {
            Ok(path.display().to_string())
        })
        .unwrap()
        .unwrap();
        assert_eq!(loaded.0, explicit);
        let loaded = read_config(None, &defaults, |path| Ok(path.display().to_string()))
            .unwrap()
            .unwrap();
        assert_eq!(loaded.0, defaults[0]);
        let loaded = read_config(None, &defaults, |path| {
            if path == defaults[0] {
                Err(std::io::ErrorKind::NotFound.into())
            } else {
                Ok("return {}".into())
            }
        })
        .unwrap()
        .unwrap();
        assert_eq!(loaded.0, defaults[1]);
        assert!(
            read_config(
                None,
                &defaults,
                |_| Err(std::io::ErrorKind::NotFound.into())
            )
            .unwrap()
            .is_none()
        );
        assert!(
            read_config(Some(explicit), &defaults, |_| Err(
                std::io::ErrorKind::NotFound.into()
            ))
            .is_err()
        );
        assert!(
            read_config(None, &defaults, |_| Err(
                std::io::ErrorKind::PermissionDenied.into()
            ))
            .is_err()
        );
    }

    #[test]
    fn lua_settings_translate_to_ghostty_options() {
        let config = parse(
            r#"local size = 6 * 2
            return { font = { family = "JetBrains Mono", size = size },
                terminal = { scrollback_limit = 0, command = "pwsh.exe" },
                colors = { theme = "Gruvbox Dark" } }"#,
        )
        .unwrap();
        assert_eq!(
            config.ghostty_args().unwrap(),
            [
                "--font-family=",
                "--font-family=JetBrains Mono",
                "--font-size=12",
                "--scrollback-limit-bytes=0",
                "--theme=Gruvbox Dark"
            ]
        );
        assert!(
            parse("return {}")
                .unwrap()
                .ghostty_args()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn floating_padding_accepts_asymmetric_percentages_and_rejects_invalid_sizes() {
        let config = parse(
            "return { floating = { padding = { top = 10, bottom = 20, left = 5, right = 15 } } }",
        )
        .unwrap();
        assert_eq!(
            config.floating.padding.unwrap().validate().unwrap(),
            FloatingPadding {
                top: 10.0,
                bottom: 20.0,
                left: 5.0,
                right: 15.0,
            }
        );
        assert!(
            parse("return { floating = { padding = { left = -1 } } }")
                .unwrap()
                .floating
                .padding
                .unwrap()
                .validate()
                .is_err()
        );
        assert!(
            parse("return { floating = { padding = { left = 50, right = 45 } } }")
                .unwrap()
                .floating
                .padding
                .unwrap()
                .validate()
                .is_err()
        );
        assert!(
            parse("return { floating = { padding = { top = math.huge } } }")
                .unwrap()
                .floating
                .padding
                .unwrap()
                .validate()
                .is_err()
        );
        assert!(parse("return { floating = { padding = { width = 10 } } }").is_err());
    }

    #[test]
    fn rejects_invalid_config_with_source_location() {
        assert!(parse("return {font = {szie = 12}}").is_err());
        assert!(parse("return {terminal = {scrollback_limit = -1}}").is_err());
        assert!(parse("return 12").is_err());
        assert!(parse("return {").err().unwrap().contains("test-config.lua"));
        for source in [
            "return {font = {size = 0}}",
            "return {font = {size = math.huge}}",
            "return {font = {family = ''}}",
            "return {terminal = {command = ''}}",
        ] {
            assert!(parse(source).unwrap().ghostty_args().is_err());
        }
    }

    #[test]
    fn a_remote_is_what_the_configuration_names() {
        let config = parse(
            r#"return { remotes = {
                vm = { address = "me@10.0.0.5", command = "pwsh.exe -NoLogo",
                       daemon = "C:\\Program Files\\nterm\\nterm-daemon.exe" },
                bare = { directory = "C:\\src", session = "work" },
                bad = { address = "-oProxyCommand=calc" },
                unnamed = { session = "two words" },
            } }"#,
        );
        let mut remotes = config.unwrap().remotes;
        let vm = remotes.remove("vm").unwrap().named("vm").unwrap();
        assert_eq!((vm.name.as_str(), vm.address.as_str()), ("vm", "me@10.0.0.5"));
        assert_eq!(vm.command.as_deref(), Some("pwsh.exe -NoLogo"));
        assert_eq!(vm.daemon.as_deref(), Some(r"C:\Program Files\nterm\nterm-daemon.exe"));
        // With no address, its name is one.
        let bare = remotes.remove("bare").unwrap().named("bare").unwrap();
        assert_eq!(bare.address, "bare");
        assert_eq!((bare.directory.as_deref(), bare.session.as_deref()), (Some(r"C:\src"), Some("work")));
        assert!(remotes.remove("unnamed").unwrap().named("unnamed").unwrap_err().contains("session"));
        // None is called what this machine is.
        let error = RemoteConfig::default().named("local").unwrap_err();
        assert_eq!(error, "remotes.local: the name local is this machine's");
        let error = remotes.remove("bad").unwrap().named("bad").unwrap_err();
        assert!(error.starts_with("remotes.bad: address"), "{error}");
        assert!(parse("return { remotes = { vm = { adress = 'x' } } }").is_err());

        // The folders there a workspace can be started in, and how deep.
        let named = |table: &str| {
            let mut remotes = parse(&format!("return {{ remotes = {{ vm = {table} }} }}")).unwrap().remotes;
            remotes.remove("vm").unwrap().named("vm")
        };
        let vm = named("{ new_roots = { 'C:/src', 'D:/work' }, new_depth = 2 }").unwrap();
        assert_eq!((vm.new_roots, vm.new_depth), (vec!["C:/src".to_owned(), "D:/work".to_owned()], Some(2)));
        // Without them, the home folder there, which its daemon knows.
        let vm = named("{}").unwrap();
        assert_eq!((vm.new_roots, vm.new_depth), (vec!["~".to_owned()], None));
        for bad in ["{ new_roots = { '' } }", "{ new_depth = 0 }"] {
            let error = named(bad).unwrap_err();
            assert!(error.starts_with("remotes.vm.new_"), "{bad}: {error}");
        }
        assert!(parse("return { remotes = { vm = { new_roots = 'C:/src' } } }").is_err());

        // Whether its shells may read this machine's clipboard: not unless
        // it says so.
        assert!(!named("{}").unwrap().clipboard_read);
        assert!(!named("{ clipboard_read = 'deny' }").unwrap().clipboard_read);
        assert!(named("{ clipboard_read = 'allow' }").unwrap().clipboard_read);
        assert!(parse("return { remotes = { vm = { clipboard_read = true } } }").is_err());
        assert!(parse("return { remotes = { vm = { clipboard_read = 'ask' } } }").is_err());
    }

    #[test]
    fn a_session_name_is_taken_and_a_bad_one_refused() {
        let passed_on =
            |args: &[&str]| prepare_args(args.iter().map(|arg| arg.to_string()).collect());
        // Refused before anything is chosen.
        for bad in [vec!["app", "--session"], vec!["app", "--session=two words"], vec!["app", "--session", ""]] {
            assert!(passed_on(&bad).unwrap_err().contains("--session"), "{bad:?}");
        }
        // And so is a command to start nterm with: there is none.
        for arg in ["-e", "--"] {
            let said = passed_on(&["app", arg, "child"]).unwrap_err();
            assert!(said.starts_with(arg) && said.contains("not started with a command"), "{said}");
        }
        // Nor is a window started on another machine, however it is asked.
        for bad in [vec!["app", "--remote", "vm"], vec!["app", "--remote=vm"], vec!["app", "--remote"]] {
            assert!(passed_on(&bad).unwrap_err().starts_with("--remote is not taken"), "{bad:?}");
        }
        let named = passed_on(&["app", "--lua-config", "--remote"]);
        assert!(!named.is_err_and(|said| said.contains("is not taken")));
        // After an option nterm passes on it is refused too: nterm reads
        // no value for one. As the value of one of its own it is that.
        assert!(passed_on(&["app", "--command", "-e"]).unwrap_err().contains("not started with a command"));
        let named = passed_on(&["app", "--lua-config", "-e"]);
        assert!(!named.is_err_and(|said| said.contains("not started with a command")));
    }

    #[test]
    fn explicit_path_is_removed_and_cli_overrides_follow_the_lua_ones() {
        let path = std::env::temp_dir().join(format!("nterm-config-{}.lua", std::process::id()));
        std::fs::write(&path, "return {font = {family = 'Lua Font', size = 12}}").unwrap();
        let result = prepare_args(vec![
            "app".into(),
            "--lua-config".into(),
            path.to_string_lossy().into_owned(),
            "--font-family=CLI Font".into(),
            "--font-size=18".into(),
        ]);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            result.unwrap(),
            [
                "app",
                "--copy-on-select=none",
                "--right-click-action=copy",
                "--selection-clear-on-typing=false",
                "--font-family=",
                "--font-family=Lua Font",
                "--font-size=12",
                "--font-family=",
                "--font-family=CLI Font",
                "--font-size=18"
            ]
        );
    }

    #[test]
    fn picker_factories_receive_shell_cwd() {
        let config = parse(
            "return { pickers = { here = function(context) return { type = 'Items', initial_query = context.cwd or 'none', items = { { text = 'x', value = 'x' } } } end } }",
        )
        .unwrap();
        let bindings = crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap();
        for (cwd, expected) in [
            (Some("/home/user/project"), "/home/user/project"),
            (None, "none"),
        ] {
            let options = bindings
                .named("here")
                .unwrap()
                .resolve(&PickerContext {
                    cwd: cwd.map(str::to_owned),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(options.params["query"], expected);
        }
    }

    fn compile(config: AppConfig) -> crate::picker::config::Bindings {
        crate::picker::config::Bindings::compile_with_actions(
            config.pickers,
            config.keys,
            config.picker_defaults,
            config.actions,
        )
        .unwrap()
    }

    #[test]
    fn lua_modules_load_only_from_absolute_directories() {
        let config = std::env::temp_dir().join("nterm.lua");
        let path = crate::preview_worker::module_path(&config);
        let templates: Vec<_> = path.split(';').collect();
        // The config's own directory comes first, so it can override bundled modules.
        assert_eq!(
            Path::new(templates[0]),
            std::env::temp_dir().join("?.lua").as_path()
        );
        assert!(templates.iter().all(|t| Path::new(t).is_absolute()));
        let lua = Lua::new();
        crate::preview_worker::set_module_path(&lua, &path).unwrap();
        let (search, native): (String, String) = lua
            .load("return package.path, package.cpath")
            .eval()
            .unwrap();
        assert_eq!(search, path);
        assert_eq!(native, "");
    }

    #[test]
    fn config_requires_modules_from_its_directory() {
        let directory =
            std::env::temp_dir().join(format!("ghostty-lua-modules-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("extra.lua"),
            "return { picker = { type = 'Items', items = { { text = 'module', value = 'x' } } } }",
        )
        .unwrap();
        let config = AppConfig::parse(
            "return { pickers = { extra = require('extra').picker } }",
            &directory.join("nterm.lua"),
        );
        std::fs::remove_dir_all(&directory).unwrap();
        let bindings = compile(config.unwrap());
        assert!(bindings.named("extra").is_some());
        // Lua's default ./?.lua is gone, so a missing module is an error.
        assert!(parse("return { x = require('extra') }").is_err());
    }

    #[test]
    fn bundled_clipboard_module_sends_the_picture_and_pastes_its_path() {
        use crate::lua_callbacks::Command;
        let bindings = compile(
            parse(
                r#"
                local clipboard = require('nterm.clipboard')
                return { actions = {
                  Paste = { label = 'Paste picture', action = clipboard.paste_image() },
                  Quoted = { label = 'Quoted', action = clipboard.paste_image {
                    format = function(path) return '"' .. path .. '"' end } },
                } }
                "#,
            )
            .unwrap(),
        );
        let run = |name: &str| bindings.lua_action(name).unwrap().callback.call_action(String::new()).unwrap();
        let one = |mut commands: Vec<Command>| {
            assert_eq!(commands.len(), 1, "{commands:?}");
            commands.remove(0)
        };
        let clipboard = |name: &str| {
            let Command::Clipboard { kinds, then } = one(run(name)) else { panic!("no clipboard read") };
            assert_eq!(kinds, crate::clipboard::Kinds { image: true, ..Default::default() });
            then
        };
        let picture = || crate::clipboard::Clip { image: Some(vec![0x89, b'P', 0, 7]), ..Default::default() };

        // The picture is sent as it is, and the path the daemon gives pasted.
        let Command::SendFile { bytes, extension, then } = one(clipboard("Paste").clipboard(Ok(picture())).unwrap())
        else {
            panic!("not sent")
        };
        assert_eq!((bytes, extension.as_str()), (vec![0x89, b'P', 0, 7], "png"));
        let pasted = one(then.kept(Ok(r"C:\kept\pasted-1-2-3.png".into())).unwrap());
        assert!(matches!(&pasted, Command::Paste(text) if text == r"C:\kept\pasted-1-2-3.png"), "{pasted:?}");

        // What is pasted is the format's.
        let Command::SendFile { then, .. } = one(clipboard("Quoted").clipboard(Ok(picture())).unwrap()) else {
            panic!("not sent")
        };
        assert!(matches!(one(then.kept(Ok("p".into())).unwrap()), Command::Paste(text) if text == "\"p\""));

        // No picture, a clipboard that cannot be read, a file not kept: said.
        let said = |command: Command, wanted: &str| {
            assert!(matches!(&command, Command::ShowToast { message, .. } if message.contains(wanted)), "{command:?}");
        };
        said(one(clipboard("Paste").clipboard(Ok(Default::default())).unwrap()), "no picture");
        said(one(clipboard("Paste").clipboard(Err("held".into())).unwrap()), "held");
        let Command::SendFile { then, .. } = one(clipboard("Paste").clipboard(Ok(picture())).unwrap()) else {
            panic!("not sent")
        };
        said(one(then.kept(Err("older".into())).unwrap()), "older");
    }

    #[test]
    fn bundled_claude_module_asks_with_the_terminal_rows_and_types_a_suggestion() {
        use crate::lua_callbacks::Command;
        let config = parse(
            r#"
            local claude = require('nterm.claude')
            -- What is asked has the rows in it, and nothing extra without them.
            assert(claude.question('why?', '') == 'why?')
            assert(claude.question('why?', 'a\nb') == 'Recent terminal output:\na\nb\n\nQuestion: why?')
            local request = claude.request('list big files', 'PS C:\\src> dir', 3)
            assert(request:find('Suggest exactly 3 shell commands that do this:\nlist big files\n', 1, true) == 1, request)
            assert(request:find('Terminal output:\nPS C:\\src> dir', 1, true), request)
            assert(not claude.request('x', ''):find('Terminal output', 1, true))
            assert(claude.request('x', ''):find('exactly 10 ', 1, true))

            -- Claude's stream: pieces of text, an error said, the rest nothing.
            assert(claude.answer_line('{"type":"stream_event","event":{"delta":{"text":"Hi"}}}') == 'Hi')
            assert(claude.answer_line('{"type":"stream_event","event":{}}') == nil)
            assert(claude.answer_line('{"type":"result","is_error":true,"result":"no"}') == '\n\nError: no\n')
            assert(claude.answer_line('{"type":"system"}') == nil)
            assert(claude.answer_line('not json') == 'not json\n')

            -- The pages: the parameter is the last argument, after the flags.
            local answer = claude.answer { model = 'm', flags = { '--x' } }
            assert(answer.args[1] == 'claude' and answer.args[#answer.args] == '{question}')
            assert(answer.args[#answer.args - 1] == '--x' and answer.args[#answer.args - 2] == 'm')
            local suggestions = claude.suggestions { program = 'c', position = 'Center' }
            assert(suggestions.args[1] == 'c' and suggestions.args[#suggestions.args] == '{request}')
            assert(suggestions.args[#suggestions.args - 1] == claude.suggestions_model)
            assert(suggestions.position == 'Center' and suggestions.sort == 'SourceOrder')
            assert(not pcall(claude.ask), 'a prompt needs its page')

            return { pickers = {
              Ask = claude.ask { page = 'Answer' },
              Answer = claude.answer(),
              Suggest = claude.suggest { page = 'Suggestions', count = 4 },
              Suggestions = claude.suggestions(),
            } }
            "#,
        )
        .unwrap();
        let bindings = compile(config);
        let context = PickerContext {
            line_before_cursor: "PS C:\\src> git".into(),
            recent_lines: vec!["PS C:\\src> cargo test".into(), "error[E0308]".into()],
            ..Default::default()
        };
        let enter = |name: &str, value: &str| {
            let callback = match bindings.named(name).unwrap().open(&context).unwrap() {
                crate::picker::config::PageOptions::Prompt(options) => {
                    let crate::picker::config::PromptAction::Lua(callback) = options.action else {
                        panic!("{name}: not a Lua action")
                    };
                    callback
                }
                crate::picker::config::PageOptions::Picker(options) => options.callback.unwrap(),
                crate::picker::config::PageOptions::Output(_) => panic!("{name}: an output page"),
            };
            callback.call(value, value, false, None, None, &Default::default()).unwrap()
        };

        // Each prompt pushes its page, with the rows in what it is asked.
        let commands = enter("Ask", "what failed?");
        let [Command::PushPicker { name, params }] = &commands[..] else { panic!("{commands:?}") };
        assert_eq!(name, "Answer");
        assert_eq!(
            params["question"],
            "Recent terminal output:\nPS C:\\src> cargo test\nerror[E0308]\n\nQuestion: what failed?"
        );
        let commands = enter("Suggest", "undo the last commit");
        let [Command::PushPicker { name, params }] = &commands[..] else { panic!("{commands:?}") };
        assert_eq!(name, "Suggestions");
        let request = &params["request"];
        assert!(request.starts_with("Suggest exactly 4 shell commands that do this:\nundo the last commit\n"), "{request}");
        assert!(request.ends_with("Terminal output:\nPS C:\\src> cargo test\nerror[E0308]"), "{request}");

        // Nothing typed asks nothing.
        assert!(enter("Ask", "").is_empty());
        assert!(enter("Suggest", "").is_empty());

        // A suggestion is typed at the cursor; what is there stays.
        let commands = enter("Suggestions", "git reset --soft HEAD~1");
        assert!(
            matches!(&commands[..], [Command::ReplacePrompt { text, before: 0, after: 0 }] if text == "git reset --soft HEAD~1"),
            "{commands:?}"
        );
        assert!(bindings.named("Answer").is_some());
    }

    #[test]
    fn bundled_github_module_asks_github_and_opens_a_workspace_for_a_repository() {
        use crate::lua_callbacks::Command;
        use crate::terminal::{workspace::Request, workspace_ui::HostRequest};
        // A root with one repository's folder in it already.
        let root = std::env::temp_dir().join(format!("nterm-github-{}", std::process::id()));
        std::fs::create_dir_all(root.join("here")).unwrap();
        let root_said = root.to_string_lossy().replace('\\', "/");
        let config = parse(&format!(
            r#"
            local github = require('nterm.github')
            -- What is typed is in the script only as part of a URL.
            local script = github.script("fuzzy 'x'; rm $y", 7)
            assert(script:find("per_page=7&q=fuzzy%20%27x%27%3B%20rm%20%24y'", 1, true), script)
            assert(not script:find('rm $y', 1, true))
            -- A row's repository, and no path or command from one that is not.
            local owner, name = github.repository('junegunn/fzf\t1\tGo\tA finder')
            assert(owner == 'junegunn' and name == 'fzf')
            for _, row in ipairs({{ 'a/..\t', 'a/b c\t', "a/b';x\t", 'a\t', 'a/b' }}) do
              assert(github.repository(row) == nil, row)
            end
            assert(not pcall(github.repos), 'the picker needs its root')
            return {{ pickers = {{
              GitHub = github.search(),
              ['GitHub repos'] = github.repos {{ root = '{root_said}/' }},
            }} }}
            "#
        ))
        .unwrap();
        let bindings = compile(config);
        let context = PickerContext::default();
        let enter = |name: &str, value: &str| {
            let callback = match bindings.named(name).unwrap().open(&context).unwrap() {
                crate::picker::config::PageOptions::Prompt(options) => {
                    let crate::picker::config::PromptAction::Lua(callback) = options.action else {
                        panic!("{name}: not a Lua action")
                    };
                    callback
                }
                crate::picker::config::PageOptions::Picker(options) => options.callback.unwrap(),
                crate::picker::config::PageOptions::Output(_) => panic!("{name}: an output page"),
            };
            let mut asked = Vec::new();
            let commands = callback
                .with_host(
                    &mut |request| {
                        let HostRequest::Workspace(Request::Create(options)) = request else { panic!("not a workspace") };
                        asked.push(options);
                        Ok(serde_json::Value::Null)
                    },
                    || callback.call(value, value, false, None, None, &Default::default()),
                )
                .unwrap();
            (commands, asked)
        };

        // The prompt shows what GitHub finds, and nothing for nothing typed.
        let (commands, _) = enter("GitHub", "fuzzy finder");
        let [Command::PushPicker { name, params }] = &commands[..] else { panic!("{commands:?}") };
        assert_eq!(name, "GitHub repos");
        assert!(params["script"].contains("&q=fuzzy%20finder'"), "{}", params["script"]);
        assert!(enter("GitHub", "  ").0.is_empty());

        // A repository that is there: a workspace in its folder, gone to.
        let (_, asked) = enter("GitHub repos", "someone/here\t1\tRust\tIt is there");
        let [options] = &asked[..] else { panic!("{asked:?}") };
        let [pane] = &options.panes.as_deref().unwrap()[..] else { panic!("{options:?}") };
        assert!(options.select);
        assert_eq!((pane.cwd.clone(), pane.command.clone()), (Some(format!("{root_said}/here")), None));

        // One that is not: a shell in the root that clones it and goes in.
        let (_, asked) = enter("GitHub repos", "someone/absent\t1\tRust\tIt is not");
        let [options] = &asked[..] else { panic!("{asked:?}") };
        let [pane] = &options.panes.as_deref().unwrap()[..] else { panic!("{options:?}") };
        assert_eq!(pane.cwd.as_deref(), Some(root_said.as_str()));
        let command = pane.command.as_deref().unwrap();
        assert!(command.contains("git clone 'https://github.com/someone/absent.git'"), "{command}");
        assert!(command.contains(&format!("'{root_said}/absent'")), "{command}");

        // A row that is no repository's asks for nothing.
        assert!(enter("GitHub repos", "not a row").1.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundled_gitlab_module_asks_a_gitlab_with_a_kept_token_and_clones_from_it() {
        use crate::lua_callbacks::Command;
        use crate::terminal::{workspace::Request, workspace_ui::HostRequest};
        let root = std::env::temp_dir().join(format!("nterm-gitlab-{}", std::process::id()));
        std::fs::create_dir_all(root.join("here")).unwrap();
        let root_said = root.to_string_lossy().replace('\\', "/");
        let config = parse(&format!(
            r#"
            local gitlab = require('nterm.gitlab')
            local github = require('nterm.github')
            -- What is typed is in the script only as part of a URL, and it
            -- has no double quote: it is one argument of a command line.
            local script = gitlab.script("fuzzy 'x'; rm $y", {{ host = 'https://git.example.com:8443', most = 7 }})
            assert(script:find("'https://git.example.com:8443/api/v4/projects?simple=true&order_by=star_count&per_page=7&search=fuzzy%20%27x%27%3B%20rm%20%24y'", 1, true), script)
            assert(not script:find('rm $y', 1, true) and not script:find('"', 1, true), script)
            -- With no credential named the token is the environment's, and
            -- nothing is asked of Credential Manager.
            assert(script:find('$t = $env:GITLAB_TOKEN', 1, true) and not script:find('Get-StoredCredential', 1, true), script)
            assert(gitlab.script('x'):find("'https://gitlab.com/api/v4/", 1, true))
            -- With one, it is read as the script runs, before the
            -- environment's: its name is in the script, and no token is.
            local kept = gitlab.script('x', {{ credential = 'nterm-gitlab' }})
            local read = kept:find("Get-StoredCredential -Target 'nterm-gitlab'", 1, true)
            local loaded = kept:find('Import-Module CredentialManager', 1, true)
            assert(loaded and loaded < read, kept)
            assert(read and read < kept:find('$env:GITLAB_TOKEN', 1, true), kept)
            assert(not kept:find('"', 1, true), kept)
            -- One kept already, under a name with a path or an address in it.
            for _, name in ipairs({{ 'gitlab.host.net/api-token', 'git:https://gitlab.host.net', 'me@gitlab' }}) do
              assert(gitlab.script('x', {{ credential = name }}):find("-Target '" .. name .. "'", 1, true), name)
            end
            local hub = github.script('x', nil, 'nterm-github')
            assert(hub:find("Get-StoredCredential -Target 'nterm-github'", 1, true) and hub:find('$env:GH_TOKEN', 1, true), hub)
            -- Neither a name nor an address goes into a script as PowerShell.
            for _, name in ipairs({{ "a'; rm", 'a b', '', 'a$b', 'a`b', 'a"b', 7 }}) do
              assert(not pcall(gitlab.script, 'x', {{ credential = name }}), tostring(name))
            end
            for _, host in ipairs({{ 'http://gitlab.com', 'https://gitlab.com/', "https://a';x", 'https://a/b', 'gitlab.com', 7 }}) do
              assert(not pcall(gitlab.script, 'x', {{ host = host }}), tostring(host))
              assert(not pcall(gitlab.search, {{ host = host }}), tostring(host))
              assert(not pcall(gitlab.repos, {{ host = host, root = '{root_said}' }}), tostring(host))
            end
            -- A row's project, in a group or in groups inside one, and no
            -- path or command from one that is not.
            local path, name = gitlab.repository('group/sub/project\t1\tA project')
            assert(path == 'group/sub/project' and name == 'project')
            path, name = gitlab.repository('someone/fzf\t1\t')
            assert(path == 'someone/fzf' and name == 'fzf')
            for _, row in ipairs({{ 'a/..\t', 'a/b c\t', "a/b';x\t", 'a\t', 'a/b', 'a//b\t', '/a\t', 'a/\t', '../a\t' }}) do
              assert(gitlab.repository(row) == nil, row)
            end
            assert(not pcall(gitlab.repos), 'the picker needs its root')
            -- Where a project is cloned from: over https, or over ssh at
            -- the name the address has, without its port, or where it says.
            assert(gitlab.remote() == 'https://gitlab.com/' and gitlab.remote(nil, false) == 'https://gitlab.com/')
            assert(gitlab.remote('https://git.example.com:8443') == 'https://git.example.com:8443/')
            assert(gitlab.remote('https://git.example.com:8443', true) == 'git@git.example.com:')
            assert(gitlab.remote(nil, 'ssh://git@gitlab.com:2222') == 'ssh://git@gitlab.com:2222/')
            assert(gitlab.remote(nil, 'ssh://me_2@gitlab.com') == 'ssh://me_2@gitlab.com/')
            for _, ssh in ipairs({{ 'git@gitlab.com', 'ssh://gitlab.com', 'ssh://git@gitlab.com/', "ssh://git@a';x", 'ssh://git@a:b', '', 7 }}) do
              assert(not pcall(gitlab.remote, nil, ssh), tostring(ssh))
              assert(not pcall(gitlab.repos, {{ ssh = ssh, root = '{root_said}' }}), tostring(ssh))
            end
            -- Asked by the PowerShell a Windows has of its own, which the
            -- module that reads a credential was made for.
            local shell = package.config:sub(1, 1) == string.char(92) and 'powershell' or 'pwsh'
            assert(gitlab.repos({{ root = '{root_said}' }}).args[1] == shell)
            assert(github.repos({{ root = '{root_said}' }}).args[1] == shell)
            -- What is answered is read as UTF-8, whatever asks.
            assert(script:find('[Text.Encoding]::UTF8.GetString(', 1, true) and script:find('Tls12', 1, true), script)
            local ours = {{ host = 'https://git.example.com', credential = 'nterm-gitlab', root = '{root_said}/' }}
            return {{ pickers = {{
              GitLab = gitlab.search(ours),
              ['GitLab repos'] = gitlab.repos(ours),
              ['GitLab over ssh'] = gitlab.repos({{ host = ours.host, ssh = true, root = ours.root }}),
            }} }}
            "#
        ))
        .unwrap();
        let bindings = compile(config);
        let context = PickerContext::default();
        let enter = |name: &str, value: &str| {
            let callback = match bindings.named(name).unwrap().open(&context).unwrap() {
                crate::picker::config::PageOptions::Prompt(options) => {
                    let crate::picker::config::PromptAction::Lua(callback) = options.action else {
                        panic!("{name}: not a Lua action")
                    };
                    callback
                }
                crate::picker::config::PageOptions::Picker(options) => options.callback.unwrap(),
                crate::picker::config::PageOptions::Output(_) => panic!("{name}: an output page"),
            };
            let mut asked = Vec::new();
            let commands = callback
                .with_host(
                    &mut |request| {
                        let HostRequest::Workspace(Request::Create(options)) = request else { panic!("not a workspace") };
                        asked.push(options);
                        Ok(serde_json::Value::Null)
                    },
                    || callback.call(value, value, false, None, None, &Default::default()),
                )
                .unwrap();
            (commands, asked)
        };

        // The prompt shows what that GitLab finds, asked with the token kept.
        let (commands, _) = enter("GitLab", "fuzzy finder");
        let [Command::PushPicker { name, params }] = &commands[..] else { panic!("{commands:?}") };
        assert_eq!(name, "GitLab repos");
        let script = &params["script"];
        assert!(script.contains("'https://git.example.com/api/v4/projects?") && script.contains("&search=fuzzy%20finder'"), "{script}");
        assert!(script.contains("-Target 'nterm-gitlab'"), "{script}");
        assert!(enter("GitLab", "  ").0.is_empty());

        // A project that is there, by its own name: a workspace in its folder.
        let (_, asked) = enter("GitLab repos", "group/sub/here\t1\tIt is there");
        let [options] = &asked[..] else { panic!("{asked:?}") };
        let [pane] = &options.panes.as_deref().unwrap()[..] else { panic!("{options:?}") };
        assert_eq!((pane.cwd.clone(), pane.command.clone()), (Some(format!("{root_said}/here")), None));

        // One that is not: cloned from that GitLab, by its whole path.
        let (_, asked) = enter("GitLab repos", "group/sub/absent\t1\tIt is not");
        let [options] = &asked[..] else { panic!("{asked:?}") };
        let [pane] = &options.panes.as_deref().unwrap()[..] else { panic!("{options:?}") };
        assert_eq!(pane.cwd.as_deref(), Some(root_said.as_str()));
        let command = pane.command.as_deref().unwrap();
        assert!(command.contains("git clone 'https://git.example.com/group/sub/absent.git'"), "{command}");
        assert!(command.contains(&format!("'{root_said}/absent'")), "{command}");

        // And over ssh, when the picker was told to.
        let (_, asked) = enter("GitLab over ssh", "group/sub/absent\t1\tIt is not");
        let [options] = &asked[..] else { panic!("{asked:?}") };
        let [pane] = &options.panes.as_deref().unwrap()[..] else { panic!("{options:?}") };
        let command = pane.command.as_deref().unwrap();
        assert!(command.contains("git clone 'git@git.example.com:group/sub/absent.git'"), "{command}");

        assert!(enter("GitLab repos", "not a row").1.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bundled_git_module_quotes_and_parses_and_builds_pickers() {
        use crate::lua_callbacks::Command;
        let config = parse(
            r#"
            local git = require('nterm.git')
            local cursor = require('nterm.cursor')
            local posix = { quote = git.quote.posix }
            local powershell = { quote = git.quote.powershell }
            assert(git.quote.posix('feature/x') == 'feature/x')
            assert(git.quote.posix('$(touch${IFS}x)') == "'$(touch${IFS}x)'")
            assert(git.quote.posix("it's") == [['it'\''s']])
            assert(git.quote.powershell("it's") == "'it''s'")
            assert(git.quote.powershell('a\u{2019}b') == "'a\u{2019}\u{2019}b'")
            -- PowerShell leaves a safe name bare, as POSIX does.
            for _, bare in ipairs({ 'main', 'feature/x-1', [[C:\src\a.txt]], '.\\b', '~/c', 'v1.2', 'a:b' }) do
              assert(git.quote.powershell(bare) == bare, bare)
            end
            for name, quoted in pairs({ ['-x'] = "'-x'", ['stash@{0}'] = "'stash@{0}'", ['a b'] = "'a b'",
                ['$x'] = "'$x'", ['a;b'] = "'a;b'", ['@x'] = "'@x'", ['\u{e9}'] = "'\u{e9}'" }) do
              assert(git.quote.powershell(name) == quoted, name)
            end

            -- The word before the cursor: not a prompt that ends in > $ # % or
            -- a space.
            local function word(before)
              return cursor.word({ line = before, line_before_cursor = before })
            end
            for _, prompt in ipairs({ [[C:\src>]], [[PS C:\> ]], 'me@host:~$ ', '[me@host src]$ ', '% ', '' }) do
              local w = word(prompt)
              assert(w.text == '' and w.erase == 0 and w.space == '', prompt)
            end
            local w = word([[PS C:\src> git switch feat/x]])
            assert(w.text == 'feat/x' and w.erase == 6 and w.space == '')
            w = word([[PS C:\src> cargo te]])
            assert(w.text == 'te' and w.erase == 2)
            w = word('$ git st')
            assert(w.text == 'st' and w.erase == 2)
            -- cmd's prompt ends in > with no space, and is not the word.
            w = word([[C:\src>git sw]])
            assert(w.text == 'sw' and w.erase == 2)
            w = word([[C:\src>foo]])
            assert(w.text == 'foo' and w.erase == 3)
            -- A prompt ending in another character with no space is taken in.
            w = word('\u{276f}git')
            assert(w.text == '\u{276f}git' and w.erase == 4)
            -- A quote opens the word only after a space or at the line's start.
            w = word("$ echo it's")
            assert(w.text == 's' and w.erase == 1)
            w = word("'ab")
            assert(w.text == 'ab' and w.erase == 3)
            w = word('$ git log main..')
            assert(w.text == 'main..' and w.erase == 6)
            w = word('$ echo \u{e9}t\u{e9}')
            assert(w.text == '\u{e9}t\u{e9}' and w.erase == 3)
            -- A quote opening the word is erased with it, and not searched for.
            w = word("$ git add 'new")
            assert(w.text == 'new' and w.erase == 4)
            w = word('$ git add "new')
            assert(w.text == 'new' and w.erase == 4)
            -- An option is not a word: what is chosen goes after it.
            w = word('$ git commit --fixup')
            assert(w.text == '' and w.erase == 0 and w.space == ' ')
            assert(git.unquote_path('plain name.txt') == 'plain name.txt')
            assert(git.unquote_path('"a\\tb \\"q\\" \\\\"') == 'a\tb "q" \\')
            assert(git.unquote_path('"\\303\\251.txt"') == '\u{e9}.txt')
            local code, path = git.status_entry('R  old.txt -> "new\\tname.txt"')
            assert(code == 'R ' and path == 'new\tname.txt')
            code, path = git.status_entry('?? "new file.txt"')
            assert(code == '??' and path == 'new file.txt')
            code, path = git.status_entry(' M src/app.rs')
            assert(code == ' M' and path == 'src/app.rs')
            return { pickers = {
              commits = git.commits(),
              branches = git.branches(),
              status = git.status(),
              cherry_pick = git.cherry_pick(),
              cherry_pick_commits = git.cherry_pick_commits(),
              stashes = git.stashes(),
              reflog = git.reflog(),
              file_history = git.file_history(),
              file_history_commits = git.file_history_commits(),
              fixups = git.fixups(),
              tags = git.tags(),
              posix_branches = git.branches(posix),
              posix_status = git.status(posix),
              powershell_stashes = git.stashes(powershell),
              powershell_tags = git.tags(powershell),
            } }
            "#,
        )
        .unwrap();
        let bindings = compile(config);

        // Each picker opens filtered by the word before the cursor, and Enter
        // puts what was chosen in its place: what the query is, and what a
        // row's Enter does, with the cursor after `before`.
        let enter = |name: &str, before: &str, row: &str| {
            let context = PickerContext {
                line: before.into(),
                line_before_cursor: before.into(),
                ..Default::default()
            };
            let options = bindings.named(name).unwrap().resolve(&context).unwrap();
            let commands = options.callback.unwrap().call(row, row, false, None, None, &Default::default()).unwrap();
            (options.params.get("query").cloned().unwrap_or_default(), commands)
        };
        let replaced = |(query, commands): (String, Vec<Command>)| match &commands[..] {
            [Command::ReplacePrompt { text, before, after: 0 }] => (query, text.clone(), *before),
            _ => panic!("{commands:?}"),
        };
        let commit = "abc1234\t2026-01-01\tmain\tA\tSubject";
        let log_row = "abc1234\t2026-01-01\tA\tSubject";
        // A hash goes in bare, in place of a partial one.
        assert_eq!(replaced(enter("commits", "$ git show ab", commit)), ("ab".into(), "abc1234".into(), 2));
        assert_eq!(replaced(enter("reflog", "$ git reset ", "abc1234\tHEAD@{0}\t2026-01-01\tx")), ("".into(), "abc1234".into(), 0));
        assert_eq!(replaced(enter("fixups", "$ git commit --fixup ", log_row)), ("".into(), "abc1234".into(), 0));
        // At an empty prompt, it is only typed: nothing is erased, so there
        // are no backspaces for the shell to ring its bell at.
        for prompt in [r"C:\src>", r"PS C:\src> ", "me@host:~$ "] {
            assert_eq!(replaced(enter("commits", prompt, commit)), ("".into(), "abc1234".into(), 0), "{prompt}");
        }
        // An option before the cursor stays, and what is chosen goes after it.
        assert_eq!(replaced(enter("fixups", "$ git commit --fixup", log_row)), ("".into(), " abc1234".into(), 0));
        // Names are quoted when they need it; a remote branch is as listed.
        let branch = |name: &str, place: &str| format!(" \t{name}\t{place}\t2026-01-01\tA\tS");
        assert_eq!(
            replaced(enter("posix_branches", "$ git switch fe", &branch("origin/feat/x", "remote"))),
            ("fe".into(), "origin/feat/x".into(), 2)
        );
        assert_eq!(
            replaced(enter("posix_branches", "$ git switch ", &branch("it's", "local"))),
            ("".into(), r"'it'\''s'".into(), 0)
        );
        assert_eq!(
            replaced(enter("posix_status", "$ git add 'new", "?? \"new file.txt\"")),
            ("new".into(), "'new file.txt'".into(), 4)
        );
        assert_eq!(
            replaced(enter("powershell_stashes", "PS C:\\> git stash apply ", "stash@{0}\t2026-01-01\tWIP")),
            ("".into(), "'stash@{0}'".into(), 0)
        );
        assert_eq!(replaced(enter("powershell_tags", "PS C:\\> git show v", "v1\t2026-01-01\tS")), ("v".into(), "v1".into(), 1));
        // Step 2 replaces the word too, but does not open filtered by it:
        // that was step 1's query.
        assert_eq!(replaced(enter("cherry_pick_commits", "$ git cherry-pick fe", log_row)), ("".into(), "abc1234".into(), 2));
        assert_eq!(replaced(enter("file_history_commits", "$ git show src/a", log_row)), ("".into(), "abc1234".into(), 5));
        let (query, commands) = enter("cherry_pick", "$ git cherry-pick fe", &branch("feature/x", "local"));
        assert_eq!(query, "fe");
        assert!(
            matches!(&commands[..], [Command::ReplacePicker { name, params }]
                if name == "Git cherry-pick commits" && params["range"] == "HEAD...feature/x"),
            "{commands:?}"
        );
        // A row that is not one does nothing.
        assert!(enter("commits", "$ ", "not a row").1.is_empty());

        let Some(repository) = git_fixture() else {
            return;
        };
        let context = PickerContext {
            line: "$ git log b.txt".into(),
            line_before_cursor: "$ git log b.txt".into(),
            ..Default::default()
        };
        // Picker, column count (None: plain lines) and the expected rows.
        let expected: [(&str, Option<usize>, &[&str]); 11] = [
            (
                "commits",
                Some(5),
                &["second on main", "feature two", "feature one", "first"],
            ),
            ("branches", Some(6), &["main", "feature/x", "base"]),
            (
                "status",
                None,
                &[" M a.txt", "A  d.txt", "?? \"new file.txt\""],
            ),
            ("cherry_pick", Some(6), &["main", "feature/x", "base"]),
            // "feature one" is already on main, so only "feature two" is offered.
            ("cherry_pick_commits", Some(4), &["feature two"]),
            ("stashes", Some(3), &["work in progress"]),
            ("reflog", Some(4), &["HEAD@{0}"]),
            // Tracked files, including the staged d.txt but not untracked ones.
            ("file_history", None, &["a.txt", "b.txt", "d.txt"]),
            ("file_history_commits", Some(4), &["second on main"]),
            ("fixups", Some(4), &["second on main"]),
            ("tags", Some(3), &["v1\t"]),
        ];
        let params = std::collections::BTreeMap::from([
            ("range".to_owned(), "HEAD...feature/x".to_owned()),
            ("path".to_owned(), "b.txt".to_owned()),
        ]);
        for (name, columns, rows) in expected {
            let options = bindings.named(name).unwrap().resolve(&context).unwrap();
            if name == "file_history" {
                // The word at the cursor starts the file search.
                assert_eq!(options.params["query"], "b.txt");
            }
            let crate::picker::config::Source::Command(command) = &options.source else {
                panic!("{name} should be a Command picker");
            };
            assert_eq!(command.args[0], "git", "{name} runs git directly");
            assert_eq!(
                command.columns.as_ref().map(|c| c.names.len()),
                columns,
                "{name}"
            );
            let args: Vec<_> = command
                .args
                .iter()
                .map(
                    |arg| match arg.strip_prefix('{').and_then(|a| a.strip_suffix('}')) {
                        Some(key) => params[key].clone(),
                        None => arg.clone(),
                    },
                )
                .collect();
            let output = std::process::Command::new(&args[0])
                .args(&args[1..])
                .current_dir(&repository)
                .output()
                .unwrap();
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(
                output.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let lines: Vec<_> = stdout.lines().filter(|line| !line.is_empty()).collect();
            if name != "reflog" {
                assert_eq!(lines.len(), rows.len(), "{name}: {stdout}");
            }
            // The fixture's commits share a timestamp, so order is not checked.
            for row in rows {
                assert!(
                    lines.iter().any(|line| line.contains(row)),
                    "{name}: no row contains {row:?} in {stdout}"
                );
            }
            for line in &lines {
                if let Some(columns) = columns {
                    assert_eq!(line.split('\t').count(), columns, "{name}: {line:?}");
                }
                assert!(!line.contains("refs/"), "{name}: {line:?}");
            }
        }
        std::fs::remove_dir_all(&repository).unwrap();
    }

    /// A scratch repository: main with a commit cherry-picked from feature/x,
    /// main tracking base, a tag, a stash, and staged, modified and untracked
    /// files. None when git is not installed.
    fn git_fixture() -> Option<PathBuf> {
        let directory =
            std::env::temp_dir().join(format!("ghostty-git-module-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "advice.detachedHead=false",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(args)
                .current_dir(&directory)
                .output()
        };
        if git(&["init", "-q"]).is_err() {
            eprintln!("git is not installed; skipping the output check");
            return None;
        }
        let write = |name: &str, text: &str| std::fs::write(directory.join(name), text).unwrap();
        let run = |args: &[&str]| {
            let output = git(args).unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        write("a.txt", "one\n");
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "first"]);
        run(&["branch", "base"]);
        run(&["switch", "-q", "-c", "feature/x"]);
        write("b.txt", "b\n");
        run(&["add", "b.txt"]);
        run(&["commit", "-q", "-m", "feature one"]);
        write("c.txt", "c\n");
        run(&["add", "c.txt"]);
        run(&["commit", "-q", "-m", "feature two"]);
        run(&["switch", "-q", "main"]);
        // Same change as "feature one", so --cherry-pick hides it.
        write("b.txt", "b\n");
        run(&["add", "b.txt"]);
        run(&["commit", "-q", "-m", "second on main"]);
        run(&["tag", "-a", "v1", "-m", "release one"]);
        run(&["branch", "--set-upstream-to=base"]);
        write("a.txt", "stashed\n");
        run(&["stash", "push", "-q", "-m", "work in progress"]);
        write("a.txt", "changed\n");
        write("d.txt", "d\n");
        run(&["add", "d.txt"]);
        write("new file.txt", "untracked\n");
        Some(directory)
    }
}

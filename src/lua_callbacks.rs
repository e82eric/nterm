//! Lua callbacks and the queued Ghostty commands they produce.
//! Shared by named actions, picker selections, item providers, and previews.

use crate::ghostty_ffi::{SnapshotCell, SnapshotCellRange};
use mlua::{Lua, LuaSerdeExt, RegistryKey, Table, UserData, UserDataMethods};
use serde::Deserialize;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(crate) struct Callback {
    pub(crate) lua: Rc<Lua>,
    pub(crate) key: RegistryKey,
    pub(crate) name: String,
}

pub(crate) struct ItemsProvider {
    pub(crate) lua: Rc<Lua>,
    pub(crate) key: RegistryKey,
}

pub(crate) struct PreviewResolver {
    pub(crate) lua: Rc<Lua>,
    pub(crate) key: RegistryKey,
    pub(crate) name: String,
    pub(crate) worker: Option<crate::preview_worker::Worker>,
}
#[derive(Deserialize)]
pub(crate) enum PreviewOutput {
    Text,
    Ansi,
    Image,
}
fn default_preview_output() -> PreviewOutput {
    PreviewOutput::Ansi
}
fn default_success_codes() -> Vec<i32> {
    vec![0]
}
#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum ResolvedPreviewSpec {
    Text {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        lines: Option<Vec<String>>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        extension: Option<String>,
        #[serde(default)]
        syntax: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        center_line: Option<usize>,
        #[serde(default)]
        highlight_line: Option<usize>,
    },
    Command {
        args: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default = "default_preview_output")]
        output: PreviewOutput,
        #[serde(default)]
        center_line: Option<usize>,
        #[serde(default = "default_success_codes")]
        success_exit_codes: Vec<i32>,
    },
}
impl PreviewResolver {
    pub(crate) fn call(
        &self,
        text: &str,
        value: &str,
        filesystem: bool,
        params: &std::collections::BTreeMap<String, String>,
        max_bytes: usize,
        max_scrollback_lines: usize,
    ) -> Result<Option<nfm_preview_file::resolved::PreviewPlan>, String> {
        use nfm_preview_file::resolved::{CommandOutput, CommandSpec, PreviewPlan};
        let result = (|| -> Result<Option<PreviewPlan>, String> {
            let function: mlua::Function = self
                .lua
                .registry_value(&self.key)
                .map_err(|e| e.to_string())?;
            let item = self.lua.create_table().map_err(|e| e.to_string())?;
            item.set("text", text).map_err(|e| e.to_string())?;
            item.set("value", value).map_err(|e| e.to_string())?;
            if filesystem {
                item.set("path", value).map_err(|e| e.to_string())?;
            }
            let lua_params = self.lua.create_table().map_err(|e| e.to_string())?;
            for (key, value) in params {
                lua_params
                    .set(key.as_str(), value.as_str())
                    .map_err(|e| e.to_string())?;
            }
            let value: mlua::Value = function
                .call((item, lua_params))
                .map_err(|e| e.to_string())?;
            if matches!(value, mlua::Value::Nil) {
                return Ok(None);
            }
            if let mlua::Value::Table(table) = &value {
                if table.get::<_, String>("type").ok().as_deref() == Some("Ansi") {
                    for pair in table.clone().pairs::<String, mlua::Value>() {
                        let (key, _) = pair.map_err(|e| e.to_string())?;
                        if !matches!(key.as_str(), "type" | "bytes" | "center_line") {
                            return Err(format!("Unknown Ansi field {key}"));
                        }
                    }
                    let bytes: mlua::String = table.get("bytes").map_err(|e| e.to_string())?;
                    let plan = PreviewPlan::Ansi {
                        bytes: std::sync::Arc::from(bytes.as_bytes()),
                        center_line: table.get("center_line").map_err(|e| e.to_string())?,
                        max_bytes,
                        max_scrollback_lines,
                    };
                    plan.validate()?;
                    return Ok(Some(plan));
                }
                if table.get::<_, String>("type").ok().as_deref() == Some("Image") {
                    for pair in table.clone().pairs::<String, mlua::Value>() {
                        let (key, _) = pair.map_err(|e| e.to_string())?;
                        if key != "type" && key != "bytes" {
                            return Err(format!("Unknown Image field {key}"));
                        }
                    }
                    let bytes: mlua::String = table.get("bytes").map_err(|e| e.to_string())?;
                    if bytes.as_bytes().len() > max_bytes {
                        return Err("Image exceeds max_bytes".into());
                    }
                    let plan = PreviewPlan::Image {
                        bytes: std::sync::Arc::from(bytes.as_bytes()),
                    };
                    plan.validate()?;
                    return Ok(Some(plan));
                }
            }
            let spec: ResolvedPreviewSpec =
                self.lua.from_value(value).map_err(|e| e.to_string())?;
            let plan = match spec {
                ResolvedPreviewSpec::Text {
                    text,
                    lines,
                    name,
                    extension,
                    syntax,
                    theme,
                    center_line,
                    highlight_line,
                } => {
                    let content = match (text, lines) {
                        (Some(text), None) => text,
                        (None, Some(lines)) => lines.join("\n"),
                        _ => {
                            return Err("Text preview requires exactly one of text or lines".into());
                        }
                    };
                    let mut request = nfm_preview_file::text::TextPreviewRequest::snapshot(content);
                    request.name = name;
                    request.extension = extension;
                    request.syntax = syntax.as_deref().map(crate::picker::config::file_syntax);
                    request.center_line = center_line;
                    request.highlight_line = highlight_line;
                    let defaults = nfm_preview_file::text::TextPreviewOptions::default();
                    PreviewPlan::Text {
                        request,
                        options: nfm_preview_file::text::TextPreviewOptions {
                            theme: theme.unwrap_or(defaults.theme),
                            max_bytes,
                            syntax: defaults.syntax,
                        },
                    }
                }
                ResolvedPreviewSpec::Command {
                    args,
                    cwd,
                    output,
                    center_line,
                    success_exit_codes,
                } => {
                    if args.first().is_none_or(String::is_empty)
                        || args.iter().any(|s| s.contains('\0'))
                        || cwd.as_ref().is_some_and(|s| s.contains('\0'))
                    {
                        return Err("Invalid preview command".into());
                    }
                    if center_line.is_some() && !matches!(output, PreviewOutput::Ansi) {
                        return Err("center_line requires Ansi command output".into());
                    }
                    let mut command = CommandSpec::new(&args[0]);
                    command.arguments = args[1..].to_vec();
                    command.working_directory = cwd
                        .or_else(|| params.get("cwd").cloned())
                        .map(std::path::PathBuf::from);
                    command.output_limit = max_bytes;
                    PreviewPlan::Command {
                        command,
                        output: match output {
                            PreviewOutput::Text => CommandOutput::Text,
                            PreviewOutput::Ansi => CommandOutput::Ansi,
                            PreviewOutput::Image => CommandOutput::Image,
                        },
                        center_line,
                        max_scrollback_lines,
                        success_exit_codes,
                    }
                }
            };
            plan.validate()?;
            Ok(Some(plan))
        })();
        result.map_err(|e| format!("picker {} preview.resolve: {e}", self.name))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreviewCommandSpec {
    pub(crate) args: Vec<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) center_line: Option<usize>,
}

/// An `Output` definition's `line` function: what to show for a line the
/// program printed.
pub(crate) struct LineFilter {
    pub(crate) lua: Rc<Lua>,
    pub(crate) key: RegistryKey,
}
impl LineFilter {
    /// The text to add for `line`, or none to show nothing for it.
    pub(crate) fn text(&self, line: &str) -> Result<Option<String>, String> {
        let function: mlua::Function = self
            .lua
            .registry_value(&self.key)
            .map_err(|error| error.to_string())?;
        match function
            .call::<_, mlua::Value>(line)
            .map_err(|error| error.to_string())?
        {
            mlua::Value::Nil => Ok(None),
            mlua::Value::String(text) => Ok(Some(text.to_string_lossy().into_owned())),
            other => Err(format!(
                "line must return a string or nil, not {}",
                other.type_name()
            )),
        }
    }
}

impl ItemsProvider {
    pub(crate) fn read(&self) -> Result<Vec<crate::picker::wire::Item>, String> {
        let function: mlua::Function = self
            .lua
            .registry_value(&self.key)
            .map_err(|error| error.to_string())?;
        let value: mlua::Value = function.call(()).map_err(|error| error.to_string())?;
        let items: Vec<crate::picker::wire::Item> = self
            .lua
            .from_value(value)
            .map_err(|error| error.to_string())?;
        crate::picker::wire::validate_items(&items)?;
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_api_passes_live_ids_and_strict_options_and_expires() {
        use crate::terminal::{workspace::Request, workspace_ui::HostRequest};
        let callback = callback(
            r#"
            local saved
            return function(app)
                if saved then saved:get_workspaces(); return end
                saved=app
                -- A workspace asked for is asked of its daemon: it is not
                -- here to describe, or to find, until the daemon answers,
                -- which is after this function has returned. The host has
                -- workspace 42 and pane 9 already.
                assert(app:create_workspace {index=5,layout='deck'} == nil)
                local w=app:get_workspace()
                assert(w.id==42)
                assert(#app:get_workspaces()==1)
                app:select_workspace(w.id)
                app:set_workspace_layout(w.id,'grid')
                app:set_workspace_style(w.id,{inner_gap=12})
                -- Nor is a pane asked for: the one listed was there.
                assert(app:create_pane {workspace=w.id,command='cmd.exe',cwd='C:/src'} == nil)
                local panes=app:get_panes()
                assert(#panes==1)
                local pane=panes[1]
                assert(pane.id==9)
                app:focus_pane(pane.id)
                app:focus_direction("down")
                app:move_pane_direction("left")
                assert(not pcall(function() app:focus_direction("sideways") end))
                app:close_pane(pane.id)
                assert(app.remove_workspace == nil)
                assert(not pcall(function() app:create_workspace {unknown=true} end))
                assert(app.rename_workspace == nil)
                assert(not pcall(function() app:create_workspace {name='build'} end))
                assert(not pcall(function() app:create_pane {name='build'} end))
                assert(not pcall(function() app:workspace {op='Rename',args={w.id,'tools'}} end))
            end
        "#,
        );
        let mut calls = Vec::new();
        callback
            .with_host(
                &mut |request| {
                    let HostRequest::Workspace(request) = request else {
                        panic!("wrong dispatcher")
                    };
                    let result = match &request {
                        Request::Create(options) => {
                            assert_eq!(options.index, Some(5));
                            assert!(options.layout.is_some());
                            serde_json::Value::Null
                        }
                        Request::Ensure(_) | Request::Get(_) => serde_json::json!({"id":42}),
                        Request::List => serde_json::json!([{"id":42}]),
                        Request::CreatePane(options) => {
                            assert_eq!(options.workspace, Some(42));
                            assert_eq!(options.cwd.as_deref(), Some("C:/src"));
                            serde_json::Value::Null
                        }
                        Request::ListPanes => serde_json::json!([{"id":9}]),
                        _ => serde_json::Value::Null,
                    };
                    calls.push(request);
                    Ok(result)
                },
                || callback.call_action(String::new()),
            )
            .unwrap();
        assert_eq!(calls.len(), 12);
        use crate::terminal::workspace::Direction;
        assert!(matches!(
            calls[9],
            Request::FocusDirection(Direction::Down)
        ));
        assert!(matches!(
            calls[10],
            Request::MovePaneDirection(Direction::Left)
        ));
        let result = callback
            .with_host(&mut |_| panic!("expired handle reached controller"), || {
                callback.call_action(String::new())
            });
        assert!(result.unwrap_err().contains("action has already returned"));
    }

    #[test]
    fn a_file_is_sent_with_any_bytes_and_a_safe_extension() {
        let commands = callback("return function(app) app:send_file('a\\0b', { extension = 'TXT1' }, function() end) end")
            .call_action(String::new())
            .unwrap();
        assert!(
            matches!(&commands[..], [Command::SendFile { bytes, extension, .. }] if bytes == b"a\0b" && extension == "TXT1")
        );
        let commands = callback("return function(app) app:send_file('x', nil, function() end) end")
            .call_action(String::new())
            .unwrap();
        assert!(matches!(&commands[..], [Command::SendFile { extension, .. }] if extension.is_empty()));
        for extension in ["'p.ng'", "'..'", "'abcdefghijk'", "'a b'"] {
            let source = format!("return function(app) app:send_file('x', {{ extension = {extension} }}, function() end) end");
            assert!(callback(&source).call_action(String::new()).is_err(), "{extension}");
        }
        // A function is wanted to be told; and the kinds read are named.
        assert!(callback("return function(app) app:send_file('x') end").call_action(String::new()).is_err());
        assert!(callback("return function(app) app:clipboard({ 'html' }, function() end) end").call_action(String::new()).is_err());
    }

    #[test]
    fn a_function_called_later_has_an_app_of_its_own() {
        let mut commands = callback(
            r#"return function(app)
                 kept = app
                 app:clipboard({ 'text', 'files' }, function(later, clip, why)
                   later:paste(clip.text .. '|' .. table.concat(clip.files, ',') .. '|' .. tostring(clip.image) .. '|' .. tostring(why))
                   -- The app of the action that asked has returned.
                   assert(not pcall(kept.paste, kept, 'late'))
                 end)
               end"#,
        )
        .call_action(String::new())
        .unwrap();
        let Some(Command::Clipboard { kinds, then }) = commands.pop() else { panic!("no clipboard read") };
        assert!(kinds.text && kinds.files && !kinds.image);
        let clip = crate::clipboard::Clip {
            text: Some("words".into()),
            files: Some(vec![r"C:\a.txt".into(), r"C:\b c.txt".into()]),
            image: None,
        };
        let later = then.clipboard(Ok(clip)).unwrap();
        assert!(matches!(&later[..], [Command::Paste(text)] if text == r"words|C:\a.txt,C:\b c.txt|nil|nil"), "{later:?}");

        // Failing, it is told why; an error in it is the caller's to show.
        let mut commands = callback("return function(app) app:send_file('x', nil, function(app, path, why) app:paste(why); error('after') end) end")
            .call_action(String::new())
            .unwrap();
        let Some(Command::SendFile { then, .. }) = commands.pop() else { panic!("not sent") };
        assert!(then.kept(Err("refused".into())).unwrap_err().contains("after"));
    }

    fn callback(source: &str) -> Callback {
        let lua = Rc::new(Lua::new());
        let key = lua
            .create_registry_value(lua.load(source).eval::<mlua::Function>().unwrap())
            .unwrap();
        Callback {
            lua,
            key,
            name: "test".into(),
        }
    }

    #[test]
    fn floating_api_returns_live_ids_and_expires_with_action() {
        use crate::terminal::floating::{Description, Request};
        // A one-workspace host: workspace 1 owns every float, and has two
        // already. What a callback asks for is asked of the daemon, and is
        // done when that answers, after the callback has returned: nothing
        // here changes while it runs.
        // Floats 1 and 2, of which 2 shows and showed last.
        let floats = [1u64, 2];
        let describe = |id: u64| Description { id, workspace: 1, visible: id == 2, focused: id == 2 };
        let mut asked: Vec<&str> = Vec::new();
        let mut made: Vec<(Option<String>, Option<String>)> = Vec::new();
        let callback = callback(
            r#"local saved; return function(app)
            if saved then saved:get_floating_panes(); return end
            saved=app
            assert(app:get_floating_pane(99) == nil)
            -- A float asked for is not here to describe, or to find: the
            -- two listed were there already.
            assert(app:create_floating_pane({command='pwsh.exe',cwd='C:\\src'}) == nil)
            assert(app:create_floating_pane() == nil)
            local all=app:get_floating_panes()
            assert(#all == 2)
            local a,b=all[1],all[2]
            assert(a.id == 1 and a.workspace == 1)
            assert(b.id == 2 and b.visible and b.focused)
            assert(#app:get_floating_panes(1) == 2)
            assert(app:get_floating_pane(a.id).id == a.id)
            assert(app:get_floating_pane(a.id, 1).id == a.id)
            assert(app:get_floating_pane(a.id, 2) == nil)
            assert(app:get_floating_pane().id == b.id)
            -- Shown, hidden and closed when the daemon answers: asked for
            -- here, and nothing is other than it was.
            app:restore_floating_pane(a.id)
            app:toggle_floating_pane()
            app:close_floating_pane(a.id)
            app:close_floating_pane()
            assert(not pcall(function() app:restore_floating_pane(99) end))
            assert(#app:get_floating_panes() == 2)
            assert(app:get_floating_pane().id == b.id and app:get_floating_pane().visible)
            local tiled=app:tile_floating_pane()
            assert(tiled.id == 50 and tiled.workspace == 1)
            assert(app:float_pane(tiled.id) == nil)
        end"#,
        );
        let mut dispatch = |request| {
            let resolve = |target: Option<u64>| match target {
                Some(target) => floats.contains(&target).then_some(target),
                None => floats.last().copied(),
            };
            let result = match request {
                Request::Create(options) => {
                    options.validate()?;
                    asked.push("create");
                    made.push((options.command, options.cwd));
                    serde_json::Value::Null
                }
                Request::Get { target, workspace } => {
                    let id = (workspace.unwrap_or(1) == 1).then(|| resolve(target)).flatten();
                    serde_json::to_value(id.map(describe)).unwrap()
                }
                Request::List { workspace } => {
                    assert_eq!(workspace.unwrap_or(1), 1);
                    serde_json::to_value(floats.map(describe)).unwrap()
                }
                Request::Restore(target) => {
                    resolve(Some(target)).ok_or("missing pane")?;
                    asked.push("restore");
                    serde_json::Value::Null
                }
                Request::Toggle => {
                    asked.push("toggle");
                    serde_json::Value::Null
                }
                Request::Close(target) => {
                    asked.push(if target.is_some() { "close one" } else { "close" });
                    serde_json::Value::Null
                }
                Request::Tile(target) => {
                    resolve(target).ok_or("missing pane")?;
                    asked.push("tile");
                    serde_json::json!({"id": 50, "workspace": 1})
                }
                Request::Float(pane) => {
                    assert_eq!(pane, 50);
                    asked.push("float");
                    serde_json::Value::Null
                }
            };
            Ok(result)
        };
        assert!(
            callback
                .with_floating(&mut dispatch, || callback.call_action(String::new()))
                .unwrap()
                .is_empty()
        );
        assert!(
            callback
                .with_floating(&mut dispatch, || callback.call_action(String::new()))
                .unwrap_err()
                .contains("already returned")
        );
        assert_eq!(asked, ["create", "create", "restore", "toggle", "close one", "close", "tile", "float"]);
        assert_eq!(made, [(Some("pwsh.exe".into()), Some("C:\\src".into())), (None, None)]);
    }
    #[test]
    fn a_float_that_cannot_be_asked_for_is_an_error_at_once_and_options_are_strict() {
        let failing = callback(
            "return function(app) local ok,err=pcall(function() app:create_floating_pane({command='bad'}) end); assert(not ok and string.find(tostring(err),'cannot be asked')); app:show_toast('Error handled','yes') end",
        );
        let commands = failing
            .with_floating(&mut |_| Err(crate::terminal::workspace_ui::NOT_ASKED.into()), || {
                failing.call_action(String::new())
            })
            .unwrap();
        assert_eq!(commands.len(), 1);
        for options in [
            "{unexpected=true}",
            "{name=''}",
            "{cwd=''}",
            "{command=''}",
            "{name='a' .. string.char(0)}",
        ] {
            let c = callback(&format!(
                "return function(app) app:create_floating_pane({options}) end"
            ));
            assert!(
                c.with_floating(&mut |_| panic!("invalid options reached host"), || c
                    .call_action(String::new()))
                    .is_err()
            );
        }
    }
    #[test]
    fn named_action_handles_expire_and_toasts_validate_duration() {
        let callback = callback(
            "local saved; return function(app) if saved then saved:get_selection_text() else saved = app; app:show_toast('Title', app:get_selection_text()) end end",
        );
        let commands = callback.call_action("selected".into()).unwrap();
        assert!(
            matches!(&commands[0], Command::ShowToast { message, duration_ms: 2000, .. } if message == "selected")
        );
        assert_eq!(commands.len(), 1);
        assert!(callback.call_action("next".into()).is_err());
        for duration in [0, 60001] {
            let callback = self::callback(&format!(
                "return function(app) app:show_toast('Title', 'Message', {duration}) end"
            ));
            assert!(callback.call_action(String::new()).is_err());
        }
        let callback =
            self::callback("return function(app) app:show_toast('Picker', 'Complete', 1000) end");
        assert!(matches!(
            &callback
                .call("", "", false, None, None, &Default::default())
                .unwrap()[0],
            Command::ShowToast {
                duration_ms: 1000,
                ..
            }
        ));
    }

    #[test]
    fn toast_table_supports_optional_headers_and_rejects_invalid_options() {
        let action = callback(
            "return function(app) app:show_toast({message='Reloaded'}); app:show_toast({header='Reload failed', message='Invalid font size', duration_ms=5000}) end",
        );
        let commands = action.call_action(String::new()).unwrap();
        assert!(
            matches!(&commands[0], Command::ShowToast {title, message, duration_ms:2000} if title.is_empty() && message == "Reloaded")
        );
        assert!(
            matches!(&commands[1], Command::ShowToast {title, message, duration_ms:5000} if title == "Reload failed" && message == "Invalid font size")
        );
        for args in [
            "{message='x', duration_ms=0}",
            "{message='x', duration_ms=60001}",
            "{header='Missing message'}",
            "{message='x', unexpected=true}",
            "{message='x'}, 'extra'",
        ] {
            let action = callback(&format!("return function(app) app:show_toast({args}) end"));
            assert!(action.call_action(String::new()).is_err(), "{args}");
        }
    }

    #[test]
    fn closures_keep_state_and_queue_actions_in_order() {
        let callback = callback(
            "local count = 0; return function(app, item) count = count + 1; app:paste(item.path); app:send_text(tostring(count) .. '\\n') end",
        );
        for expected in ["1\n", "2\n"] {
            let commands = callback
                .call(
                    "G:\\file.txt",
                    "G:\\file.txt",
                    true,
                    None,
                    None,
                    &Default::default(),
                )
                .unwrap();
            assert!(matches!(&commands[0], Command::Paste(text) if text == "G:\\file.txt"));
            assert!(matches!(&commands[1], Command::SendText(text) if text == expected));
        }
    }

    #[test]
    fn navigation_uses_snapshot_cells_and_rejects_files() {
        let callback = callback("return function(app, item) app:navigate(item) end");
        let cell = SnapshotCell { x: 3, y: 42 };
        let commands = callback
            .call(
                "word",
                "word",
                false,
                Some(7),
                Some(SnapshotCellRange {
                    start: cell,
                    end: cell,
                }),
                &Default::default(),
            )
            .unwrap();
        assert!(matches!(commands[0], Command::Navigate(target) if target == cell));
        assert!(
            callback
                .call("file", "file", true, Some(7), None, &Default::default())
                .is_err()
        );
    }

    #[test]
    fn errors_discard_actions_and_retained_app_handles_expire() {
        let callback = callback(
            "return function(app, item) if saved then saved:paste('late') else saved = app; app:paste('queued'); error('failed') end end",
        );
        assert!(
            callback
                .call("file", "file", true, None, None, &Default::default())
                .unwrap_err()
                .contains("failed")
        );
        assert!(
            callback
                .call("file", "file", true, None, None, &Default::default())
                .unwrap_err()
                .contains("already returned")
        );
    }

    #[test]
    fn item_value_and_request_params_reach_callback() {
        let callback = callback(
            "return function(app, item, params) app:send_text(string.rep('\\b', tonumber(params.replaceBefore)) .. string.rep('\\27[3~', tonumber(params.replaceAfter))); app:paste(item.value) end",
        );
        let params = std::collections::BTreeMap::from([
            ("replaceBefore".to_string(), "3".to_string()),
            ("replaceAfter".to_string(), "2".to_string()),
        ]);
        let commands = callback
            .call("display", "inserted", false, None, None, &params)
            .unwrap();
        assert!(
            matches!(&commands[0], Command::SendText(text) if text == "\x08\x08\x08\x1b[3~\x1b[3~")
        );
        assert!(matches!(&commands[1], Command::Paste(text) if text == "inserted"));
    }

    #[test]
    fn prompt_replacement_keeps_selected_text_and_both_cursor_sides() {
        let callback = callback(
            "return function(app, item, params) app:replace_prompt(item.value, tonumber(params.replaceBefore), tonumber(params.replaceAfter)) end",
        );
        let params = std::collections::BTreeMap::from([
            ("replaceBefore".into(), "3".into()),
            ("replaceAfter".into(), "2".into()),
        ]);
        let commands = callback
            .call("shown", "replacement", false, None, None, &params)
            .unwrap();
        assert!(
            matches!(&commands[0], Command::ReplacePrompt { text, before: 3, after: 2 } if text == "replacement")
        );
    }

    #[test]
    fn push_picker_queues_name_and_optional_parameters() {
        let callback = callback(
            "return function(app, item) app:push_picker('Ripgrep', {pattern=item.value}); app:push_picker('Other') end",
        );
        let commands = callback
            .call("shown", "typed", false, None, None, &Default::default())
            .unwrap();
        assert!(
            matches!(&commands[0], Command::PushPicker { name, params } if name == "Ripgrep" && params["pattern"] == "typed")
        );
        assert!(
            matches!(&commands[1], Command::PushPicker { name, params } if name == "Other" && params.is_empty())
        );
        for args in ["''", "'Ripgrep', {pattern=false}"] {
            let invalid =
                self::callback(&format!("return function(app) app:push_picker({args}) end"));
            assert!(invalid.call_action(String::new()).is_err(), "{args}");
        }
    }

    /// Going back to the shell is asked for by name: a send asks for
    /// nothing but the send.
    #[test]
    fn return_to_shell_is_its_own_command_and_a_send_is_only_a_send() {
        let callback = callback("return function(app, item) app:return_to_shell(); app:paste(item.value) end");
        let commands = callback.call("shown", "typed", false, None, None, &Default::default()).unwrap();
        assert!(matches!(&commands[..], [Command::ReturnToShell, Command::Paste(text)] if text == "typed"), "{commands:?}");
    }

    #[test]
    fn replace_picker_queues_name_and_optional_parameters() {
        let callback = callback(
            "return function(app, item) app:replace_picker('Details', {selected=item.value, query='target'}); app:replace_picker('Other') end",
        );
        let commands = callback
            .call("shown", "accepted", false, None, None, &Default::default())
            .unwrap();
        assert!(
            matches!(&commands[0], Command::ReplacePicker { name, params } if name == "Details" && params["selected"] == "accepted" && params["query"] == "target")
        );
        assert!(
            matches!(&commands[1], Command::ReplacePicker { name, params } if name == "Other" && params.is_empty())
        );
        for args in [
            "''",
            "'Details', {selected=false}",
            "'Details', {selected='a' .. string.char(0)}",
        ] {
            let invalid = self::callback(&format!(
                "return function(app) app:replace_picker({args}) end"
            ));
            assert!(invalid.call_action(String::new()).is_err(), "{args}");
        }
    }
}
#[derive(Debug)]
pub(crate) enum Command {
    ClosePicker,
    /// Close the picker and the pages beneath it, and leave copy mode: the
    /// pane is back at its shell.
    ReturnToShell,
    ReplacePicker {
        name: String,
        params: std::collections::BTreeMap<String, String>,
    },
    /// Show a named picker as a page on top of the one whose callback this
    /// is; Escape there comes back.
    PushPicker {
        name: String,
        params: std::collections::BTreeMap<String, String>,
    },
    Paste(String),
    SendText(String),
    ReplacePrompt {
        text: String,
        before: u32,
        after: u32,
    },
    Navigate(SnapshotCell),
    ShowToast {
        title: String,
        message: String,
        duration_ms: u64,
    },
    /// Read the clipboard for `kinds`, on a worker, and call `then`.
    Clipboard {
        kinds: crate::clipboard::Kinds,
        then: Later,
    },
    /// Send `bytes` to the pane's daemon to keep as a file, and call `then`
    /// with where.
    SendFile {
        bytes: Vec<u8>,
        extension: String,
        then: Later,
    },
}

/// A function of Lua's that nterm calls once something it asked for is
/// there, with a new `app` for the same pane: see `app:clipboard`.
pub(crate) struct Later {
    lua: Rc<Lua>,
    key: RegistryKey,
}
impl std::fmt::Debug for Later {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Later")
    }
}
impl Later {
    /// The function `source` evaluates to, in a state of its own.
    #[cfg(test)]
    pub(crate) fn of(source: &str) -> Self {
        let lua = Rc::new(Lua::new());
        let key = lua.create_registry_value(lua.load(source).eval::<mlua::Function>().unwrap()).unwrap();
        Self { lua, key }
    }

    /// Call it with what the clipboard held, or why it could not be read.
    pub(crate) fn clipboard(self, clip: Result<crate::clipboard::Clip, String>) -> Result<Vec<Command>, String> {
        self.call(|lua| match clip {
            Ok(clip) => {
                let table = lua.create_table()?;
                table.set("text", clip.text)?;
                if let Some(image) = clip.image {
                    table.set("image", lua.create_string(&image)?)?;
                }
                table.set("files", clip.files)?;
                Ok((mlua::Value::Table(table), mlua::Value::Nil))
            }
            Err(why) => Ok((mlua::Value::Nil, mlua::Value::String(lua.create_string(&why)?))),
        })
    }

    /// Call it with where a file was kept, or why it was not.
    pub(crate) fn kept(self, path: Result<String, String>) -> Result<Vec<Command>, String> {
        self.call(|lua| {
            Ok(match path {
                Ok(path) => (mlua::Value::String(lua.create_string(&path)?), mlua::Value::Nil),
                Err(why) => (mlua::Value::Nil, mlua::Value::String(lua.create_string(&why)?)),
            })
        })
    }

    fn call(
        self,
        args: impl for<'lua> FnOnce(&'lua Lua) -> mlua::Result<(mlua::Value<'lua>, mlua::Value<'lua>)>,
    ) -> Result<Vec<Command>, String> {
        let commands = Rc::new(RefCell::new(Vec::new()));
        let active = Rc::new(Cell::new(true));
        let result = (|| -> mlua::Result<()> {
            let function: mlua::Function = self.lua.registry_value(&self.key)?;
            let (first, second) = args(&self.lua)?;
            let app = App {
                commands: commands.clone(),
                active: active.clone(),
                generation: None,
                selection: String::new(),
                lua: Rc::downgrade(&self.lua),
            };
            function.call((app, first, second))
        })();
        active.set(false);
        let _ = self.lua.remove_registry_value(self.key);
        result.map_err(|error| error.to_string())?;
        Ok(commands.take())
    }
}

/// What `app:send_file` may end a name with, as the daemon checks too:
/// nothing (the daemon's own), or 1 to 10 ASCII letters and digits.
fn valid_extension(extension: &str) -> bool {
    extension.len() <= 10 && extension.bytes().all(|b| b.is_ascii_alphanumeric())
}

struct App {
    commands: Rc<RefCell<Vec<Command>>>,
    active: Rc<Cell<bool>>,
    generation: Option<u64>,
    selection: String,
    /// The state the function runs in, for a function it gives to be called
    /// later. Not held: the `App` is in that state.
    lua: std::rc::Weak<Lua>,
}
impl App {
    /// `function`, kept to be called later.
    fn later(&self, function: mlua::Function) -> mlua::Result<Later> {
        let lua = self.lua.upgrade().ok_or_else(|| mlua::Error::external("the configuration is gone"))?;
        let key = lua.create_registry_value(function)?;
        Ok(Later { lua, key })
    }
}
impl UserData for App {
    fn add_methods<'lua, M: UserDataMethods<'lua, Self>>(methods: &mut M) {
        methods.add_method("workspace", |lua, app, request: mlua::Value| {
            if !app.active.get() {
                return Err(mlua::Error::external("action has already returned"));
            }
            let request: crate::terminal::workspace::Request = lua.from_value(request)?;
            let handler: mlua::Function = lua.named_registry_value("nterm.workspace_handler")?;
            handler.call::<_, mlua::Value>(lua.to_value(&request)?)
        });
        for (method, op) in [
            ("create_workspace", "Create"),
            ("ensure_workspace", "Ensure"),
            ("get_workspaces", "List"),
            ("get_workspace", "Get"),
            ("select_workspace", "Select"),
            ("set_workspace_layout", "SetLayout"),
            ("set_workspace_style", "SetAppearance"),
            ("create_pane", "CreatePane"),
            ("close_pane", "ClosePane"),
            ("focus_pane", "FocusPane"),
            ("focus_direction", "FocusDirection"),
            ("move_pane_direction", "MovePaneDirection"),
            ("get_panes", "ListPanes"),
            ("set_workspace_appearance", "Appearance"),
        ] {
            methods.add_method(method, move |lua, app, args: mlua::MultiValue| {
                if !app.active.get() {
                    return Err(mlua::Error::external("action has already returned"));
                }
                let request = lua.create_table()?;
                request.set("op", op)?;
                let mut args: Vec<_> = args.into_iter().collect();
                if matches!(
                    op,
                    "SetLayout" | "SetAppearance"
                ) {
                    request.set("args", lua.create_sequence_from(args)?)?;
                } else if matches!(op, "Create" | "Ensure" | "CreatePane") {
                    request.set(
                        "args",
                        args.pop()
                            .unwrap_or(mlua::Value::Table(lua.create_table()?)),
                    )?;
                } else if let Some(arg) = args.pop() {
                    request.set("args", arg)?;
                }
                let parsed: crate::terminal::workspace::Request =
                    lua.from_value(mlua::Value::Table(request))?;
                let handler: mlua::Function =
                    lua.named_registry_value("nterm.workspace_handler")?;
                handler.call::<_, mlua::Value>(lua.to_value(&parsed)?)
            });
        }
        use crate::terminal::floating::{CreateOptions, Request};
        methods.add_method(
            "create_floating_pane",
            |lua, app, options: Option<mlua::Value>| {
                let options: CreateOptions = match options {
                    Some(options) => lua.from_value(options)?,
                    None => Default::default(),
                };
                options.validate().map_err(mlua::Error::external)?;
                app.floating(lua, Request::Create(options))
            },
        );
        methods.add_method("toggle_floating_pane", |lua, app, ()| {
            app.floating(lua, Request::Toggle)
        });
        methods.add_method("restore_floating_pane", |lua, app, target: mlua::Value| {
            app.floating(lua, Request::Restore(lua.from_value::<u64>(target)?))
        });
        methods.add_method(
            "get_floating_pane",
            |lua, app, (target, workspace): (Option<mlua::Value>, Option<u64>)| {
                app.floating(
                    lua,
                    Request::Get {
                        target: target.map(|v| lua.from_value::<u64>(v)).transpose()?,
                        workspace,
                    },
                )
            },
        );
        methods.add_method("get_floating_panes", |lua, app, workspace: Option<u64>| {
            app.floating(lua, Request::List { workspace })
        });
        methods.add_method("float_pane", |lua, app, pane: u64| {
            app.floating(lua, Request::Float(pane))
        });
        methods.add_method(
            "tile_floating_pane",
            |lua, app, target: Option<mlua::Value>| {
                app.floating(
                    lua,
                    Request::Tile(target.map(|v| lua.from_value::<u64>(v)).transpose()?),
                )
            },
        );
        methods.add_method(
            "close_floating_pane",
            |lua, app, target: Option<mlua::Value>| {
                app.floating(
                    lua,
                    Request::Close(target.map(|v| lua.from_value::<u64>(v)).transpose()?),
                )
            },
        );
        methods.add_method("get_selection_text", |_, app, ()| {
            if !app.active.get() {
                return Err(mlua::Error::external("action has already returned"));
            }
            Ok(app.selection.clone())
        });
        methods.add_method("show_toast", |lua, app, args: mlua::MultiValue| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct ToastOptions {
                #[serde(default)]
                header: Option<String>,
                message: String,
                #[serde(default)]
                duration_ms: Option<u64>,
            }
            let (title, message, duration) = if args.len() == 1
                && matches!(args.iter().next(), Some(mlua::Value::Table(_)))
            {
                let options: ToastOptions = lua.from_value(args.into_iter().next().unwrap())?;
                (
                    options.header.unwrap_or_default(),
                    options.message,
                    options.duration_ms,
                )
            } else {
                if !(2..=3).contains(&args.len()) {
                    return Err(mlua::Error::external(
                        "show_toast expects an options table or title, message, optional duration",
                    ));
                }
                <(String, String, Option<u64>) as mlua::FromLuaMulti>::from_lua_multi(args, lua)?
            };
            let duration_ms = duration.unwrap_or(2000);
            if !(1..=60000).contains(&duration_ms) {
                return Err(mlua::Error::external(
                    "toast duration must be between 1 and 60000 milliseconds",
                ));
            }
            app.push(Command::ShowToast {
                title,
                message,
                duration_ms,
            })
        });
        methods.add_method("paste", |_, app, text: String| {
            app.push(Command::Paste(text))
        });
        methods.add_method("clipboard", |_, app, (kinds, then): (Vec<String>, mlua::Function)| {
            let kinds = crate::clipboard::Kinds::of(&kinds).map_err(mlua::Error::external)?;
            let then = app.later(then)?;
            app.push(Command::Clipboard { kinds, then })
        });
        methods.add_method(
            "send_file",
            |_, app, (bytes, options, then): (mlua::String, Option<Table>, mlua::Function)| {
                let extension = match &options {
                    Some(options) => options.get::<_, Option<String>>("extension")?.unwrap_or_default(),
                    None => String::new(),
                };
                if !valid_extension(&extension) {
                    return Err(mlua::Error::external(format!(
                        "send_file: {extension:?} cannot end a file's name: up to 10 letters and digits"
                    )));
                }
                let then = app.later(then)?;
                app.push(Command::SendFile { bytes: bytes.as_bytes().to_vec(), extension, then })
            },
        );
        methods.add_method("close_picker", |_, app, ()| app.push(Command::ClosePicker));
        methods.add_method("return_to_shell", |_, app, ()| app.push(Command::ReturnToShell));
        methods.add_method("replace_picker", |_, app, (name, params): (String, Option<std::collections::BTreeMap<String, String>>)| {
            let params = params.unwrap_or_default();
            if name.is_empty() || name.contains('\0') || params.iter().any(|(key, value)| key.contains('\0') || value.contains('\0')) {
                return Err(mlua::Error::external("invalid picker replacement"));
            }
            app.push(Command::ReplacePicker { name, params })
        });
        methods.add_method("push_picker", |_, app, (name, params): (String, Option<std::collections::BTreeMap<String, String>>)| {
            let params = params.unwrap_or_default();
            if name.is_empty() || name.contains(' ') || params.iter().any(|(key, value)| key.contains(' ') || value.contains(' ')) {
                return Err(mlua::Error::external("invalid picker page"));
            }
            app.push(Command::PushPicker { name, params })
        });
        methods.add_method("send_text", |_, app, text: String| {
            app.push(Command::SendText(text))
        });
        methods.add_method(
            "replace_prompt",
            |_, app, (text, before, after): (String, u32, u32)| {
                if before > 4096 || after > 4096 || text.contains('\0') {
                    return Err(mlua::Error::external("invalid prompt replacement"));
                }
                app.push(Command::ReplacePrompt {
                    text,
                    before,
                    after,
                })
            },
        );
        methods.add_method("navigate", |_, app, item: Table| {
            if app.generation.is_none()
                || item.get::<_, Option<u64>>("snapshot_generation")? != app.generation
            {
                return Err(mlua::Error::external(
                    "navigate requires an item from this scrollback snapshot",
                ));
            }
            let range: Table = item.get("range")?;
            let start: Table = range.get("start")?;
            app.push(Command::Navigate(SnapshotCell {
                x: start.get("x")?,
                y: start.get("y")?,
            }))
        });
    }
}
impl App {
    fn floating<'lua>(
        &self,
        lua: &'lua Lua,
        request: crate::terminal::floating::Request,
    ) -> mlua::Result<mlua::Value<'lua>> {
        if !self.active.get() {
            return Err(mlua::Error::external("action has already returned"));
        }
        let handler: mlua::Function = lua.named_registry_value("nterm.floating_handler")?;
        handler.call(lua.to_value(&request)?)
    }
    fn push(&self, command: Command) -> mlua::Result<()> {
        if !self.active.get() {
            return Err(mlua::Error::external("action has already returned"));
        }
        if matches!(&command, Command::Paste(text) | Command::SendText(text) if text.contains('\0'))
        {
            return Err(mlua::Error::external("terminal text cannot contain NUL"));
        }
        self.commands.borrow_mut().push(command);
        Ok(())
    }
}
impl Callback {
    pub(crate) fn with_host<R>(
        &self,
        handler: &mut impl FnMut(
            crate::terminal::workspace_ui::HostRequest,
        ) -> Result<serde_json::Value, String>,
        call: impl FnOnce() -> Result<R, String>,
    ) -> Result<R, String> {
        let handler = RefCell::new(handler);
        self.lua
            .scope(|scope| {
                let floating = scope.create_function_mut(|lua, value: mlua::Value| {
                    let response = (handler.borrow_mut())(
                        crate::terminal::workspace_ui::HostRequest::Floating(
                            lua.from_value(value)?,
                        ),
                    )
                    .map_err(mlua::Error::external)?;
                    if response.is_null() {
                        Ok(mlua::Value::Nil)
                    } else {
                        lua.to_value(&response)
                    }
                })?;
                let workspace = scope.create_function_mut(|lua, value: mlua::Value| {
                    let response = (handler.borrow_mut())(
                        crate::terminal::workspace_ui::HostRequest::Workspace(
                            lua.from_value(value)?,
                        ),
                    )
                    .map_err(mlua::Error::external)?;
                    if response.is_null() {
                        Ok(mlua::Value::Nil)
                    } else {
                        lua.to_value(&response)
                    }
                })?;
                self.lua
                    .set_named_registry_value("nterm.floating_handler", floating)?;
                self.lua
                    .set_named_registry_value("nterm.workspace_handler", workspace)?;
                let result = call().map_err(mlua::Error::external);
                self.lua
                    .unset_named_registry_value("nterm.floating_handler")?;
                self.lua
                    .unset_named_registry_value("nterm.workspace_handler")?;
                result
            })
            .map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub(crate) fn with_floating<R>(
        &self,
        handler: &mut impl FnMut(
            crate::terminal::floating::Request,
        ) -> Result<serde_json::Value, String>,
        call: impl FnOnce() -> Result<R, String>,
    ) -> Result<R, String> {
        self.lua
            .scope(|scope| {
                let function = scope.create_function_mut(|lua, value: mlua::Value| {
                    let request = lua.from_value(value)?;
                    let response = handler(request).map_err(mlua::Error::external)?;
                    // Missing panes are Lua nil, not the JSON null sentinel.
                    if response.is_null() {
                        Ok(mlua::Value::Nil)
                    } else {
                        lua.to_value(&response)
                    }
                })?;
                self.lua
                    .set_named_registry_value("nterm.floating_handler", function)?;
                let result = call().map_err(mlua::Error::external);
                self.lua
                    .unset_named_registry_value("nterm.floating_handler")?;
                result
            })
            .map_err(|e| e.to_string())
    }
    pub(crate) fn call_action(&self, selection: String) -> Result<Vec<Command>, String> {
        let commands = Rc::new(RefCell::new(Vec::new()));
        let active = Rc::new(Cell::new(true));
        let result = (|| -> mlua::Result<()> {
            let function: mlua::Function = self.lua.registry_value(&self.key)?;
            function.call(App {
                commands: commands.clone(),
                active: active.clone(),
                generation: None,
                selection,
                lua: Rc::downgrade(&self.lua),
            })
        })();
        active.set(false);
        result.map_err(|error| format!("action {}: {error}", self.name))?;
        Ok(commands.take())
    }
    #[cfg(test)]
    pub(crate) fn call(
        &self,
        text: &str,
        value: &str,
        filesystem: bool,
        generation: Option<u64>,
        range: Option<SnapshotCellRange>,
        params: &std::collections::BTreeMap<String, String>,
    ) -> Result<Vec<Command>, String> {
        self.call_with_selection(
            text,
            value,
            filesystem,
            generation,
            range,
            params,
            String::new(),
        )
    }

    pub(crate) fn call_with_selection(
        &self,
        text: &str,
        value: &str,
        filesystem: bool,
        generation: Option<u64>,
        range: Option<SnapshotCellRange>,
        params: &std::collections::BTreeMap<String, String>,
        selection: String,
    ) -> Result<Vec<Command>, String> {
        let commands = Rc::new(RefCell::new(Vec::new()));
        let active = Rc::new(Cell::new(true));
        let result = (|| -> mlua::Result<()> {
            let item = self.lua.create_table()?;
            item.set("text", text)?;
            item.set("value", value)?;
            if filesystem {
                item.set("path", text)?;
            }
            if let Some(range) = range {
                item.set("snapshot_generation", generation)?;
                let bounds = self.lua.create_table()?;
                for (name, cell) in [("start", range.start), ("end", range.end)] {
                    let point = self.lua.create_table()?;
                    point.set("x", cell.x)?;
                    point.set("y", cell.y)?;
                    bounds.set(name, point)?;
                }
                item.set("range", bounds)?;
            }
            let function: mlua::Function = self.lua.registry_value(&self.key)?;
            let lua_params = self.lua.create_table()?;
            for (key, value) in params {
                lua_params.set(key.as_str(), value.as_str())?;
            }
            function.call((
                App {
                    commands: commands.clone(),
                    active: active.clone(),
                    generation: if filesystem { None } else { generation },
                    selection,
                    lua: Rc::downgrade(&self.lua),
                },
                item,
                lua_params,
            ))
        })();
        active.set(false);
        result.map_err(|error| format!("picker {} action: {error}", self.name))?;
        Ok(commands.take())
    }
}

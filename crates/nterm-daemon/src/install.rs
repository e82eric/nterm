//! `nterm-daemon install`: what is installed with the daemon that another
//! program has to be told of, and telling it.
//!
//! `claude` is the plugin for Claude Code in the daemon's share folder
//! (`share\nterm\claude`): Claude Code loads the folders its settings name
//! in `CLAUDE_CODE_PLUGIN_DIRS`, and this puts the plugin's among them, or
//! takes it out. Nothing else of the settings is changed, and they are
//! written only when what was written reads back as exactly that change.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// The variable of Claude Code's settings that names the folders it loads
/// plugins from, and what is between two of them.
const FOLDERS: &str = "CLAUDE_CODE_PLUGIN_DIRS";
const BETWEEN: char = if cfg!(windows) { ';' } else { ':' };

/// What the plugin calls itself: a folder the settings name that holds
/// one of that name is an older place of this plugin.
const PLUGIN: &str = "nterm";

/// The plugin installed with this daemon, if it is there.
fn plugin() -> Option<PathBuf> {
    crate::configured::installed().into_iter().map(|share| share.join("claude")).find(|folder| named(folder))
}

/// Whether `folder` holds the plugin, by what its manifest calls it.
fn named(folder: &Path) -> bool {
    let manifest = std::fs::read_to_string(folder.join(".claude-plugin").join("plugin.json")).ok();
    let manifest = manifest.and_then(|text| serde_json::from_str::<Value>(&text).ok());
    manifest.is_some_and(|manifest| manifest.get("name").and_then(Value::as_str) == Some(PLUGIN))
}

/// Claude Code's settings for this user.
fn settings() -> Result<PathBuf, String> {
    if let Some(folder) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty()) {
        return Ok(PathBuf::from(folder).join("settings.json"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    Ok(PathBuf::from(home.ok_or("there is no home folder to find Claude Code's settings in")?).join(".claude").join("settings.json"))
}

/// The folders `value` names, one by one.
fn folders(value: &str) -> Vec<String> {
    value.split(BETWEEN).map(str::trim).filter(|folder| !folder.is_empty()).map(str::to_owned).collect()
}

/// The folders the settings `text` name, as it is read.
fn named_in(text: &str) -> Result<Vec<String>, String> {
    let read: Value = serde_json::from_str(text).map_err(|error| format!("they are not read: {error}"))?;
    Ok(read.get("env").and_then(|env| env.get(FOLDERS)).and_then(Value::as_str).map(folders).unwrap_or_default())
}

/// `listed` without this plugin's folders, and with `plugin` last when
/// there is one to add.
fn with(listed: Vec<String>, plugin: Option<&Path>) -> Vec<String> {
    let ours = |folder: &String| plugin.is_some_and(|plugin| Path::new(folder) == plugin) || named(Path::new(folder));
    let mut kept: Vec<String> = listed.into_iter().filter(|folder| !ours(folder)).collect();
    kept.extend(plugin.map(|plugin| plugin.to_string_lossy().into_owned()));
    kept
}

/// The settings `text` with the variable saying `value`, changed where the
/// variable is, or where it goes: the rest is as it was written. None
/// when where that is cannot be told.
fn written(text: &str, value: &str) -> Option<String> {
    let said = serde_json::to_string(value).ok()?;
    let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let read: Value = if text.trim().is_empty() { Value::Object(Default::default()) } else { serde_json::from_str(text).ok()? };
    let root = read.as_object()?;
    // After `key`, the colon and what is between: where its value starts.
    let value_of = |text: &str, key: &str| -> Option<usize> {
        let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
        let rest = text[at..].trim_start();
        let rest = rest.strip_prefix(':')?.trim_start();
        Some(text.len() - rest.len())
    };
    match root.get("env") {
        Some(env) if env.get(FOLDERS).is_some() => {
            let start = value_of(text, FOLDERS)?;
            // The text it has now, to its closing quote.
            let mut end = None;
            let mut escaped = false;
            for (at, letter) in text[start..].char_indices().skip(1) {
                match letter {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => {
                        end = Some(start + at + 1);
                        break;
                    }
                    _ => {}
                }
            }
            text[start..].starts_with('"').then_some(())?;
            Some(format!("{}{said}{}", &text[..start], &text[end?..]))
        }
        Some(env) => {
            let open = value_of(text, "env")?;
            text[open..].starts_with('{').then_some(())?;
            let more = if env.as_object()?.is_empty() { "" } else { "," };
            Some(format!("{}{line}    \"{FOLDERS}\": {said}{more}{}", &text[..=open], &text[open + 1..]))
        }
        None if text.trim().is_empty() => Some(format!("{{{line}  \"env\": {{{line}    \"{FOLDERS}\": {said}{line}  }}{line}}}{line}")),
        None => {
            let open = text.find('{')?;
            let more = if root.is_empty() { "" } else { "," };
            let env = format!("{line}  \"env\": {{{line}    \"{FOLDERS}\": {said}{line}  }}{more}");
            Some(format!("{}{env}{}", &text[..=open], &text[open + 1..]))
        }
    }
}

/// The settings `text` naming `folders`, and nothing else of them other
/// than it was: or why that is not written.
fn changed(text: &str, folders: &[String]) -> Result<String, String> {
    let value = folders.join(&BETWEEN.to_string());
    let by_hand = || format!("set env.{FOLDERS} to {value:?} there by hand");
    let was: Value = if text.trim().is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_str(text).map_err(|error| format!("they are not read ({error}): {}", by_hand()))?
    };
    // What they are to read as: as they were, but for the one variable.
    let mut wanted = was;
    let root = wanted.as_object_mut().ok_or_else(|| format!("they are not an object: {}", by_hand()))?;
    let env = root.entry("env").or_insert_with(|| Value::Object(Default::default()));
    let env = env.as_object_mut().ok_or_else(|| format!("their env is not an object: {}", by_hand()))?;
    env.insert(FOLDERS.into(), Value::String(value.clone()));
    let text = written(text, &value).ok_or_else(|| format!("where the variable goes is not found: {}", by_hand()))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(read) if read == wanted => Ok(text),
        _ => Err(format!("the change did not read back as it should: {}", by_hand())),
    }
}

/// `install [claude [--remove]]`: prints what was done, or what is
/// installed. What is wrong, when it is not done.
pub fn run(args: &[String]) -> Result<String, String> {
    let (what, remove) = match args {
        [] => (None, false),
        [what] if what == "claude" => (Some(()), false),
        [what, remove] if what == "claude" && remove == "--remove" => (Some(()), true),
        _ => return Err("usage: nterm-daemon install [claude [--remove]]".into()),
    };
    let plugin = plugin();
    let settings = settings()?;
    let text = match std::fs::read_to_string(&settings) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", settings.display())),
    };
    let of_settings = |error: String| format!("Claude Code's settings ({}): {error}", settings.display());
    let listed = if text.trim().is_empty() { Vec::new() } else { named_in(&text).map_err(of_settings)? };
    let there = |folder: &String| plugin.as_deref().is_some_and(|plugin| Path::new(folder) == plugin);
    if what.is_none() {
        let state = match (&plugin, listed.iter().any(there), listed.iter().find(|folder| !there(folder) && named(Path::new(folder)))) {
            (None, ..) => "is not beside this daemon, so there is nothing to install".to_owned(),
            (Some(plugin), true, _) => format!("installed: Claude Code loads {}", plugin.display()),
            (Some(_), false, Some(other)) => format!("installed from another folder, {other}: `nterm-daemon install claude` has this daemon's loaded"),
            (Some(_), false, None) => "not installed: `nterm-daemon install claude` has Claude Code load it".to_owned(),
        };
        return Ok(format!("claude  {state}"));
    }
    let plugin = match (&plugin, remove) {
        (None, false) => return Err("the plugin is not beside this daemon (share\\nterm\\claude)".into()),
        (plugin, false) => plugin.as_deref(),
        (_, true) => None,
    };
    let folders = with(listed.clone(), plugin);
    if folders == listed {
        return Ok(if remove { "Claude Code loads no nterm plugin: nothing to take out.".into() } else { "Claude Code loads the plugin already.".into() });
    }
    let text = changed(&text, &folders).map_err(of_settings)?;
    if let Some(folder) = settings.parent() {
        std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    // Whole or not at all: beside it, then in its place.
    let beside = settings.with_extension("json.nterm");
    std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, &settings)).map_err(|error| format!("{}: {error}", settings.display()))?;
    Ok(match plugin {
        Some(plugin) => format!("Claude Code loads {} from its next start ({} in {}).", plugin.display(), FOLDERS, settings.display()),
        None => format!("Claude Code loads the nterm plugin no more, from its next start ({}).", settings.display()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folders: &[&str]) -> Vec<String> {
        folders.iter().map(|folder| (*folder).to_owned()).collect()
    }

    /// The variable is written where it is or where it goes, and the rest
    /// of the settings is as it was written.
    #[test]
    fn the_settings_are_changed_at_the_variable_and_nowhere_else() {
        let folders = names(&[if cfg!(windows) { r"C:\a b\claude" } else { "/a b/claude" }]);
        // No settings yet.
        let made = changed("", &folders).unwrap();
        assert_eq!(named_in(&made).unwrap(), folders);
        // None of its own: an env is added first, and the rest is as it was.
        let nested = "{\"a\":{\"env\":{}},\"env\":{\"A\":\"1\"}}";
        assert!(changed(nested, &folders).is_err(), "an env that is not the settings' own is not written in");
        let plain = "{\n  \"model\": \"x\"\n}\n";
        let with_env = changed(plain, &folders).unwrap();
        assert!(with_env.ends_with(",\n  \"model\": \"x\"\n}\n"), "{with_env}");
        assert_eq!(named_in(&with_env).unwrap(), folders);
        // An env without it, and an empty one.
        let other = "{\r\n  \"env\": {\r\n    \"A\": \"1\"\r\n  }\r\n}";
        let added = changed(other, &folders).unwrap();
        assert!(added.contains("\"A\": \"1\"\r\n") && !added.replace("\r\n", "").contains('\n'), "{added:?}");
        assert_eq!(named_in(&added).unwrap(), folders);
        assert_eq!(named_in(&changed("{\"env\":{}}", &folders).unwrap()).unwrap(), folders);
        // One that says something else, with a quote in it.
        let says = "{ \"env\": { \"CLAUDE_CODE_PLUGIN_DIRS\" : \"C:\\\\old\\\"x\", \"B\": \"2\" }, \"z\": [1] }";
        let now = changed(says, &folders).unwrap();
        assert_eq!(now, says.replace("\"C:\\\\old\\\"x\"", &serde_json::to_string(&folders[0]).unwrap()));
        // What is not settings is left.
        assert!(changed("[1]", &folders).is_err() && changed("{", &folders).is_err());
    }

    /// The plugin's folder is named once and last, and a folder that is not
    /// this plugin's stays.
    #[test]
    fn the_plugin_is_one_of_the_folders_once() {
        let plugin = Path::new(if cfg!(windows) { r"C:\share\nterm\claude" } else { "/share/nterm/claude" });
        let ours = plugin.to_string_lossy().into_owned();
        assert_eq!(with(names(&["/other"]), Some(plugin)), names(&["/other", &ours]));
        assert_eq!(with(names(&[&ours, "/other"]), Some(plugin)), names(&["/other", &ours]));
        assert_eq!(with(names(&["/other", &ours]), None), names(&["/other", &ours]), "a folder is ours by what is in it");
        assert_eq!(folders(&format!(" /a {BETWEEN}{BETWEEN}/b")), names(&["/a", "/b"]));
    }
}

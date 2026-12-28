//! The themes there are, and the one that is asked for.
use crate::grid::Theme;
use std::path::{Path, PathBuf};

mod read;
pub(crate) use read::NONE;
#[cfg(test)]
pub(crate) use read::read;

/// The user's own themes, and those that nterm comes with. One in both is the
/// user's.
fn directories() -> Vec<PathBuf> {
    [settings().map(|settings| settings.join("ghostty").join("themes")), shipped()].into_iter().flatten().collect()
}

/// Where the settings of the user's programs are.
fn settings() -> Option<PathBuf> {
    let configured = std::env::var_os("XDG_CONFIG_HOME");
    let configured = if cfg!(windows) { configured.or_else(|| std::env::var_os("LOCALAPPDATA")) } else { configured };
    match configured.filter(|folder| !folder.is_empty()) {
        Some(folder) => Some(folder.into()),
        None => Some(std::env::home_dir()?.join(".config")),
    }
}

/// Those that nterm comes with. The first call finds them, and is as nterm starts: on
/// Linux a program is not where it was once another nterm is installed over it.
pub(crate) fn shipped() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(find_shipped).clone()
}

/// `share` is beside the folder that the program is in, or further up.
fn find_shipped() -> Option<PathBuf> {
    if let Some(resources) = std::env::var_os("GHOSTTY_RESOURCES_DIR").filter(|folder| !folder.is_empty()) {
        return Some(Path::new(&resources).join("themes"));
    }
    let program = std::env::current_exe().ok()?;
    program.ancestors().skip(1).map(|folder| folder.join("share").join("ghostty").join("themes")).find(|themes| themes.is_dir())
}

pub(crate) fn installed_themes() -> Result<Vec<String>, String> {
    names_in_directories(&directories())
}

/// The theme that `asked` stands for: its name, and its colors. What is wrong with
/// it is said for each thing, and what is right of it is there all the same.
pub(crate) struct Loaded {
    pub(crate) name: String,
    pub(crate) theme: Theme,
    pub(crate) wrong: Vec<String>,
}

/// `asked` is the name of a theme, the whole path of a file, or as Ghostty has it
/// `light:one,dark:other`, of which it is always the light one: nterm does not go by
/// what the system prefers.
pub(crate) fn load(asked: &str) -> Loaded {
    load_from(asked, &directories())
}

pub(crate) fn load_from(asked: &str, directories: &[PathBuf]) -> Loaded {
    let Some(name) = light(asked) else {
        return Loaded { name: asked.into(), theme: NONE, wrong: vec![format!("theme: invalid value \"{asked}\"")] };
    };
    let (theme, wrong) = match find(&name, directories) {
        Ok((path, text)) => {
            let (theme, wrong) = read::read(&text);
            (theme, wrong.into_iter().map(|(line, wrong)| format!("{}:{line}:{wrong}", path.display())).collect())
        }
        Err(error) => (NONE, vec![error]),
    };
    Loaded { name, theme, wrong }
}

fn light(asked: &str) -> Option<String> {
    let drive = cfg!(windows) && asked.find(':') == Some(1);
    if !asked.contains([',', '=']) && (drive || !asked.contains(':')) {
        return Some(asked.trim().into());
    }
    let mut both = [None; 2];
    for part in asked.split(',') {
        let (key, name) = part.split_once(':')?;
        let name = name.trim();
        let name = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')).unwrap_or(name);
        both[["light", "dark"].iter().position(|of| *of == key.trim())?] = Some(name);
    }
    both[1].and(both[0]).map(Into::into)
}

/// The file of that theme, and what is in it.
fn find(name: &str, directories: &[PathBuf]) -> Result<(PathBuf, String), String> {
    let path = match name.strip_prefix("~/").and_then(|rest| Some(std::env::home_dir()?.join(rest))) {
        Some(path) if !cfg!(windows) => path,
        _ => name.into(),
    };
    if path.has_root() {
        return match read_file(&path) {
            Ok(Some(text)) => Ok((path, text)),
            Ok(None) => Err(format!("failed to load theme from the path \"{}\"", path.display())),
            Err(error) => Err(format!("failed to load theme from the path \"{}\": {error}", path.display())),
        };
    }
    if path.file_name() != Some(name.as_ref()) {
        return Err(format!("theme \"{name}\" cannot include path separators unless it is an absolute path"));
    }
    let mut tried = String::new();
    for path in directories.iter().map(|directory| directory.join(name)) {
        match read_file(&path) {
            Ok(Some(text)) => return Ok((path, text)),
            Ok(None) => tried += &format!(", tried path \"{}\"", path.display()),
            Err(error) => return Err(format!("failed to load theme \"{name}\" from the file \"{}\": {error}", path.display())),
        }
    }
    Err(format!("theme \"{name}\" not found{tried}"))
}

/// None if there is no such file.
fn read_file(path: &Path) -> Result<Option<String>, String> {
    if path.is_dir() {
        return Err("it is a directory".into());
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn names_in_directories(paths: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut names = std::collections::BTreeMap::new();
    for path in paths {
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
            if !entry.path().is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let key = if cfg!(windows) {
                name.to_lowercase()
            } else {
                name.clone()
            };
            names.entry(key).or_insert(name);
        }
    }
    let mut names: Vec<_> = names.into_values().collect();
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

pub(crate) fn picker_options(names: Vec<String>) -> crate::picker::config::Options {
    use crate::picker::config::*;
    Options {
        height: None,
        accept: None,
        scope: Scope::Pane,
        result_rows: Options::default().result_rows,
        position: Position::Center,
        layout: None,
        sort: Sort::Score,
        callback: None,
        keys: Vec::new(),
        source: Source::CommandPalette(
            names
                .into_iter()
                .map(|name| crate::actions::Entry {
                    id: format!("theme.{name}"),
                    label: name.clone(),
                    shortcut: None,
                    cells: Vec::new(),
                    action: crate::actions::AppAction::ApplyTheme(name),
                })
                .collect(),
        ),
        enter_action: EnterAction::Navigate,
        params: Default::default(),
        preview: None,
        preview_visible: false,
        label: None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The themes that the build installs.
    pub(crate) fn shipped() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("out/share/ghostty/themes")
    }

    /// The name of each theme, behind a checksum of the colors that Ghostty gave it
    /// before nterm read them itself. `NTERM_SAVE_THEMES` makes the file again, for
    /// other themes: with what nterm reads.
    #[test]
    #[cfg_attr(not(windows), ignore = "another package of themes is installed there")]
    fn the_themes_have_the_colors_that_ghostty_gave_them() {
        use std::fmt::Write as _;
        let sum = |theme: &Theme| {
            let mut sum = crc32fast::Hasher::new();
            let colors = &theme.colors;
            [colors.foreground, colors.background].iter().chain(&colors.palette).for_each(|color| sum.update(color));
            for color in [theme.cursor, theme.cursor_text, theme.selection_foreground, theme.selection_background] {
                sum.update(color.as_ref().map_or(&[], |color| color.as_slice()));
                sum.update(&[u8::from(color.is_some())]);
            }
            sum.finalize()
        };
        let mut now = String::new();
        for name in names_in_directories(&[shipped()]).unwrap() {
            let theme = load_from(&name, &[shipped()]).theme;
            writeln!(now, "{:08x} {name}", sum(&theme)).unwrap();
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/themes/checksums.txt");
        if std::env::var_os("NTERM_SAVE_THEMES").is_some() {
            std::fs::write(&path, &now).unwrap();
            panic!("checksums.txt is saved, and nothing was compared: take NTERM_SAVE_THEMES away for that");
        }
        let saved = std::fs::read_to_string(path).unwrap().replace('\r', "");
        let differ: Vec<_> = now.lines().filter(|line| !saved.lines().any(|other| other == *line)).collect();
        assert!(differ.is_empty(), "{} themes have other colors, or are not in checksums.txt: {differ:?}", differ.len());
        assert_eq!(now.lines().count(), saved.lines().count(), "a theme of checksums.txt is gone");
    }

    #[test]
    fn a_theme_is_the_users_own_before_the_one_that_nterm_comes_with() {
        let root = std::env::temp_dir().join(format!("nterm-theme-{}", std::process::id()));
        let [own, shipped] = ["own", "shipped"].map(|name| root.join(name));
        for (folder, name, text) in [(&own, "Both", "background = #010203"), (&shipped, "Both", ""), (&shipped, "One", "background = #040506\nforeground = red wine")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(name), text).unwrap();
        }
        let load = |name: &str| load_from(name, &[own.clone(), root.join("missing"), shipped.clone()]);
        let both = load("Both");
        assert_eq!((both.theme.colors.background, both.wrong), ([1, 2, 3], vec![]));
        let one = load("One");
        assert_eq!((one.theme.colors.background, one.theme.colors.foreground), ([4, 5, 6], NONE.colors.foreground));
        assert_eq!(one.wrong, [format!("{}:2:foreground: invalid value \"red wine\"", shipped.join("One").display())]);
        let missing = load("Other");
        assert_eq!((missing.name.as_str(), missing.theme), ("Other", NONE));
        let [first, second] = [own.join("Other"), shipped.join("Other")];
        assert!(missing.wrong[0].starts_with(&format!("theme \"Other\" not found, tried path \"{}\"", first.display())));
        assert!(missing.wrong[0].ends_with(&format!("tried path \"{}\"", second.display())));
        assert!(load("own/Both").wrong[0].contains("cannot include path separators"));
        assert_eq!(load(own.join("Both").to_str().unwrap()).theme.colors.background, [1, 2, 3]);
        assert!(load(own.to_str().unwrap()).wrong[0].contains("it is a directory"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_theme_is_asked_for_by_its_name_or_of_two() {
        let wrong = |asked: &str| load_from(asked, &[]).wrong.len();
        for asked in ["Dracula/", "a/b", "light:Dracula", "light:a,dark:b,other:c", "day:a,dark:b", "a,b", "a=b"] {
            assert_eq!(wrong(asked), 1, "{asked}");
        }
        for asked in ["light:Dracula,dark:Nord", " dark : Nord , light : \"Dracula\" "] {
            let loaded = load_from(asked, &[shipped()]);
            assert_eq!((loaded.name.as_str(), loaded.wrong.len()), ("Dracula", 0));
        }
    }

    #[test]
    fn clicking_theme_row_returns_apply_action() {
        fn text_position(shape: &egui::epaint::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(text)
                    if text.galley.text().trim().starts_with("Dracula") =>
                {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(text_position),
                _ => None,
            }
        }
        let ctx = egui::Context::default();
        let mut picker = crate::picker::Picker::start(
            None,
            ctx.clone(),
            picker_options(vec!["Dracula".into()]),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut point = None;
        for _ in 0..200 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                picker.show(ui.ctx(), 24.0);
            });
            point = output
                .shapes
                .iter()
                .find_map(|shape| text_position(&shape.shape))
                .or(point);
            output.textures_delta.clear();
            if point.is_some() {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let point = point.expect("theme row should render");
        let mut selected = None;
        for pressed in [true, false] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    selected = picker.show(ui.ctx(), 24.0);
                },
            );
            output.textures_delta.clear();
        }
        assert!(
            matches!(selected, Some(crate::picker::Action::Execute(crate::actions::AppAction::ApplyTheme(name))) if name == "Dracula")
        );
    }
    #[test]
    fn shared_picker_filters_and_returns_theme_action() {
        let ctx = egui::Context::default();
        let mut options = picker_options(vec!["Dracula".into(), "Gruvbox Dark".into()]);
        options.params.insert("query".into(), "Dracula".into());
        let mut picker = crate::picker::Picker::start(
            None,
            ctx.clone(),
            options,
        );
        assert_eq!(picker.label(), "GHOSTTY THEMES");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut selected = None;
        while selected.is_none() {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: Some(egui::Key::Enter),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| {
                    selected = picker.show(ui.ctx(), 24.0);
                },
            );
            output.textures_delta.clear();
            assert!(std::time::Instant::now() < deadline);
            if selected.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert!(
            matches!(selected, Some(crate::picker::Action::Execute(crate::actions::AppAction::ApplyTheme(name))) if name == "Dracula")
        );
    }
    #[test]
    fn theme_discovery_sorts_deduplicates_and_skips_directories() {
        let root = std::env::temp_dir().join(format!("ghostty-theme-list-{}", std::process::id()));
        let user = root.join("user");
        let bundled = root.join("bundled");
        std::fs::create_dir_all(user.join("ignored-directory")).unwrap();
        std::fs::create_dir_all(&bundled).unwrap();
        for path in [
            user.join("Zulu"),
            user.join("Alpha"),
            bundled.join("Alpha"),
            bundled.join("Beta"),
        ] {
            std::fs::write(path, "background = #123456").unwrap();
        }
        assert_eq!(
            names_in_directories(&[user, bundled, root.join("missing")]).unwrap(),
            ["Alpha", "Beta", "Zulu"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

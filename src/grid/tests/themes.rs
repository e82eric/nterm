//! The themes as nterm reads them, compared with what Ghostty reads.
use super::*;
use crate::themes::{Loaded, load_from, tests::shipped};
use std::path::{Path, PathBuf};

/// The colors with that theme, and what Ghostty says is wrong with it.
fn by_ghostty(theme: &str) -> (Theme, Vec<String>) {
    #[repr(C)]
    struct Diagnostic {
        message: *const c_char,
    }
    unsafe extern "C" {
        fn ghostty_config_get_diagnostic(config: Config, index: u32) -> Diagnostic;
    }
    with_any_config(&format!("theme = {theme}"), |config| unsafe {
        let message = |i| std::ffi::CStr::from_ptr(ghostty_config_get_diagnostic(config, i).message).to_string_lossy().into_owned();
        (theme_of(config), (0..ghostty_config_diagnostics_count(config)).map(message).collect())
    })
}

fn compare(path: &Path) -> usize {
    let name = path.to_str().unwrap();
    let Loaded { theme, wrong, .. } = load_from(name, &[]);
    let (expected, said) = by_ghostty(name);
    let Colors { foreground, background, palette } = expected.colors;
    assert_eq!((theme.colors.foreground, theme.colors.background), (foreground, background), "{name}");
    (0..256).for_each(|i| assert_eq!(theme.colors.palette[i], palette[i], "{name}: color {i}"));
    assert_eq!(theme, expected, "{name}");
    assert_eq!(wrong, said, "{name}");
    wrong.len()
}

#[test]
fn all_that_nterm_comes_with_have_the_colors_that_ghostty_gives_them() {
    on_app_thread(|_| {
        let files: Vec<PathBuf> = std::fs::read_dir(shipped()).unwrap().map(|entry| entry.unwrap().path()).collect();
        let wrong = files.iter().filter(|path| compare(path) > 0).count();
        println!("{} themes, {wrong} with something wrong in them", files.len());
        assert!(files.len() > 800);
    });
}

#[test]
fn a_theme_may_be_written_as_ghostty_takes_it() {
    on_app_thread(|_| {
        assert_eq!(with_config("", |config| unsafe { theme_of(config) }), crate::themes::NONE);
        let folder = std::env::temp_dir().join(format!("nterm-themes-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut texts: Vec<String> = [
            "",
            "background=#010203\r\n  foreground\t=\t#040506  \r\n# background = #ffffff\r\n\r\n",
            "background = #010203\nbackground =\ncursor-color = #010203\ncursor-color = \"\"",
            "background\ncursor-text\npalette\nforeground = #010203",
            "cursor-color = cell-foreground\ncursor-text = cell-background\nselection-foreground = #112233\nselection-foreground = cell-background",
            "cursor-text = red\nselection-background = LightGoldenrod\nselection-foreground = nothing",
            "palette = 0x1F=#010203\npalette = 0b11=#040506\npalette = 0O17 = blue\npalette =  7 =  rgb:1/2/3",
            "palette = 256\npalette = #010203\npalette = x=#010203\npalette = 3=\npalette = =#010203",
            "palette = 200=#010203\npalette = \npalette = 201=#010203",
            "background = \"#010203\"\nforeground = \"#040506\npalette = \"3=#070809\"",
            "background = #010203palette = 12=#040506",
        ]
        .map(str::to_owned)
        .into();
        for (written, _) in crate::themes::WRITTEN {
            texts.push(format!("background = {written}\ncursor-color = {written}\npalette = 9={written}\nselection-background = {written}"));
        }
        for (i, text) in texts.iter().enumerate() {
            let path = folder.join(i.to_string());
            std::fs::write(&path, text).unwrap();
            println!("{text:?}: {} wrong", compare(&path));
        }
        // Of these Ghostty says something else, or reads more than colors.
        for (text, wrong) in [
            ("background = #010203\nfont-size = 99\nno-such-key = 1\nwindow-padding-x = many", 0),
            ("background = #010203\npalette = 256=#010203\npalette = -1=#010203", 2),
        ] {
            let path = folder.join("other");
            std::fs::write(&path, text).unwrap();
            let loaded = load_from(path.to_str().unwrap(), &[]);
            assert_eq!((loaded.theme, loaded.wrong.len()), (by_ghostty(path.to_str().unwrap()).0, wrong), "{text:?}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    });
}

/// By its name, and of two.
#[test]
fn a_theme_is_the_one_that_ghostty_takes() {
    on_app_thread(|_| {
        let folder = shipped();
        let path = |name: &str| folder.join(name).to_str().unwrap().replace('\\', "/");
        let light = |asked: &str| load_from(asked, &[]);
        let asked = path("Dracula");
        assert_eq!((light(&asked).theme, light(&asked).wrong), by_ghostty(&asked));
        for asked in ["Dracula/", "a/b", "light:Dracula", "light:a,dark:b,other:c", "day:a,dark:b", "a,b", "a=b"] {
            let (loaded, (theme, said)) = (light(asked), by_ghostty(asked));
            assert_eq!((loaded.theme, loaded.wrong.len()), (theme, said.len()), "{asked}: {:?} and {said:?}", loaded.wrong);
            println!("{asked}: {:?}, and Ghostty: {said:?}", loaded.wrong);
        }
        for asked in ["light:Dracula,dark:Nord", " dark : Nord , light : \"Dracula\" "] {
            assert_eq!(load_from(asked, &[folder.clone()]).name, "Dracula");
        }
        let missing = folder.join("no such theme");
        let (loaded, (theme, said)) = (light(missing.to_str().unwrap()), by_ghostty(missing.to_str().unwrap()));
        assert_eq!((loaded.theme, loaded.wrong), (theme, said));
    });
}

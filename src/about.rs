//! About: what this window was built from, and each session daemon it has
//! asked after. A daemon outlives the window that started it and a remote's
//! is its own machine's, so either may be of another build than the window.

use crate::picker::wire::Item;
use crate::session::{Build, Place};

/// A place's daemon as About shows it: what it said of itself and who it
/// runs as, or why there is nothing to show.
pub(crate) type Daemon = (Place, Result<(Build, Option<String>), String>);

/// The About picker: a row for the window, one for each daemon, and one for
/// ghostty. The preview shows a row in full, with what a row has no room
/// for; Enter closes it.
pub(crate) fn picker_options() -> crate::picker::config::Options {
    use crate::picker::config;
    let own = Build {
        nterm: nterm_session::REVISION.to_owned(),
        ghostty: nterm_session::GHOSTTY_REVISION.to_owned(),
        pid: std::process::id(),
    };
    let program = std::env::current_exe().map(|path| path.display().to_string()).ok();
    let mut options = crate::themes::picker_options(Vec::new());
    options.sort = config::Sort::SourceOrder;
    options.enter_action = config::EnterAction::Close;
    options.label = Some("ABOUT");
    options.preview = Some(config::Preview::Text {
        line_numbers: None,
        text: "{item}".into(),
        wrap: true,
    });
    options.preview_visible = true;
    options.source = config::Source::Items(config::ItemsOptions {
        values: rows(&own, program.as_deref(), &crate::session::daemons()),
        provider: None,
    });
    options
}

/// A ghostty revision as a row has it: the start of it.
fn short(revision: &str) -> &str {
    revision.get(..9).unwrap_or(revision)
}

fn rows(own: &Build, program: Option<&str>, daemons: &[Daemon]) -> Vec<Item> {
    let protocol = nterm_session::protocol::PROTOCOL_VERSION;
    let mut rows = vec![Item {
        text: format!("window · {}", own.nterm),
        value: format!(
            "This window\n\nnterm    {}\nghostty  {}\nprotocol {protocol}\npid      {}{}",
            own.nterm,
            own.ghostty,
            own.pid,
            program.map(|program| format!("\nprogram  {program}")).unwrap_or_default(),
        ),
    }];
    for (place, daemon) in daemons {
        let at = place.name().map(|name| format!(" at {name}")).unwrap_or_default();
        let title = match place.name() {
            Some(name) => format!("The session daemon at {name}"),
            None => "This machine's session daemon".to_owned(),
        };
        rows.push(match daemon {
            Ok((build, who)) => {
                // One from before daemons said has no commit to compare.
                let said = if build.nterm.is_empty() { "a build that does not say" } else { &build.nterm };
                let other = build.nterm != own.nterm || build.ghostty != own.ghostty;
                Item {
                    text: format!(
                        "daemon{at} · {said} · pid {}{}",
                        build.pid,
                        if other { " · another build" } else { "" }
                    ),
                    value: format!(
                        "{title}\n\nnterm    {said}\nghostty  {}\npid      {}{}\n\n{}",
                        build.ghostty,
                        build.pid,
                        who.as_deref().map(|who| format!("\nruns as  {who}")).unwrap_or_default(),
                        match (other, place.name()) {
                            (false, _) => "The same build as this window.",
                            (true, None) =>
                                "Another build than this window. A daemon keeps running while it has \
                                 shells, so this one was started by an earlier build. A new build's \
                                 daemon takes its place once this one has ended.",
                            (true, Some(_)) =>
                                "Another build than this window: that machine's own nterm.",
                        }
                    ),
                }
            }
            Err(why) => Item {
                text: format!("daemon{at} · not connected"),
                value: format!("{title}\n\nNot connected: {why}"),
            },
        });
    }
    rows.push(Item {
        text: format!("ghostty · {}", short(&own.ghostty)),
        value: format!("The ghostty this window was built with\n\n{}", own.ghostty),
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_has_a_row_for_the_window_each_daemon_and_ghostty() {
        let build = |nterm: &str, pid| Build { nterm: nterm.into(), ghostty: "a5ed303d0c8b".into(), pid };
        let own = build("4f3649c 2026-12-13", 1);
        let texts = |daemons: &[Daemon]| -> Vec<String> {
            rows(&own, None, daemons).into_iter().map(|row| row.text).collect()
        };
        assert_eq!(
            texts(&[(Place::Here, Ok((build("4f3649c 2026-12-13", 5516), None)))]),
            ["window · 4f3649c 2026-12-13", "daemon · 4f3649c 2026-12-13 · pid 5516", "ghostty · a5ed303d0"]
        );
        // None asked after yet.
        assert_eq!(texts(&[]), ["window · 4f3649c 2026-12-13", "ghostty · a5ed303d0"]);
        // A daemon left from an earlier build, one from before any said, one
        // with another ghostty, and one that could not be reached.
        let mut newer = build("4f3649c 2026-12-13", 11);
        newer.ghostty = "ffff".into();
        assert_eq!(
            texts(&[
                (Place::Here, Ok((build("8f99d5f 2026-12-12", 7), None))),
                (Place::Remote("box".into()), Ok((build("", 9), None))),
                (Place::Remote("lab".into()), Ok((newer, None))),
                (Place::Remote("vm".into()), Err("ssh: timed out".into())),
            ])[1..5],
            [
                "daemon · 8f99d5f 2026-12-12 · pid 7 · another build",
                "daemon at box · a build that does not say · pid 9 · another build",
                "daemon at lab · 4f3649c 2026-12-13 · pid 11 · another build",
                "daemon at vm · not connected",
            ]
        );
    }

    #[test]
    fn about_opens_as_a_picker_of_its_rows() {
        let options = picker_options();
        let crate::picker::config::Source::Items(items) = &options.source else {
            panic!("expected items")
        };
        assert_eq!(items.values[0].text, format!("window · {}", nterm_session::REVISION));
        assert!(options.preview_visible && matches!(options.enter_action, crate::picker::config::EnterAction::Close));
        let picker = crate::picker::Picker::start(None, None, egui::Context::default(), options);
        assert_eq!(picker.label(), "ABOUT");
    }

    #[test]
    fn a_row_of_about_says_the_rest_in_its_preview() {
        let own = Build { nterm: "4f3649c 2026-12-13".into(), ghostty: "a5ed303d0c8b".into(), pid: 1 };
        let daemons = [
            (Place::Here, Ok((own.clone(), Some("eric@HOME".to_owned())))),
            (Place::Remote("vm".into()), Err("ssh: timed out".into())),
        ];
        let rows = rows(&own, Some("C:/bin/nterm.exe"), &daemons);
        assert!(rows[0].value.contains("ghostty  a5ed303d0c8b") && rows[0].value.ends_with("program  C:/bin/nterm.exe"));
        assert!(rows[1].value.contains("runs as  eric@HOME") && rows[1].value.ends_with("The same build as this window."));
        assert_eq!(rows[2].value, "The session daemon at vm\n\nNot connected: ssh: timed out");
        assert!(rows[3].value.ends_with("a5ed303d0c8b"));
    }
}

use super::*;
use nfm_search_core::{
    snapshot_store::SnapshotStore, store::PublishingStreamingItemStoreWithPayload,
};
use crate::session::{Previewed, Shown};
use crate::terminal::HeldRows;
use nfm_egui::fed::{Found, Page as Rows, Row};
use nterm_session::protocol::{Control, PickerSaid, PreviewKind};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[test]
fn workspace_scope_expands_picker_without_changing_cursor_origin() {
    for scope in [config::Scope::Pane, config::Scope::Workspace] {
        let ctx = egui::Context::default();
        let mut picker = items(&ctx);
        picker.scope = scope;
        picker.position = config::Position::FullPane;
        let workspace = egui::Rect::from_min_size(egui::pos2(0.0, 24.0), egui::vec2(1000.0, 700.0));
        let pane = egui::Rect::from_min_size(egui::pos2(510.0, 40.0), egui::vec2(460.0, 310.0));
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 750.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    picker.show_scoped(ui.ctx(), pane, Some(workspace), true);
                },
            );
            output.textures_delta.clear();
        }
        let panel = ctx
            .memory(|m| m.area_rect(egui::Id::new(("nterm-picker", picker.session_id))))
            .unwrap();
        let expected = if scope == config::Scope::Workspace {
            workspace
        } else {
            pane
        };
        assert!(
            expected.expand(1.0).contains_rect(panel),
            "{scope:?}: {panel:?}"
        );
        assert!(panel.width() > expected.width() * 0.9);
        picker.position = config::Position::Cursor;
        picker.cursor_row = Some(3);
        let placement = picker.placement(&ctx, workspace);
        assert_eq!(
            placement.anchor,
            Some(egui::pos2(
                pane.center().x,
                pane.top() + 4.0 * picker.typography.row_height
            ))
        );
    }
}

#[test]
fn a_layout_pads_the_pane_in_cells_and_its_preview_fills_what_is_left() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    picker.position = config::Position::Center;
    let padding = config::Padding { top: 2, bottom: 3, left: 4, right: 5 };
    picker.layout = Some(config::Layout { padding: Some(padding), ..Default::default() });
    let pane = egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(900.0, 600.0));
    let frames = |picker: &mut Picker| {
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 750.0))),
                    ..Default::default()
                },
                |ui| {
                    picker.show_scoped(ui.ctx(), pane, None, true);
                },
            );
            output.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::new(("nterm-picker", picker.session_id)))).unwrap()
    };
    // Padded, and in the middle of what the padding leaves, with no margin
    // of its own.
    let panel = frames(&mut picker);
    let cell = cell(&picker.typography, &ctx);
    let inside = egui::Rect::from_min_max(
        pane.min + egui::vec2(4.0 * cell.x, 2.0 * cell.y),
        pane.max - egui::vec2(5.0 * cell.x, 3.0 * cell.y),
    );
    let placement = picker.placement(&ctx, pane);
    assert_eq!((placement.bounds, placement.margin, placement.position), (inside, 0.0, nfm_egui::Position::Center));
    assert!((panel.left() - inside.left()).abs() < 1.0 && (panel.right() - inside.right()).abs() < 1.0, "{panel:?}");
    assert!((panel.center().y - inside.center().y).abs() < 3.0 && panel.height() < inside.height(), "{panel:?}");
    // Filling: all of what the padding leaves, wherever it was to go.
    picker.layout = Some(config::Layout {
        padding: Some(padding),
        preview_rows: Some(config::PreviewRows::Fill(config::Fill::Fill)),
        ..Default::default()
    });
    assert_eq!(picker.placement(&ctx, pane).position, nfm_egui::Position::FullPane);
    let panel = frames(&mut picker);
    assert!(inside.expand(1.0).contains_rect(panel) && panel.expand(1.0).contains_rect(inside), "{panel:?} {inside:?}");
    // The page that breaks a line is laid out as its own settings say.
    picker.line_split = true;
    let placement = picker.placement(&ctx, pane);
    assert_eq!((placement.bounds, placement.position), (pane, nfm_egui::Position::Center));
}

#[test]
fn padding_too_big_for_the_pane_leaves_room_for_the_picker() {
    let cell = egui::vec2(10.0, 20.0);
    let bounds = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(400.0, 300.0));
    let within = |padding: config::Padding| padding.within(bounds, cell);
    // 40 columns by 15 rows: this much fits.
    let fits = within(config::Padding { top: 1, bottom: 2, left: 3, right: 4 });
    assert_eq!(fits, egui::Rect::from_min_max(egui::pos2(130.0, 70.0), egui::pos2(460.0, 310.0)));
    // This much does not: 20 columns and 6 rows are left, the padding of
    // each side made smaller by the same part.
    let squeezed = within(config::Padding { top: 30, bottom: 60, left: 100, right: 100 });
    assert_eq!(squeezed.size(), egui::vec2(200.0, 120.0));
    assert_eq!(squeezed.center().x, bounds.center().x);
    assert_eq!(squeezed.top() - bounds.top(), 60.0);
    // A pane smaller than that is all the picker's.
    let small = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 60.0));
    assert_eq!(config::Padding { top: 5, bottom: 5, left: 5, right: 5 }.within(small, cell), small);
}

#[test]
fn text_preview_wrap_options_validate() {
    let items = |preview: serde_json::Value| {
        let definition = serde_json::json!({"type":"Items","items":[],"preview":preview});
        serde_json::from_value::<config::Definition>(definition)
            .map_err(|e| e.to_string())
            .and_then(|definition| definition.resolve("items", config::PickerDefaults::default()))
    };
    for (field, expected) in [(None, false), (Some(false), false), (Some(true), true)] {
        let mut preview = serde_json::json!({"type":"Text", "text":"long line"});
        if let Some(wrap) = field {
            preview["wrap"] = wrap.into();
        }
        let options = items(preview).unwrap().resolve(&Default::default()).unwrap();
        assert!(
            matches!(options.preview, Some(config::Preview::Text { wrap, .. }) if wrap == expected)
        );
    }
    assert!(items(serde_json::json!({"type":"Text", "text":"long line", "wrap":"true"})).is_err());
}

#[test]
fn text_preview_wrap_copy_preserves_hard_breaks_and_unicode() {
    for wrap in [false, true] {
        let ctx = egui::Context::default();
        let text = "a猫e\u{301}".repeat(80) + "\nsecond";
        let mut picker = Picker::start(
            None,
            ctx.clone(),
            config::Options {
                source: config::Source::Items(config::ItemsOptions {
                    values: vec![wire::Item {
                        text: "item".into(),
                        value: "item".into(),
                    }],
                    provider: None,
                }),
                preview: Some(config::Preview::Text {
                    line_numbers: None,
                    text: text.clone(),
                    wrap,
                }),
                ..Default::default()
            },
        );
        wait_selection(&ctx, &mut picker);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if !picker.shared.preview_focused() {
                frame(
                    &ctx,
                    &mut picker,
                    vec![key(egui::Key::W, egui::Modifiers::CTRL)],
                );
            }
            let (_, commands) = frame(
                &ctx,
                &mut picker,
                vec![key(
                    egui::Key::C,
                    egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                )],
            );
            if let Some(copied) = commands.iter().find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            }) {
                assert_eq!(copied.trim_end_matches('\n'), text, "wrap={wrap}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "text preview was not copied: wrap={wrap}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn worker_resolver(callback: &str) -> std::rc::Rc<crate::lua_callbacks::PreviewResolver> {
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let worker = crate::preview_worker::Worker::new(
        crate::preview_worker::ConfigSource(
            "return {pickers={test={preview={resolve=".to_owned() + callback + "}}}}",
            "@preview-test".into(),
            String::new(),
        ),
        "test".into(),
        None,
    );
    std::rc::Rc::new(crate::lua_callbacks::PreviewResolver {
        key: lua.create_registry_value(mlua::Value::Nil).unwrap(),
        lua,
        name: "test".into(),
        worker: Some(worker),
    })
}

/// The rendered preview of `value` in the bundled `nterm.git` picker built
/// by the Lua expression `picker` (e.g. `branches()`), in a scratch repository
/// prepared by `setup`, once its first line is `first_line`. None when git is
/// not installed.
fn git_module_preview(
    picker: &str,
    setup: impl FnOnce(&std::path::Path, &dyn Fn(&[&str])),
    value: &str,
    first_line: &str,
) -> Option<String> {
    let label: String = picker.chars().filter(char::is_ascii_alphanumeric).collect();
    let root =
        std::env::temp_dir().join(format!("ghostty-worker-git-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(&root)
            .output()
    };
    if git(&["init", "-q", "-b", "main"]).is_err() {
        eprintln!("git is not installed; skipping");
        return None;
    }
    setup(&root, &|args| {
        let output = git(args).unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    });
    // Preview workers evaluate the config again, so they need the module path too.
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let resolver = std::rc::Rc::new(crate::lua_callbacks::PreviewResolver {
        key: lua.create_registry_value(mlua::Value::Nil).unwrap(),
        lua,
        name: "test".into(),
        worker: Some(crate::preview_worker::Worker::new(
            crate::preview_worker::ConfigSource(
                format!("return {{ pickers = {{ test = require('nterm.git').{picker} }} }}"),
                "@git-module-test".into(),
                crate::preview_worker::module_path(&root.join("nterm.lua")),
            ),
            "test".into(),
            Some(crate::preview_worker::FactoryContext(
                serde_json::json!({"line": "", "line_before_cursor": ""}),
            )),
        )),
    });
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: value.into(),
                    value: value.into(),
                }],
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(resolver),
                max_bytes: None,
                max_scrollback_lines: None,
            }),
            params: [("cwd".into(), root.to_string_lossy().into_owned())].into(),
            ..Default::default()
        },
    );
    let text = wait_preview_rendered_text(&ctx, &mut picker, first_line);
    drop(picker);
    std::fs::remove_dir_all(&root).unwrap();
    Some(text)
}

#[test]
fn bundled_git_branch_preview_loads_in_workers_and_runs_git_directly() {
    let Some(text) = git_module_preview(
        "branches()",
        |_, git| {
            git(&["commit", "-q", "--allow-empty", "-m", "first"]);
            git(&["branch", "feature/x"]);
            git(&["commit", "-q", "--allow-empty", "-m", "second"]);
        },
        " \tfeature/x\tlocal\t2026-01-01\tTest\tfirst",
        "feature/x: 0 ahead, 1 behind main",
    ) else {
        return;
    };
    assert!(text.contains("first") && !text.contains("second"), "{text}");
}

#[test]
fn bundled_git_status_preview_shows_staged_unstaged_and_untracked_files() {
    let Some(text) = git_module_preview(
        "status()",
        |root, git| {
            std::fs::write(root.join("a.txt"), "one\n").unwrap();
            git(&["add", "a.txt"]);
            git(&["commit", "-q", "-m", "first"]);
            std::fs::write(root.join("a.txt"), "two\n").unwrap();
            git(&["add", "a.txt"]);
            std::fs::write(root.join("a.txt"), "three\n").unwrap();
        },
        "MM a.txt",
        "Staged",
    ) else {
        return;
    };
    // The unstaged diff follows, partly below the visible preview rows.
    assert!(
        text.contains("+two") && text.contains("Not staged"),
        "{text}"
    );

    // An untracked name with a space is quoted by git and shown as file text.
    git_module_preview(
        "status()",
        |root, _| std::fs::write(root.join("new file.txt"), "hello untracked\n").unwrap(),
        "?? \"new file.txt\"",
        "hello untracked",
    );
}

#[test]
#[cfg_attr(not(windows), ignore = "it runs cmd.exe and pwsh.exe")]
fn lua_preview_worker_cancels_busy_lua_and_retains_helpers_and_closures() {
    let root = std::env::temp_dir().join(format!("ghostty-lua-worker-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("text.txt"), "worker file content").unwrap();
    std::fs::write(
        root.join("image.png"),
        [
            137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 14, 73, 68, 65, 84, 120, 156, 99, 16, 145,
            211, 248, 15, 194, 0, 9, 95, 2, 179, 214, 64, 22, 134, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ],
    )
    .unwrap();
    let source = r#"
        local function read_bytes(path, cwd)
            local f = assert(io.open(cwd .. '/' .. path, 'rb'))
            local data = f:read('*a'); f:close(); return data
        end
        local function read(path, cwd) return {read_bytes(path, cwd)} end
        local run = preview.run
        return {pickers={x=function(context)
          local prefix = context.line
          return {preview={resolve=function(item, params)
            if item.value == 'slow' then
                local f = assert(io.open(params.cwd .. '/started', 'w')); f:write('yes'); f:close()
                -- Unlike a Lua loop, this native call cannot observe the hook.
                os.execute('cmd.exe /d /c ping -n 4 127.0.0.1 >nul')
            elseif item.value == 'file' then
                return {type='Text',lines=read('text.txt', params.cwd)}
            elseif item.value == 'image' then
                return {type='Image',bytes=read_bytes('image.png', params.cwd)}
            elseif item.value == 'timeout' then
                local ok = pcall(run, {args={'pwsh.exe','-NoProfile','-Command','Start-Sleep -Seconds 30'},timeout_ms=100})
                assert(not ok)
                return {type='Text',text='timeout handled'}
            else
                local result = run {args={'cmd.exe','/d','/c','echo command'},cwd=params.cwd}
                assert(result.exit_code == 0)
                return {type='Text',text=prefix .. result.stdout}
            end
          end}}
        end}}
    "#;
    let worker = crate::preview_worker::Worker::new(
        crate::preview_worker::ConfigSource(source.into(), "@worker-test".into(), String::new()),
        "x".into(),
        Some(crate::preview_worker::FactoryContext(
            serde_json::json!({"line":"captured "}),
        )),
    );
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let resolver = std::rc::Rc::new(crate::lua_callbacks::PreviewResolver {
        key: lua.create_registry_value(mlua::Value::Nil).unwrap(),
        lua,
        name: "x".into(),
        worker: Some(worker),
    });
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: ["slow", "file", "command", "timeout", "image"]
                    .into_iter()
                    .map(|v| wire::Item {
                        text: v.into(),
                        value: v.into(),
                    })
                    .collect(),
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(resolver),
                max_bytes: Some(4096),
                max_scrollback_lines: Some(100),
            }),
            params: [
                ("cwd".into(), root.to_string_lossy().into_owned()),
                ("query".into(), "slow".into()),
            ]
            .into(),
            ..Default::default()
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !root.join("started").exists() {
        frame(&ctx, &mut picker, vec![]);
        assert!(Instant::now() < deadline, "worker did not start");
        std::thread::sleep(Duration::from_millis(2));
    }
    // A native Lua call is blocked on another thread; UI frames must still finish.
    let start = Instant::now();
    frame(&ctx, &mut picker, vec![]);
    assert!(start.elapsed() < Duration::from_secs(1));
    let handoff = Instant::now();
    picker.shared.set_query("file");
    wait_preview_rendered_text(&ctx, &mut picker, "worker file content");
    assert!(
        handoff.elapsed() < Duration::from_secs(2),
        "new selection waited for blocked Lua IO"
    );
    picker.shared.set_query("image");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                picker.show(ui.ctx(), 24.0);
            },
        );
        let rendered = output
            .textures_delta
            .set
            .iter()
            .any(|(_, deltas)| deltas.iter().any(|delta| delta.image.size() == [2, 1]));
        output.textures_delta.clear();
        if rendered {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Lua image bytes were not decoded and rendered"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    picker.shared.set_query("command");
    wait_preview_rendered_text(&ctx, &mut picker, "captured command");
    picker.shared.set_query("timeout");
    wait_preview_rendered_text(&ctx, &mut picker, "timeout handled");
    picker.shared.set_query("file");
    wait_preview_rendered_text(&ctx, &mut picker, "worker file content");
    drop(picker);
    // Lua can resume before a timed-out process finishes spawning and releases
    // its working-directory handle. Cleanup remains owned by the command job.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::remove_dir_all(&root) {
            Ok(()) => break,
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("command did not release its fixture: {error}"),
        }
    }
}

#[test]
fn preview_appearance_receives_configured_copy_colors() {
    let ctx = egui::Context::default();
    let picker = items(&ctx);
    let mut frame = ctx.run_ui(egui::RawInput::default(), |_| {});
    frame.textures_delta.clear();
    let appearance = picker.appearance(&ctx);
    let palette = crate::colors::palette();
    assert_eq!(
        appearance.palette.search_active_background,
        Some(palette.match_highlight)
    );
    assert_eq!(
        appearance.palette.search_active_text,
        Some(palette.background)
    );
    assert_eq!(
        appearance.palette.search_match_background,
        Some(palette.search_match_background)
    );
    assert_eq!(
        appearance.palette.search_match_text,
        Some(palette.search_match_text)
    );
    assert_eq!(appearance.palette.yank_background, palette.yank_background);
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}
/// A Dynamic preview is resolved again when the selected row changes, not
/// each time more rows are published under it: the regression of e3746e4,
/// whose preview key had the source's version in it. Rows still coming
/// are a Command or File picker's, or the daemon's from a program.
#[test]
fn dynamic_preview_survives_stream_publications_before_completion() {
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: Vec::new(),
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(worker_resolver(
                    "function(item) calls=(calls or 0)+1; return {type='Text',text='preview call '..calls} end",
                )),
                max_bytes: None,
                max_scrollback_lines: None,
            }),
            preview_visible: true,
            sort: config::Sort::SourceOrder,
            ..Default::default()
        },
    );
    let store = Arc::new(SnapshotStore::new());
    let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
    picker.source = PickerSource::test_items(store);
    picker.shared.replace_source(&ctx, picker.source.provider(), String::new());
    for row in 0..4 {
        let previous_version = picker.shared.selection().map(|s| s.source_version);
        publisher.add_item(format!("item {row}").as_bytes(), Default::default());
        publisher.publish();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            frame(&ctx, &mut picker, Vec::new());
            if picker
                .shared
                .selection()
                .is_some_and(|s| Some(s.source_version) != previous_version)
            {
                break;
            }
            assert!(Instant::now() < deadline, "publication {row} was not displayed");
            std::thread::sleep(Duration::from_millis(2));
        }
        // The first row stays selected, and its preview is the first one.
        wait_preview_rendered_text(&ctx, &mut picker, "preview call 1");
    }
}

fn frame(
    ctx: &egui::Context,
    picker: &mut Picker,
    events: Vec<egui::Event>,
) -> (Option<Action>, Vec<egui::OutputCommand>) {
    let mut action = None;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            events,
            ..Default::default()
        },
        |ui| action = picker.show(ui.ctx(), 24.0),
    );
    output.textures_delta.clear();
    (action, output.platform_output.commands)
}
fn wait_selection(
    ctx: &egui::Context,
    picker: &mut Picker,
) -> nfm_egui::Selection<source::Candidate> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        frame(ctx, picker, vec![]);
        if let Some(selection) = picker.shared.selection() {
            return selection;
        }
        assert!(
            Instant::now() < deadline,
            "shared picker did not publish a selection"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_preview_rendered_text(
    ctx: &egui::Context,
    picker: &mut Picker,
    expected_first_line: &str,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                picker.show(ui.ctx(), 24.0);
            },
        );
        output.textures_delta.clear();
        let mut glyphs: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => {
                    Some((text.pos.y, text.pos.x, text.galley.text().to_owned()))
                }
                _ => None,
            })
            .collect();
        glyphs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut lines = Vec::<String>::new();
        let mut row_y = f32::NEG_INFINITY;
        for (y, _, text) in glyphs {
            if (y - row_y).abs() > 1.0 {
                lines.push(String::new());
                row_y = y;
            }
            lines.last_mut().unwrap().push_str(&text);
        }
        if lines
            .first()
            .is_some_and(|line| line.trim() == expected_first_line)
        {
            return lines.join("\n");
        }
        assert!(
            Instant::now() < deadline,
            "Preview never showed {expected_first_line}; rendered lines: {lines:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(windows)]
#[test]
fn command_preview_runs_through_nfm_using_the_accepted_value_and_cwd() {
    let ctx = egui::Context::default();
    let cwd = std::env::temp_dir().display().to_string();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "display".into(),
                    value: "inserted".into(),
                }],
                provider: None,
            }),
            preview: Some(config::Preview::Command {
                line_numbers: None,
                max_bytes: None,
                max_scrollback_lines: None,
                args: vec![
                    "cmd.exe".into(),
                    "/d".into(),
                    "/c".into(),
                    "echo {item}& cd".into(),
                ],
                cwd: Some(cwd.clone()),
            }),
            ..Default::default()
        },
    );
    let text = wait_preview_rendered_text(&ctx, &mut picker, "inserted");
    assert!(
        text.to_lowercase()
            .contains(&cwd.trim_end_matches(['/', '\\']).to_lowercase())
    );
}

#[cfg(windows)]
#[test]
fn lua_command_preview_resolves_once_and_nfm_owns_centering_paging_and_selection_changes() {
    let ctx = egui::Context::default();
    let command = worker_resolver(
        r#"function(item, params)
        assert(params.marker == 'passed')
        local result = preview.run {args={'cmd.exe','/d','/c','for /L %i in (0,1,29) do @echo row%i'}}
        assert(result.exit_code == 0)
        return {type='Ansi',bytes=result.stdout,center_line=tonumber(item.value)}
    end"#,
    );
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![
                    wire::Item {
                        text: "first".into(),
                        value: "20".into(),
                    },
                    wire::Item {
                        text: "second".into(),
                        value: "1".into(),
                    },
                ],
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(command),
                max_bytes: None,
                max_scrollback_lines: None,
            }),
            sort: config::Sort::SourceOrder,
            params: [("marker".into(), "passed".into())].into(),
            ..Default::default()
        },
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row14");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::PageUp, egui::Modifiers::CTRL)],
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row3");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::PageDown, egui::Modifiers::CTRL)],
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row14");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::N, egui::Modifiers::CTRL)],
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row0");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::P, egui::Modifiers::CTRL)],
    );
    assert!(!picker.shared.preview_visible());
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::P, egui::Modifiers::CTRL)],
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row0");
}
fn items(ctx: &egui::Context) -> Picker {
    Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "café shown".into(),
                    value: "inserted value".into(),
                }],
                provider: None,
            }),
            enter_action: config::EnterAction::SendInput,
            params: [("query".into(), "café".into())].into(),
            ..Default::default()
        },
    )
}
#[test]
fn an_accepted_result_is_told_apart_and_leaves_the_picker_as_it_was() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    wait_selection(&ctx, &mut picker);
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(action, Some(Action::SendInput(_))));
    // The pane ends the picker for this, or waits on its action; a page
    // shown on top comes back to it with nothing changed.
    let (action, _) = frame(&ctx, &mut picker, vec![]);
    assert!(action.is_none());
    assert_eq!(wait_selection(&ctx, &mut picker).text, "café shown");
    assert_eq!(picker.shared.query(), "café");
}

#[test]
fn unicode_display_copy_and_insert_value_survive_migration() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    assert_eq!(wait_selection(&ctx, &mut picker).text, "café shown");
    let (_, commands) = frame(&ctx, &mut picker, vec![egui::Event::Copy]);
    assert!(commands.contains(&egui::OutputCommand::CopyText("café shown".into())));
    assert_eq!(picker.shared.query(), "café");
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(action, Some(Action::SendInput(value)) if value == "inserted value"));
}

#[test]
fn complete_preview_uses_accepted_value_and_nfm_paging_and_copy() {
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "display".into(),
                    value: "inserted".into(),
                }],
                provider: None,
            }),
            preview: Some(config::Preview::Ansi {
                line_numbers: None,
                text: "\x1b[31m{item}\nsecond".into(),
            }),
            ..Default::default()
        },
    );
    assert!(
        picker.command_preview.is_none(),
        "NFM owns the complete-document preview"
    );
    wait_selection(&ctx, &mut picker);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if !picker.shared.preview_focused() {
            frame(
                &ctx,
                &mut picker,
                vec![key(egui::Key::W, egui::Modifiers::CTRL)],
            );
        }
        let (_, commands) = frame(
            &ctx,
            &mut picker,
            vec![key(
                egui::Key::C,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            )],
        );
        if commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text.contains("inserted") && text.contains("second"))) { break; }
        assert!(Instant::now() < deadline, "NFM preview was not copied");
        std::thread::sleep(Duration::from_millis(2));
    }
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Space, egui::Modifiers::ALT)],
    );
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(picker.shared.preview_focused());
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::W, egui::Modifiers::CTRL)],
    );
    assert!(!picker.shared.preview_focused());
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Space, egui::Modifiers::ALT)],
    );
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
    );
    assert!(!picker.shared.preview_focused());
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Space, egui::Modifiers::ALT)],
    );
    let (action, _) = frame(&ctx, &mut picker, vec![egui::Event::Text("a".into())]);
    assert!(action.is_none());
    assert!(picker.shared.preview_focused());
    let (_, commands) = frame(
        &ctx,
        &mut picker,
        vec![
            key(egui::Key::Y, egui::Modifiers::NONE),
            key(egui::Key::Y, egui::Modifiers::NONE),
        ],
    );
    assert!(commands.contains(&egui::OutputCommand::CopyText("second\n".into())));
}

#[test]
fn native_file_preview_callback_centers_pages_caches_and_copies_original_text() {
    let root = std::env::temp_dir().join(format!(
        "ghostty-native-file-preview-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("preview.rs");
    let text = (0..40)
        .map(|i| format!("row{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, &text).unwrap();
    let file = worker_resolver(
        r#"function(item, params)
        assert(item.text == 'display')
        local f = assert(io.open(params.cwd .. '/' .. item.value, 'rb')); local text = f:read('*a'); f:close(); return {type='Text',text=text,center_line=20,highlight_line=20}
    end"#,
    );
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "display".into(),
                    value: "preview.rs".into(),
                }],
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(file),
                max_bytes: None,
                max_scrollback_lines: None,
            }),
            params: [("cwd".into(), root.to_string_lossy().into_owned())].into(),
            ..Default::default()
        },
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row13");
    std::fs::write(&path, "changed after preview").unwrap();
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::PageUp, egui::Modifiers::CTRL)],
    );
    wait_preview_rendered_text(&ctx, &mut picker, "row2");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::W, egui::Modifiers::CTRL)],
    );
    assert!(picker.shared.preview_focused());
    let (_, commands) = frame(
        &ctx,
        &mut picker,
        vec![key(
            egui::Key::C,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        )],
    );
    assert!(commands.contains(&egui::OutputCommand::CopyText(text)));
    drop(picker);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg_attr(not(windows), ignore = "it runs cmd.exe and pwsh.exe")]
fn dynamic_preview_switches_between_native_file_image_and_text_and_caches_commands() {
    let root = std::env::temp_dir().join(format!("ghostty-dynamic-preview-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("native.txt"), "native dynamic text").unwrap();
    std::fs::write(
        root.join("image.png"),
        [
            137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 14, 73, 68, 65, 84, 120, 156, 99, 16, 145,
            211, 248, 15, 194, 0, 9, 95, 2, 179, 214, 64, 22, 134, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ],
    )
    .unwrap();
    let resolve = worker_resolver(
        r#"function(item, params)
            calls = (calls or 0) + 1
            if item.value == 'file' then
                local f = assert(io.open(params.cwd .. '/native.txt', 'rb')); local text = f:read('*a'); f:close(); return {type='Text',text=text}
            elseif item.value == 'image' then
                return {type='Command',output='Image',args={'pwsh.exe','-NoProfile','-Command',
                    '[IO.File]::AppendAllText("runs.txt", "x"); [Console]::OpenStandardOutput().Write([IO.File]::ReadAllBytes("image.png"))'}}
            else
                return {type='Command',output='Text',args={'cmd.exe','/d','/c','echo dynamic command text'}}
            end
        end"#,
    );
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: ["file", "image", "text"]
                    .into_iter()
                    .map(|v| wire::Item {
                        text: v.into(),
                        value: v.into(),
                    })
                    .collect(),
                provider: None,
            }),
            preview: Some(config::Preview::Dynamic {
                line_numbers: None,
                resolve: Some(resolve),
                max_bytes: Some(1024 * 1024),
                max_scrollback_lines: Some(100),
            }),
            params: [
                ("cwd".into(), root.to_string_lossy().into_owned()),
                ("query".into(), "file".into()),
            ]
            .into(),
            ..Default::default()
        },
    );
    wait_preview_rendered_text(&ctx, &mut picker, "native dynamic text");
    picker.shared.set_query("image");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                picker.show(ui.ctx(), 24.0);
            },
        );
        let texture = output.textures_delta.set.iter().find_map(|(id, deltas)| {
            deltas
                .iter()
                .any(|delta| delta.image.size() == [2, 1])
                .then_some(*id)
        });
        let rendered = texture.is_some_and(|id| {
            output.shapes.iter().any(
                |shape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == id),
            )
        });
        output.textures_delta.clear();
        if rendered {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Dynamic image preview was not rendered"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for _ in 0..5 {
        frame(
            &ctx,
            &mut picker,
            vec![key(egui::Key::PageDown, egui::Modifiers::CTRL)],
        );
    }
    assert_eq!(std::fs::read_to_string(root.join("runs.txt")).unwrap(), "x");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::W, egui::Modifiers::CTRL)],
    );
    assert!(
        !picker.shared.preview_focused(),
        "Images must not enter text copy mode"
    );
    picker.shared.set_query("text");
    wait_preview_rendered_text(&ctx, &mut picker, "dynamic command text");
    picker.shared.set_query("file");
    wait_preview_rendered_text(&ctx, &mut picker, "native dynamic text");
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::W, egui::Modifiers::CTRL)],
    );
    let (_, commands) = frame(
        &ctx,
        &mut picker,
        vec![key(
            egui::Key::C,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        )],
    );
    assert!(commands.contains(&egui::OutputCommand::CopyText("native dynamic text".into())));
    drop(picker);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn floating_palette_selection_returns_id_instead_of_display_label() {
    let float = |id| crate::terminal::workspace::FloatAt { workspace: 4, float: nterm_session::layout::GroupId(id) };
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::CommandPalette(vec![
                crate::actions::floating_pane_entry(float(7), "tools", false),
                crate::actions::floating_pane_entry(float(12), "nvim", true),
            ]),
            params: [("query".into(), "tools".into())].into(),
            ..Default::default()
        },
    );
    let selected = wait_selection(&ctx, &mut picker);
    assert!(selected.text.contains("tools"));
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(
        action,
        Some(Action::Execute(
            crate::actions::AppAction::RestoreFloatingPane(at)
        )) if at == float(7)
    ));
}

#[test]
fn structured_command_palette_returns_typed_action() {
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::CommandPalette(vec![crate::actions::Entry {
                id: "picker.files".into(),
                label: "Open files".into(),
                shortcut: Some("Ctrl+F".into()),
                cells: Vec::new(),
                action: crate::actions::AppAction::OpenPicker("files".into()),
            }]),
            params: [("query".into(), "/:Action=~files ".into())].into(),
            ..Default::default()
        },
    );
    let selection = wait_selection(&ctx, &mut picker);
    assert_eq!(
        picker.source.accepted_value(selection.item.node_index, &selection.text),
        "picker.files"
    );
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(
        matches!(action, Some(Action::Execute(crate::actions::AppAction::OpenPicker(name))) if name == "files")
    );
}

#[test]
fn workspace_picker_uses_workspace_bottom_and_returns_stable_targets() {
    use crate::actions::AppAction;
    use crate::terminal::{workspace::Workspace, workspace_picker::options as workspace_picker_options};
    let first = Workspace::of(41, 1, &[]);
    let second = Workspace::of(97, 2, &[]);
    let ctx = egui::Context::default();
    let mut options = workspace_picker_options(&[first, second], Some(41));
    assert_eq!(options.scope, config::Scope::Workspace);
    assert!(matches!(options.position, config::Position::Bottom));
    options.params.insert("query".into(), "2".into());
    let mut picker = Picker::start(None, ctx.clone(), options);
    let selected = wait_selection(&ctx, &mut picker);
    assert!(selected.text.contains("2"));
    assert_eq!(picker.source.label(), "WORKSPACES");
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    let expected = AppAction::SelectWorkspaceId(97);
    assert!(matches!(action, Some(Action::Execute(action)) if action == expected));
}

#[test]
fn lua_callback_retains_display_value_and_request_parameters() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let function = lua
        .load("return function() end")
        .eval::<mlua::Function>()
        .unwrap();
    let callback = std::rc::Rc::new(crate::lua_callbacks::Callback {
        key: lua.create_registry_value(function).unwrap(),
        lua,
        name: "fixture".into(),
    });
    picker.callback = Some(callback.clone());
    picker
        .request_params
        .insert("fixture".into(), "kept".into());
    wait_selection(&ctx, &mut picker);
    let (selected, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    let Some(Action::Custom(CustomAction {
        callback: actual,
        text,
        filesystem,
        range,
        value,
        params,
        accepted,
    })) = selected
    else {
        panic!("callback was not retained");
    };
    assert!(std::rc::Rc::ptr_eq(&actual, &callback));
    assert!(accepted);
    assert_eq!(text, "café shown");
    assert_eq!(value, "inserted value");
    assert!(!filesystem && range.is_none());
    assert_eq!(params["fixture"], "kept");
}

#[test]
fn picker_local_lua_key_receives_selection_without_closing() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let callback = std::rc::Rc::new(crate::lua_callbacks::Callback {
        key: lua
            .create_registry_value(
                lua.load("return function(app,item) app:close_picker(); app:paste(item.value) end")
                    .eval::<mlua::Function>()
                    .unwrap(),
            )
            .unwrap(),
        lua,
        name: "key fixture".into(),
    });
    picker.keys.push(config::PickerKey {
        description: "Paste selected item".into(),
        trigger: config::BindingTrigger::Key(egui::Key::Enter),
        mods: egui::Modifiers::CTRL,
        action: callback,
    });
    wait_selection(&ctx, &mut picker);
    let query = picker.shared.query().to_owned();
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![
            key(egui::Key::Enter, egui::Modifiers::CTRL),
            egui::Event::Text("x".into()),
        ],
    );
    let Some(Action::Custom(CustomAction {
        callback,
        text,
        filesystem,
        range,
        value,
        params,
        accepted,
    })) = action
    else {
        panic!("missing callback");
    };
    assert!(!accepted);
    assert_eq!(picker.shared.query(), query);
    assert!(!picker.shared.is_closed());
    let commands = callback
        .call_with_selection(
            &text,
            &value,
            filesystem,
            None,
            range,
            &params,
            String::new(),
        )
        .unwrap();
    assert!(
        matches!(&commands[..], [crate::lua_callbacks::Command::ClosePicker, crate::lua_callbacks::Command::Paste(text)] if text == "inserted value")
    );
    let mut repeat = key(egui::Key::Enter, egui::Modifiers::CTRL);
    if let egui::Event::Key { repeat, .. } = &mut repeat {
        *repeat = true;
    }
    assert!(
        frame(
            &ctx,
            &mut picker,
            vec![repeat, egui::Event::Text("x".into())]
        )
        .0
        .is_none()
    );
    assert_eq!(picker.shared.query(), query);
    let mut release = key(egui::Key::Enter, egui::Modifiers::CTRL);
    if let egui::Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    assert!(frame(&ctx, &mut picker, vec![release]).0.is_none());
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(action, Some(Action::SendInput(value)) if value == "inserted value"));
}

#[test]
fn picker_local_key_cannot_use_selection_after_query_edit() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    let lua = std::rc::Rc::new(mlua::Lua::new());
    picker.keys.push(config::PickerKey {
        description: "Stale fixture".into(),
        trigger: config::BindingTrigger::Key(egui::Key::Enter),
        mods: egui::Modifiers::CTRL,
        action: std::rc::Rc::new(crate::lua_callbacks::Callback {
            key: lua
                .create_registry_value(
                    lua.load("return function() error('stale') end")
                        .eval::<mlua::Function>()
                        .unwrap(),
                )
                .unwrap(),
            lua,
            name: "stale fixture".into(),
        }),
    });
    wait_selection(&ctx, &mut picker);
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![
            egui::Event::Text("no match".into()),
            key(egui::Key::Enter, egui::Modifiers::CTRL),
        ],
    );
    assert!(action.is_none());
    assert!(!picker.shared.is_closed());
}

#[test]
fn picker_enter_override_replaces_default_acceptance() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    let lua = std::rc::Rc::new(mlua::Lua::new());
    let table = lua
        .load("return {{key='Enter', action=function(app,item) app:paste(item.value) end}}")
        .eval::<mlua::Table>()
        .unwrap();
    picker.keys =
        crate::config::keybindings::parse_picker_keys(&lua, "fixture", Some(table)).unwrap();
    wait_selection(&ctx, &mut picker);
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(action, Some(Action::Custom(..))));
    assert!(!picker.shared.is_closed());
}

#[test]
fn replace_picker_from_accept_and_local_key_resets_source_and_callbacks() {
    for local_key in [false, true] {
        let ctx = egui::Context::default();
        let mut previous = items(&ctx);
        let lua = std::rc::Rc::new(mlua::Lua::new());
        let callback: mlua::Function = lua.load("return function(app,item) app:replace_picker('Details', {selected=item.value, query='target'}) end").eval().unwrap();
        previous.callback = Some(std::rc::Rc::new(crate::lua_callbacks::Callback {
            key: lua.create_registry_value(callback).unwrap(),
            lua: lua.clone(),
            name: "source".into(),
        }));
        if local_key {
            let keys = lua.load("return {{key='d', action=function(app,item) app:replace_picker('Details', {selected=item.value, query='target'}) end}}").eval().unwrap();
            previous.keys =
                crate::config::keybindings::parse_picker_keys(&lua, "source", Some(keys)).unwrap();
        }
        wait_selection(&ctx, &mut previous);
        let (action, _) = frame(
            &ctx,
            &mut previous,
            vec![key(
                if local_key {
                    egui::Key::D
                } else {
                    egui::Key::Enter
                },
                egui::Modifiers::NONE,
            )],
        );
        let Some(Action::Custom(CustomAction {
            callback,
            text,
            filesystem,
            range,
            value,
            params,
            accepted,
        })) = action
        else {
            panic!("expected callback")
        };
        assert_eq!(accepted, !local_key);
        let commands = callback
            .call(&text, &value, filesystem, None, range, &params)
            .unwrap();
        let crate::lua_callbacks::Command::ReplacePicker { name, params } = &commands[0] else {
            panic!("expected replacement")
        };
        assert_eq!(name, "Details");
        assert_eq!(params["selected"], "inserted value");
        let target = config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "target item".into(),
                    value: "target value".into(),
                }],
                provider: None,
            }),
            enter_action: config::EnterAction::SendInput,
            preview: Some(config::Preview::Text {
                line_numbers: None,
                text: "new preview".into(),
                wrap: true,
            }),
            ..Default::default()
        }
        .with_request(params.clone())
        .unwrap();
        let mut replacement = Picker::start_replacing(
            None,
            ctx.clone(),
            target,
            Some(previous),
        );
        assert!(!replacement.shared.is_closed());
        assert!(replacement.callback.is_none());
        assert!(replacement.keys.is_empty());
        assert_eq!(replacement.shared.query(), "target");
        assert_eq!(wait_selection(&ctx, &mut replacement).text, "target item");
        let (action, _) = frame(
            &ctx,
            &mut replacement,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(matches!(action, Some(Action::SendInput(value)) if value == "target value"));
    }
}

#[test]
fn command_palette_reload_entry_returns_reload_action() {
    let ctx = egui::Context::default();
    let entries = crate::actions::catalog(&config::Bindings::default(), false);
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::CommandPalette(entries),
            params: [("query".into(), "reload configuration".into())].into(),
            ..Default::default()
        },
    );
    wait_selection(&ctx, &mut picker);
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(
        action,
        Some(Action::Execute(crate::actions::AppAction::ReloadConfig))
    ));
}

#[test]
fn line_split_search_copy_accept_and_return_keep_document_coordinates() {
    let ctx = egui::Context::default();
    let mut picker = items(&ctx);
    wait_selection(&ctx, &mut picker);
    let original_query = picker.shared.query().to_owned();
    picker.position = config::Position::Top;
    picker.builtin_pickers.line_break = config::BuiltinPresentation {
        position: Some(config::Position::Center),
        preview_visible: Some(false),
        result_rows: Some(5),
        preview_rows: Some(8),
        preview_line_numbers: Some(config::LineNumbers::Hybrid),
    };
    let original_preview_visible = picker.shared.preview_visible();
    let original_line_numbers = picker.shared.preview_line_numbers();
    assert_eq!(original_line_numbers, nfm_egui::PreviewLineNumbers::Off);
    let mut lines = vec![""; 32];
    lines[31] = "name\t\"file name.txt\"\tsize";
    let source = PickerSource::split_line(&HeldRows::of(80, &lines), 0, 31).unwrap();
    picker.enter_line_split(&ctx, source);
    assert_eq!(picker.position, config::Position::Center);
    assert!(!picker.shared.preview_visible());
    assert_eq!(
        picker.shared.preview_line_numbers(),
        nfm_egui::PreviewLineNumbers::Hybrid
    );
    assert_eq!((picker.result_rows, picker.preview_rows), (5, 8));
    let selected = wait_selection(&ctx, &mut picker);
    assert_eq!(selected.text, "file name.txt");
    let range = selected.item.range.unwrap();
    assert_eq!(range.start, CellPosition { x: 6, y: 31 });
    assert_eq!(range.end, CellPosition { x: 18, y: 31 });
    let (_, copied) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::C, egui::Modifiers::CTRL)],
    );
    assert!(copied.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == "file name.txt")
    ));
    // Returning restores the old source/query; split mode never invokes the
    // parent's callback or Navigate action when accepting a fragment.
    assert!(
        matches!(picker.accept(selected), Some(Action::SendInput(text)) if text == "file name.txt")
    );
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::ALT)],
    );
    wait_selection(&ctx, &mut picker);
    assert!(picker.split_parent.is_none());
    assert_eq!(picker.position, config::Position::Top);
    assert_eq!(picker.shared.preview_visible(), original_preview_visible);
    assert_eq!(picker.shared.preview_line_numbers(), original_line_numbers);
    assert_eq!((picker.result_rows, picker.preview_rows), (RESULT_ROWS, 12));
    assert_eq!(picker.shared.query(), original_query);
}

#[test]
fn snapshot_byte_mapping_becomes_grapheme_cell_ranges() {
    let text = "界e\u{301}x ".to_owned();
    let columns = vec![0, 0, 0, 2, 2, 2, 3, 4];
    assert_eq!(text.len(), columns.len());
    let row = nfm_egui::copy_mode::TextRow {
        text,
        columns,
        wraps_to_next: false,
    };
    let line = source::split_line_cells(19, &row, 5);
    assert_eq!(line.cells[0].columns, 0..2);
    assert_eq!(line.cells[1].text, "e\u{301}");
    assert_eq!(line.cells[1].columns, 2..3);
    let result = nfm_picker_sources::line_split::split(&[line], 0, &[]);
    assert_eq!(result[0].columns, 0..4);
}

#[test]
fn final_line_split_grapheme_does_not_include_unoccupied_trailing_cells() {
    for (text, columns, end) in [
        ("file.txt", vec![10, 11, 12, 13, 14, 15, 16, 17], 18),
        ("file界", vec![10, 11, 12, 13, 14, 14, 14], 16),
        ("filee\u{301}", vec![10, 11, 12, 13, 14, 14, 14], 15),
        (
            "file👩‍💻",
            vec![10, 11, 12, 13, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14],
            16,
        ),
    ] {
        let row = nfm_egui::copy_mode::TextRow {
            text: text.into(),
            columns,
            wraps_to_next: false,
        };
        let line = source::split_line_cells(19, &row, 160);
        assert_eq!(line.cells.last().unwrap().columns.end, end, "{text}");
        let result = nfm_picker_sources::line_split::split(&[line], 0, &[]);
        let candidate = result
            .iter()
            .find(|candidate| candidate.text == text)
            .unwrap();
        assert_eq!(candidate.columns, 10..end, "{text}");
    }
}

#[test]
fn line_split_word_before_distant_exported_whitespace_has_exact_range() {
    for suffix in [" ", "\n"] {
        let row = nfm_egui::copy_mode::TextRow {
            text: format!("filename.txt{suffix}"),
            columns: (20..32).chain(std::iter::once(159)).collect(),
            wraps_to_next: false,
        };
        let line = source::split_line_cells(19, &row, 160);
        let result = nfm_picker_sources::line_split::split(&[line], 0, &[]);
        let candidate = result
            .iter()
            .find(|candidate| candidate.text == "filename.txt")
            .unwrap();
        assert_eq!(candidate.columns, 20..32, "{suffix:?}");
    }
}

#[cfg(windows)]
#[test]
fn command_source_order_survives_shared_search_and_navigation() {
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Command(config::CommandOptions {
                args: vec![
                    "cmd.exe".into(),
                    "/d".into(),
                    "/c".into(),
                    "echo xxa&& echo a".into(),
                ],
                cwd: None,
                line_continuation: None,
                unique: false,
                success_exit_codes: None,
                columns: None,
            }),
            sort: config::Sort::SourceOrder,
            params: [("query".into(), "a".into())].into(),
            enter_action: config::EnterAction::SendInput,
            ..Default::default()
        },
    );
    assert_eq!(wait_selection(&ctx, &mut picker).text.trim(), "xxa");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let appearance = picker.appearance(&ctx);
        let mut ready = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let result = picker.shared.show(
                ui.ctx(),
                nfm_egui::Placement::new(ui.ctx().content_rect()),
                &appearance,
                false,
            );
            ready = result.matched == 2 && !result.busy;
        });
        output.textures_delta.clear();
        if ready {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::N, egui::Modifiers::CTRL)],
    );
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(matches!(action, Some(Action::SendInput(value)) if value.trim() == "a"));
}
#[test]
fn file_source_reads_newest_first_and_accepts_joined_continuations() {
    let dir = std::env::temp_dir().join(format!("nterm-file-picker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("history.txt"),
        "old\nGet-Item `\r\n  -Force\nnewest\nold\n",
    )
    .unwrap();
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::TextFile(config::TextFileOptions {
                path: "{history}".into(),
                reverse: true,
                line_continuation: Some("`".into()),
                unique: true,
            }),
            sort: config::Sort::SourceOrder,
            // A relative parameter resolves against the request's cwd.
            params: [
                ("history".into(), "history.txt".into()),
                ("cwd".into(), dir.to_string_lossy().into_owned()),
            ]
            .into(),
            enter_action: config::EnterAction::SendInput,
            ..Default::default()
        },
    );
    assert_eq!(wait_selection(&ctx, &mut picker).text, "old");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let appearance = picker.appearance(&ctx);
        let mut ready = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let result = picker.shared.show(
                ui.ctx(),
                nfm_egui::Placement::new(ui.ctx().content_rect()),
                &appearance,
                false,
            );
            ready = result.matched == 3 && !result.busy;
        });
        output.textures_delta.clear();
        if ready {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    std::fs::remove_dir_all(&dir).unwrap();
    for _ in 0..2 {
        frame(
            &ctx,
            &mut picker,
            vec![key(egui::Key::N, egui::Modifiers::CTRL)],
        );
    }
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(
        matches!(&action, Some(Action::SendInput(value)) if value == "Get-Item \n  -Force"),
        "{:?}",
        action.as_ref().map(|_| ())
    );
}
#[test]
fn preview_toggle_and_help_use_shared_control() {
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Items(config::ItemsOptions {
                values: vec![wire::Item {
                    text: "one".into(),
                    value: "one".into(),
                }],
                provider: None,
            }),
            preview: Some(config::Preview::Text {
                line_numbers: None,
                text: "Preview {item}".into(),
                wrap: false,
            }),
            preview_visible: false,
            enter_action: config::EnterAction::SendInput,
            ..Default::default()
        },
    );
    wait_selection(&ctx, &mut picker);
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::P, egui::Modifiers::CTRL)],
    );
    assert!(picker.shared.preview_visible());
    frame(
        &ctx,
        &mut picker,
        vec![key(
            egui::Key::Slash,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        )],
    );
    assert!(picker.shared.keybinding_help_visible());
    assert!(
        frame(
            &ctx,
            &mut picker,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)]
        )
        .0
        .is_none()
    );
    assert!(!picker.shared.keybinding_help_visible());
    frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::P, egui::Modifiers::CTRL)],
    );
    assert!(!picker.shared.preview_visible());
    assert!(matches!(
        frame(
            &ctx,
            &mut picker,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)]
        )
        .0,
        Some(Action::Cancel)
    ));
}
#[test]
fn background_picker_does_not_consume_foreground_typing_or_focus() {
    let ctx = egui::Context::default();
    let mut background = items(&ctx);
    let mut foreground = items(&ctx);
    let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
    let floating = egui::Rect::from_min_size(egui::pos2(200.0, 100.0), egui::vec2(600.0, 500.0));
    for events in [vec![], vec![], vec![egui::Event::Text("x".into())]] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                events,
                ..Default::default()
            },
            |ui| {
                background.show_background_in_bounds(ui.ctx(), bounds);
                foreground.show_in_bounds(ui.ctx(), floating);
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(background.shared.query(), "café");
    assert_eq!(foreground.shared.query(), "caféx");
    assert!(ctx.memory(|m| {
        m.has_focus(egui::Id::new(("nterm-picker", foreground.session_id)).with("query"))
    }));
    let panel = ctx
        .memory(|m| m.area_rect(egui::Id::new(("nterm-picker", foreground.session_id))))
        .unwrap();
    assert!(floating.contains_rect(panel));
}

#[test]
fn pane_picker_focus_returns_after_floating_pane_is_shown_and_hidden() {
    let ctx = egui::Context::default();
    let mut main = items(&ctx);
    let mut floating = items(&ctx);
    let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
    for (floating_active, text) in [
        (false, ""),
        (false, "a"),
        (true, ""),
        (true, "b"),
        (false, "c"),
        (true, "d"),
        (false, "e"),
    ] {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                events: if text.is_empty() {
                    vec![]
                } else {
                    vec![egui::Event::Text(text.into())]
                },
                ..Default::default()
            },
            |ui| {
                if floating_active {
                    main.show_background_in_bounds(ui.ctx(), bounds);
                    floating.show_in_bounds(ui.ctx(), bounds);
                } else {
                    main.show_in_bounds(ui.ctx(), bounds);
                }
            },
        );
        output.drop_without_applying_deltas();
        let active = if floating_active { &floating } else { &main };
        assert!(ctx.memory(|m| {
            m.has_focus(egui::Id::new(("nterm-picker", active.session_id)).with("query"))
        }));
    }
    assert_eq!(main.shared.query(), "caféace");
    assert_eq!(floating.shared.query(), "cafébd");
}
#[test]
fn filesystem_picker_accepts_path_without_terminal_snapshot() {
    let root = std::env::temp_dir().join(format!("ghostty-shared-picker-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("file with spaces.txt");
    std::fs::write(&file, "fixture").unwrap();
    let ctx = egui::Context::default();
    let mut picker = Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::FileSystem(config::FileOptions {
                roots: vec![root.clone()],
                max_depth: 1,
                files_only: true,
                directories_only: false,
                relative: false,
                layout: config::FileLayout::Path,
            }),
            params: [("query".into(), "file with spaces".into())].into(),
            enter_action: config::EnterAction::SendInput,
            ..Default::default()
        },
    );
    wait_selection(&ctx, &mut picker);
    let (action, _) = frame(
        &ctx,
        &mut picker,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    assert!(
        matches!(action, Some(Action::SendInput(value)) if std::path::Path::new(&value) == file)
    );
    drop(picker);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn picker_double_click_override_receives_item_and_stays_open() {
    for overridden in [false, true] {
        let ctx = egui::Context::default();
        let mut picker = items(&ctx);
        if overridden {
            let lua = std::rc::Rc::new(mlua::Lua::new());
            picker.keys.push(config::PickerKey {
                trigger: config::BindingTrigger::DoubleClick, mods: egui::Modifiers::NONE, description: "Paste clicked item".into(),
                action: std::rc::Rc::new(crate::lua_callbacks::Callback {
                    key: lua.create_registry_value(lua.load("return function(app,item) app:close_picker(); app:paste(item.value) end").eval::<mlua::Function>().unwrap()).unwrap(),
                    lua, name: "double click fixture".into(),
                }),
            });
        }
        wait_selection(&ctx, &mut picker);
        frame(&ctx, &mut picker, vec![]);
        let row = egui::Id::new(("nterm-picker", picker.session_id)).with(("row", 0usize));
        let pos = ctx.read_response(row).expect("result row").rect.center();
        frame(&ctx, &mut picker, vec![egui::Event::PointerMoved(pos)]);
        let mut accepted = None;
        for _ in 0..2 {
            frame(
                &ctx,
                &mut picker,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            let (action, _) = frame(
                &ctx,
                &mut picker,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            if action.is_some() {
                accepted = action;
            }
        }
        if overridden {
            let Some(Action::Custom(CustomAction { text, value, .. })) = accepted else {
                panic!("missing clicked item");
            };
            assert_eq!(text, "café shown");
            assert_eq!(value, "inserted value");
            assert!(!picker.shared.is_closed());
        } else {
            assert!(
                matches!(accepted, Some(Action::SendInput(value)) if value == "inserted value")
            );
        }
    }
}

#[test]
fn preview_line_numbers_apply_when_a_picker_opens_or_is_replaced() {
    let ctx = egui::Context::default();
    let options = |line_numbers| config::Options {
        source: config::Source::Items(config::ItemsOptions {
            values: vec![wire::Item {
                text: "item".into(),
                value: "item".into(),
            }],
            provider: None,
        }),
        preview: Some(config::Preview::Text {
            line_numbers,
            text: "{item}".into(),
            wrap: false,
        }),
        ..Default::default()
    };
    let start = |line_numbers, previous| {
        Picker::start_replacing(
            None,
            ctx.clone(),
            options(line_numbers),
            previous,
        )
    };
    let first = start(Some(config::LineNumbers::Relative), None);
    assert_eq!(
        first.shared.preview_line_numbers(),
        nfm_egui::PreviewLineNumbers::Relative
    );
    // A replacement that reuses the control takes the new picker's style,
    // and an unset one turns numbers off.
    let second = start(Some(config::LineNumbers::Absolute), Some(first));
    assert_eq!(
        second.shared.preview_line_numbers(),
        nfm_egui::PreviewLineNumbers::Absolute
    );
    let third = start(None, Some(second));
    assert_eq!(
        third.shared.preview_line_numbers(),
        nfm_egui::PreviewLineNumbers::Off
    );
}

/// The rows of a picker of workspaces: sessions no window shows, then a
/// remote whose row says where its connection stands.
fn workspace_rows(remote: &str) -> Vec<crate::actions::Entry> {
    use crate::actions::{AppAction, Entry};
    let row = |id: &str, cells: &[&str], action| Entry {
        id: id.into(),
        label: String::new(),
        shortcut: None,
        cells: cells.iter().map(|cell| cell.to_string()).collect(),
        action,
    };
    let session = |name: &str| {
        row(name, &[name, "detached"], AppAction::AttachSession(name.into()))
    };
    let place = crate::session::Place::Remote("vm".into());
    vec![
        session("one"),
        session("two"),
        session("three"),
        row("place.vm", &["vm", remote], AppAction::PlacePage(place)),
    ]
}
fn workspace_picker(ctx: &egui::Context, rows: Vec<crate::actions::Entry>) -> Picker {
    Picker::start(
        None,
        ctx.clone(),
        config::Options {
            source: config::Source::Workspaces(rows),
            sort: config::Sort::Score,
            ..Default::default()
        },
    )
}

#[test]
fn a_picker_of_workspaces_keeps_where_its_selection_is_as_a_remote_connects() {
    let ctx = egui::Context::default();
    let mut picker = workspace_picker(&ctx, workspace_rows("connecting\u{2026}"));
    let folders = picker.list_folders(crate::session::Place::Here).expect("it lists folders");
    folders.set(&["C:/src/a".into(), "C:/src/b".into()], true);
    let first = wait_selection(&ctx, &mut picker);
    // Down the list, which is up or down on screen as the query is.
    let to_third = |picker: &mut Picker, key| {
        for _ in 0..2 {
            frame(&ctx, picker, vec![self::key(key, egui::Modifiers::NONE)]);
        }
        picker.shared.selection().unwrap()
    };
    let mut selected = to_third(&mut picker, egui::Key::ArrowDown);
    if selected.index == first.index {
        selected = to_third(&mut picker, egui::Key::ArrowUp);
    }
    assert_eq!((selected.member, selected.text.contains("three")), (0, true));
    // The remote connects, and its row says so: the rows are given again.
    assert!(picker.set_entries(&ctx, workspace_rows("connected")));
    let deadline = Instant::now() + Duration::from_secs(5);
    let now = loop {
        frame(&ctx, &mut picker, vec![]);
        // Shown once the selection is of the rows as they were searched again.
        if let Some(now) = picker.shared.selection()
            && !std::ptr::addr_eq(Arc::as_ptr(&now.snapshot), Arc::as_ptr(&selected.snapshot))
        {
            break now;
        }
        assert!(Instant::now() < deadline, "the rows given again were not shown");
        std::thread::sleep(Duration::from_millis(2));
    };
    // The selection is where it was, on the same row.
    assert_eq!((now.member, now.index), (selected.member, selected.index));
}


/// On a folder's row Tab shows what is in the folder, and Ctrl+U what is
/// above the page's, each as a page: Enter is what starts a workspace.
#[test]
fn a_folders_row_is_gone_into_with_tab_and_out_of_with_ctrl_u() {
    use crate::actions::AppAction;
    let ctx = egui::Context::default();
    let place = crate::session::Place::Here;
    // A page of folders alone has none of the picker's own rows.
    let mut picker = workspace_picker(&ctx, Vec::new());
    let folders = picker.list_folders(place.clone()).expect("it lists folders");
    folders.set(&[r"C:\src".into()], true);
    let selected = wait_selection(&ctx, &mut picker);
    assert_eq!(selected.text, r"C:\src");
    let pressed = |picker: &mut Picker, key, modifiers| frame(&ctx, picker, vec![self::key(key, modifiers)]).0;
    let inside = pressed(&mut picker, egui::Key::Tab, egui::Modifiers::NONE);
    let Some(Action::Execute(AppAction::FolderPage(of, folder))) = inside else { panic!("Tab did not go in") };
    assert_eq!((of, folder.as_deref()), (place.clone(), Some(r"C:\src")));
    let above = pressed(&mut picker, egui::Key::U, egui::Modifiers::CTRL);
    assert!(matches!(above, Some(Action::Execute(AppAction::FolderUp))), "Ctrl+U did not go up");
    let chosen = pressed(&mut picker, egui::Key::Enter, egui::Modifiers::NONE);
    let Some(Action::Execute(AppAction::CreateWorkspaceIn(of, folder))) = chosen else { panic!("Enter") };
    assert_eq!((of, folder.as_str()), (place, r"C:\src"));
    // A session's row is no folder: Tab does nothing on it, and Ctrl+U
    // goes up from the page all the same.
    let ctx = egui::Context::default();
    let pressed = |picker: &mut Picker, key, modifiers| frame(&ctx, picker, vec![self::key(key, modifiers)]).0;
    let mut picker = workspace_picker(&ctx, workspace_rows("connected"));
    wait_selection(&ctx, &mut picker);
    assert!(pressed(&mut picker, egui::Key::Tab, egui::Modifiers::NONE).is_none());
    let above = pressed(&mut picker, egui::Key::U, egui::Modifiers::CTRL);
    assert!(matches!(above, Some(Action::Execute(AppAction::FolderUp))));
}

/// A picker of what a copy of 80 rows, "row 0" to "row 79", has, and the daemon
/// as it knows it.
struct Listing {
    ctx: egui::Context,
    picker: Picker,
    shown: Arc<Shown>,
    told: Arc<Mutex<Vec<PickerSaid>>>,
    copy: HeldRows,
}

/// What the pane asked for it with.
const ASKED: u64 = 4;
const COPY: CopyAt = CopyAt { number: 1, columns: 10 };

impl Listing {
    fn new() -> Self {
        let lines: Vec<String> = (0..80).map(|row| format!("row {row}")).collect();
        let copy = HeldRows::of(COPY.columns, &lines.iter().map(String::as_str).collect::<Vec<_>>());
        let ctx = egui::Context::default();
        let source = config::Source::Scrollback { regex: regex::Regex::new(".+").unwrap(), unique: false, prompts: false };
        let preview = Some(config::Preview::Scrollback { rows: 12, line_numbers: None });
        let options = config::Options { source, preview, preview_visible: false, ..Default::default() };
        let picker = Picker::start(Some(Asked { copy: COPY, ask: Ok(ASKED) }), ctx.clone(), options);
        let told = Arc::new(Mutex::new(Vec::new()));
        let hears = told.clone();
        let tell = move |control| {
            if let Control::Picker { said, .. } = control {
                hears.lock().unwrap().push(said);
            }
        };
        let mut shown = Shown::new(9, "scrollback".into(), String::new(), tell, || {});
        shown.asked = Some(ASKED);
        Self { ctx, picker, shown: Arc::new(shown), told, copy }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Option<Action> {
        frame(&self.ctx, &mut self.picker, events).0
    }

    /// What the daemon is told next that `wanted` takes.
    fn hears<T>(&mut self, wanted: impl Fn(&PickerSaid) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.frame(vec![]);
            let found = self.told.lock().unwrap().drain(..).filter_map(|said| wanted(&said)).last();
            if let Some(found) = found {
                return found;
            }
            assert!(Instant::now() < deadline, "the daemon was not told");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn asked(&mut self) -> (u64, String) {
        self.hears(|said| match said {
            PickerSaid::Query { revision, query, .. } => Some((*revision, query.clone())),
            _ => None,
        })
    }

    /// The daemon answers with these rows of the copy.
    fn answer(&mut self, (revision, query): (u64, String), rows: &[u32]) {
        let page = Rows {
            version: 1,
            rows: rows.iter().map(|row| Row { index: 100 + *row as usize, text: format!("row {row}"), fields: None }).collect(),
            ..Default::default()
        };
        let (source, results) = page.into_rows();
        let found = Found {
            revision,
            query,
            source: Arc::new(source),
            epoch: 0,
            append_only: true,
            matched: rows.len(),
            results,
            total: 80,
            skipped: 0,
            done: true,
        };
        self.shown.found(revision, found, rows.iter().map(|row| cells(*row)).collect());
    }

    /// It sends the rows around `y` for a preview.
    fn sends_around(&mut self, y: u64) {
        let request = self.hears(|said| match said {
            PickerSaid::Preview { request, .. } => Some(*request),
            _ => None,
        });
        let bytes = Some((PreviewKind::Rows, self.copy.around(y, 5).encode()));
        self.shown.previewed(request, Ok(Previewed { bytes, ..Default::default() }));
    }
}

/// The cells of the digits of row `row`.
fn cells(row: u32) -> CellRange {
    let y = row.into();
    CellRange { start: CellPosition { x: 4, y }, end: CellPosition { x: 5, y } }
}

#[test]
fn a_scrollback_picker_is_open_before_the_daemon_runs_it_and_lists_what_that_finds() {
    let mut on = Listing::new();
    on.frame(vec![egui::Event::Text("ro".into())]);
    on.frame(vec![]);
    assert!(on.picker.awaits(ASKED) && !on.picker.awaits(ASKED + 1));
    assert_eq!(on.picker.copy(), Some(COPY));
    on.picker.opened(on.shown.clone());
    assert!(!on.picker.awaits(ASKED));
    // It is asked what was typed meanwhile, and then all that is.
    let first = on.asked();
    assert_eq!(first.1, "ro");
    on.frame(vec![egui::Event::Text("w".into())]);
    let second = on.asked();
    assert!(second.0 > first.0 && second.1 == "row");
    // What it found for the first is not wanted any more.
    on.answer(first, &[1]);
    on.answer(second, &[60, 61]);
    let selected = wait_selection(&on.ctx, &mut on.picker);
    assert_eq!((selected.text.as_str(), selected.item.range), ("row 60", Some(cells(60))));

    // The rows around the selected one show, and are had for the next too.
    let around = on.picker.source.rows_around();
    let around = || around(&selected, &nfm_egui::Cancellation::never());
    std::thread::scope(|scope| {
        let rows = scope.spawn(around);
        on.sends_around(60);
        rows.join().unwrap().unwrap();
    });
    let (document, range) = around().unwrap();
    let range = range.unwrap();
    assert_eq!(document.source_row(60).unwrap().text, "row 60");
    assert_eq!((Some(range.start), Some(range.end)), (document.source_position(60, 4), document.source_position(60, 5)));

    // Enter goes to its first cell.
    let chosen = on.frame(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert!(matches!(chosen, Some(Action::Navigate(cell)) if cell == cells(60).start));
    // Gone, it is the daemon's no more.
    on.told.lock().unwrap().clear();
    drop(on.picker);
    assert!(matches!(on.told.lock().unwrap()[..], [PickerSaid::Close { refused: None, .. }]));
}

#[test]
fn a_line_is_split_while_its_rows_are_on_their_way_and_the_rows_listed_come_back() {
    let mut on = Listing::new();
    on.picker.opened(on.shown.clone());
    let asked = on.asked();
    on.answer(asked, &[60, 61]);
    wait_selection(&on.ctx, &mut on.picker);
    on.frame(vec![key(egui::Key::B, egui::Modifiers::CTRL)]);
    // What is typed now is for the parts.
    on.frame(vec![egui::Event::Text("ow".into())]);
    assert!(on.picker.line_split && on.picker.shared.query() == "ow" && on.picker.copy() == Some(COPY));
    on.sends_around(60);
    let part = wait_selection(&on.ctx, &mut on.picker);
    let cell = |x| CellPosition { x, y: 60 };
    assert_eq!((part.text.as_str(), part.item.range), ("row", Some(CellRange { start: cell(0), end: cell(2) })));
    // Back at the rows, which the daemon is asked for again.
    on.frame(vec![key(egui::Key::ArrowLeft, egui::Modifiers::ALT)]);
    let asked = on.asked();
    assert!(!on.picker.line_split && asked.1.is_empty());
    on.answer(asked, &[7]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while wait_selection(&on.ctx, &mut on.picker).text != "row 7" {
        assert!(Instant::now() < deadline);
    }
}

#[test]
fn a_scrollback_picker_that_the_daemon_will_not_run_says_why() {
    let mut on = Listing::new();
    on.frame(vec![]);
    on.picker.refused(ASKED + 1, "of another");
    assert!(on.picker.error.lock().unwrap().is_none());
    on.picker.refused(ASKED, "The copy is gone");
    on.frame(vec![]);
    assert_eq!(on.picker.error.lock().unwrap().as_deref(), Some("The copy is gone"));
    assert!(on.frame(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]).is_none());
    // Other pickers list no copy.
    let options = config::Options { source: config::Source::CommandPalette(Vec::new()), ..Default::default() };
    assert!(Page::Picker(Picker::start(None, on.ctx.clone(), options)).copy().is_none());
}

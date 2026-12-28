#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
// What a pane is drawn with has more types in it than are looked into otherwise.
#![recursion_limit = "256"]

mod about;
mod actions;
mod app;
mod clipboard;
mod colors;
mod config;
mod error_log;
mod gpu;
mod graphics;
mod grid;
mod input;
mod lua_callbacks;
#[cfg(windows)]
mod memory;
mod messages;
mod native_error;
mod painter;
mod picker;
mod presentation;
mod preview_worker;
mod search;
mod session;
mod terminal;
mod themes;
mod toast;
mod worker;


fn main() -> std::process::ExitCode {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|panic| {
            Err(native_error::FatalError::new(
                "continue after an internal application failure",
                native_error::panic_detail(panic.as_ref()),
            ))
        });
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            native_error::show(&error.to_string());
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), native_error::FatalError> {
    use native_error::FatalResult;
    let mut issues = Vec::new();
    let arguments = std::env::args_os()
        .enumerate()
        .map(|(index, argument)| {
            argument.into_string().map_err(|_| {
                native_error::FatalError::new(
                    "read startup arguments",
                    format!("Argument {index} contains invalid Unicode"),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (style, pickers, floating_padding, ui_colors, reload_source) =
        config::prepare_with_reload(arguments, &mut issues).fatal("read startup arguments")?;
    #[cfg(windows)]
    if let Err(error) = memory::limit() {
        session::window_log(format_args!("the window's memory has no limit: {error}"));
    }
    crate::colors::COLORS.configure(ui_colors);
    app::run(style, pickers, floating_padding, issues, reload_source)
}

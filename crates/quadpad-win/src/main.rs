//! quadpad in a native Windows window.
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's Windows runner.

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    // See `quadpad-gtk`'s identical lines for why this resolution lives
    // here rather than in `quadpad-core`.
    let cli_args = std::env::args_os().skip(1).map(std::path::PathBuf::from);
    let app = match quadraui::paths::resolve(quadraui::AppPathKind::UserData) {
        Ok(data_dir) => quadpad_core::QuadpadApp::with_persistence(data_dir),
        Err(_) => quadpad_core::QuadpadApp::new(),
    }
    .with_cli_args(cli_args);
    // Unlike `gtk::RunConfig`, Win's default is single-instance *off* —
    // opt in so a second launch forwards its `argv` here via
    // `WM_COPYDATA` as `UiEvent::OpenRequested` (`QuadpadApp::handle`
    // opens it) instead of opening a second window.
    let config = quadraui::win::RunConfig::new(quadpad_core::APP_NAME).with_single_instance(true);
    match quadraui::win::run_with(app, config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quadpad: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn main() -> std::process::ExitCode {
    eprintln!("quadpad-win only runs on Windows; use the build for your platform.");
    std::process::ExitCode::FAILURE
}

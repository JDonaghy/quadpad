//! quadpad in a GTK4 window (Linux).
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's GTK runner.

/// Reverse-DNS app id: GTK/GLib's single-instance dedup and dock/taskbar
/// integration key off this.
const APP_ID: &str = "io.github.jdonaghy.quadpad";

fn main() -> std::process::ExitCode {
    // Handled before anything GTK-related: a bug report can run this with
    // no display at all, and the answer must name the exact quadraui
    // revision the binary was built against (`quadpad_core::version_line`).
    if std::env::args_os().skip(1).any(|a| a == "--version") {
        println!("{}", quadpad_core::version_line());
        return std::process::ExitCode::SUCCESS;
    }

    // `quadpad-core` stays backend-neutral, so it can't resolve its own
    // data directory — this binary already depends on a concrete
    // backend feature (`gtk`), so it does it here and hands the result
    // in. No directory (an unsupported platform, or a resolution
    // failure) falls back to an unpersisted session rather than
    // refusing to start.
    let cli_args = std::env::args_os().skip(1).map(std::path::PathBuf::from);
    let app = match quadraui::paths::resolve(quadraui::AppPathKind::UserData) {
        Ok(data_dir) => quadpad_core::QuadpadApp::with_persistence(data_dir),
        Err(_) => quadpad_core::QuadpadApp::new(),
    }
    .with_cli_args(cli_args);
    // `RunConfig::new`'s single-instance dedup defaults on: GTK forwards
    // a second launch's `argv` to this one as `UiEvent::OpenRequested`
    // (`QuadpadApp::handle` opens it) instead of starting a new window.
    let config = quadraui::gtk::RunConfig::new(APP_ID, quadpad_core::APP_NAME);
    match quadraui::gtk::run_with(app, config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quadpad: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

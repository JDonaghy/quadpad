//! quadpad in a GTK4 window (Linux).
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's GTK runner.

/// Reverse-DNS app id: GTK/GLib's single-instance dedup and dock/taskbar
/// integration key off this.
const APP_ID: &str = "io.github.jdonaghy.quadpad";

fn main() -> std::process::ExitCode {
    // `quadpad-core` stays backend-neutral, so it can't resolve its own
    // data directory — this binary already depends on a concrete
    // backend feature (`gtk`), so it does it here and hands the result
    // in. No directory (an unsupported platform, or a resolution
    // failure) falls back to an unpersisted session rather than
    // refusing to start.
    let app = match quadraui::paths::resolve(quadraui::AppPathKind::UserData) {
        Ok(data_dir) => quadpad_core::QuadpadApp::with_persistence(data_dir),
        Err(_) => quadpad_core::QuadpadApp::new(),
    };
    let config = quadraui::gtk::RunConfig::new(APP_ID, quadpad_core::APP_NAME);
    match quadraui::gtk::run_with(app, config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quadpad: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

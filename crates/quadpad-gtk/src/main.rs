//! quadpad in a GTK4 window (Linux).
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's GTK runner.

/// Reverse-DNS app id: GTK/GLib's single-instance dedup and dock/taskbar
/// integration key off this.
const APP_ID: &str = "io.github.jdonaghy.quadpad";

fn main() -> std::process::ExitCode {
    let app = quadpad_core::QuadpadApp::new();
    let config = quadraui::gtk::RunConfig::new(APP_ID, quadpad_core::APP_NAME);
    match quadraui::gtk::run_with(app, config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quadpad: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

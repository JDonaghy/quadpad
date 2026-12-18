//! quadpad in a native macOS window.
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's macOS runner.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let app = quadpad_core::QuadpadApp::new();
    let config = quadraui::macos::RunConfig::new(quadpad_core::APP_NAME);
    match quadraui::macos::run_with(app, config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quadpad: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("quadpad-mac only runs on macOS; use the build for your platform.");
    std::process::ExitCode::FAILURE
}

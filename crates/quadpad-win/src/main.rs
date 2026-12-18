//! quadpad in a native Windows window.
//!
//! All application state and behaviour live in `quadpad-core`; this
//! binary only hands `QuadpadApp` to quadraui's Windows runner.

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    let app = quadpad_core::QuadpadApp::new();
    let config = quadraui::win::RunConfig::new(quadpad_core::APP_NAME);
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

//! Backend-neutral core of quadpad.
//!
//! The application logic, view state and persistence live here. Platform
//! binaries are thin wiring around it.

mod app;
mod command;
mod encoding;
mod ex;
mod find;
mod layout;
mod menu;
mod persistence;
mod settings;

pub use app::{QuadpadApp, TAB_GROUP_ID};
pub use command::Command;
pub use encoding::{
    DecodeError, DecodedText, Encoding, LineEnding, LineEndingSummary, LineEndings, decode, encode,
};

/// The application's display name.
pub const APP_NAME: &str = "quadpad";

/// The git revision of quadraui this binary was built against, resolved
/// from `Cargo.lock` at build time (`build.rs`). `"unknown"` only if
/// neither `Cargo.lock` nor the workspace `Cargo.toml` was readable.
pub const QUADRAUI_REV: &str = env!("QUADPAD_QUADRAUI_REV");

/// One line for `quadpad --version`: this build's own version plus the
/// quadraui revision it is made of, so a bug report can say exactly what
/// it ran.
pub fn version_line() -> String {
    format!(
        "{APP_NAME} {} (quadraui {QUADRAUI_REV})",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_is_quadpad() {
        assert_eq!(APP_NAME, "quadpad");
    }

    #[test]
    fn version_line_names_app_version_and_quadraui_revision() {
        let line = version_line();
        assert!(line.starts_with("quadpad "), "got {line:?}");
        assert!(line.contains(env!("CARGO_PKG_VERSION")), "got {line:?}");
        assert!(line.contains(QUADRAUI_REV), "got {line:?}");
        assert!(line.contains("quadraui"), "got {line:?}");
    }
}

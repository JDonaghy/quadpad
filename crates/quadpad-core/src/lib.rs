//! Backend-neutral core of quadpad.
//!
//! The application logic, view state and persistence live here. Platform
//! binaries are thin wiring around it.

mod app;
mod command;
mod encoding;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_is_quadpad() {
        assert_eq!(APP_NAME, "quadpad");
    }
}

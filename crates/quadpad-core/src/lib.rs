//! Backend-neutral core of quadpad.
//!
//! The application logic, view state and persistence live here. Platform
//! binaries are thin wiring around it.

mod app;

pub use app::{QuadpadApp, TAB_BAR_ID};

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

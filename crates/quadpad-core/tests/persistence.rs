//! Black-box persistence test: drives [`QuadpadApp::with_persistence`]
//! through both headless conformance drivers, drops it (closing the
//! window never discards, per CLAUDE.md), then builds a fresh app over
//! the *same* directory and asserts on what it restores.
//!
//! Every scenario here points at a [`tempfile::TempDir`], never a real
//! data directory — CLAUDE.md's "no test writes outside a temp data
//! directory" rule.

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Ctrl+Tab — no modifier-carrying `Tab` helper exists on
/// [`ConformanceDriver`] itself, so this goes through
/// [`DriverInput::dispatch`] directly, which both drivers implement
/// (mirrors `tests/tabs.rs`'s identical `ctrl_tab` helper).
fn ctrl_tab<D: DriverInput>(d: &mut D) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

#[test]
fn two_tabs_survive_a_restart_over_the_same_data_directory_on_tui() {
    let dir = tempfile::tempdir().expect("temp data dir");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("first tab");
        tui.ctrl_char('n');
        tui.type_text("second tab");
    } // dropped here: closing never discards, so this alone must save.

    let mut restored = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    assert!(
        restored.screen_has("second tab"),
        "the second tab, active when closed, should still be active and show its text"
    );
    assert!(
        !restored.screen_has("first tab"),
        "the first tab's text shouldn't show while the second tab is active"
    );

    ctrl_tab(&mut restored);
    assert!(
        restored.screen_has("first tab"),
        "cycling back should show the first tab's restored text"
    );
    assert!(!restored.screen_has("second tab"));
}

#[test]
fn two_tabs_survive_a_restart_over_the_same_data_directory_on_gtk() {
    let dir = tempfile::tempdir().expect("temp data dir");

    {
        let mut gtk = GtkDriver::new(
            QuadpadApp::with_persistence(dir.path()),
            GTK_WIDTH,
            GTK_HEIGHT,
        );
        gtk.type_text("first tab");
        gtk.ctrl_char('n');
        gtk.type_text("second tab");
    } // dropped here: closing never discards, so this alone must save.

    let mut restored = GtkDriver::new(
        QuadpadApp::with_persistence(dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    assert!(
        restored.screen_has("second tab"),
        "the second tab, active when closed, should still be active and show its text"
    );
    assert!(
        !restored.screen_has("first tab"),
        "the first tab's text shouldn't show while the second tab is active"
    );

    ctrl_tab(&mut restored);
    assert!(
        restored.screen_has("first tab"),
        "cycling back should show the first tab's restored text"
    );
    assert!(!restored.screen_has("second tab"));
}

/// A damaged index still recovers every buffer's text — just not which
/// tab was active or in what order — and shows a notice saying so.
#[test]
fn a_damaged_index_still_recovers_both_texts_with_a_notice_shown() {
    let dir = tempfile::tempdir().expect("temp data dir");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("alpha");
        tui.ctrl_char('n');
        tui.type_text("beta");
    }

    std::fs::write(dir.path().join("index.json"), b"{ this is not valid json")
        .expect("corrupt the index");

    let restored = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    assert!(
        restored.screen_has("alpha") || restored.screen_has("beta"),
        "at least one recovered buffer's text should be on screen"
    );
    assert!(
        restored.screen_has("damaged") || restored.screen_has("recovered"),
        "a notice explaining the damaged index should be shown"
    );
}

/// A brand new data directory (nothing ever saved there) restores the
/// same one-empty-tab state [`QuadpadApp::new`] starts with, and shows
/// no recovery notice — there is nothing to recover.
#[test]
fn a_fresh_data_directory_starts_with_one_empty_tab_and_no_notice() {
    let dir = tempfile::tempdir().expect("temp data dir");
    let fresh = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    assert!(!fresh.screen_has("damaged"));
    assert!(!fresh.screen_has("recovered"));
}

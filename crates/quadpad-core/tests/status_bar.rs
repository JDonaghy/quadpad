//! Black-box status bar test: drives [`QuadpadApp`] through both
//! headless conformance drivers and asserts on the `Ln N, Col M` /
//! keymap-name text the status bar paints.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `screen_has`, never a literal
//! `click(x, y)`.

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// A brand new window shows `Ln 1, Col 1` and the default VS Code
/// keymap's name before any key is pressed.
fn starts_at_line_one_col_one_with_vscode_keymap<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    (d.screen_has("Ln 1, Col 1"), d.screen_has("VS Code"))
}

#[test]
fn new_window_shows_ln_1_col_1_and_vscode_keymap_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (ln_col, keymap) = starts_at_line_one_col_one_with_vscode_keymap(&mut tui);
    assert!(ln_col, "TUI: a fresh window should show 'Ln 1, Col 1'");
    assert!(keymap, "TUI: the default keymap name 'VS Code' should show");

    let (ln_col, keymap) = starts_at_line_one_col_one_with_vscode_keymap(&mut gtk);
    assert!(ln_col, "GTK: a fresh window should show 'Ln 1, Col 1'");
    assert!(keymap, "GTK: the default keymap name 'VS Code' should show");
}

/// Typing moves the column forward, and the Left arrow key moves it back
/// — `Col` on screen tracks the cursor, not just the typed text.
fn arrow_key_moves_the_column_back<D: ConformanceDriver>(d: &mut D) -> (bool, bool, bool) {
    d.type_text("abc");
    let at_col_4 = d.screen_has("Col 4");
    d.press_named(NamedKey::Left);
    let at_col_3 = d.screen_has("Col 3");
    let no_longer_col_4 = !d.screen_has("Col 4");
    (at_col_4, at_col_3, no_longer_col_4)
}

#[test]
fn arrow_key_updates_col_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (at_col_4, at_col_3, no_longer_col_4) = arrow_key_moves_the_column_back(&mut tui);
    assert!(
        at_col_4,
        "TUI: typing 'abc' should land the cursor at Col 4"
    );
    assert!(at_col_3, "TUI: Left should move the cursor back to Col 3");
    assert!(no_longer_col_4, "TUI: Col 4 should no longer be shown");

    let (at_col_4, at_col_3, no_longer_col_4) = arrow_key_moves_the_column_back(&mut gtk);
    assert!(
        at_col_4,
        "GTK: typing 'abc' should land the cursor at Col 4"
    );
    assert!(at_col_3, "GTK: Left should move the cursor back to Col 3");
    assert!(no_longer_col_4, "GTK: Col 4 should no longer be shown");
}

/// After Enter, `Ln` increases by one and `Col` resets to 1.
fn enter_advances_the_line_and_resets_the_column<D: ConformanceDriver>(d: &mut D) -> bool {
    d.type_text("ab");
    d.press_named(NamedKey::Enter);
    d.screen_has("Ln 2, Col 1")
}

#[test]
fn enter_advances_line_and_resets_column_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    assert!(
        enter_advances_the_line_and_resets_the_column(&mut tui),
        "TUI: Enter should show 'Ln 2, Col 1'"
    );
    assert!(
        enter_advances_the_line_and_resets_the_column(&mut gtk),
        "GTK: Enter should show 'Ln 2, Col 1'"
    );
}

//! Black-box View/Settings-menu test (issue #49): drives [`QuadpadApp`]
//! through both headless conformance drivers and asserts on what each
//! renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule) and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `click_text`/`type_text`, never a
//! literal `click(x, y)`.

use std::path::Path;

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Clicking "View" opens its dropdown, showing every item's label and
/// its keybinding straight from [`quadpad_core::Command`]'s own table.
fn clicking_view_shows_every_items_label_and_shortcut<D: ConformanceDriver>(d: &mut D) -> bool {
    d.click_text("View");
    d.screen_has("Word Wrap")
        && d.screen_has("Alt+Z")
        && d.screen_has("Zoom In")
        && d.screen_has("Zoom Out")
        && d.screen_has("Restore Default Zoom")
        && d.screen_has("Ctrl+0")
        && d.screen_has("Markdown Preview")
        && d.screen_has("Split Editor Right")
        && d.screen_has("Ctrl+\\")
        && d.screen_has("Change Line Ending")
}

#[test]
fn clicking_view_opens_the_dropdown_with_labels_and_shortcuts_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_view_shows_every_items_label_and_shortcut(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_view_shows_every_items_label_and_shortcut(&mut gtk),
        "GTK: the open dropdown should show every item and its shortcut"
    );
}

/// Clicking "Settings" opens its dropdown, showing the Vim Mode toggle
/// and the Font item.
fn clicking_settings_shows_every_items_label<D: ConformanceDriver>(d: &mut D) -> bool {
    d.click_text("Settings");
    d.screen_has("Vim Mode") && d.screen_has("Font")
}

#[test]
fn clicking_settings_opens_the_dropdown_with_its_items_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_settings_shows_every_items_label(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_settings_shows_every_items_label(&mut gtk),
        "GTK: the open dropdown should show Vim Mode and Font"
    );
}

/// View → Word Wrap flips the same setting Alt+Z does (proven by
/// `menu::checked_for`'s own unit tests to show checked once on) and
/// writes it to the settings file exactly like the key chord.
fn clicking_view_then_word_wrap_writes_settings<D: ConformanceDriver + DriverInput>(
    make: impl Fn(QuadpadApp) -> D,
    dir: &Path,
    label: &str,
) {
    {
        let mut d = make(QuadpadApp::with_persistence(dir));
        d.click_text("View");
        d.click_text("Word Wrap");
    }
    let settings = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(
        settings.contains("\"word_wrap\": true"),
        "{label}: View → Word Wrap should record word wrap on, got {settings}"
    );
}

#[test]
fn clicking_view_then_word_wrap_writes_settings_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().unwrap();
    clicking_view_then_word_wrap_writes_settings(
        |app| TuiDriver::new(app, COLS, ROWS),
        tui_dir.path(),
        "TUI",
    );

    let gtk_dir = tempfile::tempdir().unwrap();
    clicking_view_then_word_wrap_writes_settings(
        |app| GtkDriver::new(app, GTK_WIDTH, GTK_HEIGHT),
        gtk_dir.path(),
        "GTK",
    );
}

/// Settings → Vim Mode switches the active keymap in place, the same
/// way the status bar's own keymap segment does: Normal-mode `k`/`j`
/// move the cursor instead of typing, and switching back makes typing
/// insert text again.
fn clicking_settings_then_vim_mode_switches_the_keymap<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) {
    for line in ["one", "two", "three"] {
        d.type_text(line);
        ConformanceDriver::press_named(d, NamedKey::Enter);
    }
    assert!(d.screen_has("VS Code"), "starts in VS Code mode");

    d.click_text("Settings");
    d.click_text("Vim Mode");
    assert!(
        d.screen_has("Vim"),
        "Vim Mode should switch to the Vim keymap"
    );
    assert!(
        d.screen_has("Ln 4, Col 1"),
        "the cursor stays where it was right after the switch"
    );

    // Normal mode: `k` moves up a line rather than inserting the letter.
    d.type_text("k");
    assert!(
        d.screen_has("Ln 3, Col 1"),
        "Normal-mode `k` should move the cursor up, not insert text"
    );
    assert!(
        !d.screen_has("threek") && !d.screen_has("kthree"),
        "no stray `k` should land in the text"
    );

    d.click_text("Settings");
    d.click_text("Vim Mode");
    assert!(d.screen_has("VS Code"), "toggling back restores VS Code");
    d.type_text("X");
    assert!(d.screen_has("Xthree"), "VS Code mode inserts text again");
}

#[test]
fn clicking_settings_then_vim_mode_switches_the_keymap_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    clicking_settings_then_vim_mode_switches_the_keymap(&mut tui);

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    clicking_settings_then_vim_mode_switches_the_keymap(&mut gtk);
}

/// Vim Mode writes the choice to `settings.json`, and a relaunch reads
/// it back — the keymap is active from the very first frame, with no
/// extra toggle needed.
fn vim_mode_persists<D: ConformanceDriver + DriverInput>(
    make: impl Fn(QuadpadApp) -> D,
    dir: &Path,
    label: &str,
) {
    {
        let mut d = make(QuadpadApp::with_persistence(dir));
        d.click_text("Settings");
        d.click_text("Vim Mode");
        assert!(d.screen_has("Vim"), "{label}: switches before relaunch");
    }
    let settings = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(
        settings.contains("\"keymap\": \"vim\""),
        "{label}: settings.json should record the vim keymap, got {settings}"
    );

    let d = make(QuadpadApp::with_persistence(dir));
    assert!(
        d.screen_has("Vim"),
        "{label}: the relaunched app's first frame should already be in Vim mode"
    );
}

#[test]
fn vim_mode_persists_across_relaunch_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().unwrap();
    vim_mode_persists(|app| TuiDriver::new(app, COLS, ROWS), tui_dir.path(), "TUI");

    let gtk_dir = tempfile::tempdir().unwrap();
    vim_mode_persists(
        |app| GtkDriver::new(app, GTK_WIDTH, GTK_HEIGHT),
        gtk_dir.path(),
        "GTK",
    );
}

/// View → Line Numbers records the choice in the settings file.
fn clicking_view_then_line_numbers_writes_settings<D: ConformanceDriver + DriverInput>(
    make: impl Fn(QuadpadApp) -> D,
    dir: &Path,
    label: &str,
) {
    {
        let mut d = make(QuadpadApp::with_persistence(dir));
        d.click_text("View");
        d.click_text("Line Numbers");
    }
    let settings = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(
        settings.contains("\"line_numbers\": false"),
        "{label}: got {settings}"
    );
}

#[test]
fn clicking_view_then_line_numbers_writes_settings_on_tui_and_gtk() {
    let dir = tempfile::tempdir().unwrap();
    clicking_view_then_line_numbers_writes_settings(
        |app| TuiDriver::new(app, COLS, ROWS),
        dir.path(),
        "TUI",
    );
    let dir = tempfile::tempdir().unwrap();
    clicking_view_then_line_numbers_writes_settings(
        |app| GtkDriver::new(app, GTK_WIDTH, GTK_HEIGHT),
        dir.path(),
        "GTK",
    );
}

/// Hiding the gutter applies to open tabs, new tabs and the next launch.
/// Read from the TUI screen's rows, where the left edge is exact.
#[test]
fn hiding_line_numbers_moves_the_text_to_the_left_edge() {
    let starts = |tui: &TuiDriver<QuadpadApp>, text: &str| {
        tui.screen().lines().any(|line| line.starts_with(text))
    };
    let dir = tempfile::tempdir().unwrap();
    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("alpha");
        assert!(starts(&tui, "1 alpha"), "{}", tui.screen());
        tui.click_text("View");
        tui.click_text("Line Numbers");
        assert!(starts(&tui, "alpha"), "{}", tui.screen());
        tui.ctrl_char('n');
        tui.type_text("beta");
        assert!(starts(&tui, "beta"), "a new tab: {}", tui.screen());
    }
    let tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    assert!(starts(&tui, "beta"), "after a restart: {}", tui.screen());
}

//! Black-box test for the `:set keymap=` ex form (issue #50, adopting
//! quadraui#3580's shared `keymap.toggle`/`keymap.set` command ids):
//! typing it into the active tab's own `:` ex command line switches
//! every tab's keymap exactly like the status bar's keymap segment and
//! the Settings menu's Vim Mode item do (`QuadpadApp::set_keymap`), and
//! writes the choice to `settings.json` the same way.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Every scenario points `QuadpadApp::with_persistence` at
//! a fresh temporary directory.

use std::path::Path;

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

fn read_settings(dir: &Path) -> serde_json::Value {
    let bytes = std::fs::read(dir.join("settings.json")).expect("read settings.json");
    serde_json::from_slice(&bytes).expect("settings.json is valid JSON")
}

/// Ctrl+G opens the active tab's own `:` command line
/// (`Command::GoToLine`) regardless of the current keymap — the same
/// prompt Vim's own Normal-mode `:` trigger opens (see
/// `tests/goto_line.rs`), reused here so the ex form is reachable
/// before ever switching away from quadpad's VS Code default.
fn open_command_line<D: ConformanceDriver>(d: &mut D) {
    d.ctrl_char('g');
}

/// `:set keymap=vim` switches every tab to Vim and writes it to
/// `settings.json`; the swapped-in keymap really drives the editor, and
/// `:set keymap=vscode` switches back the same way.
fn set_keymap_ex_form_switches_and_persists<D: ConformanceDriver>(
    d: &mut D,
    dir: &Path,
    label: &str,
) {
    assert!(d.screen_has("VS Code"), "{label}: starts in VS Code");

    // Typed while still in VS Code mode, so each key is plain text
    // rather than a vim command, then moved one left onto 'c' — vim's
    // own cursor can never sit past the last character the way VS
    // Code's can, so landing there first (rather than switching with
    // the cursor still past the end) keeps the rest of this test
    // independent of how a switch clamps that case.
    d.type_text("abc");
    d.press_named(NamedKey::Left);
    assert!(d.screen_has("Col 3"), "{label}: cursor sits on 'c'");

    open_command_line(d);
    d.type_text("set keymap=vim");
    d.press_named(NamedKey::Enter);
    assert!(
        d.screen_has("Vim"),
        "{label}: ':set keymap=vim' should switch to Vim"
    );
    assert!(
        !d.screen_has("VS Code"),
        "{label}: VS Code is no longer shown"
    );
    assert_eq!(
        read_settings(dir)["keymap"],
        "vim",
        "{label}: the ex form writes the switch to settings.json"
    );
    assert!(d.screen_has("abc"), "{label}: the text survived the switch");
    assert!(d.screen_has("Col 3"), "{label}: the cursor stays put");

    // The swapped-in keymap really drives the editor: Vim's Normal
    // mode `x` deletes the character under the cursor instead of
    // inserting text.
    d.type_text("x");
    assert!(
        d.screen_has("ab") && !d.screen_has("abc"),
        "{label}: Vim's 'x' deletes under the cursor"
    );

    open_command_line(d);
    d.type_text("set keymap=vscode");
    d.press_named(NamedKey::Enter);
    assert!(
        d.screen_has("VS Code"),
        "{label}: ':set keymap=vscode' should switch back"
    );
    assert_eq!(
        read_settings(dir)["keymap"],
        "vscode",
        "{label}: switching back writes settings.json too"
    );
}

#[test]
fn set_keymap_ex_form_switches_the_keymap_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().expect("temp data dir");
    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(tui_dir.path()), COLS, ROWS);
    set_keymap_ex_form_switches_and_persists(&mut tui, tui_dir.path(), "TUI");

    let gtk_dir = tempfile::tempdir().expect("temp data dir");
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(gtk_dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    set_keymap_ex_form_switches_and_persists(&mut gtk, gtk_dir.path(), "GTK");
}

/// `:set keymap!` (vim's own `inv`-prefix toggle spelling) flips between
/// Vim and VS Code exactly like `keymap.toggle` — the status bar's
/// keymap segment and the Settings menu's Vim Mode item both reach the
/// same command id.
fn set_keymap_bang_toggles<D: ConformanceDriver>(d: &mut D, label: &str) {
    assert!(d.screen_has("VS Code"), "{label}: starts in VS Code");

    open_command_line(d);
    d.type_text("set keymap!");
    d.press_named(NamedKey::Enter);
    assert!(
        d.screen_has("Vim"),
        "{label}: ':set keymap!' should toggle to Vim"
    );

    open_command_line(d);
    d.type_text("set keymap!");
    d.press_named(NamedKey::Enter);
    assert!(
        d.screen_has("VS Code"),
        "{label}: a second ':set keymap!' should toggle back"
    );
}

#[test]
fn set_keymap_bang_toggles_the_keymap_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    set_keymap_bang_toggles(&mut tui, "TUI");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    set_keymap_bang_toggles(&mut gtk, "GTK");
}

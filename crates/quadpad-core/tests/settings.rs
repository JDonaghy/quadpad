//! Black-box settings test: `settings.json` in the data directory picks
//! the keymap, the status bar's keymap segment switches it at runtime,
//! and a malformed file falls back to defaults with a notice.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Every scenario points `QuadpadApp::with_persistence` at
//! a fresh temporary directory.

use std::path::Path;

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{AppLogic, NamedKey, UiEvent};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

const NOTICE: &str = "settings file couldn't be read";

fn write_settings(dir: &Path, json: &str) {
    std::fs::write(dir.join("settings.json"), json).expect("write settings.json");
}

fn read_settings(dir: &Path) -> serde_json::Value {
    let bytes = std::fs::read(dir.join("settings.json")).expect("read settings.json");
    serde_json::from_slice(&bytes).expect("settings.json is valid JSON")
}

/// Center of the first painted run matching `needle` — the status bar's
/// `SegmentClicked` needs a press and a release on the same segment,
/// which `ConformanceDriver::click_text`'s bare press-down doesn't give
/// (mirrors `tests/line_endings.rs`'s identical helper).
trait FindCenter {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)>;
}

impl<A: AppLogic> FindCenter for TuiDriver<A> {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

impl<A: AppLogic> FindCenter for GtkDriver<A> {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

fn click_segment<D: DriverInput + FindCenter>(d: &mut D, needle: &str) {
    let (x, y) = d
        .find_center(needle)
        .unwrap_or_else(|| panic!("{needle:?} not painted"));
    d.mouse_down(x, y);
    d.mouse_up(x, y);
}

/// With `keymap: vim`, `i` enters Insert mode, `hello` is typed, and
/// Escape returns to Normal mode — the status bar showing each mode.
fn vim_insert_then_escape<D: ConformanceDriver>(d: &mut D, label: &str) {
    assert!(d.screen_has("Vim"), "{label}: status bar should show 'Vim'");
    d.type_text("i");
    assert!(
        d.screen_has("Insert"),
        "{label}: `i` should show Insert mode in the status bar"
    );
    d.type_text("hello");
    d.press_named(NamedKey::Escape);
    assert!(d.screen_has("hello"), "{label}: `ihello<Esc>` types hello");
    assert!(
        d.screen_has("Normal"),
        "{label}: Escape should show Normal mode in the status bar"
    );
    assert!(
        !d.screen_has("Insert"),
        "{label}: Insert mode should be gone"
    );
    // In Normal mode a letter is a command, not text.
    d.type_text("x");
    assert!(
        d.screen_has("hell") && !d.screen_has("hello"),
        "{label}: Normal-mode `x` deletes the character under the cursor"
    );
}

#[test]
fn keymap_vim_setting_types_in_insert_mode_and_escapes_to_normal_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().expect("temp data dir");
    write_settings(tui_dir.path(), r#"{"keymap": "vim"}"#);
    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(tui_dir.path()), COLS, ROWS);
    vim_insert_then_escape(&mut tui, "TUI");

    let gtk_dir = tempfile::tempdir().expect("temp data dir");
    write_settings(gtk_dir.path(), r#"{"keymap": "vim"}"#);
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(gtk_dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    vim_insert_then_escape(&mut gtk, "GTK");
}

/// Clicking the keymap segment switches VS Code → Vim → VS Code, keeping
/// the text and the cursor where they were, and writes the choice to
/// `settings.json`.
fn toggle_keeps_text_and_cursor<D: ConformanceDriver + DriverInput + FindCenter>(
    d: &mut D,
    dir: &Path,
    label: &str,
) {
    d.type_text("hello");
    ConformanceDriver::press_named(d, NamedKey::Left);
    ConformanceDriver::press_named(d, NamedKey::Left);
    assert!(d.screen_has("Col 4"), "{label}: cursor starts at Col 4");

    click_segment(d, "VS Code");
    assert!(d.screen_has("Vim"), "{label}: the click switches to Vim");
    assert!(
        !d.screen_has("VS Code"),
        "{label}: VS Code is no longer shown"
    );
    assert!(d.screen_has("hello"), "{label}: the text is unchanged");
    assert!(d.screen_has("Col 4"), "{label}: the cursor stays at Col 4");
    assert_eq!(
        read_settings(dir)["keymap"],
        "vim",
        "{label}: the switch is written to settings.json"
    );

    // The swapped-in keymap really drives the editor: `x` in Normal
    // mode deletes the `l` under the cursor instead of typing.
    d.type_text("x");
    assert!(
        d.screen_has("helo"),
        "{label}: Vim's `x` deletes under the cursor"
    );

    click_segment(d, "Vim");
    assert!(d.screen_has("VS Code"), "{label}: the click switches back");
    assert!(d.screen_has("Col 4"), "{label}: the cursor still stays put");
    d.type_text("L");
    assert!(
        d.screen_has("helLo"),
        "{label}: VS Code keys type text again, at the same cursor"
    );
    assert_eq!(read_settings(dir)["keymap"], "vscode");
}

#[test]
fn clicking_the_keymap_segment_switches_keymap_in_place_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().expect("temp data dir");
    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(tui_dir.path()), COLS, ROWS);
    toggle_keeps_text_and_cursor(&mut tui, tui_dir.path(), "TUI");

    let gtk_dir = tempfile::tempdir().expect("temp data dir");
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(gtk_dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    toggle_keeps_text_and_cursor(&mut gtk, gtk_dir.path(), "GTK");
}

/// Editing `settings.json` in another program applies when the window
/// regains focus, keeping the text and cursor; a malformed edit keeps
/// the current keymap and shows the notice until it's fixed.
fn focus_reloads_the_settings_file<D: ConformanceDriver + DriverInput>(
    d: &mut D,
    dir: &Path,
    label: &str,
) {
    d.type_text("abc");
    assert!(d.screen_has("VS Code"));

    write_settings(dir, r#"{"keymap": "vim"}"#);
    d.dispatch(UiEvent::WindowFocused(true));
    assert!(d.screen_has("Vim"), "{label}: refocus applies keymap: vim");
    assert!(d.screen_has("abc"), "{label}: text unchanged");
    assert!(d.screen_has("Col 4"), "{label}: cursor unchanged");

    write_settings(dir, "{ broken");
    d.dispatch(UiEvent::WindowFocused(true));
    assert!(d.screen_has(NOTICE), "{label}: malformed file shows notice");
    assert!(d.screen_has("Vim"), "{label}: current keymap is kept");

    write_settings(dir, r#"{"keymap": "vscode"}"#);
    d.dispatch(UiEvent::WindowFocused(true));
    assert!(!d.screen_has(NOTICE), "{label}: a good file clears notice");
    assert!(d.screen_has("VS Code"), "{label}: and switches back");
}

#[test]
fn refocusing_the_window_reloads_the_settings_file_on_tui_and_gtk() {
    let tui_dir = tempfile::tempdir().expect("temp data dir");
    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(tui_dir.path()), COLS, ROWS);
    focus_reloads_the_settings_file(&mut tui, tui_dir.path(), "TUI");

    let gtk_dir = tempfile::tempdir().expect("temp data dir");
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(gtk_dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    focus_reloads_the_settings_file(&mut gtk, gtk_dir.path(), "GTK");
}

/// A malformed settings file falls back to the default (VS Code) keymap,
/// shows a notice, still restores every buffer, and is left untouched.
fn malformed_settings_falls_back<D: ConformanceDriver>(d: &mut D, label: &str) {
    assert!(d.screen_has(NOTICE), "{label}: the notice is shown");
    assert!(d.screen_has("VS Code"), "{label}: default keymap in use");
    assert!(
        d.screen_has("kept text"),
        "{label}: the buffer is restored regardless"
    );
}

#[test]
fn a_malformed_settings_file_falls_back_to_defaults_without_losing_buffers() {
    let dir = tempfile::tempdir().expect("temp data dir");
    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("kept text");
    } // dropped: closing never discards.
    write_settings(dir.path(), r#"{"keymap": "emacs"}"#);

    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    malformed_settings_falls_back(&mut tui, "TUI");
    drop(tui);
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    malformed_settings_falls_back(&mut gtk, "GTK");
    drop(gtk);

    assert_eq!(
        std::fs::read_to_string(dir.path().join("settings.json")).unwrap(),
        r#"{"keymap": "emacs"}"#,
        "a malformed file is never overwritten on its own"
    );
}

/// A missing settings file uses the defaults silently and writes them
/// out, so there is a file for the user to edit.
fn missing_settings_uses_defaults<D: ConformanceDriver>(d: &mut D, label: &str) {
    assert!(d.screen_has("VS Code"), "{label}: default keymap in use");
    assert!(!d.screen_has(NOTICE), "{label}: no notice for a first run");
}

#[test]
fn a_missing_settings_file_uses_defaults_and_writes_them_out() {
    let tui_dir = tempfile::tempdir().expect("temp data dir");
    let mut tui = TuiDriver::new(QuadpadApp::with_persistence(tui_dir.path()), COLS, ROWS);
    missing_settings_uses_defaults(&mut tui, "TUI");
    let written = read_settings(tui_dir.path());
    assert_eq!(written["keymap"], "vscode");
    assert_eq!(written["word_wrap"], false);
    assert_eq!(written["zoom"], 100);

    let gtk_dir = tempfile::tempdir().expect("temp data dir");
    let mut gtk = GtkDriver::new(
        QuadpadApp::with_persistence(gtk_dir.path()),
        GTK_WIDTH,
        GTK_HEIGHT,
    );
    missing_settings_uses_defaults(&mut gtk, "GTK");
}

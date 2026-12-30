//! Black-box File-menu test: drives [`QuadpadApp`] through both headless
//! conformance drivers and asserts on what each renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule) and run against both `TuiDriver` and
//! `GtkDriver`, except the one scenario that actually reaches the real
//! file-open dialog: `tests/open_save.rs`'s own doc explains why only
//! TUI can script that headlessly (GTK shows a real `gtk4::FileDialog`
//! there, answerable only by a human or a real window manager) — this
//! file's own `Open…` scenario stays `TuiDriver`-only for the same
//! reason, per CLAUDE.md's exemption for behaviour that genuinely cannot
//! run on GTK yet.

use std::sync::{Mutex, MutexGuard, OnceLock};

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 80;
const ROWS: u16 = 20;
const GTK_WIDTH: i32 = 700;
const GTK_HEIGHT: i32 = 320;

/// Clicking "File" opens its dropdown, showing every item's label and
/// its keybinding straight from [`quadpad_core::Command`]'s own table —
/// this process (and both drivers, which share it) always resolves to
/// `Command::host_platform() == Platform::Linux`, so the hints render
/// plain `Ctrl+`, never a Cmd glyph.
fn clicking_file_shows_every_items_label_and_shortcut<D: ConformanceDriver>(d: &mut D) -> bool {
    d.click_text("File");
    d.screen_has("New")
        && d.screen_has("Ctrl+N")
        && d.screen_has("Open…")
        && d.screen_has("Ctrl+O")
        && d.screen_has("Save")
        && d.screen_has("Ctrl+S")
        && d.screen_has("Save As…")
        && d.screen_has("Ctrl+Shift+S")
        && d.screen_has("Close Tab")
        && d.screen_has("Ctrl+W")
        && d.screen_has("Exit")
}

#[test]
fn clicking_file_opens_the_dropdown_with_labels_and_shortcuts_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_file_shows_every_items_label_and_shortcut(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_file_shows_every_items_label_and_shortcut(&mut gtk),
        "GTK: the open dropdown should show every item and its shortcut"
    );
}

/// Clicking "File" then "New" dispatches `Command::New` exactly like
/// Ctrl+N does (an added, Untitled tab) and leaves the dropdown closed.
fn clicking_new_adds_a_tab_and_closes_the_menu<D: ConformanceDriver>(d: &mut D) -> (usize, bool) {
    d.click_text("File");
    d.click_text("New");
    (d.inventory().count("Untitled"), d.screen_has("Save As…"))
}

#[test]
fn clicking_file_then_new_adds_an_untitled_tab_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (tabs, menu_still_open) = clicking_new_adds_a_tab_and_closes_the_menu(&mut tui);
    assert_eq!(
        tabs,
        2,
        "TUI: two Untitled tabs should be visible:\n{}",
        tui.screen()
    );
    assert!(
        !menu_still_open,
        "TUI: the dropdown should have closed after New"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (tabs, menu_still_open) = clicking_new_adds_a_tab_and_closes_the_menu(&mut gtk);
    assert_eq!(tabs, 2, "GTK: two Untitled tabs should be visible");
    assert!(
        !menu_still_open,
        "GTK: the dropdown should have closed after New"
    );
}

/// Escape closes an open dropdown without activating anything — no new
/// tab, no change to the one already open.
fn escape_closes_the_dropdown_untouched<D: ConformanceDriver>(d: &mut D) -> (bool, usize) {
    d.click_text("File");
    d.press_named(NamedKey::Escape);
    (d.screen_has("Save As…"), d.inventory().count("Untitled"))
}

#[test]
fn escape_closes_the_dropdown_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (dropdown_open, tabs) = escape_closes_the_dropdown_untouched(&mut tui);
    assert!(
        !dropdown_open,
        "TUI: Escape should have closed the dropdown"
    );
    assert_eq!(tabs, 1, "TUI: Escape must not activate New");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (dropdown_open, tabs) = escape_closes_the_dropdown_untouched(&mut gtk);
    assert!(
        !dropdown_open,
        "GTK: Escape should have closed the dropdown"
    );
    assert_eq!(tabs, 1, "GTK: Escape must not activate New");
}

/// Alt+F opens the File menu without any prior click — the editor holds
/// keyboard focus from the first frame, so this also confirms the
/// mnemonic reaches the bar regardless of where focus currently sits.
fn alt_f_opens_the_file_menu<D: ConformanceDriver + DriverInput>(d: &mut D) -> bool {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char('f'),
        modifiers: Modifiers {
            alt: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
    d.screen_has("New")
}

#[test]
fn alt_f_opens_the_file_menu_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        alt_f_opens_the_file_menu(&mut tui),
        "TUI: Alt+F should open File:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        alt_f_opens_the_file_menu(&mut gtk),
        "GTK: Alt+F should open File"
    );
}

// ── TuiDriver-only: the real file-open dialog ──────────────────────────

/// Serializes every test in this binary that points the process's
/// current directory at its own [`IsolatedCwd`] — mirrors
/// `tests/open_save.rs`'s own `cwd_lock`'s doc on why that has to be
/// serialized at all (the in-canvas picker's root is one value shared by
/// every test thread).
fn cwd_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// A fixture directory the in-canvas file picker can walk, with the
/// process's current directory pointed at it for as long as this guard
/// lives — mirrors `tests/open_save.rs`'s own `IsolatedCwd`'s doc on why
/// a private, system-temp-rooted directory (never a subdirectory of a
/// shared one) is what actually stops one test's picker from
/// fuzzy-matching another test's fixture.
struct IsolatedCwd {
    dir: tempfile::TempDir,
    previous: std::path::PathBuf,
    _lock: MutexGuard<'static, ()>,
}

impl IsolatedCwd {
    fn new() -> Self {
        let _lock = cwd_lock().lock().unwrap_or_else(|p| p.into_inner());
        let previous = std::env::current_dir().expect("current dir");
        let dir = tempfile::tempdir().expect("fixture dir");
        std::env::set_current_dir(dir.path()).expect("chdir into fixture dir");
        Self {
            dir,
            previous,
            _lock,
        }
    }

    fn path(&self) -> &std::path::Path {
        self.dir.path()
    }
}

impl Drop for IsolatedCwd {
    /// Restores the process's previous current directory before the
    /// field drops below release [`cwd_lock`], so no other test can
    /// start browsing while this one's cwd is still being put back.
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.previous);
    }
}

/// The scripted dialog events for typing `text` into the in-canvas file
/// picker's query field, then confirming it — same shape
/// `tests/open_save.rs::dialog_type_and_enter` uses.
fn dialog_type_and_enter(text: &str) -> Vec<UiEvent> {
    let mut events: Vec<UiEvent> = text
        .chars()
        .map(|c| UiEvent::KeyPressed {
            key: Key::Char(c),
            modifiers: Modifiers::default(),
            repeat: false,
        })
        .collect();
    events.push(UiEvent::KeyPressed {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    });
    events
}

/// Clicking "File" then "Open…" reaches the same in-canvas file picker
/// Ctrl+O does — `Command::Open` dispatched through the menu rather than
/// a key chord.
#[test]
fn clicking_open_shows_the_in_canvas_picker_on_tui() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue47_menu_open_target.txt";
    std::fs::write(dir.path().join(filename), "opened through the File menu")
        .expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.click_text("File");
    tui.click_text("Open…");

    assert!(
        tui.screen_has("opened through the File menu"),
        "the opened file's text should show:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has(filename),
        "the tab should show the file's name:\n{}",
        tui.screen()
    );
}

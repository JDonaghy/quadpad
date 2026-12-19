//! Black-box test for issue #11, "closing a tab asks whether to save":
//! drives [`QuadpadApp`] through [`TuiDriver`] only.
//!
//! `GtkDriver` has no scripted dialog surface to drive here — the
//! Save/Don't Save/Cancel prompt shows a real `gtk4::AlertDialog` there,
//! which can only be answered by a human or a real window manager, not a
//! headless test (the same reason `tests/open_save.rs` is `TuiDriver`-
//! only for Ctrl+O/Ctrl+S/Ctrl+Shift+S). TUI instead drives its own
//! in-canvas message dialog through a nested draw-and-read loop a test
//! *can* script — [`TuiDriver::queue_dialog_events`] — so every scenario
//! below is `TuiDriver`-only, per CLAUDE.md's exemption for behaviour
//! that genuinely cannot run on GTK yet.
//!
//! The prompt's buttons are Save (default — Enter alone activates it),
//! Don't Save (one `Right` press over) and Cancel (`is_cancel` — Escape
//! resolves to it too), matching
//! `quadraui::tui::services::TuiPlatformServices::show_message_dialog`'s
//! own keyboard model. Both the message dialog and (on Save, for an
//! unnamed scratchpad) the Save As file picker resolve inside the same
//! single `ctrl_char('w')` dispatch call, so one `queue_dialog_events`
//! call ahead of it must carry every event either dialog needs, in
//! order — there is no way to feed more input mid-call (see
//! `TuiDriver::queue_dialog_events`'s own doc).
//!
//! `quadpad_core` never sets `FileDialogOptions::initial_dir`, so the
//! in-canvas Save As picker falls back to the process's own current
//! directory (see `quadraui`'s `FilePicker::from_dialog_options` doc).
//! Every fixture file here therefore lives under a [`tempfile::TempDir`]
//! created *inside* that directory (`tempdir_in`, still auto-removed on
//! drop) rather than the system temp location a plain
//! `tempfile::tempdir()` would resolve to, so the picker's walk actually
//! finds it.

use std::path::Path;

use quadpad_core::{QuadpadApp, TAB_BAR_ID};
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent, WidgetId};

const COLS: u16 = 120;
const ROWS: u16 = 20;

/// A fresh, uniquely named temp directory inside the process's current
/// directory — see this module's doc for why it has to be there rather
/// than the system temp location.
fn cwd_tempdir() -> tempfile::TempDir {
    let cwd = std::env::current_dir().expect("current dir");
    tempfile::Builder::new()
        .prefix("quadpad_test_")
        .tempdir_in(&cwd)
        .expect("temp dir under cwd")
}

/// `path`, written as the forward-slash relative path from the
/// process's current directory — what a Save dialog's typed query must
/// equal for `quadraui`'s `FileKind::confirm` to resolve `root.join
/// (query)` back to exactly this path.
fn rel_to_cwd(path: &Path) -> String {
    let cwd = std::env::current_dir().expect("current dir");
    path.strip_prefix(&cwd)
        .expect("fixture path must be under cwd")
        .to_string_lossy()
        .replace('\\', "/")
}

/// The scripted events for typing `text` into the in-canvas Save As
/// picker's query field, then confirming it.
fn dialog_type_and_enter(text: &str) -> Vec<UiEvent> {
    let mut events: Vec<UiEvent> = text
        .chars()
        .map(|c| UiEvent::KeyPressed {
            key: Key::Char(c),
            modifiers: Modifiers::default(),
            repeat: false,
        })
        .collect();
    events.push(key_named(NamedKey::Enter));
    events
}

fn key_named(key: NamedKey) -> UiEvent {
    UiEvent::KeyPressed {
        key: Key::Named(key),
        modifiers: Modifiers::default(),
        repeat: false,
    }
}

/// Plain Enter — activates the save prompt's default (Save) button.
fn choose_save() -> Vec<UiEvent> {
    vec![key_named(NamedKey::Enter)]
}

/// One `Right` press moves keyboard focus from Save (default, first) to
/// Don't Save (second); Enter then activates it.
fn choose_dont_save() -> Vec<UiEvent> {
    vec![key_named(NamedKey::Right), key_named(NamedKey::Enter)]
}

/// Escape resolves straight to the cancel button regardless of which
/// button currently has focus.
fn choose_cancel() -> Vec<UiEvent> {
    vec![key_named(NamedKey::Escape)]
}

/// Cancel on a modified tab's save prompt keeps the tab open with its
/// text untouched.
#[test]
fn cancel_keeps_the_tab_and_its_text() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("unsaved edit");
    assert!(tui.screen_has("●"), "sanity: the tab should be modified");

    tui.queue_dialog_events(choose_cancel());
    tui.ctrl_char('w');

    assert!(
        tui.screen_has("unsaved edit"),
        "Cancel must leave the tab and its text in place:\n{}",
        tui.screen()
    );
    assert_eq!(
        tui.inventory().count("Untitled"),
        1,
        "Cancel must not close the tab:\n{}",
        tui.screen()
    );
}

/// Don't Save closes the tab outright, discarding the edit — and, since
/// nothing ever wrote it anywhere durable, it does not come back after a
/// restart.
#[test]
fn dont_save_closes_the_tab_and_the_text_is_gone_after_a_restart() {
    let data_dir = tempfile::tempdir().expect("persistence data dir");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.ctrl_char('n'); // a second tab, so closing the first isn't refused as the last one.
        tui.type_text("discard me");
        assert!(
            tui.screen_has("●"),
            "sanity: the new tab should be modified"
        );

        tui.queue_dialog_events(choose_dont_save());
        tui.ctrl_char('w');

        assert!(
            !tui.screen_has("discard me"),
            "Don't Save must close the tab immediately:\n{}",
            tui.screen()
        );
    } // dropped here — the debounced save prunes the discarded tab's buffer file.

    let restored = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
    assert!(
        !restored.screen_has("discard me"),
        "a Don't Save discard must stay gone after a restart:\n{}",
        restored.screen()
    );
}

/// Save, on a tab that already has a file, writes it and closes the tab
/// with no further dialog.
#[test]
fn save_writes_the_file_and_closes_the_tab() {
    let dir = cwd_tempdir();
    let filename = "quadpad_issue11_save_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "original").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    tui.ctrl_char('a');
    tui.type_text("edited then saved on close");
    assert!(
        tui.screen_has("●"),
        "sanity: the opened tab should be modified"
    );

    tui.queue_dialog_events(choose_save());
    tui.ctrl_char('w');

    assert_eq!(
        std::fs::read_to_string(&path).expect("read saved file"),
        "edited then saved on close",
        "Save must write the edit to the tab's own file"
    );
    assert!(
        !tui.screen_has("edited then saved on close"),
        "Save must close the tab once the write succeeds:\n{}",
        tui.screen()
    );
}

/// Save on an unnamed scratchpad (no file yet) opens a Save As dialog —
/// picking a destination there writes the file and closes the tab, same
/// as Save on an already-named one.
#[test]
fn save_on_an_unnamed_scratchpad_opens_save_as() {
    let dir = cwd_tempdir();
    let filename = "quadpad_issue11_saveas_target.txt";
    let rel = rel_to_cwd(&dir.path().join(filename));

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.ctrl_char('n'); // a second tab, so closing the first isn't refused as the last one.
    tui.type_text("content for save as on close");
    assert!(
        tui.screen_has("●"),
        "sanity: the scratchpad should be modified"
    );

    // One queue carries both dialogs' events in order: Enter resolves
    // the save prompt to Save, then the Save As picker's own typed
    // destination and Enter.
    let mut events = choose_save();
    events.extend(dialog_type_and_enter(&rel));
    tui.queue_dialog_events(events);
    tui.ctrl_char('w');

    assert_eq!(
        std::fs::read_to_string(dir.path().join(filename)).expect("read saved file"),
        "content for save as on close"
    );
    assert!(
        !tui.screen_has("content for save as on close"),
        "Save As must close the tab once the write succeeds:\n{}",
        tui.screen()
    );
}

/// Cancelling the Save As picker (an unnamed scratchpad with nowhere
/// else to go) leaves the tab open with its edit intact, rather than
/// closing over a save that never happened.
#[test]
fn cancelling_save_as_leaves_the_tab_open() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("still unsaved");
    assert!(
        tui.screen_has("●"),
        "sanity: the scratchpad should be modified"
    );

    let mut events = choose_save();
    events.push(key_named(NamedKey::Escape)); // cancels the Save As picker.
    tui.queue_dialog_events(events);
    tui.ctrl_char('w');

    assert!(
        tui.screen_has("still unsaved"),
        "a cancelled Save As must leave the tab open with its edit:\n{}",
        tui.screen()
    );
}

/// Clicking a modified tab's own close button in the tab strip shows the
/// same prompt Ctrl+W does.
#[test]
fn clicking_a_modified_tabs_close_button_shows_the_same_prompt() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("edited");
    assert!(tui.screen_has("●"), "sanity: the tab should be modified");

    let (x, y) = tui
        .tab_close_center(&WidgetId::new(TAB_BAR_ID), 0)
        .expect("the only tab's close button is painted");
    tui.queue_dialog_events(choose_cancel());
    tui.click(x, y);

    assert!(
        tui.screen_has("edited"),
        "Cancel from a close-button click must leave the tab open too:\n{}",
        tui.screen()
    );
    assert_eq!(tui.inventory().count("Untitled"), 1);
}

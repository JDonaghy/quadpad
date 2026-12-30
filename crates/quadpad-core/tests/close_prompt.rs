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
//! directory (see `quadraui`'s `FilePicker::from_dialog_options` doc),
//! walked recursively up to 5 levels deep. That directory is one value
//! shared by every test thread in this binary, so each test below
//! points it at its own private [`IsolatedCwd`] rather than a
//! subdirectory of a shared one — see `tests/open_save.rs`'s own doc for
//! why.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use quadpad_core::{QuadpadApp, TAB_GROUP_ID};
use quadraui::primitive::painted_sub_center;
use quadraui::primitives::tab_bar::TabBarSubPart;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, TabGroupSubPart, UiEvent, WidgetId};

/// Center of tab `idx`'s body (or, through [`tab_close_center`], close
/// button) in pane 0's own strip — every test in this file has exactly
/// one pane. `TabGroup` paints every pane's strip through a direct
/// (non-widget-contract) `Primitive::paint` call on that pane's own
/// `TabBar`, so the painted-layout record keys this by the *group's*
/// id plus a [`TabGroupSubPart::Strip`] sub-target rather than a
/// separate id of the strip's own — see
/// [`quadraui::TabGroup::sub_regions`]'s doc.
fn tab_center(idx: usize) -> Option<(f32, f32)> {
    painted_sub_center(
        &WidgetId::new(TAB_GROUP_ID),
        TabGroupSubPart::Strip(0, TabBarSubPart::Tab(idx)).sub_target(),
    )
}

/// The close button of tab `idx` in pane 0's own strip — see
/// [`tab_center`]'s doc.
fn tab_close_center(idx: usize) -> Option<(f32, f32)> {
    painted_sub_center(
        &WidgetId::new(TAB_GROUP_ID),
        TabGroupSubPart::Strip(0, TabBarSubPart::TabClose(idx)).sub_target(),
    )
}

const COLS: u16 = 120;
const ROWS: u16 = 20;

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
    let dir = IsolatedCwd::new();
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
    let dir = IsolatedCwd::new();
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

    let (x, y) = tab_close_center(0).expect("the only tab's close button is painted");
    tui.queue_dialog_events(choose_cancel());
    tui.click(x, y);

    assert!(
        tui.screen_has("edited"),
        "Cancel from a close-button click must leave the tab open too:\n{}",
        tui.screen()
    );
    assert_eq!(tui.inventory().count("Untitled"), 1);
}

/// Don't Save on the *only* open tab — the normal state right after
/// launch — can't remove the tab outright (quadpad always keeps at
/// least one open), so it must reset it to a fresh, empty Untitled tab
/// instead. Either way the discarded text must be gone, including after
/// a restart, the same as [`dont_save_closes_the_tab_and_the_text_is_gone_after_a_restart`].
#[test]
fn dont_save_on_the_only_tab_resets_it_and_the_text_is_gone_after_a_restart() {
    let data_dir = tempfile::tempdir().expect("persistence data dir");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.type_text("discard me too");
        assert!(
            tui.screen_has("●"),
            "sanity: the only tab should be modified"
        );

        tui.queue_dialog_events(choose_dont_save());
        tui.ctrl_char('w');

        assert!(
            !tui.screen_has("discard me too"),
            "Don't Save on the last tab must discard its text immediately:\n{}",
            tui.screen()
        );
        assert_eq!(
            tui.inventory().count("Untitled"),
            1,
            "quadpad must still have exactly one tab open:\n{}",
            tui.screen()
        );
        assert!(
            !tui.screen_has("●"),
            "the reset tab must not still read as modified:\n{}",
            tui.screen()
        );
    } // dropped here — the debounced save prunes the discarded text.

    let restored = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
    assert!(
        !restored.screen_has("discard me too"),
        "a Don't Save discard on the last tab must stay gone after a restart:\n{}",
        restored.screen()
    );
}

/// Save on the *only* open tab has the same last-tab constraint as
/// Don't Save: it must still write the file and leave quadpad with one
/// tab open, reset to empty rather than still carrying the just-saved
/// text.
#[test]
fn save_on_the_only_tab_writes_the_file_and_resets_the_tab() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue11_save_only_tab_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "original").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    tui.ctrl_char('a');
    tui.type_text("edited then saved on close of the only tab");
    assert!(
        tui.screen_has("●"),
        "sanity: the opened tab should be modified"
    );

    tui.queue_dialog_events(choose_save());
    tui.ctrl_char('w');

    assert_eq!(
        std::fs::read_to_string(&path).expect("read saved file"),
        "edited then saved on close of the only tab",
        "Save must write the edit to the tab's own file"
    );
    assert!(
        !tui.screen_has("edited then saved on close of the only tab"),
        "Save on the last tab must reset it to empty once the write succeeds:\n{}",
        tui.screen()
    );
    assert_eq!(
        tui.inventory().count("Untitled"),
        1,
        "quadpad must still have exactly one tab open:\n{}",
        tui.screen()
    );
}

/// Clicking × on a modified tab that is *not* the active one and
/// choosing Cancel must leave the previously active tab active again —
/// the one path where [`Scratchpad::activate`]'s call ahead of the
/// prompt matters, since it's what makes `Self::save_active` target the
/// right buffer on `Save`. Only one tab's editor paints at a time, so
/// "the first tab is active" is checked by what's on screen, not by a
/// label (both unnamed tabs read "Untitled").
#[test]
fn cancel_on_an_inactive_tabs_close_button_restores_the_previously_active_tab() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("first tab text");
    tui.ctrl_char('n'); // second tab, now active; first tab stays modified.
    assert!(
        tui.screen_has("●"),
        "sanity: the first tab should still be modified"
    );

    let (x, y) = tab_close_center(0).expect("the first tab's close button is painted");
    tui.queue_dialog_events(choose_cancel());
    tui.click(x, y);

    assert_eq!(tui.inventory().count("Untitled"), 2, "both tabs stay open");
    assert!(
        !tui.screen_has("first tab text"),
        "the second (originally active) tab must be active again after Cancel, not the first:\n{}",
        tui.screen()
    );

    let (tab_x, tab_y) = tab_center(0).expect("the first tab is painted");
    tui.click(tab_x, tab_y);
    assert!(
        tui.screen_has("first tab text"),
        "the first tab's text must still be there once reactivated:\n{}",
        tui.screen()
    );
}

//! Black-box Open/Save test: drives [`QuadpadApp`] through
//! [`TuiDriver`] only.
//!
//! `GtkDriver` has no scripted dialog surface to drive here — Ctrl+O/
//! Ctrl+S/Ctrl+Shift+S show a real `gtk4::FileDialog` there, which can
//! only be answered by a human or a real window manager, not a headless
//! test. TUI instead drives its own in-canvas file picker through a
//! nested draw-and-read loop that a test *can* script —
//! [`TuiDriver::queue_dialog_events`] — so every scenario below is
//! `TuiDriver`-only, per CLAUDE.md's exemption for behaviour that
//! genuinely cannot run on GTK yet.
//!
//! `quadpad_core` never sets `FileDialogOptions::initial_dir`, so the
//! in-canvas picker falls back to the process's own current directory
//! (see `quadraui`'s `FilePicker::from_dialog_options` doc), walked
//! recursively up to 5 levels deep. That directory is one value shared
//! by every test thread in this binary, so each test below points it at
//! its own private [`IsolatedCwd`] rather than a subdirectory of a
//! shared one: two tests' fixtures living under a common ancestor would
//! let one test's picker fuzzy-match and open a *different* test's
//! file — a typed query and some other file's name can both be valid
//! subsequence matches of each other's relative path, and which one
//! scores higher depends on the random temp-dir name prepended to each,
//! which no test controls.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use quadpad_core::QuadpadApp;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 120;
const ROWS: u16 = 20;

/// Serializes every test in this binary that points the process's
/// current directory at its own [`IsolatedCwd`] — the picker's root is
/// one value shared by every test thread, so two tests' windows of
/// having it pointed somewhere must never overlap, or whichever test's
/// `set_current_dir` lands second silently redirects the other's walk.
fn cwd_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// A fixture directory the in-canvas file picker can walk, with the
/// process's current directory pointed at it for as long as this guard
/// lives — restored, and [`cwd_lock`] released, on drop. Lives under the
/// system temp location ([`tempfile::tempdir`]), never nested inside the
/// crate's own working directory, so it shares no ancestor with any
/// other test's fixture directory: the picker's recursive walk from this
/// root can only ever reach this one test's own files, no matter what
/// else is running in parallel.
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
/// equal for [`quadraui`]'s `FileKind::confirm` to resolve `root.join
/// (query)` back to exactly this path, since `root` there is the
/// process's current directory (see this module's doc).
fn rel_to_cwd(path: &Path) -> String {
    let cwd = std::env::current_dir().expect("current dir");
    path.strip_prefix(&cwd)
        .expect("fixture path must be under cwd")
        .to_string_lossy()
        .replace('\\', "/")
}

/// The scripted dialog events for typing `text` into the in-canvas file
/// picker's query field, then confirming it — narrows the fuzzy filter
/// (Open) or sets the destination (Save) down to exactly one candidate,
/// the same shape `quadraui`'s own file-picker tests use.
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

/// Ctrl+Shift+S — no modifier-carrying helper for this on
/// [`ConformanceDriver`] (mirrors `tests/tabs.rs`'s own `ctrl_tab`
/// helper for the same reason), so this goes through
/// [`DriverInput::dispatch`] directly.
fn ctrl_shift_char<D: DriverInput>(d: &mut D, c: char) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char(c),
        modifiers: Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// Opening a file shows its text and the file's own name in the tab —
/// not the usual "Untitled".
#[test]
fn ctrl_o_opens_a_file_showing_its_text_and_name() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_open_target.txt";
    std::fs::write(dir.path().join(filename), "hello from disk").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');

    assert!(
        tui.screen_has("hello from disk"),
        "the opened file's text should show:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has(filename),
        "the tab should show the file's name:\n{}",
        tui.screen()
    );
}

/// Editing a file-backed tab, saving it with Ctrl+S, then opening the
/// same path again (as a fresh tab) shows the edit — both on disk and
/// back in the app.
#[test]
fn editing_saving_and_reopening_shows_the_edit() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_edit_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "original").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    assert!(tui.screen_has("original"));

    tui.ctrl_char('a'); // select all
    tui.type_text("replaced content");
    tui.ctrl_char('s');

    assert_eq!(
        std::fs::read_to_string(&path).expect("read saved file"),
        "replaced content",
        "Ctrl+S should write the edit back to the same file"
    );

    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    assert!(
        tui.screen_has("replaced content"),
        "reopening the file should show the saved edit:\n{}",
        tui.screen()
    );
}

/// Saving a CRLF file keeps every line CRLF, including a newly typed
/// line — the save path round-trips through `crate::encoding`'s own
/// `encode`, which puts each tracked ending back.
#[test]
fn saving_a_crlf_file_keeps_crlf() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_crlf_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, b"line one\r\nline two\r\n").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');

    tui.ctrl_char('a');
    tui.type_text("new one");
    ConformanceDriver::press_named(&mut tui, NamedKey::Enter);
    tui.type_text("new two");
    tui.ctrl_char('s');

    let bytes = std::fs::read(&path).expect("read saved file");
    let text = String::from_utf8(bytes).expect("utf8");
    assert!(
        text.contains("new one") && text.contains("new two"),
        "the edit should be on disk:\n{text:?}"
    );
    let without_crlf = text.replace("\r\n", "");
    assert!(
        !without_crlf.contains('\n'),
        "every line break, including the newly typed one, should be CRLF, not bare LF:\n{text:?}"
    );
}

/// Dropping the app (closing the window, per CLAUDE.md, never discards)
/// with a modified file-backed tab flushes the edit to this app's own
/// persisted buffer copy; restoring over the same data directory shows
/// that edit back — the real file on disk, never touched by a save,
/// stays exactly as it was.
#[test]
fn restart_restores_an_unsaved_edit_on_a_file_backed_tab() {
    let data_dir = tempfile::tempdir().expect("persistence data dir");
    let file_dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_restart_target.txt";
    let path = file_dir.path().join(filename);
    std::fs::write(&path, "original content").expect("write fixture");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.queue_dialog_events(dialog_type_and_enter(filename));
        tui.ctrl_char('o');
        tui.ctrl_char('a');
        tui.type_text("edited but never saved");
    } // dropped here, with no Ctrl+S — the drop flush alone must capture this.

    let restored = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
    assert!(
        restored.screen_has("edited but never saved"),
        "the unsaved edit should survive the restart:\n{}",
        restored.screen()
    );
    assert!(
        restored.screen_has(filename),
        "the restored tab should still show the file's name:\n{}",
        restored.screen()
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read original file"),
        "original content",
        "never pressing Ctrl+S must leave the real file on disk untouched"
    );
}

/// Restarting with a modified file-backed tab restores not just its
/// unsaved text but its modified marker too: the restored tab still
/// shows the dirty dot, and Ctrl+W still shows a save prompt for it —
/// the same as it would have before the restart — rather than
/// discarding the edit into a buffer file about to be pruned while the
/// real file on disk keeps its old content. No dialog events are
/// queued, so the prompt resolves via the synthesized Escape
/// (`TuiDriver`'s own default — see its doc) straight to Cancel, the
/// same observable effect "refuses to close" had before this prompt
/// existed.
#[test]
fn restart_restores_the_modified_marker_so_ctrl_w_still_prompts() {
    let data_dir = tempfile::tempdir().expect("persistence data dir");
    let file_dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_restart_modified_target.txt";
    let path = file_dir.path().join(filename);
    std::fs::write(&path, "original content").expect("write fixture");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.queue_dialog_events(dialog_type_and_enter(filename));
        tui.ctrl_char('o');
        tui.ctrl_char('a');
        tui.type_text("edited but never saved");
    } // dropped here, with no Ctrl+S — the restored tab must still be dirty.

    let mut restored = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
    assert!(
        restored.screen_has("●"),
        "the restored tab must still show its modified marker:\n{}",
        restored.screen()
    );

    restored.ctrl_char('w');
    assert!(
        restored.screen_has("edited but never saved"),
        "Ctrl+W's save prompt, resolved to Cancel, must leave a tab \
         restored with unsaved edits open:\n{}",
        restored.screen()
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read original file"),
        "original content",
        "the real file on disk must stay untouched since there was no Ctrl+S"
    );
}

/// A file with a NUL byte is binary content `crate::encoding::decode`
/// refuses, per CLAUDE.md's "a file with NUL bytes … is refused with a
/// clear message" — [`QuadpadApp::open_file`] shows that through a
/// message dialog. The dialog's own nested draw-and-read loop resolves
/// (and the next repaint covers) before control returns here, so what's
/// left to assert black-box is the one behaviour that survives: the
/// refused content never opens a tab.
#[test]
fn opening_a_binary_file_does_not_open_a_tab() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_binary_target.bin";
    std::fs::write(dir.path().join(filename), b"abc\0def").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');

    assert_eq!(
        tui.inventory().count(filename),
        0,
        "a refused binary file must not open a tab named after it:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has("Untitled"),
        "the original empty scratchpad must still be the only tab:\n{}",
        tui.screen()
    );
}

/// A file-backed tab whose file was deleted between launches restores
/// as an editable tab marked missing, with its own text intact.
#[test]
fn a_file_deleted_between_launches_shows_as_a_missing_tab_with_its_text_intact() {
    let data_dir = tempfile::tempdir().expect("persistence data dir");
    let file_dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_missing_target.txt";
    let path = file_dir.path().join(filename);
    std::fs::write(&path, "will disappear").expect("write fixture");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.queue_dialog_events(dialog_type_and_enter(filename));
        tui.ctrl_char('o');
    }

    std::fs::remove_file(&path).expect("remove fixture");

    let restored = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
    assert!(
        restored.screen_has("will disappear"),
        "the tab's own text must stay intact even though the file is gone:\n{}",
        restored.screen()
    );
    assert!(
        restored.screen_has("missing"),
        "a missing marker should show on the tab:\n{}",
        restored.screen()
    );
}

/// Changing a file on disk, then focusing the window, reloads an
/// unmodified buffer's text in place (issue #10's first acceptance
/// criterion) — no restart needed, unlike
/// `a_file_deleted_between_launches_shows_as_a_missing_tab_with_its_text_intact`
/// above.
#[test]
fn window_focus_reloads_an_unmodified_tab_whose_file_changed_on_disk() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue10_reload_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "original content").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    assert!(
        tui.screen_has("original content"),
        "sanity: the file should have opened:\n{}",
        tui.screen()
    );

    std::fs::write(&path, "changed on disk").expect("rewrite fixture");
    tui.dispatch(UiEvent::WindowFocused(true));

    assert!(
        tui.screen_has("changed on disk"),
        "regaining focus should reload the unmodified tab's text:\n{}",
        tui.screen()
    );
    assert!(
        !tui.screen_has("original content"),
        "the stale text should no longer be shown:\n{}",
        tui.screen()
    );
}

/// The same on-disk change, but on a tab with unsaved edits, leaves the
/// buffer alone and shows a warning instead of reloading or saving over
/// it — issue #10's second acceptance criterion.
#[test]
fn window_focus_warns_but_does_not_overwrite_a_modified_tab_whose_file_changed_on_disk() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue10_conflict_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "original content").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    tui.ctrl_char('a'); // select all
    tui.type_text("edited but unsaved");
    assert!(
        tui.screen_has("edited but unsaved"),
        "sanity: the tab should have an unsaved edit:\n{}",
        tui.screen()
    );

    std::fs::write(&path, "changed on disk").expect("rewrite fixture");
    tui.dispatch(UiEvent::WindowFocused(true));

    assert!(
        tui.screen_has("edited but unsaved"),
        "an unsaved edit must survive an external change untouched:\n{}",
        tui.screen()
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read fixture"),
        "changed on disk",
        "the real file on disk must stay untouched too"
    );
    assert!(
        tui.screen_has("changed on disk since you opened it"),
        "a visible warning should show for the conflicting tab:\n{}",
        tui.screen()
    );
}

/// A file deleted while its tab is open and focused shows the missing
/// marker as soon as the window regains focus, with no restart needed —
/// issue #10's third acceptance criterion.
#[test]
fn window_focus_marks_a_tab_missing_once_its_file_is_deleted() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue10_delete_target.txt";
    let path = dir.path().join(filename);
    std::fs::write(&path, "will disappear").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');

    std::fs::remove_file(&path).expect("remove fixture");
    tui.dispatch(UiEvent::WindowFocused(true));

    assert!(
        tui.screen_has("will disappear"),
        "the tab's own text must stay intact even though the file is gone:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has("missing"),
        "a missing marker should show on the tab once focus returns:\n{}",
        tui.screen()
    );
}

/// Ctrl+Shift+S saves a brand new scratchpad under a chosen name and
/// renames its tab to match.
#[test]
fn ctrl_shift_s_saves_a_new_scratchpad_under_a_chosen_name() {
    let dir = IsolatedCwd::new();
    let filename = "quadpad_issue8_saveas_target.txt";
    let rel = rel_to_cwd(&dir.path().join(filename));

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("content for save as");
    tui.queue_dialog_events(dialog_type_and_enter(&rel));
    ctrl_shift_char(&mut tui, 's');

    assert!(
        tui.screen_has(filename),
        "the tab should be renamed to the chosen file:\n{}",
        tui.screen()
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(filename)).expect("read saved file"),
        "content for save as"
    );
}

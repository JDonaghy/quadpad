//! Black-box test for issue #9: a command-line file argument opens
//! alongside the restored tabs, and delivering `UiEvent::OpenRequested`
//! (how a second launch's `argv` reaches a running instance — GTK's
//! `connect_open`/Win's `WM_COPYDATA` forwarding, both decoded through
//! `quadraui::event::classify_open_args`) opens or activates a tab the
//! same way.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver` /
//! `DriverInput`, run against both `TuiDriver` and `GtkDriver`.

use std::path::Path;

use quadpad_core::QuadpadApp;
use quadraui::UiEvent;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// `path`'s file name as a `&str`, for a tab-strip label assertion that
/// doesn't care about its parent directory (a fresh [`tempfile::TempDir`]
/// every time).
fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .expect("utf-8 name")
}

/// An `OpenRequested` naming a single file, no URLs — what every real
/// backend's `argv`-classifying forward decodes a plain file path into.
fn open_requested(path: &Path) -> UiEvent {
    UiEvent::OpenRequested {
        urls: Vec::new(),
        files: vec![path.to_path_buf()],
    }
}

/// A `quadpad file.txt` launch opens the argument as a new, active tab
/// right alongside whatever [`QuadpadApp::with_persistence`] restored —
/// and cycling away and back still finds the restored tab exactly as it
/// was, confirming the two don't collide.
#[test]
fn a_cli_argument_opens_alongside_a_restored_tab_on_tui() {
    let data_dir = tempfile::tempdir().expect("temp data dir");
    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(data_dir.path()), COLS, ROWS);
        tui.type_text("restored text");
    } // dropped here: closing never discards, so this alone must save.

    let fixture_dir = tempfile::tempdir().expect("temp fixture dir");
    let path = fixture_dir.path().join("cli_argument.txt");
    std::fs::write(&path, "from the command line").expect("write fixture");

    let app = QuadpadApp::with_persistence(data_dir.path()).with_cli_args(vec![path.clone()]);
    let mut tui = TuiDriver::new(app, COLS, ROWS);
    assert!(
        tui.screen_has("from the command line"),
        "the CLI argument's tab should be open and active:\n{}",
        tui.screen()
    );
    assert!(tui.screen_has(file_name(&path)));

    // Cycle back to the restored tab: it must still be there, untouched.
    tui.dispatch(UiEvent::KeyPressed {
        key: quadraui::Key::Named(quadraui::NamedKey::Tab),
        modifiers: quadraui::Modifiers {
            ctrl: true,
            shift: true,
            ..quadraui::Modifiers::default()
        },
        repeat: false,
    });
    assert!(
        tui.screen_has("restored text"),
        "the restored tab should still be reachable, right where it was:\n{}",
        tui.screen()
    );
}

#[test]
fn open_requested_opens_a_new_tab_and_activates_it_on_tui() {
    let fixture_dir = tempfile::tempdir().expect("temp fixture dir");
    let path = fixture_dir.path().join("opened_via_event.txt");
    std::fs::write(&path, "delivered by OpenRequested").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("original scratchpad text");

    tui.dispatch(open_requested(&path));

    assert!(
        tui.screen_has("delivered by OpenRequested"),
        "the newly opened file's text should be shown, and its tab active:\n{}",
        tui.screen()
    );
    assert!(tui.screen_has(file_name(&path)));
    assert!(
        !tui.screen_has("original scratchpad text"),
        "the previously active tab should no longer be the one shown:\n{}",
        tui.screen()
    );
}

#[test]
fn open_requested_opens_a_new_tab_and_activates_it_on_gtk() {
    let fixture_dir = tempfile::tempdir().expect("temp fixture dir");
    let path = fixture_dir.path().join("opened_via_event.txt");
    std::fs::write(&path, "delivered by OpenRequested").expect("write fixture");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    gtk.type_text("original scratchpad text");

    gtk.dispatch(open_requested(&path));

    assert!(
        gtk.screen_has("delivered by OpenRequested"),
        "the newly opened file's text should be shown, and its tab active:\n{:?}",
        gtk.inventory()
    );
    assert!(gtk.screen_has(file_name(&path)));
    assert!(
        !gtk.screen_has("original scratchpad text"),
        "the previously active tab should no longer be the one shown:\n{:?}",
        gtk.inventory()
    );
}

#[test]
fn reopening_an_already_open_file_activates_its_tab_instead_of_duplicating_it_on_tui() {
    let fixture_dir = tempfile::tempdir().expect("temp fixture dir");
    let path = fixture_dir.path().join("already_open.txt");
    std::fs::write(&path, "on disk").expect("write fixture");

    let app = QuadpadApp::new().with_cli_args(vec![path.clone()]);
    let mut tui = TuiDriver::new(app, COLS, ROWS);
    tui.ctrl_char('a'); // select all of "on disk"
    tui.type_text("edited in memory"); // diverges from what's on disk

    tui.ctrl_char('n'); // a third, empty tab, now active
    assert!(
        !tui.screen_has("edited in memory"),
        "the new empty tab should be active, not the file's tab:\n{}",
        tui.screen()
    );

    tui.dispatch(open_requested(&path));

    assert!(
        tui.screen_has("edited in memory"),
        "re-requesting the open file should activate its existing tab \
         with its edit intact, not re-read the file from disk:\n{}",
        tui.screen()
    );
    assert_eq!(
        tui.inventory().count(file_name(&path)),
        1,
        "the file's tab should appear exactly once, not duplicated:\n{}",
        tui.screen()
    );
}

#[test]
fn reopening_an_already_open_file_activates_its_tab_instead_of_duplicating_it_on_gtk() {
    let fixture_dir = tempfile::tempdir().expect("temp fixture dir");
    let path = fixture_dir.path().join("already_open.txt");
    std::fs::write(&path, "on disk").expect("write fixture");

    let app = QuadpadApp::new().with_cli_args(vec![path.clone()]);
    let mut gtk = GtkDriver::new(app, GTK_WIDTH, GTK_HEIGHT);
    gtk.ctrl_char('a'); // select all of "on disk"
    gtk.type_text("edited in memory"); // diverges from what's on disk

    gtk.ctrl_char('n'); // a third, empty tab, now active
    assert!(
        !gtk.screen_has("edited in memory"),
        "the new empty tab should be active, not the file's tab:\n{:?}",
        gtk.inventory()
    );

    gtk.dispatch(open_requested(&path));

    assert!(
        gtk.screen_has("edited in memory"),
        "re-requesting the open file should activate its existing tab \
         with its edit intact, not re-read the file from disk:\n{:?}",
        gtk.inventory()
    );
    assert_eq!(
        gtk.inventory().count(file_name(&path)),
        1,
        "the file's tab should appear exactly once, not duplicated:\n{:?}",
        gtk.inventory()
    );
}

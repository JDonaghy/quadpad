//! Black-box test: dropping files on the window
//! (`UiEvent::FilesDropped`) opens them the same way Ctrl+O and
//! `quadpad file.txt` do.
//!
//! The event is injected through `DriverInput::dispatch`, so the TUI's
//! lack of a native drop surface does not matter: every scenario that
//! opens a file is written once, generic over
//! `quadraui::testing::ConformanceDriver`, and run against both
//! `TuiDriver` and `GtkDriver`.
//!
//! The refusal scenarios (a directory, a binary file) are `TuiDriver`
//! only: they show a message dialog, and `GtkDriver`'s
//! `show_message_dialog` is a real `gtk4::AlertDialog` that blocks
//! until a user answers it, with no scripted input to resolve it
//! headlessly. `TuiDriver`'s in-canvas dialog resolves on its own once
//! its scripted input (here, none) runs out.

use std::path::{Path, PathBuf};

use quadpad_core::QuadpadApp;
use quadraui::UiEvent;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// `path`'s file name as a `&str`, for a tab-strip label assertion.
fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .expect("utf-8 name")
}

/// A drop of `paths` somewhere inside the window. The position is
/// arbitrary: quadpad ignores where a drop lands.
fn dropped(paths: &[&Path]) -> UiEvent {
    quadraui::event::files_dropped(paths.iter().map(|p| p.to_path_buf()).collect(), 40.0, 40.0)
}

/// Writes `content` to `name` inside `dir` and returns its path.
fn fixture(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, content).expect("write fixture");
    path
}

fn single_file_opens_and_activates<D: ConformanceDriver + DriverInput>(driver: &mut D) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = fixture(
        dir.path(),
        "dropped_single.txt",
        b"text from a dropped file",
    );

    driver.type_text("scratchpad before the drop");
    driver.dispatch(dropped(&[&path]));

    assert!(
        driver.screen_has("text from a dropped file"),
        "the dropped file's text should be shown in the active tab"
    );
    assert!(driver.screen_has(file_name(&path)));
    assert!(
        !driver.screen_has("scratchpad before the drop"),
        "the dropped file's tab should be the active one"
    );
}

fn several_files_open_with_the_last_active<D: ConformanceDriver + DriverInput>(driver: &mut D) {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = fixture(dir.path(), "drop_first.txt", b"first dropped body");
    let second = fixture(dir.path(), "drop_second.txt", b"second dropped body");

    driver.dispatch(dropped(&[&first, &second]));

    assert!(driver.screen_has(file_name(&first)), "first tab missing");
    assert!(driver.screen_has(file_name(&second)), "second tab missing");
    assert!(
        driver.screen_has("second dropped body"),
        "the last dropped file should be the active tab"
    );
    assert!(
        !driver.screen_has("first dropped body"),
        "only the last dropped file's text should be shown"
    );
}

fn an_already_open_file_is_activated_not_duplicated<D: ConformanceDriver + DriverInput>(
    driver: &mut D,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = fixture(dir.path(), "drop_twice.txt", b"on disk");

    driver.dispatch(dropped(&[&path]));
    ConformanceDriver::ctrl_char(driver, 'a');
    driver.type_text("edited in memory");
    ConformanceDriver::ctrl_char(driver, 'n'); // a new empty tab, now active
    assert!(!driver.screen_has("edited in memory"));

    driver.dispatch(dropped(&[&path]));

    assert!(
        driver.screen_has("edited in memory"),
        "dropping an open file should activate its tab, keeping its edits"
    );
    assert_eq!(
        driver.inventory().count(file_name(&path)),
        1,
        "dropping an open file must not open a duplicate tab"
    );
}

#[test]
fn a_dropped_file_opens_and_is_active_on_tui() {
    single_file_opens_and_activates(&mut TuiDriver::new(QuadpadApp::new(), COLS, ROWS));
}

#[test]
fn a_dropped_file_opens_and_is_active_on_gtk() {
    single_file_opens_and_activates(&mut GtkDriver::new(
        QuadpadApp::new(),
        GTK_WIDTH,
        GTK_HEIGHT,
    ));
}

#[test]
fn several_dropped_files_open_with_the_last_active_on_tui() {
    several_files_open_with_the_last_active(&mut TuiDriver::new(QuadpadApp::new(), COLS, ROWS));
}

#[test]
fn several_dropped_files_open_with_the_last_active_on_gtk() {
    several_files_open_with_the_last_active(&mut GtkDriver::new(
        QuadpadApp::new(),
        GTK_WIDTH,
        GTK_HEIGHT,
    ));
}

#[test]
fn dropping_an_open_file_activates_it_on_tui() {
    an_already_open_file_is_activated_not_duplicated(&mut TuiDriver::new(
        QuadpadApp::new(),
        COLS,
        ROWS,
    ));
}

#[test]
fn dropping_an_open_file_activates_it_on_gtk() {
    an_already_open_file_is_activated_not_duplicated(&mut GtkDriver::new(
        QuadpadApp::new(),
        GTK_WIDTH,
        GTK_HEIGHT,
    ));
}

/// `TuiDriver` only: see the module doc for why refusal dialogs cannot
/// run on `GtkDriver`.
#[test]
fn a_dropped_directory_is_refused_on_tui() {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path().join("dropped_folder_xyz");
    std::fs::create_dir(&folder).expect("create folder");
    fixture(&folder, "inside_folder.txt", b"inside the folder");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("still here");
    tui.dispatch(dropped(&[&folder]));

    assert_eq!(
        tui.inventory().count("dropped_folder_xyz"),
        0,
        "a dropped folder must not open a tab:\n{}",
        tui.screen()
    );
    assert!(
        !tui.screen_has("inside_folder"),
        "a dropped folder's contents must not be opened:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has("still here"),
        "the active tab should be untouched:\n{}",
        tui.screen()
    );
}

/// `TuiDriver` only: see the module doc for why refusal dialogs cannot
/// run on `GtkDriver`. A good file dropped alongside the refused one
/// still opens.
#[test]
fn a_dropped_binary_file_is_refused_on_tui() {
    let dir = tempfile::tempdir().expect("temp dir");
    let binary = fixture(dir.path(), "dropped_binary.bin", b"abc\0def");
    let good = fixture(dir.path(), "dropped_good.txt", b"good text survives");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.dispatch(dropped(&[&good, &binary]));

    assert_eq!(
        tui.inventory().count(file_name(&binary)),
        0,
        "a refused binary file must not open a tab:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has("good text survives"),
        "the readable file from the same drop should still open and stay active:\n{}",
        tui.screen()
    );
}

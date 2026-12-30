//! Black-box Edit/Search-menu test (issue #48): drives [`QuadpadApp`]
//! through both headless conformance drivers and asserts on what each
//! renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule) and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `click_text`/`type_text`, never a
//! literal `click(x, y)`.

use std::rc::Rc;

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::app::install_os_clipboard;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, NullClipboard};
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Points this test thread's `EditorWidget` OS clipboard leg at
/// [`NullClipboard`], so Cut/Copy/Paste round-trip through the widget's
/// own in-process entry. Without it every test thread shares the real
/// desktop clipboard, and tests running in parallel overwrite each
/// other's copied text between a Cut and its Paste.
fn isolate_clipboard() {
    install_os_clipboard(Rc::new(NullClipboard));
}

/// Clicking "Edit" opens its dropdown, showing every item's label and
/// its keybinding straight from [`quadpad_core::Command`]'s own table.
fn clicking_edit_shows_every_items_label_and_shortcut<D: ConformanceDriver>(d: &mut D) -> bool {
    d.click_text("Edit");
    d.screen_has("Undo")
        && d.screen_has("Ctrl+Z")
        && d.screen_has("Redo")
        && d.screen_has("Ctrl+Y")
        && d.screen_has("Cut")
        && d.screen_has("Ctrl+X")
        && d.screen_has("Copy")
        && d.screen_has("Ctrl+C")
        && d.screen_has("Paste")
        && d.screen_has("Ctrl+V")
        && d.screen_has("Select All")
        && d.screen_has("Ctrl+A")
        && d.screen_has("Time/Date")
        && d.screen_has("F5")
}

#[test]
fn clicking_edit_opens_the_dropdown_with_labels_and_shortcuts_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_edit_shows_every_items_label_and_shortcut(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_edit_shows_every_items_label_and_shortcut(&mut gtk),
        "GTK: the open dropdown should show every item and its shortcut"
    );
}

/// Clicking "Search" opens its dropdown, showing every item's label and
/// its keybinding.
fn clicking_search_shows_every_items_label_and_shortcut<D: ConformanceDriver>(d: &mut D) -> bool {
    d.click_text("Search");
    d.screen_has("Find…")
        && d.screen_has("Ctrl+F")
        && d.screen_has("Replace…")
        && d.screen_has("Ctrl+H")
        && d.screen_has("Go To Line…")
        && d.screen_has("Ctrl+G")
}

#[test]
fn clicking_search_opens_the_dropdown_with_labels_and_shortcuts_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_search_shows_every_items_label_and_shortcut(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_search_shows_every_items_label_and_shortcut(&mut gtk),
        "GTK: the open dropdown should show every item and its shortcut"
    );
}

/// Typing text, then Edit → Undo, removes it — the same
/// `Command::Undo` Ctrl+Z dispatches, run from a menu click instead.
fn clicking_edit_then_undo_removes_typed_text<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    d.type_text("hello");
    let before = d.screen_has("hello");
    d.click_text("Edit");
    d.click_text("Undo");
    let after = d.screen_has("hello");
    (before, after)
}

#[test]
fn clicking_edit_then_undo_removes_typed_text_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (before, after) = clicking_edit_then_undo_removes_typed_text(&mut tui);
    assert!(before, "TUI: 'hello' should be on screen before Undo");
    assert!(!after, "TUI: Undo should have removed 'hello'");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (before, after) = clicking_edit_then_undo_removes_typed_text(&mut gtk);
    assert!(before, "GTK: 'hello' should be on screen before Undo");
    assert!(!after, "GTK: Undo should have removed 'hello'");
}

/// Edit → Undo then Edit → Redo brings the typed text back.
fn clicking_edit_then_undo_then_redo<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    d.type_text("hello");
    d.click_text("Edit");
    d.click_text("Undo");
    let after_undo = d.screen_has("hello");
    d.click_text("Edit");
    d.click_text("Redo");
    let after_redo = d.screen_has("hello");
    (after_undo, after_redo)
}

#[test]
fn clicking_edit_then_undo_then_redo_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (after_undo, after_redo) = clicking_edit_then_undo_then_redo(&mut tui);
    assert!(!after_undo, "TUI: Undo should have removed 'hello'");
    assert!(after_redo, "TUI: Redo should bring 'hello' back");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (after_undo, after_redo) = clicking_edit_then_undo_then_redo(&mut gtk);
    assert!(!after_undo, "GTK: Undo should have removed 'hello'");
    assert!(after_redo, "GTK: Redo should bring 'hello' back");
}

/// Edit → Undo/Redo works while a Vim Insert session is still open
/// (issue #58, finishing #55): no `<Esc>` is sent before the menu
/// click, yet the typed text still comes and goes, rather than the
/// click silently no-opping against a document that refuses to step
/// its history mid-session.
fn clicking_edit_then_undo_then_redo_during_vim_insert_session<D: ConformanceDriver>(
    d: &mut D,
) -> (bool, bool) {
    d.click_text("Settings");
    d.click_text("Vim Mode");
    d.type_text("i");
    d.type_text("hello");
    d.click_text("Edit");
    d.click_text("Undo");
    let after_undo = d.screen_has("hello");
    d.click_text("Edit");
    d.click_text("Redo");
    let after_redo = d.screen_has("hello");
    (after_undo, after_redo)
}

#[test]
fn clicking_edit_then_undo_then_redo_during_vim_insert_session_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (has_hello_after_undo, has_hello_after_redo) =
        clicking_edit_then_undo_then_redo_during_vim_insert_session(&mut tui);
    assert!(
        !has_hello_after_undo,
        "TUI: Undo should remove 'hello' from an open Insert session"
    );
    assert!(has_hello_after_redo, "TUI: Redo should bring 'hello' back");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (has_hello_after_undo, has_hello_after_redo) =
        clicking_edit_then_undo_then_redo_during_vim_insert_session(&mut gtk);
    assert!(
        !has_hello_after_undo,
        "GTK: Undo should remove 'hello' from an open Insert session"
    );
    assert!(has_hello_after_redo, "GTK: Redo should bring 'hello' back");
}

/// Edit → Cut, with no selection, does nothing — the item is disabled
/// rather than hidden, and clicking a disabled item never fires (the
/// dropdown stays open, over the same text a real activation would have
/// closed it to reveal, so this closes it with Escape before reading
/// the screen back).
fn clicking_edit_then_cut_without_a_selection_does_nothing<D: ConformanceDriver>(
    d: &mut D,
) -> bool {
    d.type_text("hello");
    d.click_text("Edit");
    d.click_text("Cut");
    d.press_named(NamedKey::Escape);
    d.screen_has("hello")
}

#[test]
fn clicking_edit_then_cut_without_a_selection_does_nothing_on_tui_and_gtk() {
    isolate_clipboard();
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_edit_then_cut_without_a_selection_does_nothing(&mut tui),
        "TUI: disabled Cut must not touch the text:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_edit_then_cut_without_a_selection_does_nothing(&mut gtk),
        "GTK: disabled Cut must not touch the text"
    );
}

/// Edit → Select All selects the whole buffer — confirmed by typing
/// right after, which replaces the old selection the same way it would
/// replace any other one.
fn clicking_edit_then_select_all_then_typing_replaces_everything<D: ConformanceDriver>(
    d: &mut D,
) -> (bool, bool) {
    d.type_text("hello world");
    d.click_text("Edit");
    d.click_text("Select All");
    d.type_text("x");
    (d.screen_has("hello"), d.screen_has("x"))
}

#[test]
fn clicking_edit_then_select_all_then_typing_replaces_everything_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (has_hello, has_x) =
        clicking_edit_then_select_all_then_typing_replaces_everything(&mut tui);
    assert!(!has_hello, "TUI: Select All then typing should replace it");
    assert!(has_x, "TUI: the typed replacement should be on screen");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (has_hello, has_x) =
        clicking_edit_then_select_all_then_typing_replaces_everything(&mut gtk);
    assert!(!has_hello, "GTK: Select All then typing should replace it");
    assert!(has_x, "GTK: the typed replacement should be on screen");
}

/// Selecting the typed text with Select All, then Edit → Cut, removes it;
/// Edit → Paste brings it straight back.
fn clicking_edit_then_cut_then_paste_round_trips_the_selection<D: ConformanceDriver>(
    d: &mut D,
) -> (bool, bool, bool) {
    d.type_text("hello");
    let before = d.screen_has("hello");
    d.click_text("Edit");
    d.click_text("Select All");
    d.click_text("Edit");
    d.click_text("Cut");
    let after_cut = d.screen_has("hello");
    d.click_text("Edit");
    d.click_text("Paste");
    let after_paste = d.screen_has("hello");
    (before, after_cut, after_paste)
}

#[test]
fn clicking_edit_then_cut_then_paste_round_trips_the_selection_on_tui_and_gtk() {
    isolate_clipboard();
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (before, after_cut, after_paste) =
        clicking_edit_then_cut_then_paste_round_trips_the_selection(&mut tui);
    assert!(before, "TUI: 'hello' should be on screen before Cut");
    assert!(!after_cut, "TUI: Cut should have removed 'hello'");
    assert!(after_paste, "TUI: Paste should bring 'hello' back");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (before, after_cut, after_paste) =
        clicking_edit_then_cut_then_paste_round_trips_the_selection(&mut gtk);
    assert!(before, "GTK: 'hello' should be on screen before Cut");
    assert!(!after_cut, "GTK: Cut should have removed 'hello'");
    assert!(after_paste, "GTK: Paste should bring 'hello' back");
}

/// Edit → Copy leaves the selection in place and puts it on the
/// clipboard — proven by Paste right after inserting a second copy next
/// to the first.
fn clicking_edit_then_copy_then_paste_duplicates_the_selection<D: ConformanceDriver>(
    d: &mut D,
) -> bool {
    d.type_text("hi");
    d.click_text("Edit");
    d.click_text("Select All");
    d.click_text("Edit");
    d.click_text("Copy");
    d.press_named(NamedKey::End);
    d.click_text("Edit");
    d.click_text("Paste");
    d.screen_has("hihi")
}

#[test]
fn clicking_edit_then_copy_then_paste_duplicates_the_selection_on_tui_and_gtk() {
    isolate_clipboard();
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_edit_then_copy_then_paste_duplicates_the_selection(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_edit_then_copy_then_paste_duplicates_the_selection(&mut gtk),
        "GTK: Copy then Paste should leave two copies of the text"
    );
}

/// Search → Find…, then typing a query, opens the same find bar Ctrl+F
/// does — shown by the usual match-count text appearing once a query
/// reaches it.
fn clicking_search_then_find_opens_the_find_bar<D: ConformanceDriver>(d: &mut D) -> bool {
    d.type_text("foo bar foo");
    d.click_text("Search");
    d.click_text("Find…");
    d.type_text("foo");
    d.screen_has("1 of 2")
}

#[test]
fn clicking_search_then_find_opens_the_find_bar_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_search_then_find_opens_the_find_bar(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_search_then_find_opens_the_find_bar(&mut gtk),
        "GTK: Search then Find… should open the find bar"
    );
}

/// Search → Replace… opens the find bar with its replace row showing —
/// Tab reaches a distinct replace field, and submitting it changes the
/// document the same as Ctrl+H already does.
fn clicking_search_then_replace_changes_text<D: ConformanceDriver>(d: &mut D) -> bool {
    d.type_text("foo bar foo");
    d.click_text("Search");
    d.click_text("Replace…");
    d.type_text("foo");
    d.press_named(NamedKey::Tab);
    d.type_text("qux");
    d.press_named(NamedKey::Enter);
    d.press_named(NamedKey::Escape);
    d.screen_has("qux bar foo")
}

#[test]
fn clicking_search_then_replace_changes_text_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_search_then_replace_changes_text(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_search_then_replace_changes_text(&mut gtk),
        "GTK: Search then Replace… should replace the first match"
    );
}

/// Search → Go To Line… opens the same `:` command line Ctrl+G does.
fn clicking_search_then_go_to_line_moves_the_cursor<D: ConformanceDriver>(d: &mut D) -> bool {
    for line in ["one", "two", "three"] {
        d.type_text(line);
        d.press_named(NamedKey::Enter);
    }
    d.click_text("Search");
    d.click_text("Go To Line…");
    d.type_text("1");
    d.press_named(NamedKey::Enter);
    d.screen_has("Ln 1, Col 1")
}

#[test]
fn clicking_search_then_go_to_line_moves_the_cursor_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        clicking_search_then_go_to_line_moves_the_cursor(&mut tui),
        "TUI:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        clicking_search_then_go_to_line_moves_the_cursor(&mut gtk),
        "GTK: Search then Go To Line… should move the cursor"
    );
}

//! Black-box app-skeleton test: drives [`QuadpadApp`] through both
//! headless conformance drivers and asserts on what each renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `screen_has`, never a literal
//! `click(x, y)` — TUI cells and GTK pixels are different units.
//! `GtkDriver` paints into an in-memory Cairo surface, so this needs no
//! `DISPLAY`.

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Typing `hello` into a brand new window shows `hello` on screen — the
/// editor holds keyboard focus from the very first frame
/// ([`QuadpadApp::setup`]), so no click or Tab press is needed first.
fn types_hello<D: ConformanceDriver>(d: &mut D) -> bool {
    d.type_text("hello");
    d.screen_has("hello")
}

#[test]
fn typing_appears_on_screen_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        types_hello(&mut tui),
        "TUI: typed text should appear on screen"
    );
    assert!(
        types_hello(&mut gtk),
        "GTK: typed text should appear on screen"
    );
}

/// Enter, Backspace, arrow keys, Home and End edit and move like
/// Notepad: typing `ab`, Enter, `cd`, then Left (between `c` and `d`),
/// Home (line start), End (line end), Backspace leaves `ab` on the first
/// line and `c` on the second — `d` deleted from the line's end.
fn edits_and_moves_like_notepad<D: ConformanceDriver>(d: &mut D) -> (bool, bool, bool) {
    d.type_text("ab");
    d.press_named(NamedKey::Enter);
    d.type_text("cd");
    d.press_named(NamedKey::Left);
    d.press_named(NamedKey::Home);
    d.press_named(NamedKey::End);
    d.press_named(NamedKey::Backspace);
    (d.screen_has("ab"), d.screen_has("c"), d.screen_has("cd"))
}

#[test]
fn enter_backspace_arrows_home_end_edit_like_notepad_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (ab, c, cd) = edits_and_moves_like_notepad(&mut tui);
    assert!(ab, "TUI: first line 'ab' should be untouched");
    assert!(c, "TUI: second line should still show 'c'");
    assert!(
        !cd,
        "TUI: 'd' should have been deleted from the second line"
    );

    let (ab, c, cd) = edits_and_moves_like_notepad(&mut gtk);
    assert!(ab, "GTK: first line 'ab' should be untouched");
    assert!(c, "GTK: second line should still show 'c'");
    assert!(
        !cd,
        "GTK: 'd' should have been deleted from the second line"
    );
}

/// Ctrl+A then typing replaces everything: selecting all and typing over
/// it leaves only the new text.
fn select_all_then_type_replaces_everything<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    d.type_text("hello world");
    d.ctrl_char('a');
    d.type_text("bye");
    (d.screen_has("bye"), d.screen_has("hello"))
}

#[test]
fn ctrl_a_then_typing_replaces_everything_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (bye, hello) = select_all_then_type_replaces_everything(&mut tui);
    assert!(
        bye,
        "TUI: 'bye' should appear after replacing the selection"
    );
    assert!(
        !hello,
        "TUI: 'hello' should be gone — Ctrl+A selected it all"
    );

    let (bye, hello) = select_all_then_type_replaces_everything(&mut gtk);
    assert!(
        bye,
        "GTK: 'bye' should appear after replacing the selection"
    );
    assert!(
        !hello,
        "GTK: 'hello' should be gone — Ctrl+A selected it all"
    );
}

/// Ctrl+Z undoes the typing and Ctrl+Y redoes it. `EditorWidget` runs
/// these against the document's own undo history directly (the VS Code
/// keymap's own grammar has no Ctrl+Z/Ctrl+Y binding yet; the widget's
/// `history_step` is what papers over that), so this works even though
/// `EditEngine` itself does not bind these keys.
fn undo_and_redo<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    d.type_text("hello");
    let typed = d.screen_has("hello");
    d.ctrl_char('z');
    let after_undo = d.screen_has("hello");
    (typed, after_undo)
}

#[test]
fn ctrl_z_undoes_and_ctrl_y_redoes_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (typed, after_undo) = undo_and_redo(&mut tui);
    assert!(typed, "TUI: typed text should appear before undo");
    assert!(!after_undo, "TUI: Ctrl+Z should undo the typing");
    tui.ctrl_char('y');
    assert!(
        tui.screen_has("hello"),
        "TUI: Ctrl+Y should redo the typing"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (typed, after_undo) = undo_and_redo(&mut gtk);
    assert!(typed, "GTK: typed text should appear before undo");
    assert!(!after_undo, "GTK: Ctrl+Z should undo the typing");
    gtk.ctrl_char('y');
    assert!(
        gtk.screen_has("hello"),
        "GTK: Ctrl+Y should redo the typing"
    );
}

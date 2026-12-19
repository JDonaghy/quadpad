//! Black-box Go To Line test (issue #13): drives [`QuadpadApp`] through
//! both headless conformance drivers and asserts on what each renders.
//!
//! Ctrl+G opens `quadraui::app::EditorWidget`'s own built-in `:` command
//! line (`QuadpadApp::goto_line_shortcut`); typing a bare line number
//! and Enter is that widget's existing
//! `quadraui_editor::ex::BuiltinSet::GOTO_LINE` behaviour, not anything
//! `quadpad_core` implements itself. This test exercises the wiring —
//! opening the prompt, showing it in the status bar
//! (`Scratchpad::status_bar_node`), and the resulting cursor move — not
//! the underlying ex-command engine.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `screen_has`, never a literal
//! `click(x, y)`.

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Ctrl+G.
fn ctrl_g<D: ConformanceDriver>(d: &mut D) {
    d.ctrl_char('g');
}

/// Five lines, cursor left on the last one. `ConformanceDriver` has no
/// literal newline helper, so each line is its own `type_text` plus a
/// `NamedKey::Enter`.
fn five_lines<D: ConformanceDriver>(d: &mut D) {
    for line in ["one", "two", "three", "four", "five"] {
        d.type_text(line);
        d.press_named(NamedKey::Enter);
    }
}

/// Ctrl+G shows the command line's own `:` prompt, with nothing typed
/// yet, in place of the usual `Ln N, Col M`; typing a line number and
/// Enter moves the cursor there and restores the normal status bar.
fn goto_line_moves_the_cursor<D: ConformanceDriver>(d: &mut D) -> (bool, bool, bool, bool) {
    five_lines(d);
    let normal_status_before = d.screen_has("Ln 6, Col 1");
    ctrl_g(d);
    let prompt_shown = d.screen_has(" : ");
    d.type_text("2");
    d.press_named(NamedKey::Enter);
    let moved = d.screen_has("Ln 2, Col 1");
    let prompt_gone = !d.screen_has(" : 2 ");
    (normal_status_before, prompt_shown, moved, prompt_gone)
}

#[test]
fn ctrl_g_goes_to_a_line_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (before, prompt, moved, gone) = goto_line_moves_the_cursor(&mut tui);
    assert!(before, "TUI: five typed lines should land on 'Ln 6, Col 1'");
    assert!(prompt, "TUI: Ctrl+G should show the ':' command line");
    assert!(moved, "TUI: ':2' + Enter should show 'Ln 2, Col 1'");
    assert!(gone, "TUI: the prompt should close once it's submitted");

    let (before, prompt, moved, gone) = goto_line_moves_the_cursor(&mut gtk);
    assert!(before, "GTK: five typed lines should land on 'Ln 6, Col 1'");
    assert!(prompt, "GTK: Ctrl+G should show the ':' command line");
    assert!(moved, "GTK: ':2' + Enter should show 'Ln 2, Col 1'");
    assert!(gone, "GTK: the prompt should close once it's submitted");
}

/// Escape cancels the open prompt without moving the cursor, the same
/// as a plain `EditorWidget`'s own `/`/`?`/`:` prompts.
fn escape_cancels_without_moving<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    five_lines(d);
    ctrl_g(d);
    d.type_text("2");
    d.press_named(NamedKey::Escape);
    let still_on_six = d.screen_has("Ln 6, Col 1");
    let prompt_gone = !d.screen_has(" : 2 ");
    (still_on_six, prompt_gone)
}

#[test]
fn escape_cancels_goto_line_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (still_on_six, prompt_gone) = escape_cancels_without_moving(&mut tui);
    assert!(still_on_six, "TUI: Escape must not move the cursor");
    assert!(prompt_gone, "TUI: Escape must close the prompt");

    let (still_on_six, prompt_gone) = escape_cancels_without_moving(&mut gtk);
    assert!(still_on_six, "GTK: Escape must not move the cursor");
    assert!(prompt_gone, "GTK: Escape must close the prompt");
}

//! Black-box find/replace test (issue #12): drives [`QuadpadApp`] through
//! both headless conformance drivers and asserts on what each renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule). Locates things with `screen_has`, never a
//! literal `click(x, y)`.

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Ctrl+F.
fn ctrl_f<D: ConformanceDriver>(d: &mut D) {
    d.ctrl_char('f');
}

/// Ctrl+H.
fn ctrl_h<D: ConformanceDriver>(d: &mut D) {
    d.ctrl_char('h');
}

/// F3 (`forward`) / Shift+F3 — no modifier-carrying function-key helper
/// exists on [`ConformanceDriver`] itself, so this goes through
/// [`DriverInput::dispatch`] directly, which every conformance driver
/// also implements.
fn f3<D: DriverInput>(d: &mut D, forward: bool) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Named(NamedKey::F(3)),
        modifiers: Modifiers {
            shift: !forward,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// Alt+C — the find/replace panel's own "toggle match case" chord.
fn alt_c<D: DriverInput>(d: &mut D) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char('c'),
        modifiers: Modifiers {
            alt: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// Ctrl+Enter — the replace field's "replace all" chord.
fn ctrl_enter<D: DriverInput>(d: &mut D) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// Typing a query into a freshly opened find bar shows the match count
/// and highlights the first match; F3 advances through every match and
/// wraps back to the first past the last one.
fn find_advances_and_wraps<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> (bool, bool, bool, bool) {
    d.type_text("foo bar foo baz foo");
    ctrl_f(d);
    d.type_text("foo");
    let first = d.screen_has("1 of 3");
    f3(d, true);
    let second = d.screen_has("2 of 3");
    f3(d, true);
    let third = d.screen_has("3 of 3");
    f3(d, true);
    let wrapped = d.screen_has("1 of 3");
    (first, second, third, wrapped)
}

#[test]
fn find_advances_and_wraps_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (first, second, third, wrapped) = find_advances_and_wraps(&mut tui);
    assert!(first, "TUI: first search should show '1 of 3'");
    assert!(second, "TUI: F3 should advance to '2 of 3'");
    assert!(third, "TUI: F3 should advance to '3 of 3'");
    assert!(
        wrapped,
        "TUI: F3 past the last match should wrap to '1 of 3'"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (first, second, third, wrapped) = find_advances_and_wraps(&mut gtk);
    assert!(first, "GTK: first search should show '1 of 3'");
    assert!(second, "GTK: F3 should advance to '2 of 3'");
    assert!(third, "GTK: F3 should advance to '3 of 3'");
    assert!(
        wrapped,
        "GTK: F3 past the last match should wrap to '1 of 3'"
    );
}

/// Match case on and off give different results on mixed-case text.
fn case_sensitivity_changes_the_match_count<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> (bool, bool) {
    d.type_text("Foo foo FOO");
    ctrl_f(d);
    d.type_text("foo");
    let insensitive = d.screen_has("1 of 3");
    alt_c(d);
    let sensitive = d.screen_has("1 of 1");
    (insensitive, sensitive)
}

#[test]
fn match_case_toggle_changes_results_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (insensitive, sensitive) = case_sensitivity_changes_the_match_count(&mut tui);
    assert!(
        insensitive,
        "TUI: case-insensitive search should find all 3 'foo's"
    );
    assert!(
        sensitive,
        "TUI: case-sensitive search should find only the lowercase 'foo'"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (insensitive, sensitive) = case_sensitivity_changes_the_match_count(&mut gtk);
    assert!(
        insensitive,
        "GTK: case-insensitive search should find all 3 'foo's"
    );
    assert!(
        sensitive,
        "GTK: case-sensitive search should find only the lowercase 'foo'"
    );
}

/// Replace (current match) changes the text and undoes in one step.
fn replace_current_is_one_undo_step<D: ConformanceDriver>(d: &mut D) -> (bool, bool, bool, bool) {
    d.type_text("foo bar foo");
    ctrl_h(d);
    d.type_text("foo");
    d.press_named(NamedKey::Tab);
    d.type_text("qux");
    d.press_named(NamedKey::Enter);
    // Closes the overlay so it no longer paints over the single line of
    // document text underneath it — the rest of this scenario is about
    // what Replace left in the document, not the overlay itself.
    d.press_named(NamedKey::Escape);
    let replaced = d.screen_has("qux bar foo");
    let gone = !d.screen_has("foo bar foo");
    d.ctrl_char('z');
    let undone = d.screen_has("foo bar foo");
    let not_double_undone = !d.screen_has("qux");
    (replaced, gone, undone, not_double_undone)
}

#[test]
fn replace_current_is_one_undo_step_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (replaced, gone, undone, not_double_undone) = replace_current_is_one_undo_step(&mut tui);
    assert!(replaced, "TUI: Replace should change only the first match");
    assert!(gone, "TUI: the original text should be gone after replace");
    assert!(undone, "TUI: one undo should restore the original text");
    assert!(
        not_double_undone,
        "TUI: one undo should fully revert the replace, leaving no 'qux'"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (replaced, gone, undone, not_double_undone) = replace_current_is_one_undo_step(&mut gtk);
    assert!(replaced, "GTK: Replace should change only the first match");
    assert!(gone, "GTK: the original text should be gone after replace");
    assert!(undone, "GTK: one undo should restore the original text");
    assert!(
        not_double_undone,
        "GTK: one undo should fully revert the replace, leaving no 'qux'"
    );
}

/// Replace All changes every match and undoes all of them in one step.
fn replace_all_is_one_undo_step<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> (bool, bool, bool) {
    d.type_text("foo bar foo baz foo");
    ctrl_h(d);
    d.type_text("foo");
    ConformanceDriver::press_named(d, NamedKey::Tab);
    d.type_text("qux");
    ctrl_enter(d);
    // Closes the overlay so it no longer paints over the single line of
    // document text underneath it.
    ConformanceDriver::press_named(d, NamedKey::Escape);
    let replaced = d.screen_has("qux bar qux baz qux");
    ConformanceDriver::ctrl_char(d, 'z');
    let undone = d.screen_has("foo bar foo baz foo");
    let not_double_undone = !d.screen_has("qux");
    (replaced, undone, not_double_undone)
}

#[test]
fn replace_all_is_one_undo_step_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (replaced, undone, not_double_undone) = replace_all_is_one_undo_step(&mut tui);
    assert!(replaced, "TUI: Replace All should change every match");
    assert!(undone, "TUI: one undo should restore every match");
    assert!(
        not_double_undone,
        "TUI: one undo should fully revert Replace All, leaving no 'qux'"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (replaced, undone, not_double_undone) = replace_all_is_one_undo_step(&mut gtk);
    assert!(replaced, "GTK: Replace All should change every match");
    assert!(undone, "GTK: one undo should restore every match");
    assert!(
        not_double_undone,
        "GTK: one undo should fully revert Replace All, leaving no 'qux'"
    );
}

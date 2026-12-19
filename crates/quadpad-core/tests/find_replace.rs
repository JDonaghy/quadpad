//! Black-box find/replace test (issue #12): drives [`QuadpadApp`] through
//! both headless conformance drivers and asserts on what each renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule). Locates things with `screen_has`, never a
//! literal `click(x, y)`.

use quadpad_core::{QuadpadApp, TAB_GROUP_ID};
use quadraui::gtk::testing::GtkDriver;
use quadraui::primitive::painted_sub_center;
use quadraui::primitives::tab_bar::TabBarSubPart;
use quadraui::testing::{Anchor, ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{AppLogic, Key, Modifiers, NamedKey, TabGroupSubPart, UiEvent, WidgetId};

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

/// Center of tab `idx` in pane 0's own strip — every test in this file
/// has exactly one pane. `TabGroup` paints every pane's strip through a
/// direct (non-widget-contract) `Primitive::paint` call on that pane's
/// own `TabBar`, so the painted-layout record keys this by the
/// *group's* id plus a [`TabGroupSubPart::Strip`] sub-target rather
/// than a separate id of the strip's own — see
/// [`quadraui::TabGroup::sub_regions`]'s doc. Needed at all because
/// every tab here is labelled `"Untitled"`, so two tabs are
/// indistinguishable by text alone and
/// [`ConformanceDriver::click_text`] can't target one specifically.
trait TabCenter {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)>;
}

impl<A: AppLogic> TabCenter for TuiDriver<A> {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)> {
        painted_sub_center(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Strip(0, TabBarSubPart::Tab(idx)).sub_target(),
        )
    }
}

impl<A: AppLogic> TabCenter for GtkDriver<A> {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)> {
        painted_sub_center(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Strip(0, TabBarSubPart::Tab(idx)).sub_target(),
        )
    }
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

/// Editing the document after a match is found, but before Replace
/// fires, shifts that match's real position without ever re-running a
/// search. Replace must notice the cached `[start, end)` no longer
/// covers the query it was found for and do nothing, rather than
/// deleting/inserting over whatever text happens to sit there now. The
/// overlay stays open (and painted on top of the editor) for the whole
/// scenario, so the final check closes it first — same as every other
/// test here — before reading the document's own text back off the
/// screen.
fn replace_current_after_editing_the_document_does_not_corrupt_text<D: ConformanceDriver>(
    d: &mut D,
) -> (bool, bool) {
    d.type_text("foo bar");
    ctrl_h(d);
    d.type_text("bar");
    ConformanceDriver::press_named(d, NamedKey::Tab);
    d.type_text("qux");
    // Click back into the editor's own text — not the overlay, which
    // stays open and keeps pointing at "bar" at column 4 — and type
    // before the match, shifting it to column 6 without the overlay
    // ever finding out. `LeftEdge` lands the caret at "foo"'s own
    // column 0, so the insert lands before every character of it.
    d.click_text_at("foo", Anchor::LeftEdge);
    d.type_text("xx");
    // "R1" (`FindReplacePanel::replace_one_glyph`) reports
    // `FindReplaceEvent::ReplaceCurrent` the same way Enter in the
    // replace field does, without needing focus moved back onto it.
    d.click_text("R1");
    ConformanceDriver::press_named(d, NamedKey::Escape);
    let intact = d.screen_has("xxfoo bar");
    let no_replacement_leaked_in = !d.screen_has("qux");
    (intact, no_replacement_leaked_in)
}

#[test]
#[ignore = "blocked on quadraui exposing a public EditorInput constructor for \
            pointer events (Place/SelectWord/Scroll) for a non-View host — \
            see the BLOCKED_ON_UPSTREAM request filed against JDonaghy/quadraui. \
            TabGroup pane bodies can't yet feed a click into EditorWidget, so \
            d.click_text_at(\"foo\", ...) below no longer moves the cursor."]
fn replace_current_after_editing_the_document_does_not_corrupt_text_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (intact, no_qux) =
        replace_current_after_editing_the_document_does_not_corrupt_text(&mut tui);
    assert!(
        intact,
        "TUI: Replace must not touch text at the match's old, now-stale position"
    );
    assert!(no_qux, "TUI: a stale match must not get replaced at all");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (intact, no_qux) =
        replace_current_after_editing_the_document_does_not_corrupt_text(&mut gtk);
    assert!(
        intact,
        "GTK: Replace must not touch text at the match's old, now-stale position"
    );
    assert!(no_qux, "GTK: a stale match must not get replaced at all");
}

/// Searching on one tab, switching to another by clicking the tab strip
/// (the overlay stays open through it), then Replace All must not apply
/// the first tab's match positions to the second tab's document. Both
/// tabs' text is the same length on purpose, so a buggy Replace All
/// applying the wrong tab's ranges still lands in bounds and corrupts
/// real text instead of erroring out. Escaping at the end to close the
/// overlay before the final check is the same pattern every other test
/// here uses before reading document text back off the screen.
fn replace_all_after_switching_tabs_leaves_the_other_tab_alone<
    D: ConformanceDriver + DriverInput + TabCenter,
>(
    d: &mut D,
) -> (bool, bool) {
    d.type_text("foo bar foo");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("hello world");
    let (x, y) = d.nth_tab_center(0).expect("the first tab is painted");
    d.click(x, y);
    ctrl_h(d);
    d.type_text("foo");
    ConformanceDriver::press_named(d, NamedKey::Tab);
    d.type_text("qux");
    // Switches to the second tab without ever closing the overlay or
    // re-running the search — `FindState::matches` still holds the
    // first tab's own two "foo" matches.
    let (x, y) = d.nth_tab_center(1).expect("the second tab is painted");
    d.click(x, y);
    d.click_text("R*");
    ConformanceDriver::press_named(d, NamedKey::Escape);
    (d.screen_has("hello world"), !d.screen_has("qux"))
}

#[test]
fn replace_all_after_switching_tabs_leaves_the_other_tab_alone_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (intact, no_qux) = replace_all_after_switching_tabs_leaves_the_other_tab_alone(&mut tui);
    assert!(
        intact,
        "TUI: Replace All on the wrong tab's matches must not corrupt this tab's own text"
    );
    assert!(
        no_qux,
        "TUI: the other tab's query-less document must not get replaced at all"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (intact, no_qux) = replace_all_after_switching_tabs_leaves_the_other_tab_alone(&mut gtk);
    assert!(
        intact,
        "GTK: Replace All on the wrong tab's matches must not corrupt this tab's own text"
    );
    assert!(
        no_qux,
        "GTK: the other tab's query-less document must not get replaced at all"
    );
}

/// Searching moves the cursor onto the match (the status bar's
/// `Ln N, Col M` lands on the match's end); Shift+F3 steps backwards
/// and wraps from the first match to the last; F3 still steps with the
/// overlay closed, without reopening it.
fn find_moves_cursor_and_steps_both_ways<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> [bool; 6] {
    d.type_text("foo bar foo baz foo");
    ctrl_f(d);
    d.type_text("foo");
    let on_first = d.screen_has("1 of 3") && d.screen_has("Col 4 ");
    f3(d, false);
    let back_wrapped = d.screen_has("3 of 3") && d.screen_has("Col 20 ");
    f3(d, false);
    let back_again = d.screen_has("2 of 3") && d.screen_has("Col 12 ");
    ConformanceDriver::press_named(d, NamedKey::Escape);
    let closed = !d.screen_has("of 3");
    f3(d, true);
    let closed_step = d.screen_has("Col 20 ");
    let still_closed = !d.screen_has("of 3");
    [
        on_first,
        back_wrapped,
        back_again,
        closed,
        closed_step,
        still_closed,
    ]
}

fn check_find_moves_cursor_and_steps_both_ways(backend: &str, r: [bool; 6]) {
    let [
        on_first,
        back_wrapped,
        back_again,
        closed,
        closed_step,
        still_closed,
    ] = r;
    assert!(
        on_first,
        "{backend}: search should land on the first match and move the cursor to Col 4"
    );
    assert!(
        back_wrapped,
        "{backend}: Shift+F3 from the first match should wrap to the last (Col 20)"
    );
    assert!(
        back_again,
        "{backend}: Shift+F3 should step back to the middle match (Col 12)"
    );
    assert!(closed, "{backend}: Escape should close the find overlay");
    assert!(
        closed_step,
        "{backend}: F3 with the overlay closed should still advance to the next match (Col 20)"
    );
    assert!(
        still_closed,
        "{backend}: F3 with a previous query should not reopen the overlay"
    );
}

#[test]
fn find_moves_cursor_and_steps_both_ways_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    check_find_moves_cursor_and_steps_both_ways(
        "TUI",
        find_moves_cursor_and_steps_both_ways(&mut tui),
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    check_find_moves_cursor_and_steps_both_ways(
        "GTK",
        find_moves_cursor_and_steps_both_ways(&mut gtk),
    );
}

/// A query with no match in the document says so, and F3 on it leaves
/// the cursor where it was.
fn no_match_says_no_results<D: ConformanceDriver + DriverInput>(d: &mut D) -> (bool, bool) {
    d.type_text("foo bar");
    ctrl_f(d);
    d.type_text("zzz");
    let no_results = d.screen_has("No results");
    f3(d, true);
    let cursor_unmoved = d.screen_has("No results") && d.screen_has("Col 8 ");
    (no_results, cursor_unmoved)
}

#[test]
fn no_match_says_no_results_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (no_results, unmoved) = no_match_says_no_results(&mut tui);
    assert!(
        no_results,
        "TUI: a query with no match should show 'No results'"
    );
    assert!(
        unmoved,
        "TUI: F3 with no match should leave the cursor alone"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (no_results, unmoved) = no_match_says_no_results(&mut gtk);
    assert!(
        no_results,
        "GTK: a query with no match should show 'No results'"
    );
    assert!(
        unmoved,
        "GTK: F3 with no match should leave the cursor alone"
    );
}

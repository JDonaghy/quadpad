//! Black-box tab-strip test: drives [`QuadpadApp`] through both headless
//! conformance drivers and asserts on what each renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), except the "click a specific tab"
//! scenario: `ConformanceDriver::click_text` locates the first painted
//! run matching a label, and every tab here is labelled `"Untitled"` (new
//! scratchpads are unnamed), so two tabs are indistinguishable by text
//! alone. [`TabCenter`] is a small local adapter over each driver's own
//! `tab_center` (already exported for exactly this on both `TuiDriver`
//! and `GtkDriver` — see `quadraui::compose::workspace`'s module doc) so
//! that one scenario can still run generically over both backends
//! instead of being duplicated per backend.

use quadpad_core::{QuadpadApp, TAB_GROUP_ID};
use quadraui::gtk::testing::GtkDriver;
use quadraui::primitive::painted_sub_center;
use quadraui::primitives::tab_bar::TabBarSubPart;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{AppLogic, Key, Modifiers, NamedKey, TabGroupSubPart, UiEvent, WidgetId};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Center of tab `idx` in pane 0's own strip — every test in this file
/// has exactly one pane. `TabGroup` paints every pane's strip through a
/// direct (non-widget-contract) `Primitive::paint` call on that pane's
/// own [`quadraui::TabBar`], so unlike a bare `TabBar`'s own widget-
/// contract registration, the painted-layout record keys this by the
/// *group's* id plus a [`TabGroupSubPart::Strip`] sub-target, not a
/// separate id of the strip's own — see [`quadraui::TabGroup::sub_regions`]'s
/// doc. Needed at all because every tab here shares the "Untitled"
/// label, so [`quadraui::testing::ConformanceDriver::click_text`] can't
/// target one specifically.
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

/// Ctrl+Tab / Ctrl+Shift+Tab — no modifier-carrying `Tab` helper exists
/// on [`ConformanceDriver`] itself (only `ctrl_char`/`press_named`), so
/// this goes through [`DriverInput::dispatch`] directly, which every
/// conformance driver also implements.
fn ctrl_tab<D: DriverInput>(d: &mut D, shift: bool) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers {
            ctrl: true,
            shift,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// Ctrl+N opens a new unnamed scratchpad and switches to it: typing into
/// it leaves only that text in the editor area, and the strip now shows
/// two tabs.
fn ctrl_n_opens_a_second_empty_tab<D: ConformanceDriver>(d: &mut D) -> (bool, bool, usize) {
    d.type_text("one");
    d.ctrl_char('n');
    d.type_text("two");
    (
        d.screen_has("two"),
        d.screen_has("one"),
        d.inventory().count("Untitled"),
    )
}

#[test]
fn ctrl_n_then_typing_shows_two_tabs_with_only_the_new_tabs_text() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (has_two, has_one, tabs) = ctrl_n_opens_a_second_empty_tab(&mut tui);
    assert!(has_two, "TUI: the new tab's own typing should be visible");
    assert!(
        !has_one,
        "TUI: the first tab's text should not show while the second is active"
    );
    assert_eq!(tabs, 2, "TUI: two tabs should be visible");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (has_two, has_one, tabs) = ctrl_n_opens_a_second_empty_tab(&mut gtk);
    assert!(has_two, "GTK: the new tab's own typing should be visible");
    assert!(
        !has_one,
        "GTK: the first tab's text should not show while the second is active"
    );
    assert_eq!(tabs, 2, "GTK: two tabs should be visible");
}

/// Clicking the first tab shows its own text again: each tab keeps its
/// own text independently of whichever tab is active. The click also
/// moves quadraui's own keyboard focus onto the tab strip (`TabBar`'s
/// `handle` requests it), so this types right after the click too —
/// confirming `QuadpadApp::handle` hands focus back to the editor rather
/// than leaving the next keystroke stranded on the tab strip.
fn clicking_the_first_tab_restores_its_text<D: ConformanceDriver + DriverInput + TabCenter>(
    d: &mut D,
) -> (bool, bool, bool) {
    d.type_text("one");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("two");
    let (x, y) = d.nth_tab_center(0).expect("the first tab is painted");
    d.click(x, y);
    let (has_one, has_two) = (d.screen_has("one"), d.screen_has("two"));
    d.type_text("X");
    (has_one, has_two, d.screen_has("oneX"))
}

#[test]
fn clicking_the_first_tab_shows_its_original_text() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (has_one, has_two, typed_after_click) = clicking_the_first_tab_restores_its_text(&mut tui);
    assert!(has_one, "TUI: the first tab's own text should be back");
    assert!(!has_two, "TUI: the second tab's text should not show");
    assert!(
        typed_after_click,
        "TUI: typing right after a tab click should still reach the editor"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (has_one, has_two, typed_after_click) = clicking_the_first_tab_restores_its_text(&mut gtk);
    assert!(has_one, "GTK: the first tab's own text should be back");
    assert!(!has_two, "GTK: the second tab's text should not show");
    assert!(
        typed_after_click,
        "GTK: typing right after a tab click should still reach the editor"
    );
}

/// Ctrl+W closes an unmodified tab outright, with no prompt — a modified
/// tab's Ctrl+W instead shows a save prompt (`tests/close_prompt.rs`,
/// `TuiDriver`-only: a native message dialog has no scripted surface on
/// `GtkDriver` — see that test module's own doc).
fn ctrl_w_closes_a_clean_tab<D: ConformanceDriver>(d: &mut D) -> usize {
    d.ctrl_char('n');
    d.ctrl_char('w');
    d.inventory().count("Untitled")
}

#[test]
fn ctrl_w_closes_an_unmodified_tab_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert_eq!(
        ctrl_w_closes_a_clean_tab(&mut tui),
        1,
        "TUI: an unmodified tab should close"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert_eq!(
        ctrl_w_closes_a_clean_tab(&mut gtk),
        1,
        "GTK: an unmodified tab should close"
    );
}

/// The modified marker (`●`) appears after an edit and disappears once
/// undo returns the buffer to its opening state.
fn modified_marker_tracks_undo_history<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    d.type_text("a");
    let dirty_after_edit = d.screen_has("●");
    d.ctrl_char('z');
    let dirty_after_undo = d.screen_has("●");
    (dirty_after_edit, dirty_after_undo)
}

#[test]
fn modified_marker_appears_after_an_edit_and_disappears_after_undo() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (after_edit, after_undo) = modified_marker_tracks_undo_history(&mut tui);
    assert!(after_edit, "TUI: the modified marker should appear");
    assert!(
        !after_undo,
        "TUI: the modified marker should disappear once undone back to the start"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (after_edit, after_undo) = modified_marker_tracks_undo_history(&mut gtk);
    assert!(after_edit, "GTK: the modified marker should appear");
    assert!(
        !after_undo,
        "GTK: the modified marker should disappear once undone back to the start"
    );
}

/// Ctrl+Tab cycles the active tab even though the editor holds keyboard
/// focus. `ConformanceDriver` has no modifier-carrying `Tab` press
/// helper, so [`ctrl_tab`] goes through [`DriverInput::dispatch`]
/// directly — which both drivers implement, so this still runs
/// generically over both.
fn ctrl_tab_cycles_the_active_tab<D: ConformanceDriver + DriverInput>(d: &mut D) -> (bool, bool) {
    d.type_text("one");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("two");
    assert!(d.screen_has("two"));

    ctrl_tab(d, false);
    let back_to_tab_0 = d.screen_has("one") && !d.screen_has("two");

    ctrl_tab(d, true);
    let back_to_tab_1 = d.screen_has("two");

    (back_to_tab_0, back_to_tab_1)
}

#[test]
fn ctrl_tab_cycles_the_active_tab_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (back_to_tab_0, back_to_tab_1) = ctrl_tab_cycles_the_active_tab(&mut tui);
    assert!(back_to_tab_0, "TUI: Ctrl+Tab should cycle back to tab 0");
    assert!(
        back_to_tab_1,
        "TUI: Ctrl+Shift+Tab should cycle back to tab 1"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (back_to_tab_0, back_to_tab_1) = ctrl_tab_cycles_the_active_tab(&mut gtk);
    assert!(back_to_tab_0, "GTK: Ctrl+Tab should cycle back to tab 0");
    assert!(
        back_to_tab_1,
        "GTK: Ctrl+Shift+Tab should cycle back to tab 1"
    );
}

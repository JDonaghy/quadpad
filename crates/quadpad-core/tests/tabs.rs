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

use quadpad_core::{QuadpadApp, TAB_BAR_ID};
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{AppLogic, Key, Modifiers, NamedKey, UiEvent, WidgetId};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Center of tab `idx` in the strip addressed by [`TAB_BAR_ID`], for a
/// click that cannot be targeted by its (shared, "Untitled") label.
trait TabCenter {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)>;
}

impl<A: AppLogic> TabCenter for TuiDriver<A> {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)> {
        self.tab_center(&WidgetId::new(TAB_BAR_ID), idx)
    }
}

impl<A: AppLogic> TabCenter for GtkDriver<A> {
    fn nth_tab_center(&self, idx: usize) -> Option<(f32, f32)> {
        self.tab_center(&WidgetId::new(TAB_BAR_ID), idx)
    }
}

/// Ctrl+N — no modifier-carrying helper for it exists on
/// [`ConformanceDriver`] itself (only `ctrl_char`/`press_named`), so this
/// goes through [`DriverInput::dispatch`] directly, which every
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
/// own text independently of whichever tab is active.
fn clicking_the_first_tab_restores_its_text<D: ConformanceDriver + DriverInput + TabCenter>(
    d: &mut D,
) -> (bool, bool) {
    d.type_text("one");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("two");
    let (x, y) = d.nth_tab_center(0).expect("the first tab is painted");
    d.click(x, y);
    (d.screen_has("one"), d.screen_has("two"))
}

#[test]
fn clicking_the_first_tab_shows_its_original_text() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (has_one, has_two) = clicking_the_first_tab_restores_its_text(&mut tui);
    assert!(has_one, "TUI: the first tab's own text should be back");
    assert!(!has_two, "TUI: the second tab's text should not show");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (has_one, has_two) = clicking_the_first_tab_restores_its_text(&mut gtk);
    assert!(has_one, "GTK: the first tab's own text should be back");
    assert!(!has_two, "GTK: the second tab's text should not show");
}

/// Ctrl+W closes an unmodified tab, and refuses when the active tab has
/// unsaved edits — no text is discarded silently until a save prompt
/// exists.
fn ctrl_w_closes_clean_but_not_dirty<D: ConformanceDriver>(d: &mut D) -> (usize, usize) {
    d.ctrl_char('n');
    d.ctrl_char('w');
    let after_clean_close = d.inventory().count("Untitled");
    d.ctrl_char('n');
    d.type_text("x");
    d.ctrl_char('w');
    let after_dirty_close_attempt = d.inventory().count("Untitled");
    (after_clean_close, after_dirty_close_attempt)
}

#[test]
fn ctrl_w_closes_an_unmodified_tab_but_not_a_modified_one() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (clean, dirty) = ctrl_w_closes_clean_but_not_dirty(&mut tui);
    assert_eq!(clean, 1, "TUI: an unmodified tab should close");
    assert_eq!(dirty, 2, "TUI: a modified tab should stay open");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (clean, dirty) = ctrl_w_closes_clean_but_not_dirty(&mut gtk);
    assert_eq!(clean, 1, "GTK: an unmodified tab should close");
    assert_eq!(dirty, 2, "GTK: a modified tab should stay open");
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
/// focus — TUI-only: `ConformanceDriver` has no modifier-carrying `Tab`
/// press helper, so this goes through `TuiDriver`'s own `DriverInput`
/// directly rather than being written generically.
#[test]
fn ctrl_tab_cycles_the_active_tab_on_tui() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("one");
    tui.ctrl_char('n');
    tui.type_text("two");
    assert!(tui.screen_has("two"));

    ctrl_tab(&mut tui, false);
    assert!(tui.screen_has("one"), "Ctrl+Tab should cycle back to tab 0");
    assert!(!tui.screen_has("two"));

    ctrl_tab(&mut tui, true);
    assert!(
        tui.screen_has("two"),
        "Ctrl+Shift+Tab should cycle back to tab 1"
    );
}

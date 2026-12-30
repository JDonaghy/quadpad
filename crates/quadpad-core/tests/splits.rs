//! Black-box split-editor-group test: drives [`QuadpadApp`] through both
//! headless conformance drivers and asserts on what each renders.
//!
//! Written once, generic over [`quadraui::testing::ConformanceDriver`]
//! (CLAUDE.md's testing rule) for every scenario but one:
//! `closing_a_panes_last_tab_removes_the_pane` answers a save prompt
//! through [`quadraui::tui::testing::TuiDriver::queue_dialog_events`],
//! which only exists on `TuiDriver` — `GtkDriver` shows a real
//! `gtk4::AlertDialog` there with no scripted surface, the same reason
//! `tests/close_prompt.rs` is `TuiDriver`-only (see that file's own doc).
//! That one scenario stays `TuiDriver`-only too, per CLAUDE.md's
//! exemption for behaviour that genuinely cannot run on GTK yet.
//!
//! `TabGroup` paints every pane's tab strip and its own drag/drop
//! overlay through direct `Primitive` calls rather than through
//! [`quadraui::DrawsPrimitives::draw_dyn`]'s own widget-contract
//! registration (see `tests/tabs.rs`'s doc for why), so a dragged tab's
//! start point, and a pane's own body/edge geometry a drop needs to
//! target, are only resolvable through
//! [`quadraui::primitive::with_painted_widgets`]'s lower-level
//! `painted_sub_rect`/`painted_sub_center` against
//! [`quadraui::TabGroupSubPart`]. Unlike `quadraui::compute_drop_zone`'s
//! pixel-unit edge-zone math, which would need redoing for GTK's pixel
//! units, the helpers below (`tab_center`, `pane_body`,
//! `right_edge_of`, …) read those same sub-part rects back in whatever
//! unit the driver that last painted uses, so one body runs unmodified
//! against both.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use quadpad_core::{QuadpadApp, TAB_GROUP_ID};
use quadraui::gtk::testing::GtkDriver;
use quadraui::primitive::with_painted_widgets;
use quadraui::primitives::tab_bar::TabBarSubPart;
use quadraui::testing::{Anchor, ConformanceDriver, DriverInput, LogicalViewport};
use quadraui::tui::testing::TuiDriver;
use quadraui::{
    AppLogic, Key, Modifiers, MouseButton, NamedKey, Point, Rect, ScrollDelta, TabGroupSubPart,
    UiEvent, WidgetId,
};

const VIEWPORT: LogicalViewport = LogicalViewport::new(80, 20);
const COLS: u16 = 80;
const ROWS: u16 = 20;
const GTK_WIDTH: i32 = 640;
const GTK_HEIGHT: i32 = 320;

/// Center of tab `idx` in pane `pane_idx`'s own strip — see this file's
/// own doc and `tests/tabs.rs`'s identical helper. A free function, not
/// a driver method: the painted-layout record it reads is thread-local,
/// populated by whichever driver painted last, so this needs no type
/// parameter of its own to run generically.
fn tab_center(pane_idx: usize, idx: usize) -> Option<(f32, f32)> {
    with_painted_widgets(|p| {
        p.painted_sub_center(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Strip(pane_idx, TabBarSubPart::Tab(idx)).sub_target(),
        )
    })
}

/// Center of tab `idx`'s own close button in pane `pane_idx`'s strip.
fn tab_close_center(pane_idx: usize, idx: usize) -> Option<(f32, f32)> {
    with_painted_widgets(|p| {
        p.painted_sub_center(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Strip(pane_idx, TabBarSubPart::TabClose(idx)).sub_target(),
        )
    })
}

/// Pane `idx`'s own content body — excludes its tab strip, so this is
/// exactly `quadraui::compute_drop_zone`'s edge-band geometry.
fn pane_body(idx: usize) -> Option<Rect> {
    with_painted_widgets(|p| {
        p.painted_sub_rect(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Pane(idx).sub_target(),
        )
    })
}

/// Pane divider `idx`'s own rect.
fn divider_rect(idx: usize) -> Option<Rect> {
    with_painted_widgets(|p| {
        p.painted_sub_rect(
            &WidgetId::new(TAB_GROUP_ID),
            TabGroupSubPart::Divider(idx).sub_target(),
        )
    })
}

/// A point inside pane `idx`'s right-edge drop band —
/// `quadraui::compute_drop_zone`'s `edge_zone_size` reserves 20% of a
/// dimension (floored at 3, capped at half), so a point 1 unit in from
/// the right edge is inside that band for any pane this wide, in either
/// driver's own unit (TUI cells or GTK pixels).
fn right_edge_of(idx: usize) -> (f32, f32) {
    let body = pane_body(idx).expect("the pane is painted");
    (body.x + body.width - 1.0, body.y + body.height / 2.0)
}

/// Center of pane `idx`'s own body — away from any edge band, so a drop
/// there merges into the pane rather than splitting it further.
fn center_of(idx: usize) -> (f32, f32) {
    let body = pane_body(idx).expect("the pane is painted");
    (body.x + body.width / 2.0, body.y + body.height / 2.0)
}

/// The first painted point containing `needle`, in whichever driver
/// painted last — `TuiDriver::find`/`GtkDriver::find` are both inherent
/// (not a shared trait method, since their underlying scans differ: TUI
/// scans rendered cells character by character, GTK matches whole
/// painted glyph runs), so this is a small local adapter over each, the
/// same shape `tests/tabs.rs`'s `TabCenter` uses for the same reason.
trait FindPoint {
    fn find_point(&self, needle: &str) -> Option<(f32, f32)>;
}

impl<A: AppLogic> FindPoint for TuiDriver<A> {
    fn find_point(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

impl<A: AppLogic> FindPoint for GtkDriver<A> {
    fn find_point(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

/// A left double-click at `(x, y)` — [`quadraui::UiEvent::DoubleClick`]
/// dispatched directly, since neither driver's `ConformanceDriver`
/// surface has a raw-coordinate double-click of its own (`TuiDriver`
/// keeps one inherently, for exactly this, but `GtkDriver` relies on
/// real click timing in production and has no equivalent test helper).
fn double_click_at<D: DriverInput>(d: &mut D, x: f32, y: f32) {
    d.dispatch(UiEvent::DoubleClick {
        widget: None,
        button: MouseButton::Left,
        position: Point::new(x, y),
    });
}

/// One scroll-wheel notch at `(x, y)`, `lines` deep — negative scrolls
/// toward the top of the buffer, positive toward its end (matching
/// `quadraui::EditorEvent::Wheel`'s own `dy` convention, which this
/// passes straight through as `ScrollDelta::y`).
fn scroll_at(d: &mut impl DriverInput, x: f32, y: f32, dy: f32) {
    d.dispatch(UiEvent::Scroll {
        widget: None,
        delta: ScrollDelta::new(0.0, dy),
        position: Point::new(x, y),
    });
}

/// Splits pane 0 into two panes by dragging tab 0 ("left", not the
/// active tab) onto pane 0's own right edge, leaving "right" (the tab
/// that was active) behind in pane 0 and "left" in the new pane 1 —
/// every pointer/restart scenario below starts from this same split.
fn split_left_and_right<D: ConformanceDriver + DriverInput>(d: &mut D) {
    d.type_text("left");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("right");
    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    d.drag(tab0_x, tab0_y, edge_x, edge_y);
}

fn dropping_a_tab_on_a_panes_right_edge_splits_it_into_two_panes<
    D: ConformanceDriver + DriverInput,
>(
    d: &mut D,
) -> (bool, bool, bool) {
    d.type_text("left");
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("right");

    // Before the split: one pane, so only the active tab's own text
    // ("right") shows.
    let before = d.screen_has("right") && !d.screen_has("left");

    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    d.drag(tab0_x, tab0_y, edge_x, edge_y);

    // After the split: two panes side by side, each showing its own
    // tab's text at once.
    let after = d.screen_has("left") && d.screen_has("right");
    (before, after, pane_body(1).is_some())
}

#[test]
fn dropping_a_tab_on_a_panes_right_edge_splits_it_into_two_panes_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (before, after, has_pane1) =
        dropping_a_tab_on_a_panes_right_edge_splits_it_into_two_panes(&mut tui);
    assert!(
        before,
        "TUI: only the active tab's text should show before the split"
    );
    assert!(
        after,
        "TUI: both panes' own tabs should be visible side by side after the split"
    );
    assert!(has_pane1, "TUI: a second pane should now exist");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (before, after, has_pane1) =
        dropping_a_tab_on_a_panes_right_edge_splits_it_into_two_panes(&mut gtk);
    assert!(
        before,
        "GTK: only the active tab's text should show before the split"
    );
    assert!(
        after,
        "GTK: both panes' own tabs should be visible side by side after the split"
    );
    assert!(has_pane1, "GTK: a second pane should now exist");
}

fn dragging_a_tab_onto_another_panes_body_moves_it_there<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> (bool, bool, bool) {
    split_left_and_right(d);
    assert!(pane_body(1).is_some(), "the split created a second pane");

    // A third tab, opened in (now-active) pane 1 alongside "left".
    ConformanceDriver::ctrl_char(d, 'n');
    d.type_text("third");
    assert!(
        tab_center(1, 1).is_some(),
        "pane 1 should now hold two tabs"
    );

    // Drag that third tab onto pane 0's body (its center, away from any
    // edge band) — a merge, not a further split.
    let (third_x, third_y) = tab_center(1, 1).expect("the third tab is painted in pane 1");
    let (center_x, center_y) = center_of(0);
    d.drag(third_x, third_y, center_x, center_y);

    (
        tab_center(0, 1).is_some(),
        tab_center(1, 1).is_none(),
        pane_body(1).is_some(),
    )
}

#[test]
fn dragging_a_tab_onto_another_panes_body_moves_it_there_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (moved_in, gone_from_source, pane1_survives) =
        dragging_a_tab_onto_another_panes_body_moves_it_there(&mut tui);
    assert!(
        moved_in,
        "TUI: pane 0 should now hold the moved tab as its second tab"
    );
    assert!(
        gone_from_source,
        "TUI: pane 1 should be back down to its one original tab"
    );
    assert!(pane1_survives, "TUI: pane 1 itself should still exist");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (moved_in, gone_from_source, pane1_survives) =
        dragging_a_tab_onto_another_panes_body_moves_it_there(&mut gtk);
    assert!(
        moved_in,
        "GTK: pane 0 should now hold the moved tab as its second tab"
    );
    assert!(
        gone_from_source,
        "GTK: pane 1 should be back down to its one original tab"
    );
    assert!(pane1_survives, "GTK: pane 1 itself should still exist");
}

#[test]
fn closing_a_panes_last_tab_removes_the_pane() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    split_left_and_right(&mut tui);
    assert!(pane_body(1).is_some(), "the split created a second pane");
    // The drag moved "left" into the new pane 1, leaving "right" (the
    // tab that was active) in pane 0 — both still modified from typing
    // into them, so closing either's last tab goes through the same
    // save prompt `tests/close_prompt.rs` drives; one `Right` + `Enter`
    // answers it with Don't Save.
    assert!(tui.screen_has("left") && tui.screen_has("right"));

    let (close_x, close_y) = tab_close_center(1, 0).expect("pane 1's only tab has a close button");
    tui.queue_dialog_events(vec![
        UiEvent::KeyPressed {
            key: Key::Named(NamedKey::Right),
            modifiers: Modifiers::default(),
            repeat: false,
        },
        UiEvent::KeyPressed {
            key: Key::Named(NamedKey::Enter),
            modifiers: Modifiers::default(),
            repeat: false,
        },
    ]);
    tui.click(close_x, close_y);

    assert!(
        pane_body(1).is_none(),
        "the emptied pane should be gone, collapsing back to one pane:\n{}",
        tui.screen()
    );
    assert!(
        tui.screen_has("right"),
        "the surviving pane's own tab should still show its text"
    );
}

fn a_split_survives_a_restart_with_no_other_edit<
    D: ConformanceDriver<App = QuadpadApp> + DriverInput,
>(
    dir: &Path,
) -> (bool, bool, bool) {
    {
        let mut d = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
        split_left_and_right(&mut d);
        assert!(pane_body(1).is_some(), "the split created a second pane");
        // No further edit after the split — only the drag-driven
        // `PaneLayout` mutation itself should still be enough to move
        // the debounce deadline and get flushed on drop below.
    } // dropped here: closing never discards, so this alone must save.

    let restored = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
    (
        pane_body(1).is_some(),
        restored.screen_has("left"),
        restored.screen_has("right"),
    )
}

#[test]
fn a_split_survives_a_restart_with_no_other_edit_on_both_drivers() {
    let dir = tempfile::tempdir().expect("temp data dir");
    let (has_pane1, has_left, has_right) =
        a_split_survives_a_restart_with_no_other_edit::<TuiDriver<QuadpadApp>>(dir.path());
    assert!(
        has_pane1,
        "TUI: the split should still be there after a restart with no other edit"
    );
    assert!(has_left && has_right, "TUI: both tabs' text should survive");

    let dir = tempfile::tempdir().expect("temp data dir");
    let (has_pane1, has_left, has_right) =
        a_split_survives_a_restart_with_no_other_edit::<GtkDriver<QuadpadApp>>(dir.path());
    assert!(
        has_pane1,
        "GTK: the split should still be there after a restart with no other edit"
    );
    assert!(has_left && has_right, "GTK: both tabs' text should survive");
}

fn a_divider_drag_survives_a_restart_with_no_other_edit<
    D: ConformanceDriver<App = QuadpadApp> + DriverInput,
>(
    dir: &Path,
) -> (f32, f32) {
    let first_pane0_width;
    {
        let mut d = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
        split_left_and_right(&mut d);
        assert!(pane_body(1).is_some(), "the split created a second pane");
    } // flushes: text edits + the split both mark the debounce dirty.

    {
        let _d = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
        first_pane0_width = pane_body(0).expect("pane 0 restored").width;
    }

    {
        let mut d = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
        let divider = divider_rect(0).expect("the restored layout still has its one divider");
        let (dx, dy) = (
            divider.x + divider.width / 2.0,
            divider.y + divider.height / 2.0,
        );
        // Drag it noticeably rightward — no further text edit, tab
        // open/close or anything else that would mark the debounce dirty
        // on its own.
        d.drag(dx, dy, dx + 20.0, dy);
    } // dropped with only the divider ratio changed.

    let _restored = D::new_fixture(QuadpadApp::with_persistence(dir), VIEWPORT);
    let second_pane0_width = pane_body(0).expect("pane 0 restored again").width;
    (first_pane0_width, second_pane0_width)
}

#[test]
fn a_divider_drag_survives_a_restart_with_no_other_edit_on_both_drivers() {
    let dir = tempfile::tempdir().expect("temp data dir");
    let (first, second) =
        a_divider_drag_survives_a_restart_with_no_other_edit::<TuiDriver<QuadpadApp>>(dir.path());
    assert_ne!(
        first, second,
        "TUI: the divider drag should have persisted across the restart with no other edit"
    );

    let dir = tempfile::tempdir().expect("temp data dir");
    let (first, second) =
        a_divider_drag_survives_a_restart_with_no_other_edit::<GtkDriver<QuadpadApp>>(dir.path());
    assert_ne!(
        first, second,
        "GTK: the divider drag should have persisted across the restart with no other edit"
    );
}

/// Pane 1 (holding "left") is focused right after
/// [`split_left_and_right`]'s drag; pane 0 (holding "right") is not.
/// Clicking pane 0's own body must both focus it and place the cursor
/// at the clicked position — not just the first ("focus only") half of
/// that, which is all a pane body click did before quadraui exposed a
/// public `EditorInput` pointer constructor. `LeftEdge` lands the click
/// right before "right"'s own first character, so a correct placement
/// makes the very next keystroke land right before it too.
fn clicking_an_unfocused_panes_body_focuses_it_and_places_the_cursor<
    D: ConformanceDriver + DriverInput,
>(
    d: &mut D,
) -> (bool, bool) {
    split_left_and_right(d);
    assert!(pane_body(1).is_some(), "the split created a second pane");

    d.click_text_at("right", Anchor::LeftEdge);
    d.type_text("Z");

    (d.screen_has("Zright"), !d.screen_has("leftZ"))
}

#[test]
fn clicking_an_unfocused_panes_body_focuses_it_and_places_the_cursor_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (placed_at_click, not_in_other_pane) =
        clicking_an_unfocused_panes_body_focuses_it_and_places_the_cursor(&mut tui);
    assert!(
        placed_at_click,
        "TUI: the click should both focus pane 0 and place the cursor right where it landed"
    );
    assert!(
        not_in_other_pane,
        "TUI: the keystroke after the click should not reach the other (now unfocused) pane"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (placed_at_click, not_in_other_pane) =
        clicking_an_unfocused_panes_body_focuses_it_and_places_the_cursor(&mut gtk);
    assert!(
        placed_at_click,
        "GTK: the click should both focus pane 0 and place the cursor right where it landed"
    );
    assert!(
        not_in_other_pane,
        "GTK: the keystroke after the click should not reach the other (now unfocused) pane"
    );
}

/// A double-click on a pane body's own text selects the word under it —
/// typing right after replaces the whole word, not just inserts beside
/// it. Pane 1 (holding "left", already focused by the split) is a
/// single word on its own line, so the entire painted run under
/// [`FindPoint::find_point`] *is* the word: its center always lands
/// inside it, in either driver's own unit.
fn double_click_in_a_pane_body_selects_the_word_under_it<
    D: ConformanceDriver + DriverInput + FindPoint,
>(
    d: &mut D,
) -> bool {
    split_left_and_right(d);
    assert!(pane_body(1).is_some(), "the split created a second pane");

    let (x, y) = d.find_point("left").expect("\"left\" is painted in pane 1");
    double_click_at(d, x, y);
    d.type_text("X");

    d.screen_has("X") && !d.screen_has("left")
}

#[test]
fn double_click_in_a_pane_body_selects_the_word_under_it_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    assert!(
        double_click_in_a_pane_body_selects_the_word_under_it(&mut tui),
        "TUI: the double-click should select \"left\" wholesale, so typing replaces it"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    assert!(
        double_click_in_a_pane_body_selects_the_word_under_it(&mut gtk),
        "GTK: the double-click should select \"left\" wholesale, so typing replaces it"
    );
}

/// Scrolling the wheel over one pane's body scrolls only that pane's own
/// view — never the other pane's, which this file's own
/// [`QuadpadApp::handle`] routing (keyed off the editor id the scroll
/// landed on) must resolve independently per pane. Each pane gets its
/// own 40-line buffer, longer than either driver's own small fixture
/// viewport can show at once, so only a wheel scroll reveals a pane's
/// own later lines.
fn scrolling_the_wheel_in_a_pane_body_scrolls_only_that_panes_view<
    D: ConformanceDriver + DriverInput,
>(
    d: &mut D,
) -> (bool, bool, bool) {
    let lines_for =
        |prefix: &str| -> Vec<String> { (0..40).map(|n| format!("{prefix}{n}")).collect() };

    let type_lines = |d: &mut D, lines: &[String]| {
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                ConformanceDriver::press_named(d, NamedKey::Enter);
            }
            d.type_text(line);
        }
    };

    // Ctrl+Home after each tab's own typing: typing 40 lines in a row
    // auto-follows the cursor down to the last one, so without this both
    // tabs would already be scrolled to their own bottom before the
    // first wheel event ever fires.
    let ctrl_home = |d: &mut D| {
        d.dispatch(UiEvent::KeyPressed {
            key: Key::Named(NamedKey::Home),
            modifiers: Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            repeat: false,
        });
    };

    let a_lines = lines_for("A");
    type_lines(d, &a_lines);
    ctrl_home(d);
    ConformanceDriver::ctrl_char(d, 'n');
    let b_lines = lines_for("B");
    type_lines(d, &b_lines);
    ctrl_home(d);

    // Splits pane 0 (tab "A…", not active) off tab 0 onto its own right
    // edge, leaving tab "B…" (active) in pane 0 and "A…" in pane 1 — the
    // same drag [`split_left_and_right`] runs, just against these two
    // multi-line tabs instead.
    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    d.drag(tab0_x, tab0_y, edge_x, edge_y);
    assert!(pane_body(1).is_some(), "the split created a second pane");

    let before_scroll = d.screen_has("B0") && d.screen_has("A0");

    // Scroll pane 0's own body well past its visible range — enough
    // notches (3 lines each, per `editor_input_for`) to clamp its
    // `scroll_top` to the buffer's own maximum regardless of how many
    // rows either driver's fixture viewport actually shows.
    let (px, py) = center_of(0);
    for _ in 0..40 {
        scroll_at(d, px, py, -1.0);
    }

    (
        before_scroll,
        !d.screen_has("B0") && d.screen_has("B39"),
        d.screen_has("A0"),
    )
}

#[test]
fn scrolling_the_wheel_in_a_pane_body_scrolls_only_that_panes_view_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (before, scrolled, other_pane_untouched) =
        scrolling_the_wheel_in_a_pane_body_scrolls_only_that_panes_view(&mut tui);
    assert!(
        before,
        "TUI: both panes' own top lines should show right after the split"
    );
    assert!(
        scrolled,
        "TUI: scrolling pane 0's body should move its own view down to its last line"
    );
    assert!(
        other_pane_untouched,
        "TUI: pane 1's own view should still be at its top line, untouched by pane 0's scroll"
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (before, scrolled, other_pane_untouched) =
        scrolling_the_wheel_in_a_pane_body_scrolls_only_that_panes_view(&mut gtk);
    assert!(
        before,
        "GTK: both panes' own top lines should show right after the split"
    );
    assert!(
        scrolled,
        "GTK: scrolling pane 0's body should move its own view down to its last line"
    );
    assert!(
        other_pane_untouched,
        "GTK: pane 1's own view should still be at its top line, untouched by pane 0's scroll"
    );
}

/// Ctrl+\ ("Split Editor") shows the active tab's own buffer a second
/// time in a new sibling pane, and an edit typed into *either* view
/// shows up in the other immediately — both widgets alias one
/// `quadraui_editor::Editor` session through
/// `EditorWidget::from_shared_session`. Checks `FrameInventory::count`
/// (not just `screen_has`) so a regression that only painted one pane's
/// body twice over, rather than genuinely two separate panes each
/// showing the shared text, would still be caught. Types into the
/// newly-focused pane first, then clicks back into the original pane
/// and types there too, so a fix that only keeps one direction of the
/// alias working (e.g. the new tab aliasing the old one, but not vice
/// versa) can't pass by accident.
fn splitting_the_editor_shows_the_same_buffer_live_in_both_panes<
    D: ConformanceDriver + DriverInput,
>(
    d: &mut D,
) -> (bool, bool, usize, usize) {
    d.type_text("shared");
    ConformanceDriver::ctrl_char(d, '\\');
    let two_panes = pane_body(1).is_some();
    let painted_twice_before = d.inventory().count("shared") == 2;

    // Typed into whichever pane the split just focused — appends to the
    // one document both panes' own views now point at.
    d.type_text("!");
    let painted_after_new_pane_edit = d.inventory().count("shared!");

    // Clicks back into pane 0 (the original, now unfocused) and types
    // there too — the other direction of the same alias.
    let (center_x, center_y) = center_of(0);
    d.click(center_x, center_y);
    d.type_text("?");

    (
        two_panes,
        painted_twice_before,
        painted_after_new_pane_edit,
        d.inventory().count("shared!?"),
    )
}

#[test]
fn splitting_the_editor_shows_the_same_buffer_live_in_both_panes_on_both_drivers() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (two_panes, painted_twice_before, painted_after_new_pane_edit, painted_after_both_edits) =
        splitting_the_editor_shows_the_same_buffer_live_in_both_panes(&mut tui);
    assert!(two_panes, "TUI: the split should create a second pane");
    assert!(
        painted_twice_before,
        "TUI: both panes should paint the pre-split text once each:\n{}",
        tui.screen()
    );
    assert_eq!(
        painted_after_new_pane_edit,
        2,
        "TUI: the edit typed into the newly split pane should show in both panes' own bodies:\n{}",
        tui.screen()
    );
    assert_eq!(
        painted_after_both_edits,
        2,
        "TUI: the edit typed back into the original pane should show in both panes' own bodies too:\n{}",
        tui.screen()
    );

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (two_panes, painted_twice_before, painted_after_new_pane_edit, painted_after_both_edits) =
        splitting_the_editor_shows_the_same_buffer_live_in_both_panes(&mut gtk);
    assert!(two_panes, "GTK: the split should create a second pane");
    assert!(
        painted_twice_before,
        "GTK: both panes should paint the pre-split text once each"
    );
    assert_eq!(
        painted_after_new_pane_edit, 2,
        "GTK: the edit typed into the newly split pane should show in both panes' own bodies"
    );
    assert_eq!(
        painted_after_both_edits, 2,
        "GTK: the edit typed back into the original pane should show in both panes' own bodies too"
    );
}

/// Serializes every test in this binary that points the process's
/// current directory at its own [`IsolatedCwd`] — mirrors
/// `tests/open_save.rs`'s own `cwd_lock`'s doc on why that has to be
/// serialized at all (the in-canvas picker's root is one value shared by
/// every test thread).
fn cwd_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// A fixture directory the in-canvas file picker can walk, with the
/// process's current directory pointed at it for as long as this guard
/// lives — mirrors `tests/open_save.rs`'s own `IsolatedCwd`'s doc on why
/// a private, system-temp-rooted directory (never a subdirectory of a
/// shared one) is what actually stops one test's picker from
/// fuzzy-matching another test's fixture.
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

/// The scripted dialog events for typing `text` into the in-canvas file
/// picker's query field, then confirming it — the same shape
/// `tests/open_save.rs`'s own `dialog_type_and_enter` uses.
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

/// Saving through one pane of a split buffer must clear the modified
/// marker (and adopt the saved path) on the *other* pane's own tab too —
/// otherwise the sibling still shows `●` for text already on disk, and
/// `Scratchpad::close_tab` still refuses to close it without a prompt.
/// `TuiDriver`-only, like `tests/open_save.rs`'s own Ctrl+O/Ctrl+S
/// scenarios: getting a real path onto a tab needs that file's own
/// in-canvas picker, which only `TuiDriver` can script.
#[test]
fn saving_one_split_view_clears_the_modified_marker_on_the_other_view_too() {
    let dir = IsolatedCwd::new();
    let filename = "shared.txt";
    std::fs::write(dir.path().join(filename), "original").expect("write fixture");

    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.queue_dialog_events(dialog_type_and_enter(filename));
    tui.ctrl_char('o');
    assert!(
        tui.screen_has("original"),
        "sanity: the file should have opened:\n{}",
        tui.screen()
    );

    // `QuadpadApp::new` starts with one empty "Untitled" scratchpad;
    // Ctrl+O opens the fixture alongside it rather than replacing it.
    // Closing that first (unmodified, so no prompt) leaves pane 0 with
    // just the fixture's own tab, so every tab index used below is
    // unambiguous.
    let (untitled_close_x, untitled_close_y) =
        tab_close_center(0, 0).expect("the default Untitled tab has a close button");
    tui.click(untitled_close_x, untitled_close_y);
    assert!(
        !tui.screen_has("Untitled"),
        "the Untitled tab should be gone"
    );

    tui.ctrl_char('\\');
    assert!(pane_body(1).is_some(), "the split created a second pane");
    tui.type_text("!");
    assert_eq!(
        tui.inventory().count("●"),
        2,
        "both panes should show the modified marker right after the edit:\n{}",
        tui.screen()
    );

    tui.ctrl_char('s');

    assert_eq!(
        tui.inventory().count("●"),
        0,
        "saving through one pane must clear the modified marker on both:\n{}",
        tui.screen()
    );

    // The pane the save didn't happen in should now close with no
    // prompt, since it is no longer modified either.
    let (close_x, close_y) = tab_close_center(0, 0).expect("pane 0's own tab has a close button");
    tui.click(close_x, close_y);
    assert!(
        pane_body(1).is_none(),
        "the closed pane's tab had nothing left unsaved, so no prompt should have blocked it:\n{}",
        tui.screen()
    );
}

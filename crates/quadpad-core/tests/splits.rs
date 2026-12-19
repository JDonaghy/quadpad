//! Black-box split-editor-group test: drives [`QuadpadApp`] through
//! [`TuiDriver`] only.
//!
//! `TabGroup` paints every pane's tab strip and its own drag/drop
//! overlay through direct `Primitive` calls rather than through
//! [`quadraui::DrawsPrimitives::draw_dyn`]'s own widget-contract
//! registration (see `tests/tabs.rs`'s doc for why), so a dragged tab's
//! start point, and a pane's own body/edge geometry a drop needs to
//! target, are only resolvable through
//! [`quadraui::primitive::with_painted_widgets`]'s lower-level
//! `painted_sub_rect`/`painted_sub_center` against
//! [`quadraui::TabGroupSubPart`]. `GtkDriver` exposes the identical
//! `TAB_GROUP_ID`/`TabGroupSubPart` scheme (`tests/tabs.rs` already runs
//! generically over both for plain tab clicks), but pixel-unit edge-zone
//! math (20% of a pane's width/height, from
//! `quadraui::compute_drop_zone`) would need this file's own geometry
//! redone in GTK's pixel units rather than TUI's cell units, which is
//! more duplication than this slice's scope buys — left `TuiDriver`-
//! only per CLAUDE.md's exemption for behaviour that genuinely cannot
//! run on GTK *yet*.

use quadpad_core::{QuadpadApp, TAB_GROUP_ID};
use quadraui::primitive::with_painted_widgets;
use quadraui::primitives::tab_bar::TabBarSubPart;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, Rect, TabGroupSubPart, UiEvent, WidgetId};

const COLS: u16 = 80;
const ROWS: u16 = 20;

/// Center of tab `idx` in pane `pane_idx`'s own strip — see this file's
/// own doc and `tests/tabs.rs`'s identical helper.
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

/// A point inside pane `idx`'s right-edge drop band —
/// `quadraui::compute_drop_zone`'s `edge_zone_size` reserves 20% of a
/// dimension (floored at 3, capped at half), so a point 1 cell in from
/// the right edge is inside that band for any pane this wide.
fn right_edge_of(idx: usize) -> (f32, f32) {
    let body = pane_body(idx).expect("the pane is painted");
    (body.x + body.width - 1.0, body.y + body.height / 2.0)
}

#[test]
fn dropping_a_tab_on_a_panes_right_edge_splits_it_into_two_panes() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("left");
    tui.ctrl_char('n');
    tui.type_text("right");

    // Before the split: one pane, so only the active tab's own text
    // ("right") shows.
    assert!(tui.screen_has("right"));
    assert!(!tui.screen_has("left"));

    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    tui.drag(tab0_x, tab0_y, edge_x, edge_y);

    // After the split: two panes side by side, each showing its own
    // tab's text at once.
    assert!(
        tui.screen_has("left") && tui.screen_has("right"),
        "both panes' own tabs should be visible side by side after the split"
    );
    assert!(pane_body(1).is_some(), "a second pane should now exist");
}

#[test]
fn dragging_a_tab_onto_another_panes_body_moves_it_there() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("left");
    tui.ctrl_char('n');
    tui.type_text("right");
    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    tui.drag(tab0_x, tab0_y, edge_x, edge_y);
    assert!(pane_body(1).is_some(), "the split created a second pane");

    // A third tab, opened in (now-active) pane 1 alongside "right".
    tui.ctrl_char('n');
    tui.type_text("third");
    assert!(
        tab_center(1, 1).is_some(),
        "pane 1 should now hold two tabs"
    );

    // Drag that third tab onto pane 0's body (its center, away from any
    // edge band) — a merge, not a further split.
    let (third_x, third_y) = tab_center(1, 1).expect("the third tab is painted in pane 1");
    let pane0 = pane_body(0).expect("pane 0 is painted");
    let center0 = (pane0.x + pane0.width / 2.0, pane0.y + pane0.height / 2.0);
    tui.drag(third_x, third_y, center0.0, center0.1);

    assert!(
        tab_center(0, 1).is_some(),
        "pane 0 should now hold the moved tab as its second tab"
    );
    assert!(
        tab_center(1, 1).is_none(),
        "pane 1 should be back down to its one original tab"
    );
    assert!(pane_body(1).is_some(), "pane 1 itself should still exist");
}

#[test]
fn closing_a_panes_last_tab_removes_the_pane() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    tui.type_text("left");
    tui.ctrl_char('n');
    tui.type_text("right");
    let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
    let (edge_x, edge_y) = right_edge_of(0);
    tui.drag(tab0_x, tab0_y, edge_x, edge_y);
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

#[test]
fn a_split_survives_a_restart_with_no_other_edit() {
    let dir = tempfile::tempdir().expect("temp data dir");

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("left");
        tui.ctrl_char('n');
        tui.type_text("right");
        let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
        let (edge_x, edge_y) = right_edge_of(0);
        tui.drag(tab0_x, tab0_y, edge_x, edge_y);
        assert!(pane_body(1).is_some(), "the split created a second pane");
        // No further edit after the split — only the drag-driven
        // `PaneLayout` mutation itself should still be enough to move
        // the debounce deadline and get flushed on drop below.
    } // dropped here: closing never discards, so this alone must save.

    let restored = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    assert!(
        pane_body(1).is_some(),
        "the split should still be there after a restart with no other edit"
    );
    assert!(restored.screen_has("left") && restored.screen_has("right"));
}

#[test]
fn a_divider_drag_survives_a_restart_with_no_other_edit() {
    let dir = tempfile::tempdir().expect("temp data dir");

    let first_pane0_width;
    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        tui.type_text("left");
        tui.ctrl_char('n');
        tui.type_text("right");
        let (tab0_x, tab0_y) = tab_center(0, 0).expect("tab 0 is painted in pane 0");
        let (edge_x, edge_y) = right_edge_of(0);
        tui.drag(tab0_x, tab0_y, edge_x, edge_y);
        assert!(pane_body(1).is_some(), "the split created a second pane");
    } // flushes: text edits + the split both mark the debounce dirty.

    {
        let _tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        first_pane0_width = pane_body(0).expect("pane 0 restored").width;
    }

    {
        let mut tui = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        let divider = with_painted_widgets(|p| {
            p.painted_sub_rect(
                &WidgetId::new(TAB_GROUP_ID),
                TabGroupSubPart::Divider(0).sub_target(),
            )
        })
        .expect("the restored layout still has its one divider");
        let (dx, dy) = (
            divider.x + divider.width / 2.0,
            divider.y + divider.height / 2.0,
        );
        // Drag it noticeably rightward — no further text edit, tab
        // open/close or anything else that would mark the debounce dirty
        // on its own.
        tui.drag(dx, dy, dx + 20.0, dy);
    } // dropped with only the divider ratio changed.

    let _restored = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
    let second_pane0_width = pane_body(0).expect("pane 0 restored again").width;
    assert_ne!(
        first_pane0_width, second_pane0_width,
        "the divider drag should have persisted across the restart with no other edit"
    );
}

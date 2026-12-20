//! Black-box word wrap test: drives [`QuadpadApp`] through both headless
//! conformance drivers and asserts on what each renders.
//!
//! Alt+Z (`QuadpadApp::wrap_shortcut`) flips the editor view's soft
//! wrap; `quadraui::app::EditorWidget` does the wrapping itself. This
//! test exercises the wiring: a line longer than the viewport runs off
//! the right edge (horizontally scrolled to the cursor) with wrap off,
//! and splits across several painted rows with wrap on.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`,
//! and run against both `TuiDriver` and `GtkDriver`. `ConformanceDriver`
//! has no modifier-key helper other than Ctrl, so Alt+Z goes through
//! `DriverInput::dispatch`, as the zoom test does for its keys.
//!
//! "One row" is asserted as "the line's end is shown and its start is
//! not painted on a row above it" rather than "the start is not
//! painted": GTK records a horizontally scrolled line as one text run
//! clipped by the editor's bounds, so its start still counts as
//! painted there even when it is scrolled out of view.

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// `w01 w02 … w40`: 159 characters, far wider than either viewport, with
/// no token a substring of another.
fn long_line() -> String {
    (1..=40)
        .map(|n| format!("w{n:02}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn alt_z<D: DriverInput>(d: &mut D) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char('z'),
        modifiers: Modifiers {
            alt: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// What one driver showed at each step of the scenario.
struct Observed {
    /// Wrap off, cursor at the end of the long line: its end was shown,
    /// and its start was not on a row above it.
    off_one_row: bool,
    /// Wrap on: both ends shown at once.
    on_both_shown: bool,
    /// Wrap on: the line's start painted on a row above its end.
    on_start_above_end: bool,
    /// Wrap toggled back off, then End: back on one row.
    off_again_one_row: bool,
}

/// The long line's end is shown, and its start is not painted on a row
/// above it.
fn on_one_row<D: ConformanceDriver>(d: &D) -> bool {
    d.screen_has("w40") && !d.inventory().above("w01", "w40")
}

fn wrap_toggles_rows<D: ConformanceDriver + DriverInput>(d: &mut D) -> Observed {
    d.type_text(&long_line());
    let off_one_row = on_one_row(d);

    alt_z(d);
    let on_both_shown = d.screen_has("w01") && d.screen_has("w40");
    let on_start_above_end = d.inventory().above("w01", "w40");

    alt_z(d);
    ConformanceDriver::press_named(d, NamedKey::End);
    let off_again_one_row = on_one_row(d);

    Observed {
        off_one_row,
        on_both_shown,
        on_start_above_end,
        off_again_one_row,
    }
}

fn check(label: &str, o: Observed) {
    assert!(
        o.off_one_row,
        "{label}: with wrap off a long line should stay on one row, scrolled to the cursor"
    );
    assert!(
        o.on_both_shown,
        "{label}: with wrap on both ends of the long line should be visible"
    );
    assert!(
        o.on_start_above_end,
        "{label}: with wrap on the line's start should sit on a row above its end"
    );
    assert!(
        o.off_again_one_row,
        "{label}: toggling wrap off again should put the line back on one row"
    );
}

#[test]
fn alt_z_wraps_a_long_line_onto_several_rows_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    check("TUI", wrap_toggles_rows(&mut tui));

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    check("GTK", wrap_toggles_rows(&mut gtk));
}

/// The toggle is written to `settings.json` and comes back on the next
/// launch, wrapping the restored text on the very first rendered frame
/// — no key needed first to make the editor catch up to its real size.
fn wrap_persists<D: ConformanceDriver + DriverInput>(make: impl Fn(QuadpadApp) -> D, label: &str) {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut d = make(QuadpadApp::with_persistence(dir.path()));
        d.type_text(&long_line());
        alt_z(&mut d);
        assert!(
            d.inventory().above("w01", "w40"),
            "{label}: Alt+Z should wrap the line before relaunch"
        );
    }
    let settings = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(
        settings.contains("\"word_wrap\": true"),
        "{label}: settings.json should record word wrap on, got {settings}"
    );

    let d = make(QuadpadApp::with_persistence(dir.path()));
    assert!(
        d.inventory().above("w01", "w40"),
        "{label}: the relaunched app's first frame should wrap the restored line"
    );
}

#[test]
fn word_wrap_persists_across_relaunch_on_tui_and_gtk() {
    wrap_persists(|app| TuiDriver::new(app, COLS, ROWS), "TUI");
    wrap_persists(|app| GtkDriver::new(app, GTK_WIDTH, GTK_HEIGHT), "GTK");
}

const NARROW_COLS: u16 = 50;
const NARROW_ROWS: u16 = 10;
const WIDE_COLS: u16 = 90;

/// `n01 n02 … n18`: 71 characters — wider than [`NARROW_COLS`] but
/// narrower than `quadraui::app::EditorWidget`'s own 80-column default,
/// so wrapping it at [`NARROW_COLS`] proves the real window width was
/// used rather than that default or a stale, previously-reported one.
fn narrow_line() -> String {
    (1..=18)
        .map(|n| format!("n{n:02}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The very first frame a [`TuiDriver`] paints, and the frame right
/// after a resize, both wrap at the window's own width rather than
/// `EditorWidget`'s 80-column default or whatever size the editor last
/// reported back through `set_viewport_size`.
///
/// TUI-only: `GtkDriver` has no `resize` — nothing in
/// `quadraui::testing` exposes one for it yet.
#[test]
fn word_wrap_uses_the_real_window_width_on_first_frame_and_after_resize_on_tui() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut d = TuiDriver::new(QuadpadApp::with_persistence(dir.path()), COLS, ROWS);
        d.type_text(&narrow_line());
        alt_z(&mut d);
    }

    // First frame: `TuiDriver::new` renders once during setup, before
    // this test sends it any event, with wrap already on and the line
    // already restored from the relaunch above.
    let mut d = TuiDriver::new(
        QuadpadApp::with_persistence(dir.path()),
        NARROW_COLS,
        NARROW_ROWS,
    );
    assert!(
        d.inventory().above("n01", "n18"),
        "the first frame at {NARROW_COLS} columns should wrap the line, not fit it on one row \
         the way the editor's 80-column default would"
    );

    // Frame right after a resize: widen past the line's length first —
    // back on one row — then narrow back below it and render with no
    // other event in between.
    d.resize(WIDE_COLS, NARROW_ROWS);
    d.render();
    assert!(
        !d.inventory().above("n01", "n18"),
        "widening past the line's length should put it back on one row"
    );
    d.resize(NARROW_COLS, NARROW_ROWS);
    d.render();
    assert!(
        d.inventory().above("n01", "n18"),
        "the frame right after narrowing back to {NARROW_COLS} columns should already wrap at \
         the new width"
    );
}

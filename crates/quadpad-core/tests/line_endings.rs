//! Black-box status bar test for the encoding/line-ending segments: drives
//! [`QuadpadApp`] through both headless conformance drivers and asserts on
//! what each renders and does on a click.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule). Decode/encode round-trip coverage for
//! `quadpad_core`'s encoding module (the part of this issue with no UI at
//! all) lives in that module's own `#[cfg(test)]` block instead.

use quadpad_core::QuadpadApp;
use quadraui::AppLogic;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 60;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

/// Center of the first painted run matching `needle`, for a click this
/// test drives as an explicit down+up pair — `StatusBar`'s own
/// `Interactive::handle` only emits `SegmentClicked` on a release that
/// lands where the matching press did (see that widget's own doc), unlike
/// `ConformanceDriver::click_text`'s bare press-down.
trait FindCenter {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)>;
}

impl<A: AppLogic> FindCenter for TuiDriver<A> {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

impl<A: AppLogic> FindCenter for GtkDriver<A> {
    fn find_center(&self, needle: &str) -> Option<(f32, f32)> {
        self.find(needle)
    }
}

/// Clicks (down, then up) the center of the first painted run matching
/// `needle`.
fn click_segment<D: DriverInput + FindCenter>(d: &mut D, needle: &str) {
    let (x, y) = d
        .find_center(needle)
        .unwrap_or_else(|| panic!("{needle:?} not painted"));
    d.mouse_down(x, y);
    d.mouse_up(x, y);
}

/// A brand new window shows `UTF-8` and this platform's default line
/// ending (`LF` on every CI/dev box this test runs on) before any edit.
fn starts_with_utf8_and_platform_default_ending<D: ConformanceDriver>(d: &mut D) -> (bool, bool) {
    let ending = if cfg!(windows) { "CRLF" } else { "LF" };
    (d.screen_has("UTF-8"), d.screen_has(ending))
}

#[test]
fn new_window_shows_utf8_and_default_line_ending_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (utf8, ending) = starts_with_utf8_and_platform_default_ending(&mut tui);
    assert!(utf8, "TUI: a fresh window should show 'UTF-8'");
    assert!(
        ending,
        "TUI: a fresh window should show the platform's default ending"
    );

    let (utf8, ending) = starts_with_utf8_and_platform_default_ending(&mut gtk);
    assert!(utf8, "GTK: a fresh window should show 'UTF-8'");
    assert!(
        ending,
        "GTK: a fresh window should show the platform's default ending"
    );
}

/// Clicking the line-ending segment cycles it: LF → CR → CRLF (starting
/// point is whatever the platform default is; this asserts the two
/// click-driven steps away from it, which is platform-independent).
fn clicking_the_line_ending_segment_cycles_it<D: ConformanceDriver + DriverInput + FindCenter>(
    d: &mut D,
) -> (bool, bool) {
    let start = if cfg!(windows) { "CRLF" } else { "LF" };
    let after_one = if cfg!(windows) { "LF" } else { "CR" };
    let after_two = if cfg!(windows) { "CR" } else { "CRLF" };

    assert!(d.screen_has(start));
    click_segment(d, start);
    let first_step = d.screen_has(after_one);
    click_segment(d, after_one);
    let second_step = d.screen_has(after_two);
    (first_step, second_step)
}

#[test]
fn clicking_the_line_ending_segment_cycles_crlf_lf_cr_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let (first, second) = clicking_the_line_ending_segment_cycles_it(&mut tui);
    assert!(first, "TUI: the first click should advance the ending");
    assert!(second, "TUI: the second click should advance it again");

    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let (first, second) = clicking_the_line_ending_segment_cycles_it(&mut gtk);
    assert!(first, "GTK: the first click should advance the ending");
    assert!(second, "GTK: the second click should advance it again");
}

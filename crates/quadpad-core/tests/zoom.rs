//! Black-box zoom test (issue #13): drives [`QuadpadApp`] through
//! [`GtkDriver`] only.
//!
//! `TuiDriver`-only is CLAUDE.md's exemption for a scenario that can't
//! run on GTK; this is the mirror image of it — a scenario that
//! genuinely can't run on TUI. `quadraui::Backend::set_editor_font`'s
//! own doc says so directly: "Fixed-cell backends (TUI) have no font
//! concept — every glyph already occupies exactly one terminal cell",
//! and its default body (which `TuiBackend` never overrides) is a
//! no-op. There is nothing for a zoom keybinding to change there.
//!
//! `GtkDriver::dispatch` repaints on `Reaction::Redraw`
//! (`QuadpadApp::zoom_shortcut`'s own return), and that repaint is what
//! re-measures `Backend::char_width`/`line_height` from whatever font
//! `QuadpadApp::apply_zoom` just set — see `gtk::run::render_frame`,
//! shared by the real runner and this headless driver alike. So reading
//! `char_width()` right back off the driver after dispatching a zoom key
//! already reflects it, with no extra render call needed.

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::DriverInput;
use quadraui::{Backend, Key, Modifiers, UiEvent};

const GTK_WIDTH: i32 = 600;
const GTK_HEIGHT: i32 = 300;

fn ctrl_key<D: DriverInput>(d: &mut D, c: char) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char(c),
        modifiers: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

#[test]
fn ctrl_plus_zooms_in_ctrl_minus_zooms_out_and_ctrl_0_resets_on_gtk() {
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);
    let base = gtk.backend().char_width();

    ctrl_key(&mut gtk, '=');
    let zoomed_in = gtk.backend().char_width();
    assert!(
        zoomed_in > base,
        "Ctrl+Plus should widen the editor's rendered characters \
         (base {base}, after Ctrl+Plus {zoomed_in})"
    );

    ctrl_key(&mut gtk, '0');
    let reset = gtk.backend().char_width();
    assert_eq!(
        reset, base,
        "Ctrl+0 should restore the backend's default editor font size"
    );

    ctrl_key(&mut gtk, '-');
    let zoomed_out = gtk.backend().char_width();
    assert!(
        zoomed_out < base,
        "Ctrl+Minus should narrow the editor's rendered characters \
         (base {base}, after Ctrl+Minus {zoomed_out})"
    );
}

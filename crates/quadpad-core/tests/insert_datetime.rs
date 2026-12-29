//! Black-box "insert date/time" test (issue #13): drives [`QuadpadApp`]
//! through both headless conformance drivers and asserts on what each
//! renders.
//!
//! F5's inserted text is always exactly 19 characters —
//! `"%I:%M %p %m/%d/%Y"` zero-pads every numeric field (`%I`/`%M`/`%m`/
//! `%d` to 2 digits, `%Y` to 4) and `%p` is always 2 letters — so the
//! cursor's column after it is deterministic without this test needing
//! to know the actual date or time. That same fixed length is what lets
//! a single Ctrl+Z's return to the pre-insert column stand in for
//! "removed the whole timestamp in one step", not just some of it.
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

/// The length of `Command::InsertDateTime`'s `"%I:%M %p %m/%d/%Y"`
/// format, always exactly this long — see this module's doc.
const TIMESTAMP_LEN: usize = 19;

/// F5 inserts a timestamp right after the cursor, moving it `TIMESTAMP_LEN`
/// columns forward in one step; Ctrl+Z undoes the whole thing at once,
/// and only it — the text typed just before F5 is its own undo step.
fn f5_inserts_one_timestamp<D: ConformanceDriver>(d: &mut D) -> (bool, bool, bool, bool) {
    d.type_text("qzq");
    let before = d.screen_has("Ln 1, Col 4");
    d.press_named(NamedKey::F(5));
    let after_insert = d.screen_has(&format!("Ln 1, Col {}", 4 + TIMESTAMP_LEN));
    d.ctrl_char('z');
    let after_undo = d.screen_has("Ln 1, Col 4");
    let typing_kept = d.screen_has("qzq");
    (before, after_insert, after_undo, typing_kept)
}

#[test]
fn f5_inserts_a_timestamp_as_one_undo_step_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (before, after_insert, after_undo, typing_kept) = f5_inserts_one_timestamp(&mut tui);
    assert!(before, "TUI: typing 'qzq' should land at 'Ln 1, Col 4'");
    assert!(
        after_insert,
        "TUI: F5 should insert a 19-char timestamp right after the cursor"
    );
    assert!(
        after_undo,
        "TUI: one Ctrl+Z should undo the whole timestamp, not part of it"
    );
    assert!(
        typing_kept,
        "TUI: undoing the timestamp should keep the text typed before F5"
    );

    let (before, after_insert, after_undo, typing_kept) = f5_inserts_one_timestamp(&mut gtk);
    assert!(before, "GTK: typing 'qzq' should land at 'Ln 1, Col 4'");
    assert!(
        after_insert,
        "GTK: F5 should insert a 19-char timestamp right after the cursor"
    );
    assert!(
        after_undo,
        "GTK: one Ctrl+Z should undo the whole timestamp, not part of it"
    );
    assert!(
        typing_kept,
        "GTK: undoing the timestamp should keep the text typed before F5"
    );
}

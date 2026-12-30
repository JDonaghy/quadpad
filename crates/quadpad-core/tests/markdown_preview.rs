//! Black-box markdown preview test (issue #16): drives [`QuadpadApp`]
//! through both headless conformance drivers and asserts on what each
//! renders.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`
//! (CLAUDE.md's testing rule), and run against both `TuiDriver` and
//! `GtkDriver`. Locates things with `screen_has`/`inventory`, never a
//! literal `click(x, y)`.
//!
//! The preview pane is rendered through
//! `quadraui::compose::markdown::render_markdown_to_styled` (via
//! `quadraui::Markdown`), so this test exercises the wiring — the
//! Ctrl+Shift+V accelerator `QuadpadApp::setup` registers, toggling it
//! open/closed, and `Scratchpad::preview_node` rebuilding it every
//! frame — not the renderer itself, which already has its own unit
//! tests in `quadraui`.

use quadpad_core::QuadpadApp;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::{ConformanceDriver, DriverInput};
use quadraui::tui::testing::TuiDriver;
use quadraui::{Key, Modifiers, NamedKey, UiEvent};

const COLS: u16 = 80;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 800;
const GTK_HEIGHT: i32 = 300;

/// Total occurrences of `needle` across every painted text run, summed
/// rather than counted per-run: `FrameInventory::count` counts *runs*
/// containing `needle`, which undercounts here on `TuiDriver` — the
/// preview pane sits close enough to the editor's own text that its box
/// border touches a line with no space in between, so the cell-grid
/// row-scan that builds `TuiDriver`'s text runs (splitting only on
/// blanks) merges the editor's raw `Title` and the preview's rendered
/// `Title` into one run (`"Title────…╮Title"`), which `count` only
/// counts once. Summing `str::matches` per run instead counts both.
fn occurrences<D: ConformanceDriver>(d: &D, needle: &str) -> usize {
    d.inventory()
        .text_runs()
        .iter()
        .map(|run| run.text.matches(needle).count())
        .sum()
}

/// Ctrl+Shift+V — no modifier-carrying helper for this exists on
/// [`ConformanceDriver`] itself (mirrors `tests/tabs.rs`'s `ctrl_tab` and
/// `tests/open_save.rs`'s `ctrl_shift_char`), so this goes through
/// [`DriverInput::dispatch`] directly, which every conformance driver
/// also implements.
fn ctrl_shift_v<D: DriverInput>(d: &mut D) {
    d.dispatch(UiEvent::KeyPressed {
        key: Key::Char('v'),
        modifiers: Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
}

/// `# Title`, `**bold**` and `- item` on their own lines — the heading
/// and bold text the acceptance criteria name, plus a bulleted item
/// whose `•` marker (`quadraui::compose::markdown`'s bullet glyph) never
/// appears in the raw buffer. That gives an unambiguous "this text was
/// rendered by the preview, not just typed" signal that a plain
/// substring match on word content alone can't: the heading's and
/// bold's own words stay literally present, punctuation and all, in the
/// editor's own raw text, with or without the preview open.
fn type_markdown_fixture<D: ConformanceDriver>(d: &mut D) {
    d.type_text("# Title");
    d.press_named(NamedKey::Enter);
    d.type_text("**bold**");
    d.press_named(NamedKey::Enter);
    d.type_text("- item");
}

/// Ctrl+Shift+V opens a preview pane that renders the heading and bold
/// text distinctly from the editor's own raw markdown syntax — shown
/// here as `Title`/`bold` each becoming paintable *twice* (once as the
/// editor's own raw text, once more as the preview's rendered output)
/// and the bullet's `•` appearing at all, since the editor never paints
/// that glyph on its own. A further edit updates the preview immediately
/// — no refresh step runs between the extra heading typed here and the
/// count checked right after. Toggling again drops every one of those
/// back to its pre-toggle state, with the editor's raw dash back to
/// being the only "list marker" on screen.
#[allow(clippy::type_complexity)]
fn toggle_opens_updates_and_closes_the_preview<D: ConformanceDriver + DriverInput>(
    d: &mut D,
) -> (
    usize,
    usize,
    bool,
    usize,
    usize,
    bool,
    bool,
    usize,
    usize,
    bool,
) {
    type_markdown_fixture(d);

    let title_before = occurrences(d, "Title");
    let bold_before = occurrences(d, "bold");
    let bullet_before = d.screen_has("\u{2022}");

    ctrl_shift_v(d);

    let title_open = occurrences(d, "Title");
    let bold_open = occurrences(d, "bold");
    let bullet_open = d.screen_has("\u{2022}");
    let side_by_side = d.inventory().left_of("-", "\u{2022}");

    // Typing more text updates the preview with no manual refresh: the
    // view is rebuilt from the live document on every frame, so the
    // very next inventory already reflects it.
    ConformanceDriver::press_named(d, NamedKey::Enter);
    d.type_text("## Section");
    let section_live = occurrences(d, "Section");

    ctrl_shift_v(d);

    let title_closed = occurrences(d, "Title");
    let bullet_closed = d.screen_has("\u{2022}");

    (
        title_before,
        bold_before,
        bullet_before,
        title_open,
        bold_open,
        bullet_open,
        side_by_side,
        section_live,
        title_closed,
        bullet_closed,
    )
}

#[test]
fn ctrl_shift_v_toggles_markdown_preview_on_tui_and_gtk() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let mut gtk = GtkDriver::new(QuadpadApp::new(), GTK_WIDTH, GTK_HEIGHT);

    let (
        title_before,
        bold_before,
        bullet_before,
        title_open,
        bold_open,
        bullet_open,
        side_by_side,
        section_live,
        title_closed,
        bullet_closed,
    ) = toggle_opens_updates_and_closes_the_preview(&mut tui);
    assert_eq!(
        title_before, 1,
        "TUI: only the raw '# Title' line should paint 'Title' before the preview opens"
    );
    assert_eq!(
        bold_before, 1,
        "TUI: only the raw '**bold**' line should paint 'bold' before the preview opens"
    );
    assert!(
        !bullet_before,
        "TUI: the bullet glyph must not appear before the preview renders the list"
    );
    assert_eq!(
        title_open, 2,
        "TUI: the preview should add its own rendered 'Title' beside the editor's raw one"
    );
    assert_eq!(
        bold_open, 2,
        "TUI: the preview should add its own rendered 'bold' beside the editor's raw one"
    );
    assert!(
        bullet_open,
        "TUI: the preview should render '- item' with a bullet glyph"
    );
    assert!(
        side_by_side,
        "TUI: the editor's raw dash should sit to the left of the preview's bullet"
    );
    assert_eq!(
        section_live, 2,
        "TUI: typing a new heading should show up in the preview immediately, with no refresh"
    );
    assert_eq!(
        title_closed, 1,
        "TUI: closing the preview should drop 'Title' back to just the editor's own"
    );
    assert!(
        !bullet_closed,
        "TUI: closing the preview should remove the bullet glyph entirely"
    );

    let (
        title_before,
        bold_before,
        bullet_before,
        title_open,
        bold_open,
        bullet_open,
        side_by_side,
        section_live,
        title_closed,
        bullet_closed,
    ) = toggle_opens_updates_and_closes_the_preview(&mut gtk);
    assert_eq!(
        title_before, 1,
        "GTK: only the raw '# Title' line should paint 'Title' before the preview opens"
    );
    assert_eq!(
        bold_before, 1,
        "GTK: only the raw '**bold**' line should paint 'bold' before the preview opens"
    );
    assert!(
        !bullet_before,
        "GTK: the bullet glyph must not appear before the preview renders the list"
    );
    assert_eq!(
        title_open, 2,
        "GTK: the preview should add its own rendered 'Title' beside the editor's raw one"
    );
    assert_eq!(
        bold_open, 2,
        "GTK: the preview should add its own rendered 'bold' beside the editor's raw one"
    );
    assert!(
        bullet_open,
        "GTK: the preview should render '- item' with a bullet glyph"
    );
    assert!(
        side_by_side,
        "GTK: the editor's raw dash should sit to the left of the preview's bullet"
    );
    assert_eq!(
        section_live, 2,
        "GTK: typing a new heading should show up in the preview immediately, with no refresh"
    );
    assert_eq!(
        title_closed, 1,
        "GTK: closing the preview should drop 'Title' back to just the editor's own"
    );
    assert!(
        !bullet_closed,
        "GTK: closing the preview should remove the bullet glyph entirely"
    );
}

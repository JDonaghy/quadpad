//! Black-box test for syntax highlighting: a file's tokens are painted
//! in more than one colour when its extension names a language, and in
//! one colour when it doesn't. Colours are read cell by cell, which only
//! `TuiDriver` offers.

use std::collections::HashSet;

use quadpad_core::QuadpadApp;
use quadraui::Reaction;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const CODE: &str = "fn main() { let s = \"text\"; }";

fn open(dir: &std::path::Path, name: &str) -> TuiDriver<QuadpadApp> {
    let path = dir.join(name);
    std::fs::write(&path, CODE).expect("fixture");
    TuiDriver::new(QuadpadApp::new().with_cli_args([path]), 60, 10)
}

/// The number of foreground colours used for the letters of [`CODE`],
/// away from the cursor in its first column.
fn colours(tui: &TuiDriver<QuadpadApp>) -> usize {
    let screen = tui.screen();
    let (y, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(CODE))
        .expect("the code is on screen");
    let start = line[..line.find(CODE).unwrap()].chars().count();
    tui.styled_row(y as u16)[start + 1..start + CODE.len()]
        .iter()
        .filter(|(c, _)| c.is_alphabetic())
        .map(|(_, style)| format!("{:?}", style.fg))
        .collect::<HashSet<_>>()
        .len()
}

#[test]
fn a_rust_file_is_coloured_and_a_text_file_is_not() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(colours(&open(dir.path(), "a.rs")) > 1);
    assert_eq!(colours(&open(dir.path(), "a.txt")), 1);
}

#[test]
fn typing_keeps_the_colours_in_step() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut tui = open(dir.path(), "a.rs");
    let before = colours(&tui);
    tui.type_text("// ");
    assert_eq!(colours(&tui), 1, "the whole line is now a comment");
    for _ in 0..3 {
        tui.press_named(quadraui::NamedKey::Backspace);
    }
    assert_eq!(colours(&tui), before);
}

/// A file too big to parse in one slice opens as plain text, and the
/// colours arrive from the idle ticks that follow, in the background tab
/// as well as the active one.
#[test]
fn a_large_file_gets_its_colours_from_ticks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let text = format!("{CODE}\n").repeat(300 * 1024 / CODE.len());
    let paths = ["a.rs", "b.rs"].map(|name| dir.path().join(name));
    for path in &paths {
        std::fs::write(path, &text).expect("fixture");
    }
    let mut tui = TuiDriver::new(QuadpadApp::new().with_cli_args(paths), 60, 10);
    assert_eq!(colours(&tui), 1, "the first parse is still unfinished");

    let mut ticks = 0;
    while tui.tick() != Reaction::Continue {
        ticks += 1;
        assert!(ticks < 10_000, "the parse never finished");
    }
    assert!(colours(&tui) > 1);

    tui.click_text("a.rs");
    assert!(colours(&tui) > 1, "the background tab finished too");
}

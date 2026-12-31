//! Black-box tests for Vim's command line: the row below the status bar
//! that shows `:`/`/`/`?` as they are typed and every message after, and
//! the file, tab and quit commands quadpad answers.
//!
//! Written once, generic over `quadraui::testing::ConformanceDriver`,
//! and run against both `TuiDriver` and `GtkDriver`. Tests that care
//! where something is painted read the TUI screen's rows.

use std::path::{Path, PathBuf};

use quadpad_core::QuadpadApp;
use quadraui::NamedKey;
use quadraui::gtk::testing::GtkDriver;
use quadraui::testing::ConformanceDriver;
use quadraui::tui::testing::TuiDriver;

const COLS: u16 = 80;
const ROWS: u16 = 16;
const GTK_WIDTH: i32 = 900;
const GTK_HEIGHT: i32 = 400;

/// An app in Vim mode with `files` open, each on its own temp dir.
fn vim_app(dir: &Path, files: &[(&str, &str)]) -> QuadpadApp {
    let data = dir.join("data");
    std::fs::create_dir_all(&data).expect("data dir");
    std::fs::write(data.join("settings.json"), r#"{"keymap": "vim"}"#).expect("settings");
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, text)| {
            let path = dir.join(name);
            std::fs::write(&path, text).expect("fixture");
            path
        })
        .collect();
    QuadpadApp::with_persistence(data).with_cli_args(paths)
}

/// Runs `check` on both backends, each in a fresh directory.
fn on_both(files: &[(&str, &str)], check: impl Fn(&mut dyn Screen, &Path, &str)) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut tui = TuiDriver::new(vim_app(dir.path(), files), COLS, ROWS);
    check(&mut tui, dir.path(), "TUI");
    let dir = tempfile::tempdir().expect("temp dir");
    let mut gtk = GtkDriver::new(vim_app(dir.path(), files), GTK_WIDTH, GTK_HEIGHT);
    check(&mut gtk, dir.path(), "GTK");
}

/// The part of `ConformanceDriver` these tests use, as a trait object.
trait Screen {
    fn keys(&mut self, text: &str);
    fn named(&mut self, key: NamedKey);
    fn has(&mut self, text: &str) -> bool;
    /// Types `line` (with its `:` or `/`) and Enter.
    fn enter(&mut self, line: &str) {
        self.keys(line);
        self.named(NamedKey::Enter);
    }
}

impl<D: ConformanceDriver> Screen for D {
    fn keys(&mut self, text: &str) {
        self.type_text(text);
    }
    fn named(&mut self, key: NamedKey) {
        self.press_named(key);
    }
    fn has(&mut self, text: &str) -> bool {
        self.screen_has(text)
    }
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).expect("read file")
}

#[test]
fn a_prompt_opens_at_the_left_of_the_last_row_and_leaves_the_status_bar_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let app = vim_app(dir.path(), &[("a.txt", "one\ntwo\nthree\n")]);
    let mut tui = TuiDriver::new(app, COLS, ROWS);
    let row = |tui: &TuiDriver<QuadpadApp>, from_bottom: usize| {
        let screen = tui.screen();
        let rows: Vec<&str> = screen.lines().collect();
        rows[rows.len() - from_bottom].trim_end().to_string()
    };
    assert_eq!(row(&tui, 1), "", "the row is there, and empty");
    assert!(row(&tui, 2).contains("Ln 1, Col 1"));

    for typed in [":s/one/1", "/thr", "?tw"] {
        tui.type_text(typed);
        assert_eq!(row(&tui, 1), typed);
        assert!(row(&tui, 2).contains("Ln 1, Col 1"), "{typed}");
        tui.press_named(NamedKey::Escape);
        assert_eq!(row(&tui, 1), "", "Escape clears {typed}");
    }
}

#[test]
fn errors_are_shown_until_the_next_key() {
    on_both(&[("a.txt", "one\ntwo\n")], |d, _, on| {
        d.enter(":nosuch");
        assert!(d.has("E492: Not an editor command: nosuch"), "{on}");
        d.keys("j");
        assert!(!d.has("E492"), "{on}: the next key clears it");
        d.enter("/absent");
        assert!(d.has("E486"), "{on}: a failed search says so");
        d.enter(":set keymap?");
        assert!(d.has("keymap=vim"), "{on}");
    });
}

#[test]
fn w_writes_the_file_and_reports_it() {
    on_both(&[("a.txt", "one\ntwo\n")], |d, dir, on| {
        d.keys("x");
        d.enter(":w");
        assert_eq!(read(dir.join("a.txt")), "ne\ntwo\n", "{on}");
        assert!(d.has("\"a.txt\" 2L, 7B written"), "{on}");
    });
}

#[test]
fn w_with_a_name_writes_a_copy_and_will_not_overwrite_without_a_bang() {
    on_both(&[("b.txt", "keep\n"), ("a.txt", "one\n")], |d, dir, on| {
        let b = dir.join("b.txt");
        d.enter(&format!(":w {}", b.display()));
        assert!(d.has("E13: File exists"), "{on}");
        assert_eq!(read(b.clone()), "keep\n", "{on}");
        d.enter(&format!(":w! {}", b.display()));
        assert_eq!(read(b), "one\n", "{on}");

        // The tab is still a.txt.
        d.keys("x");
        d.enter(":w");
        assert_eq!(read(dir.join("a.txt")), "ne\n", "{on}");
    });
}

#[test]
fn q_refuses_unsaved_edits_and_a_bang_discards_them() {
    on_both(&[("b.txt", "bee\n"), ("a.txt", "one\n")], |d, dir, on| {
        d.keys("x");
        d.enter(":q");
        assert!(d.has("E37: No write since last change"), "{on}");
        assert!(d.has("a.txt"), "{on}: the tab stays open");
        d.enter(":q!");
        assert!(!d.has("a.txt"), "{on}: the tab is closed");
        assert!(d.has("bee"), "{on}: the other tab is showing");
        assert_eq!(read(dir.join("a.txt")), "one\n", "{on}: file untouched");
    });
}

#[test]
fn wq_writes_and_closes() {
    on_both(&[("b.txt", "bee\n"), ("a.txt", "one\n")], |d, dir, on| {
        d.keys("x");
        d.enter(":wq");
        assert_eq!(read(dir.join("a.txt")), "ne\n", "{on}");
        assert!(d.has("\"a.txt\" 1L, 3B written"), "{on}");
        assert!(d.has("bee"), "{on}: the other tab is showing");
    });
}

#[test]
fn e_opens_a_file_and_reports_a_missing_one() {
    on_both(&[("a.txt", "one\n")], |d, dir, on| {
        std::fs::write(dir.join("c.txt"), "sea\n").expect("fixture");
        d.enter(&format!(":e {}", dir.join("c.txt").display()));
        assert!(d.has("sea"), "{on}");
        d.enter(":e /nosuch/z.txt");
        assert!(d.has("Can't find file"), "{on}");
        d.enter(":bp");
        assert!(d.has("one"), "{on}: :bp goes back");
    });
}

/// `:q` on the only tab ends the run, and the app is saved first.
#[test]
fn q_on_the_only_tab_quits() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut tui = TuiDriver::new(vim_app(dir.path(), &[]), COLS, ROWS);
    tui.type_text(":q");
    assert!(!tui.exited());
    tui.press_named(NamedKey::Enter);
    assert!(tui.exited());
}

/// The VS Code keymap has no command-line row: Go To Line's prompt is
/// painted over the status bar, which comes back afterwards, and an
/// error goes into the status bar.
#[test]
fn vs_code_mode_borrows_the_status_bar_row() {
    let mut tui = TuiDriver::new(QuadpadApp::new(), COLS, ROWS);
    let last = |tui: &TuiDriver<QuadpadApp>| {
        tui.screen()
            .lines()
            .last()
            .unwrap_or_default()
            .trim_end()
            .to_string()
    };
    assert!(last(&tui).contains("Ln 1, Col 1"));
    tui.ctrl_char('g');
    tui.type_text("nosuch");
    assert_eq!(last(&tui), ":nosuch");
    tui.press_named(NamedKey::Enter);
    assert!(last(&tui).contains("E492: Not an editor command: nosuch"));
    assert!(last(&tui).contains("Ln 1, Col 1"));
}

#[test]
fn shift_z_twice_writes_and_closes() {
    on_both(&[("a.txt", "alpha"), ("b.txt", "beta")], |d, dir, label| {
        d.keys("xZZ");
        assert_eq!(read(dir.join("b.txt")), "eta", "{label}");
        assert!(!d.has("eta"), "{label}: b.txt closed");
        assert!(d.has("alpha"), "{label}: a.txt is active");
    });
}

#[test]
fn shift_z_q_closes_without_writing() {
    on_both(&[("a.txt", "alpha"), ("b.txt", "beta")], |d, dir, label| {
        d.keys("xZQ");
        assert_eq!(read(dir.join("b.txt")), "beta", "{label}: untouched");
        assert!(d.has("alpha"), "{label}: a.txt is active");
        assert!(!d.has("E37"), "{label}: nothing is refused");
    });
}

#[test]
fn shift_z_twice_is_text_in_insert_mode() {
    on_both(&[("a.txt", "alpha")], |d, _, label| {
        d.keys("iZZ");
        assert!(d.has("ZZalpha"), "{label}");
    });
}

#[test]
fn a_visual_mode_search_shows_what_is_typed() {
    on_both(&[("a.txt", "alpha beta")], |d, _, label| {
        d.keys("v/bet");
        assert!(d.has("/bet"), "{label}");
    });
}

/// `:set` reaches the tab it was typed in, the other tabs and the
/// settings file, and asking for the value changes nothing.
#[test]
fn set_number_and_wrap_apply_everywhere_and_are_remembered() {
    let long = format!("{}tail", "word ".repeat(40));
    let files = [("a.txt", long.as_str()), ("b.txt", "beta")];
    on_both(&files, |d, dir, label| {
        let settings = || read(dir.join("data").join("settings.json"));
        d.enter(":set nonumber wrap");
        assert!(!d.has("E518"), "{label}");
        assert!(settings().contains("\"line_numbers\": false"), "{label}");
        assert!(settings().contains("\"word_wrap\": true"), "{label}");
        d.enter(":set number?");
        assert!(d.has("nonumber"), "{label}: the value is reported");
        assert!(settings().contains("\"line_numbers\": false"), "{label}");

        d.enter(":q");
        // GTK reports a painted line whole, clipped or not, so only the
        // TUI can tell whether a.txt wraps.
        let tui = label == "TUI";
        assert!(!tui || d.has("tail"), "{label}: a.txt wraps too");
        d.enter(":set number! nowrap");
        assert!(settings().contains("\"line_numbers\": true"), "{label}");
        assert!(settings().contains("\"word_wrap\": false"), "{label}");
        assert!(!tui || !d.has("tail"), "{label}: wrap is off again");
    });
}

//! Literal, case-toggleable find/replace over a `quadraui_editor::Document`,
//! for the Ctrl+F/Ctrl+H overlay in [`crate::app`].
//!
//! The search itself is `quadraui_editor::line_matches` — the same
//! `quadraui-vim` regex engine `/`/`?`/`:s` use — rather than a
//! hand-rolled substring scan: [`find_all`] builds a `\V`-prefixed
//! ("very nomagic": only `\` stays special) vim pattern out of the
//! literal query, with `\c`/`\C` picking case-insensitive/-sensitive
//! regardless of any `'ignorecase'` default, and lets that engine do the
//! matching. `FindReplacePanel`'s regex/whole-word toggles stay hidden
//! (`crate::app::FindState::new`) since there's no UI for them yet, not
//! because the underlying search can't do more than literal text.
//! `case_sensitive` off folds Unicode case (the `regex` crate's own
//! `(?i)`), not just ASCII.

use quadraui_editor::{Document, line_matches};
use quadraui_text::{Edit, Pos, Range};

/// One match of a find query, as the half-open `[start, end)` character
/// range it spans — always on a single line, since a query never
/// contains a newline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub start: Pos,
    pub end: Pos,
}

/// Builds the `\V`-prefixed vim pattern that makes `query` match
/// literally — `\V` ("very nomagic") leaves every character but `\`
/// alone, so only a backslash in the query itself needs escaping — with
/// `\c`/`\C` forcing case-insensitive/-sensitive regardless of any
/// `'ignorecase'` default the engine would otherwise consult.
fn literal_pattern(query: &str, case_sensitive: bool) -> String {
    let mut pattern = String::with_capacity(query.len() + 4);
    pattern.push_str(if case_sensitive { "\\V\\C" } else { "\\V\\c" });
    for c in query.chars() {
        if c == '\\' {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

/// Byte offset `byte` into `text`, as a character column — `line_matches`
/// reports byte spans; [`Match`] (like every other position in this
/// crate) is character-based.
fn byte_to_char_col(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().count()
}

/// Every match of `query` in `doc`, in reading order (line, then
/// column). Empty for an empty query or a document with no match.
pub fn find_all(doc: &Document, query: &str, case_sensitive: bool) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let pattern = literal_pattern(query, case_sensitive);
    let mut matches = Vec::new();
    for line in 0..doc.line_count() {
        let Some(raw) = doc.line(line) else { continue };
        let text = raw.trim_end_matches(['\n', '\r']);
        for (start, end) in line_matches(doc, line, &pattern) {
            matches.push(Match {
                start: Pos::new(line, byte_to_char_col(text, start)),
                end: Pos::new(line, byte_to_char_col(text, end)),
            });
        }
    }
    matches
}

/// The index into `matches` (sorted in reading order, as [`find_all`]
/// returns them) that Find Next/Previous should land on from `from`:
/// the nearest match strictly after (`forward`) or before it, wrapping
/// around to the first/last match when there's none in that direction.
/// `None` only when `matches` is empty.
pub fn nearest_match(matches: &[Match], from: Pos, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        matches.iter().position(|m| m.start > from).or(Some(0))
    } else {
        matches
            .iter()
            .rposition(|m| m.start < from)
            .or(Some(matches.len() - 1))
    }
}

/// Replaces `m` in `doc` with `replacement`, as one undo step.
pub fn replace_one(doc: &mut Document, m: Match, replacement: &str) {
    replace_all(doc, std::slice::from_ref(&m), replacement);
}

/// Replaces every match in `matches` with `replacement`, as a single
/// undo step covering every edit. Processes them in reverse reading
/// order, so replacing one never shifts the still-pending position of
/// an earlier one on the same line. Returns how many were actually
/// replaced — a match whose delete fails (e.g. a range the caller never
/// re-validated against the live document) is skipped outright rather
/// than still getting `replacement` inserted over whatever is there.
pub fn replace_all(doc: &mut Document, matches: &[Match], replacement: &str) -> usize {
    if matches.is_empty() {
        return 0;
    }
    doc.begin_undo_group();
    let mut replaced = 0;
    for m in matches.iter().rev() {
        if doc.apply(Edit::delete(Range::new(m.start, m.end))).is_ok() {
            let _ = doc.apply(Edit::insert(m.start, replacement));
            replaced += 1;
        }
    }
    doc.end_undo_group();
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadraui_editor::UndoKind;

    #[test]
    fn find_all_is_empty_for_an_empty_query() {
        let doc = Document::from_text("banana", UndoKind::Linear);
        assert!(find_all(&doc, "", false).is_empty());
    }

    #[test]
    fn find_all_finds_every_non_overlapping_match_in_reading_order() {
        let doc = Document::from_text("foo bar foo baz foo", UndoKind::Linear);
        let matches = find_all(&doc, "foo", true);
        assert_eq!(
            matches,
            vec![
                Match {
                    start: Pos::new(0, 0),
                    end: Pos::new(0, 3)
                },
                Match {
                    start: Pos::new(0, 8),
                    end: Pos::new(0, 11)
                },
                Match {
                    start: Pos::new(0, 16),
                    end: Pos::new(0, 19)
                },
            ]
        );
    }

    #[test]
    fn find_all_spans_multiple_lines() {
        let doc = Document::from_text("foo\nbar\nfoo", UndoKind::Linear);
        let matches = find_all(&doc, "foo", true);
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].start, Pos::new(0, 0));
        assert_eq!(matches[1].start, Pos::new(2, 0));
    }

    #[test]
    fn case_sensitive_toggle_changes_matches_on_mixed_case_text() {
        let doc = Document::from_text("Foo foo FOO", UndoKind::Linear);
        assert_eq!(find_all(&doc, "foo", false).len(), 3);
        assert_eq!(find_all(&doc, "foo", true).len(), 1);
    }

    #[test]
    fn nearest_match_advances_and_wraps_forward() {
        let doc = Document::from_text("a a a", UndoKind::Linear);
        let matches = find_all(&doc, "a", true);
        assert_eq!(nearest_match(&matches, Pos::new(0, 0), true), Some(1));
        assert_eq!(nearest_match(&matches, Pos::new(0, 4), true), Some(0));
    }

    #[test]
    fn nearest_match_steps_back_and_wraps() {
        let doc = Document::from_text("a a a", UndoKind::Linear);
        let matches = find_all(&doc, "a", true);
        assert_eq!(nearest_match(&matches, Pos::new(0, 4), false), Some(1));
        assert_eq!(nearest_match(&matches, Pos::new(0, 0), false), Some(2));
    }

    #[test]
    fn replace_one_changes_only_that_match_as_one_undo_step() {
        let mut doc = Document::from_text("foo bar foo", UndoKind::Linear);
        let matches = find_all(&doc, "foo", true);
        replace_one(&mut doc, matches[0], "qux");
        assert_eq!(doc.text(), "qux bar foo");
        assert!(doc.can_undo());
        assert!(doc.undo());
        assert_eq!(doc.text(), "foo bar foo");
        assert!(!doc.can_undo());
    }

    #[test]
    fn replace_all_skips_a_match_whose_delete_fails_rather_than_inserting_anyway() {
        let mut doc = Document::from_text("foo", UndoKind::Linear);
        // Out of bounds for a one-line document — `Edit::delete` errors,
        // so the insert half must never run either.
        let bogus = Match {
            start: Pos::new(5, 0),
            end: Pos::new(5, 3),
        };
        let n = replace_all(&mut doc, &[bogus], "qux");
        assert_eq!(n, 0);
        assert_eq!(
            doc.text(),
            "foo",
            "a failed delete must not still insert the replacement"
        );
    }

    #[test]
    fn find_all_folds_non_ascii_case_when_case_insensitive() {
        // The vim-regex engine's own `(?i)` is Unicode-aware, unlike a
        // hand-rolled `eq_ignore_ascii_case` scan.
        let doc = Document::from_text("Café CAFÉ café", UndoKind::Linear);
        assert_eq!(find_all(&doc, "café", false).len(), 3);
        assert_eq!(find_all(&doc, "café", true).len(), 1);
    }

    #[test]
    fn find_all_treats_a_literal_backslash_as_itself() {
        // `\V` alone would still treat a bare `\` as an escape
        // introducer — `literal_pattern` must escape it before handing
        // the query to the engine.
        let doc = Document::from_text(r"a\b c", UndoKind::Linear);
        let matches = find_all(&doc, r"a\b", true);
        assert_eq!(
            matches,
            vec![Match {
                start: Pos::new(0, 0),
                end: Pos::new(0, 3)
            }]
        );
    }

    #[test]
    fn replace_all_changes_every_match_as_one_undo_step() {
        let mut doc = Document::from_text("foo bar foo baz foo", UndoKind::Linear);
        let matches = find_all(&doc, "foo", true);
        let n = replace_all(&mut doc, &matches, "qux");
        assert_eq!(n, 3);
        assert_eq!(doc.text(), "qux bar qux baz qux");
        assert!(doc.undo(), "replace all should undo in one step");
        assert_eq!(doc.text(), "foo bar foo baz foo");
        assert!(!doc.can_undo());
    }
}

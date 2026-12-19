//! Plain substring search over a `quadraui_editor::Document`, for the
//! Ctrl+F/Ctrl+H find/replace overlay in [`crate::app`].
//!
//! Matching is literal — no regex, no whole-word — which is all the
//! `FindReplacePanel` primitive this crate wires up asks for today (the
//! panel hides its regex/whole-word toggles). `case_sensitive` compares
//! characters as typed; otherwise it folds ASCII case on both sides.

use quadraui_editor::Document;
use quadraui_text::{Edit, Pos, Range};

/// One match of a find query, as the half-open `[start, end)` character
/// range it spans — always on a single line, since a query never
/// contains a newline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub start: Pos,
    pub end: Pos,
}

/// Every match of `query` in `doc`, in reading order (line, then
/// column). Empty for an empty query or a document with no match.
pub fn find_all(doc: &Document, query: &str, case_sensitive: bool) -> Vec<Match> {
    let needle: Vec<char> = query.chars().collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for line in 0..doc.line_count() {
        let Some(raw) = doc.line(line) else { continue };
        let text: Vec<char> = raw.trim_end_matches(['\n', '\r']).chars().collect();
        if needle.len() > text.len() {
            continue;
        }
        let mut col = 0;
        while col + needle.len() <= text.len() {
            let found = text[col..col + needle.len()]
                .iter()
                .zip(needle.iter())
                .all(|(&a, &b)| {
                    if case_sensitive {
                        a == b
                    } else {
                        a.eq_ignore_ascii_case(&b)
                    }
                });
            if found {
                matches.push(Match {
                    start: Pos::new(line, col),
                    end: Pos::new(line, col + needle.len()),
                });
                col += needle.len();
            } else {
                col += 1;
            }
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
/// an earlier one on the same line. Returns how many were replaced.
pub fn replace_all(doc: &mut Document, matches: &[Match], replacement: &str) -> usize {
    if matches.is_empty() {
        return 0;
    }
    doc.begin_undo_group();
    for m in matches.iter().rev() {
        let _ = doc.apply(Edit::delete(Range::new(m.start, m.end)));
        let _ = doc.apply(Edit::insert(m.start, replacement));
    }
    doc.end_undo_group();
    matches.len()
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
    fn find_all_finds_every_overlapping_free_match_in_reading_order() {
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

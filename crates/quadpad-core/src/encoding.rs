//! Decodes a file's raw bytes into text, and encodes text back into
//! bytes that round-trip exactly. No UI, no `quadraui` types: this module
//! only ever sees `&[u8]`/`String`.
//!
//! [`quadraui_editor::Document`] (via its `RopeBuffer`) treats `"\n"` and
//! `"\r\n"` as line breaks but deliberately not a lone `"\r"` — tested and
//! documented in `quadraui-editor`'s own `buffer.rs`, not a bug to route
//! around. So a line ending with a lone `"\r"` can't be told apart from a
//! `"\r"` to look through once it sits inside a `Document`'s text: this
//! module normalises every line break to `"\n"` before the text ever
//! reaches a `Document`, and keeps the original per-line endings here in
//! [`LineEndings`] so [`encode`] can put them back on save.

use std::fmt;

/// A file's text encoding, detected from its leading bytes (a BOM) or
/// assumed. Notepad's own set: UTF-8 with or without a byte-order mark,
/// and UTF-16 in either byte order (always BOM-prefixed — this module
/// never guesses UTF-16 without one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// No BOM. The default for a new buffer, and what any file without a
    /// recognised BOM is assumed to be.
    Utf8,
    /// `EF BB BF` led the file; preserved on save.
    Utf8Bom,
    /// `FF FE` led the file.
    Utf16Le,
    /// `FE FF` led the file.
    Utf16Be,
}

impl Encoding {
    /// The status bar's label for this encoding.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        }
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const UTF16LE_BOM: [u8; 2] = [0xFF, 0xFE];
const UTF16BE_BOM: [u8; 2] = [0xFE, 0xFF];

/// One line's terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Crlf,
    Lf,
    Cr,
}

impl LineEnding {
    /// `"\r\n"`, `"\n"` or `"\r"` — the literal bytes this ending writes.
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Crlf => "\r\n",
            LineEnding::Lf => "\n",
            LineEnding::Cr => "\r",
        }
    }

    /// The status bar's label for this ending.
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Crlf => "CRLF",
            LineEnding::Lf => "LF",
            LineEnding::Cr => "CR",
        }
    }

    /// A new buffer's ending: CRLF on Windows, LF everywhere else —
    /// matching Notepad.
    pub fn default_for_platform() -> Self {
        if cfg!(windows) {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        }
    }

    /// The next ending in the status bar's click-to-convert cycle:
    /// CRLF → LF → CR → CRLF.
    pub fn next(self) -> Self {
        match self {
            LineEnding::Crlf => LineEnding::Lf,
            LineEnding::Lf => LineEnding::Cr,
            LineEnding::Cr => LineEnding::Crlf,
        }
    }
}

impl fmt::Display for LineEnding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The status bar's summary of a buffer's line endings: uniform (one of
/// the three kinds), or a mix of more than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEndingSummary {
    Crlf,
    Lf,
    Cr,
    Mixed,
}

impl LineEndingSummary {
    /// The status bar's label for this summary.
    pub fn label(self) -> &'static str {
        match self {
            LineEndingSummary::Crlf => "CRLF",
            LineEndingSummary::Lf => "LF",
            LineEndingSummary::Cr => "CR",
            LineEndingSummary::Mixed => "Mixed",
        }
    }
}

impl fmt::Display for LineEndingSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl From<LineEnding> for LineEndingSummary {
    fn from(ending: LineEnding) -> Self {
        match ending {
            LineEnding::Crlf => LineEndingSummary::Crlf,
            LineEnding::Lf => LineEndingSummary::Lf,
            LineEnding::Cr => LineEndingSummary::Cr,
        }
    }
}

/// A buffer's line-ending state: the ending new lines are given (typed
/// `Enter`, or no observed ending at all) and the per-line-break endings
/// actually seen — e.g. loaded from a file mixing CRLF and LF.
///
/// Tracked here rather than in [`quadraui_editor::Document`] because a
/// lone-CR buffer's text, once normalised to `"\n"` for the `Document` (see
/// this module's doc), carries no trace of which kind of break each `"\n"`
/// stood for — this is that trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEndings {
    default: LineEnding,
    /// One entry per line break currently in the buffer, in order.
    /// `observed.len()` tracks the buffer's line count minus one; see
    /// [`Self::sync_line_breaks`].
    observed: Vec<LineEnding>,
}

impl LineEndings {
    /// A brand new buffer: no lines yet, `Enter` inserts the platform's
    /// default ending.
    pub fn new_for_platform() -> Self {
        Self {
            default: LineEnding::default_for_platform(),
            observed: Vec::new(),
        }
    }

    /// Seeds state from a decoded file: `default` is what further typed
    /// lines will use, `observed` is each line break actually found.
    pub fn from_parts(default: LineEnding, observed: Vec<LineEnding>) -> Self {
        Self { default, observed }
    }

    /// The ending a newly typed line gets.
    pub fn default_ending(&self) -> LineEnding {
        self.default
    }

    /// Every line break currently tracked, in order.
    pub fn observed(&self) -> &[LineEnding] {
        &self.observed
    }

    /// The status bar's summary: uniform if every observed break (or, with
    /// none observed yet, the default) agrees, `Mixed` otherwise.
    pub fn summary(&self) -> LineEndingSummary {
        match self.observed.split_first() {
            None => self.default.into(),
            Some((first, rest)) => {
                if rest.iter().all(|e| e == first) {
                    (*first).into()
                } else {
                    LineEndingSummary::Mixed
                }
            }
        }
    }

    /// Converts every line break (and the default for new ones) to
    /// `ending` — the status bar's "convert this buffer" action.
    pub fn convert_to(&mut self, ending: LineEnding) {
        self.default = ending;
        for e in &mut self.observed {
            *e = ending;
        }
    }

    /// Keeps `observed` the right length for a buffer with `line_count`
    /// lines (`line_count - 1` breaks), growing with the default ending
    /// and shrinking from the end as lines are typed/removed.
    ///
    /// An approximation for edits made anywhere but the end of a loaded
    /// file's mixed endings — exact per-position tracking would need
    /// every edit's location, which the status bar's summary/convert
    /// actions don't need.
    pub fn sync_line_breaks(&mut self, line_count: usize) {
        let breaks = line_count.saturating_sub(1);
        if breaks > self.observed.len() {
            self.observed.resize(breaks, self.default);
        } else {
            self.observed.truncate(breaks);
        }
    }
}

/// Why [`decode`] refused a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The file contains a NUL byte — Notepad's heuristic for "this isn't
    /// text", checked before UTF-8 validation so a binary file with
    /// coincidentally valid UTF-8 bytes is still refused.
    NulByte,
    /// The file is not valid UTF-8 (and carried no UTF-16 BOM).
    InvalidUtf8,
    /// The file carried a UTF-16 BOM but its code units don't decode to
    /// valid UTF-16 (odd byte count, or an unpaired surrogate).
    InvalidUtf16,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::NulByte => write!(f, "file contains a NUL byte and is not text"),
            DecodeError::InvalidUtf8 => write!(f, "file is not valid UTF-8"),
            DecodeError::InvalidUtf16 => write!(f, "file is not valid UTF-16"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A decoded file: its text (line breaks normalised to `"\n"`, ready to
/// hand straight to [`quadraui_editor::Document::from_text`]), the
/// encoding it was decoded as, and its original per-line endings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    pub encoding: Encoding,
    pub text: String,
    pub endings: LineEndings,
}

/// Decodes `bytes` per this module's doc: a UTF-16 BOM selects UTF-16 in
/// that byte order, a UTF-8 BOM is stripped and preserved for [`encode`],
/// and anything else is assumed UTF-8.
///
/// Refuses (rather than guesses) a file with a NUL byte or invalid text —
/// see [`DecodeError`].
pub fn decode(bytes: &[u8]) -> Result<DecodedText, DecodeError> {
    if let Some(body) = bytes.strip_prefix(&UTF16LE_BOM) {
        return decode_utf16(body, Encoding::Utf16Le, u16::from_le_bytes);
    }
    if let Some(body) = bytes.strip_prefix(&UTF16BE_BOM) {
        return decode_utf16(body, Encoding::Utf16Be, u16::from_be_bytes);
    }
    let (encoding, body) = match bytes.strip_prefix(&UTF8_BOM) {
        Some(body) => (Encoding::Utf8Bom, body),
        None => (Encoding::Utf8, bytes),
    };
    if body.contains(&0u8) {
        return Err(DecodeError::NulByte);
    }
    let decoded = std::str::from_utf8(body).map_err(|_| DecodeError::InvalidUtf8)?;
    let (text, endings) = split_line_endings(decoded);
    Ok(DecodedText {
        encoding,
        text,
        endings,
    })
}

fn decode_utf16(
    body: &[u8],
    encoding: Encoding,
    from_bytes: fn([u8; 2]) -> u16,
) -> Result<DecodedText, DecodeError> {
    if !body.len().is_multiple_of(2) {
        return Err(DecodeError::InvalidUtf16);
    }
    let units = body
        .chunks_exact(2)
        .map(|c| from_bytes([c[0], c[1]]))
        .collect::<Vec<u16>>();
    let decoded: String = char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| DecodeError::InvalidUtf16)?;
    let (text, endings) = split_line_endings(&decoded);
    Ok(DecodedText {
        encoding,
        text,
        endings,
    })
}

/// Splits `s` into `"\n"`-joined text plus the [`LineEndings`] that
/// restore its exact original breaks: `"\r\n"`, lone `"\r"` and `"\n"` are
/// all recognised. `default` seeds the ending a newly typed line gets —
/// the last observed ending if there is one, else the platform default.
fn split_line_endings(s: &str) -> (String, LineEndings) {
    let mut text = String::with_capacity(s.len());
    let mut observed = Vec::new();
    let mut chars = s.char_indices().peekable();
    let mut line_start = 0usize;
    while let Some(&(idx, ch)) = chars.peek() {
        if ch == '\r' || ch == '\n' {
            text.push_str(&s[line_start..idx]);
            chars.next();
            let (ending, end) = if ch == '\r' {
                if matches!(chars.peek(), Some(&(_, '\n'))) {
                    chars.next();
                    (LineEnding::Crlf, idx + 2)
                } else {
                    (LineEnding::Cr, idx + 1)
                }
            } else {
                (LineEnding::Lf, idx + 1)
            };
            observed.push(ending);
            text.push('\n');
            line_start = end;
        } else {
            chars.next();
        }
    }
    text.push_str(&s[line_start..]);
    let default = observed
        .last()
        .copied()
        .unwrap_or_else(LineEnding::default_for_platform);
    (text, LineEndings::from_parts(default, observed))
}

/// Rejoins `text` (as `Document` holds it, `"\n"`-only) using `endings`'
/// per-break original terminators.
fn join_line_endings(text: &str, endings: &LineEndings) -> String {
    let observed = endings.observed();
    let mut out = String::with_capacity(text.len());
    for (i, part) in text.split('\n').enumerate() {
        out.push_str(part);
        if let Some(ending) = observed.get(i) {
            out.push_str(ending.as_str());
        }
    }
    out
}

/// Encodes `file` back into bytes: the exact original bytes, for any file
/// [`decode`] produced without modifying `text`/`endings`/`encoding`.
pub fn encode(file: &DecodedText) -> Vec<u8> {
    let joined = join_line_endings(&file.text, &file.endings);
    match file.encoding {
        Encoding::Utf8 => joined.into_bytes(),
        Encoding::Utf8Bom => {
            let mut out = UTF8_BOM.to_vec();
            out.extend(joined.into_bytes());
            out
        }
        Encoding::Utf16Le => encode_utf16(&joined, &UTF16LE_BOM, u16::to_le_bytes),
        Encoding::Utf16Be => encode_utf16(&joined, &UTF16BE_BOM, u16::to_be_bytes),
    }
}

fn encode_utf16(text: &str, bom: &[u8; 2], to_bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut out = bom.to_vec();
    for unit in text.encode_utf16() {
        out.extend_from_slice(&to_bytes(unit));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lf_round_trips() {
        let bytes = b"a\nb\nc";
        let decoded = decode(bytes).unwrap();
        assert_eq!(decoded.encoding, Encoding::Utf8);
        assert_eq!(decoded.text, "a\nb\nc");
        assert_eq!(decoded.endings.summary(), LineEndingSummary::Lf);
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn crlf_round_trips_and_normalises_text_to_lf() {
        let bytes = b"a\r\nb\r\nc";
        let decoded = decode(bytes).unwrap();
        assert_eq!(decoded.text, "a\nb\nc", "Document only ever sees \\n");
        assert_eq!(decoded.endings.summary(), LineEndingSummary::Crlf);
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn lone_cr_round_trips() {
        let bytes = b"a\rb\rc";
        let decoded = decode(bytes).unwrap();
        assert_eq!(decoded.text, "a\nb\nc");
        assert_eq!(decoded.endings.summary(), LineEndingSummary::Cr);
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn mixed_endings_round_trip_and_summarise_as_mixed() {
        let bytes = b"a\r\nb\nc\rd";
        let decoded = decode(bytes).unwrap();
        assert_eq!(decoded.text, "a\nb\nc\nd");
        assert_eq!(decoded.endings.summary(), LineEndingSummary::Mixed);
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn utf8_bom_round_trips_and_is_preserved() {
        let mut bytes = UTF8_BOM.to_vec();
        bytes.extend_from_slice(b"hello\n");
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.encoding, Encoding::Utf8Bom);
        assert_eq!(decoded.text, "hello\n");
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn utf16_le_round_trips() {
        let mut bytes = UTF16LE_BOM.to_vec();
        for unit in "hi\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.encoding, Encoding::Utf16Le);
        assert_eq!(decoded.text, "hi\n");
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn utf16_be_round_trips() {
        let mut bytes = UTF16BE_BOM.to_vec();
        for unit in "hi\r\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.encoding, Encoding::Utf16Be);
        assert_eq!(decoded.endings.summary(), LineEndingSummary::Crlf);
        assert_eq!(encode(&decoded), bytes);
    }

    #[test]
    fn nul_byte_is_refused_with_a_clear_reason() {
        let err = decode(b"a\0b").unwrap_err();
        assert_eq!(err, DecodeError::NulByte);
        assert!(err.to_string().to_lowercase().contains("nul"));
    }

    #[test]
    fn invalid_utf8_is_refused_with_a_clear_reason() {
        let err = decode(&[0xFF, 0xFE, 0xFF, 0x00, 0x80]).unwrap_err();
        // `FF FE` here is not a BOM because it's immediately followed by
        // bytes with an odd count after the BOM strip — still, invalid
        // UTF-16 should be reported, not silently treated as UTF-8.
        assert!(matches!(err, DecodeError::InvalidUtf16));
    }

    #[test]
    fn invalid_utf8_no_bom_is_refused() {
        let err = decode(&[0x80, 0x81, 0x82]).unwrap_err();
        assert_eq!(err, DecodeError::InvalidUtf8);
        assert!(err.to_string().to_lowercase().contains("utf-8"));
    }

    #[test]
    fn convert_to_makes_a_mixed_buffer_uniform() {
        let mut endings = LineEndings::from_parts(
            LineEnding::Lf,
            vec![LineEnding::Crlf, LineEnding::Lf, LineEnding::Cr],
        );
        assert_eq!(endings.summary(), LineEndingSummary::Mixed);
        endings.convert_to(LineEnding::Lf);
        assert_eq!(endings.summary(), LineEndingSummary::Lf);
        assert!(endings.observed().iter().all(|e| *e == LineEnding::Lf));
    }

    #[test]
    fn sync_line_breaks_grows_and_shrinks_with_the_default_ending() {
        let mut endings = LineEndings::new_for_platform();
        endings.sync_line_breaks(3); // 3 lines => 2 breaks
        assert_eq!(endings.observed().len(), 2);
        endings.sync_line_breaks(1); // back to 1 line => 0 breaks
        assert!(endings.observed().is_empty());
    }

    /// A CRLF file's decoded text, fed straight into
    /// [`quadraui_editor::Document::from_text`], produces exactly as many
    /// lines as the file had — not one extra per `\r\n`, which a naive
    /// "split on `\n` and leave the `\r`" decode would leave as a lone
    /// `\r` at the end of each line, read back whole by the document's
    /// own `\r\n`-aware line splitter as a trailing blank line.
    #[test]
    fn decoded_crlf_text_shows_no_blank_lines_in_a_document() {
        let decoded = decode(b"a\r\nb\r\nc").unwrap();
        let doc =
            quadraui_editor::Document::from_text(&decoded.text, quadraui_editor::UndoKind::Linear);
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line(0).as_deref(), Some("a"));
        assert_eq!(doc.line(1).as_deref(), Some("b"));
        assert_eq!(doc.line(2).as_deref(), Some("c"));
    }

    #[test]
    fn default_ending_matches_platform() {
        let expected = if cfg!(windows) {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        };
        assert_eq!(LineEnding::default_for_platform(), expected);
    }
}

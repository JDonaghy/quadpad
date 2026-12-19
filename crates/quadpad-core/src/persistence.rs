//! Saves every scratchpad tab to its own file shortly after each edit,
//! and restores them on the next launch.
//!
//! On disk, under one directory (`Store::new`'s `dir`):
//! - `buffers/<id>.txt` — one tab's text, verbatim.
//! - `index.json` — `format_version`, the active tab, per-tab metadata
//!   (cursor, scroll, encoding, line endings) in tab order, and — once a
//!   split has happened — the [`crate::layout::PaneLayout`] naming
//!   every pane's tree position, tab list and active tab.
//!
//! Both are written atomically: a temp file next to the final name, then
//! a rename, so a write interrupted mid-way never leaves a half-written
//! file at the name a later read trusts. If `index.json` is missing or
//! unreadable, [`Store::load`] falls back to recovering every buffer
//! file it can still find under `buffers/` — layout (order, active tab,
//! cursor, scroll) is lost, but no buffer's text is.
//!
//! No `quadraui` types reach this module — same "no UI" rule
//! [`crate::encoding`]'s own module doc states, so both stay testable
//! with no display.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::encoding::{Encoding, LineEnding, LineEndings};
use crate::layout::PaneLayout;

/// Bumped whenever [`PersistedIndex`]'s shape changes in a way that adds
/// new data for an older [`Store::load`] to read. [`Store::save`] and
/// [`Store::save_with_layout`] always write this current version.
///
/// [`Store::load`] accepts any version from `1` up to this one: every
/// field added since version `1` — [`PersistedIndex::layout`] included —
/// is `#[serde(default)]`, so an older index simply deserializes with
/// those fields absent (`layout: None`) rather than failing to parse.
/// Only a version *newer* than this build knows, or a genuinely corrupt
/// file, falls back to [`Store::recover_from_buffers`].
const FORMAT_VERSION: u32 = 2;

const INDEX_FILE: &str = "index.json";
const BUFFERS_DIR: &str = "buffers";

/// How long after the *last* edit [`crate::app::QuadpadApp::tick`] waits
/// before writing — see [`DebounceGate`].
pub(crate) const SAVE_DEBOUNCE: Duration = Duration::from_millis(750);

/// The longest [`DebounceGate::should_flush`] ever lets a save wait,
/// even while edits keep arriving faster than [`SAVE_DEBOUNCE`] apart —
/// see [`DebounceGate`]'s doc. Bounds how much a `kill -9` between
/// edits during a continuous burst (steady typing, or anything else
/// that marks state dirty) can lose.
pub(crate) const SAVE_MAX_WAIT: Duration = Duration::from_secs(5);

/// One tab to persist, owned rather than borrowed: [`Store::save`] is
/// called from a debounced tick, well after the moment the data was
/// read off the live `Tab`, so there is nothing left to borrow from by
/// then.
#[derive(PartialEq)]
pub(crate) struct PendingTab {
    pub id: u64,
    pub text: String,
    pub encoding: Encoding,
    pub line_endings: LineEndings,
    pub cursor: (usize, usize),
    pub scroll: (usize, usize),
    /// The file this tab is backed by, if it was opened (or saved to)
    /// one — `None` for a plain scratchpad.
    pub path: Option<PathBuf>,
    /// Whether this tab had unsaved edits as of this save — carried
    /// through so a restore after this snapshot can tell a modified
    /// file-backed tab apart from a clean one even though undo history
    /// itself is never restored (see [`RestoredTab::modified`]).
    pub modified: bool,
}

/// One tab [`Store::load`] restored.
pub(crate) struct RestoredTab {
    pub id: u64,
    pub text: String,
    pub encoding: Encoding,
    pub line_endings: LineEndings,
    pub cursor: (usize, usize),
    pub scroll: (usize, usize),
    pub path: Option<PathBuf>,
    /// `path` is `Some` but no longer exists on disk, checked once at
    /// load time — the file disappeared or moved between launches. The
    /// tab's own text (this module's own saved buffer copy, never the
    /// live file) stays intact either way.
    pub missing: bool,
    /// Whether this tab still had unsaved edits when it was last saved
    /// — [`crate::app::Tab::from_restored`] carries this straight into
    /// its own modified marker, since the freshly restored document has
    /// no undo tree of its own yet to show that the text here and the
    /// file at `path` (if any) have actually diverged.
    pub modified: bool,
}

/// What [`Store::load`] found on disk.
pub(crate) struct Loaded {
    /// Empty on a brand new data directory — the caller falls back to
    /// its own default (one empty tab) in that case.
    pub tabs: Vec<RestoredTab>,
    pub active: usize,
    /// The next id [`crate::app::Scratchpad`] should hand out, so a
    /// freshly opened tab never collides with a restored one.
    pub next_id: u64,
    /// `index.json` was missing or unreadable, so every tab above came
    /// from scanning `buffers/` directly rather than the index: order,
    /// active tab, cursor and scroll are all defaults, not what was
    /// last seen. A host shows this so the user knows why their layout
    /// reset even though their text didn't. Always `false` when `tabs`
    /// is empty — there is nothing to tell the user about on a data
    /// directory that was never written to.
    pub index_recovered: bool,
    /// The saved pane tree, if the index named one — `None` when no
    /// split had happened as of the last save, or when `index_recovered`
    /// is `true` (nothing to recover a layout from in that case either).
    ///
    /// `#[allow(dead_code)]`: nothing reads this outside this module's
    /// own tests yet — `QuadpadApp`/`Scratchpad` don't construct a
    /// `PaneLayout` to save in the first place. A sibling slice wires
    /// split editor groups up to both ends of this field.
    #[allow(dead_code)]
    pub layout: Option<PaneLayout>,
}

/// Persists tabs under `dir` and restores them — see the module doc for
/// the on-disk layout.
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX_FILE)
    }

    fn buffers_dir(&self) -> PathBuf {
        self.dir.join(BUFFERS_DIR)
    }

    fn buffer_path(&self, id: u64) -> PathBuf {
        self.buffers_dir().join(format!("{id}.txt"))
    }

    /// Writes every tab in `tabs`, the active index and the next id to
    /// hand out — see the module doc for the layout and atomicity
    /// guarantee. Best-effort: an I/O failure partway through (disk
    /// full, permissions) is swallowed rather than panicking a running
    /// editor over a persistence hiccup — the next successful save
    /// still catches up, and nothing in this call corrupts what was
    /// there before it (every write lands via a rename, never in place).
    pub fn save(&self, tabs: &[PendingTab], active: usize, next_id: u64) {
        self.save_with_layout(tabs, active, next_id, None);
    }

    /// Same as [`Self::save`], but also persists `layout` — every
    /// pane's tree position, tab list and active tab — alongside the
    /// tab index, so [`Store::load`] can restore split editor groups,
    /// not just the tabs themselves.
    pub fn save_with_layout(
        &self,
        tabs: &[PendingTab],
        active: usize,
        next_id: u64,
        layout: Option<&PaneLayout>,
    ) {
        let _ = self.try_save(tabs, active, next_id, layout);
    }

    fn try_save(
        &self,
        tabs: &[PendingTab],
        active: usize,
        next_id: u64,
        layout: Option<&PaneLayout>,
    ) -> io::Result<()> {
        fs::create_dir_all(self.buffers_dir())?;
        let mut persisted = Vec::with_capacity(tabs.len());
        let mut keep_ids = HashSet::with_capacity(tabs.len());
        for tab in tabs {
            write_atomic(&self.buffer_path(tab.id), tab.text.as_bytes())?;
            keep_ids.insert(tab.id);
            persisted.push(PersistedTab::from_pending(tab));
        }
        prune_orphan_buffers(&self.buffers_dir(), &keep_ids);
        let index = PersistedIndex {
            format_version: FORMAT_VERSION,
            active,
            next_id,
            tabs: persisted,
            layout: layout.cloned(),
        };
        let json = serde_json::to_vec_pretty(&index).map_err(io::Error::other)?;
        write_atomic(&self.index_path(), &json)
    }

    /// Reads back whatever [`Self::save`] last wrote. See [`Loaded`]'s
    /// doc for the corrupt/missing-index recovery path.
    pub fn load(&self) -> Loaded {
        match fs::read(self.index_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PersistedIndex>(&bytes).ok())
        {
            Some(index) if (1..=FORMAT_VERSION).contains(&index.format_version) => {
                self.load_from_index(index)
            }
            _ => self.recover_from_buffers(),
        }
    }

    fn load_from_index(&self, index: PersistedIndex) -> Loaded {
        let mut tabs = Vec::with_capacity(index.tabs.len());
        for tab in index.tabs {
            if let Ok(text) = fs::read_to_string(self.buffer_path(tab.id)) {
                let mut restored = tab.into_restored(text);
                restored.missing = restored.path.as_ref().is_some_and(|p| !p.exists());
                tabs.push(restored);
            }
            // A tab whose buffer file went missing (but the index still
            // names it) is dropped rather than restored with empty
            // text, which would silently discard a real edit instead of
            // just losing the one tab it belonged to.
        }
        let active = index.active.min(tabs.len().saturating_sub(1));
        let next_id = next_id_after(&tabs, index.next_id);
        Loaded {
            tabs,
            active,
            next_id,
            index_recovered: false,
            layout: index.layout,
        }
    }

    /// `index.json` is missing, unreadable or from a format this build
    /// doesn't know: recover every buffer file still under `buffers/`,
    /// in id order, with no layout to restore.
    fn recover_from_buffers(&self) -> Loaded {
        let mut ids: Vec<u64> = fs::read_dir(self.buffers_dir())
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| buffer_id_from_path(&entry.path()))
            .collect();
        ids.sort_unstable();

        let tabs: Vec<RestoredTab> = ids
            .into_iter()
            .filter_map(|id| {
                fs::read_to_string(self.buffer_path(id))
                    .ok()
                    .map(|text| RestoredTab {
                        id,
                        text,
                        encoding: Encoding::Utf8,
                        line_endings: LineEndings::new_for_platform(),
                        cursor: (0, 0),
                        scroll: (0, 0),
                        // No index to read a path back from — same
                        // "layout is lost" fallback every other restored
                        // field already takes on this path.
                        path: None,
                        missing: false,
                        // No index to read the modified flag back from
                        // either — a buffer recovered this way always
                        // restores as clean, same fallback.
                        modified: false,
                    })
            })
            .collect();

        let next_id = next_id_after(&tabs, 0);
        let index_recovered = !tabs.is_empty();
        Loaded {
            tabs,
            active: 0,
            next_id,
            index_recovered,
            layout: None,
        }
    }
}

/// The id to hand out next: whichever of `declared` (the index's own
/// `next_id`, `0` when there was no index) or one past every restored
/// tab's id is larger — covers an index that under-counted (shouldn't
/// happen from this module's own `save`, but a hand-edited or
/// older-format file might) as well as the no-index recovery path.
fn next_id_after(tabs: &[RestoredTab], declared: u64) -> u64 {
    let highest = tabs.iter().map(|t| t.id + 1).max().unwrap_or(0);
    declared.max(highest)
}

/// The numeric id a buffer file's name encodes (`"<id>.txt"`), or `None`
/// for anything else found in `buffers/` — a leftover atomic-write temp
/// file (`.N.txt.tmp`) included, since its stem after stripping `.tmp`
/// still carries the leading dot.
fn buffer_id_from_path(path: &Path) -> Option<u64> {
    path.file_stem()?.to_str()?.parse().ok()
}

/// Writes `bytes` to a temp file next to `path`, fsyncs it, renames it
/// onto `path`, then fsyncs the containing directory — so the rename
/// itself, not just the temp file's contents, is still there after a
/// crash or power loss (the issue title's "survive … reboot"). Without
/// the fsyncs, a filesystem is free to reorder the rename ahead of the
/// data actually reaching disk.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    // Best-effort: opening a directory as a file to fsync it fails on
    // some platforms (e.g. Windows). When it does, the rename has still
    // happened — just without the extra guarantee that it alone
    // survives a crash right after.
    if let Some(dir) = path.parent().and_then(|parent| fs::File::open(parent).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Writes `bytes` to a real file `path` atomically — the same
/// temp-file-then-rename guarantee [`write_atomic`] gives every buffer/
/// index write. [`crate::app::QuadpadApp`]'s Ctrl+S/Ctrl+Shift+S call
/// this, so saving a file goes through this module rather than
/// re-implementing the atomic write at the call site.
pub(crate) fn save_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes)
}

/// Reads `path`'s raw bytes for [`crate::app::QuadpadApp`]'s Ctrl+O to
/// decode via [`crate::encoding::decode`] — reading, like [`save_file`]'s
/// writing, goes through this module rather than the call site reaching
/// for `std::fs` directly.
pub(crate) fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Deletes every file directly under `dir` whose name isn't `<id>.txt`
/// for an id in `keep` — a closed tab's old buffer file, or a crashed
/// write's leftover temp file (see [`buffer_id_from_path`]'s doc).
fn prune_orphan_buffers(dir: &Path, keep: &HashSet<u64>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let keep_this = buffer_id_from_path(&path).is_some_and(|id| keep.contains(&id));
        if !keep_this {
            let _ = fs::remove_file(&path);
        }
    }
}

/// How long [`DebounceGate::should_flush`] waits, since
/// [`DebounceGate::mark_dirty`] was last called, before signalling a
/// save is due — reset on every [`DebounceGate::mark_dirty`] call, so a
/// burst of edits writes once after the burst settles rather than once
/// per edit. Also bounded by `max_wait` (fixed from the *first* dirty
/// mark in the current burst, never reset by a later one): without it,
/// edits arriving faster than `delay` apart — steady typing, say — would
/// push the deadline out forever and a `kill -9` could lose the whole
/// session, not just the debounce window the issue's acceptance
/// criterion bounds the loss to.
pub(crate) struct DebounceGate {
    delay: Duration,
    max_wait: Duration,
    /// Reset on every [`Self::mark_dirty`] — the debounce half of the
    /// deadline.
    dirty_since: Option<Instant>,
    /// Set once per burst, on the first [`Self::mark_dirty`] after a
    /// [`Self::clear`] — the max-wait half of the deadline.
    first_dirty: Option<Instant>,
}

impl DebounceGate {
    pub fn new(delay: Duration, max_wait: Duration) -> Self {
        Self {
            delay,
            max_wait,
            dirty_since: None,
            first_dirty: None,
        }
    }

    /// Marks state as changed as of `now`, pushing the debounce deadline
    /// out by `delay` from here. The max-wait deadline doesn't move: it
    /// stays `max_wait` after whichever `mark_dirty` call started this
    /// burst (the one following the last [`Self::clear`]).
    pub fn mark_dirty(&mut self, now: Instant) {
        self.first_dirty.get_or_insert(now);
        self.dirty_since = Some(now);
    }

    /// Whether anything has changed since the last [`Self::clear`].
    pub fn is_dirty(&self) -> bool {
        self.dirty_since.is_some()
    }

    /// Whether `delay` has elapsed since the last [`Self::mark_dirty`],
    /// or `max_wait` has elapsed since the burst's first one.
    pub fn should_flush(&self, now: Instant) -> bool {
        let Some(since) = self.dirty_since else {
            return false;
        };
        if now.saturating_duration_since(since) >= self.delay {
            return true;
        }
        self.first_dirty
            .is_some_and(|first| now.saturating_duration_since(first) >= self.max_wait)
    }

    /// How much longer until [`Self::should_flush`] would answer `true`,
    /// or `None` if nothing is dirty at all — for scheduling a wake-up
    /// (`Reaction::RedrawAfter`) exactly when the save is due, instead
    /// of relying on a backend's own idle-poll cadence.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let since = self.dirty_since?;
        let debounce_left = self
            .delay
            .saturating_sub(now.saturating_duration_since(since));
        let max_wait_left = self.first_dirty.map(|first| {
            self.max_wait
                .saturating_sub(now.saturating_duration_since(first))
        });
        Some(match max_wait_left {
            Some(max_wait_left) => debounce_left.min(max_wait_left),
            None => debounce_left,
        })
    }

    /// Marks state as saved — the save that just ran captured everything
    /// dirty as of when it read the state.
    pub fn clear(&mut self) {
        self.dirty_since = None;
        self.first_dirty = None;
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedIndex {
    format_version: u32,
    active: usize,
    next_id: u64,
    tabs: Vec<PersistedTab>,
    /// `None` until the first split happens — [`PaneLayout`] itself
    /// derives `Serialize`/`Deserialize` directly, so this field is
    /// saved and restored verbatim with no separate `Persisted*` shadow
    /// type to keep in sync with it.
    #[serde(default)]
    layout: Option<PaneLayout>,
}

#[derive(Serialize, Deserialize)]
struct PersistedTab {
    id: u64,
    encoding: String,
    line_ending_default: String,
    line_ending_observed: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
    scroll_top: usize,
    scroll_left: usize,
    /// `None` for a plain scratchpad — present once a tab has been
    /// opened from, or saved to, a real file.
    #[serde(default)]
    path: Option<PathBuf>,
    /// See [`RestoredTab::modified`]. Defaults to `false` reading an
    /// index written before this field existed — the same
    /// backward-compatible shape `path` above already takes, since
    /// there is nothing to recover for a tab an older build never
    /// tracked this for.
    #[serde(default)]
    modified: bool,
}

impl PersistedTab {
    fn from_pending(tab: &PendingTab) -> Self {
        Self {
            id: tab.id,
            encoding: encoding_tag(tab.encoding).to_string(),
            line_ending_default: ending_tag(tab.line_endings.default_ending()).to_string(),
            line_ending_observed: tab
                .line_endings
                .observed()
                .iter()
                .map(|e| ending_tag(*e).to_string())
                .collect(),
            cursor_line: tab.cursor.0,
            cursor_col: tab.cursor.1,
            scroll_top: tab.scroll.0,
            scroll_left: tab.scroll.1,
            path: tab.path.clone(),
            modified: tab.modified,
        }
    }

    /// `missing` is left `false` here — [`Store::load_from_index`] fills
    /// it in with a real filesystem check once it has `self.path`
    /// available, which this method, taking only `self`, doesn't need to
    /// duplicate.
    fn into_restored(self, text: String) -> RestoredTab {
        let default = ending_from_tag(&self.line_ending_default);
        let observed = self
            .line_ending_observed
            .iter()
            .map(|tag| ending_from_tag(tag))
            .collect();
        RestoredTab {
            id: self.id,
            text,
            encoding: encoding_from_tag(&self.encoding),
            line_endings: LineEndings::from_parts(default, observed),
            cursor: (self.cursor_line, self.cursor_col),
            scroll: (self.scroll_top, self.scroll_left),
            path: self.path,
            missing: false,
            modified: self.modified,
        }
    }
}

fn encoding_tag(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "utf8",
        Encoding::Utf8Bom => "utf8-bom",
        Encoding::Utf16Le => "utf16-le",
        Encoding::Utf16Be => "utf16-be",
    }
}

fn encoding_from_tag(tag: &str) -> Encoding {
    match tag {
        "utf8-bom" => Encoding::Utf8Bom,
        "utf16-le" => Encoding::Utf16Le,
        "utf16-be" => Encoding::Utf16Be,
        _ => Encoding::Utf8,
    }
}

fn ending_tag(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::Crlf => "crlf",
        LineEnding::Lf => "lf",
        LineEnding::Cr => "cr",
    }
}

fn ending_from_tag(tag: &str) -> LineEnding {
    match tag {
        "crlf" => LineEnding::Crlf,
        "cr" => LineEnding::Cr,
        _ => LineEnding::Lf,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(id: u64, text: &str) -> PendingTab {
        PendingTab {
            id,
            text: text.to_string(),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
            cursor: (1, 2),
            scroll: (3, 4),
            path: None,
            modified: false,
        }
    }

    #[test]
    fn save_then_load_round_trips_text_order_and_active_tab() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "first"), pending(1, "second")], 1, 2);

        let loaded = store.load();
        assert!(!loaded.index_recovered);
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.next_id, 2);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.tabs[0].text, "first");
        assert_eq!(loaded.tabs[1].text, "second");
        assert_eq!(loaded.tabs[0].cursor, (1, 2));
        assert_eq!(loaded.tabs[0].scroll, (3, 4));
    }

    #[test]
    fn loading_a_directory_that_was_never_saved_to_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = Store::new(dir.path()).load();
        assert!(loaded.tabs.is_empty());
        assert!(
            !loaded.index_recovered,
            "nothing to recover, nothing to report"
        );
    }

    #[test]
    fn a_corrupt_index_still_recovers_every_buffers_text_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "alpha"), pending(1, "beta")], 1, 2);

        fs::write(dir.path().join(INDEX_FILE), b"not json at all").unwrap();

        let loaded = store.load();
        assert!(loaded.index_recovered);
        let texts: Vec<&str> = loaded.tabs.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["alpha", "beta"]);
        // Layout is gone, not carried over from the corrupted index.
        assert_eq!(loaded.active, 0);
        assert_eq!(loaded.tabs[0].cursor, (0, 0));
    }

    #[test]
    fn an_index_from_a_newer_format_version_recovers_from_buffers_like_a_corrupt_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "alpha"), pending(1, "beta")], 1, 2);

        // Hand-edit the saved index's `format_version` to one this
        // build doesn't know how to read — same fallback path as a
        // genuinely corrupt index, not a panic or silently-wrong data.
        let bytes = fs::read(dir.path().join(INDEX_FILE)).unwrap();
        let mut index: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        index["format_version"] = serde_json::json!(FORMAT_VERSION + 1);
        fs::write(dir.path().join(INDEX_FILE), index.to_string()).unwrap();

        let loaded = store.load();
        assert!(loaded.index_recovered);
        let texts: Vec<&str> = loaded.tabs.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["alpha", "beta"]);
        assert_eq!(
            loaded.active, 0,
            "layout is not carried over from a version it can't read"
        );
    }

    #[test]
    fn a_missing_index_with_surviving_buffer_files_still_recovers_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "only one")], 0, 1);
        fs::remove_file(dir.path().join(INDEX_FILE)).unwrap();

        let loaded = store.load();
        assert!(loaded.index_recovered);
        assert_eq!(loaded.tabs.len(), 1);
        assert_eq!(loaded.tabs[0].text, "only one");
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temp_files_behind() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "hello")], 0, 1);

        let names: Vec<String> = fs::read_dir(dir.path().join(BUFFERS_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["0.txt"]);
        assert!(dir.path().join(INDEX_FILE).is_file());
    }

    #[test]
    fn a_closed_tab_buffer_file_is_pruned_on_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "first"), pending(1, "second")], 0, 2);
        store.save(&[pending(1, "second")], 0, 2);

        let names: Vec<String> = fs::read_dir(dir.path().join(BUFFERS_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["1.txt"]);
    }

    #[test]
    fn save_then_load_round_trips_a_tabs_file_path() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("notes.txt");
        fs::write(&file, b"on disk").unwrap();
        let mut tab = pending(0, "in buffer");
        tab.path = Some(file.clone());
        store.save(&[tab], 0, 1);

        let loaded = store.load();
        assert_eq!(loaded.tabs[0].path.as_deref(), Some(file.as_path()));
        assert!(
            !loaded.tabs[0].missing,
            "the file still exists, so it isn't missing"
        );
    }

    #[test]
    fn a_tabs_file_that_vanished_is_restored_as_missing_with_its_text_intact() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("gone.txt");
        fs::write(&file, b"original").unwrap();
        let mut tab = pending(0, "edited but never saved to disk");
        tab.path = Some(file.clone());
        store.save(&[tab], 0, 1);

        fs::remove_file(&file).unwrap();

        let loaded = store.load();
        assert!(
            loaded.tabs[0].missing,
            "the file is gone, so this is missing"
        );
        assert_eq!(loaded.tabs[0].text, "edited but never saved to disk");
    }

    #[test]
    fn save_then_load_round_trips_a_tabs_modified_flag() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut tab = pending(0, "unsaved edit");
        tab.modified = true;
        store.save(&[tab], 0, 1);

        let loaded = store.load();
        assert!(
            loaded.tabs[0].modified,
            "a modified tab's flag must round-trip so a restore can tell it \
             apart from a clean one with no undo tree to show that"
        );
    }

    #[test]
    fn a_tab_with_no_path_round_trips_as_a_plain_scratchpad() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "no file")], 0, 1);

        let loaded = store.load();
        assert_eq!(loaded.tabs[0].path, None);
        assert!(!loaded.tabs[0].missing);
    }

    #[test]
    fn debounce_gate_flushes_only_once_the_delay_has_elapsed_since_the_last_edit() {
        let base = Instant::now();
        let mut gate = DebounceGate::new(Duration::from_millis(500), Duration::from_secs(60));
        assert!(!gate.is_dirty());

        gate.mark_dirty(base);
        assert!(!gate.should_flush(base + Duration::from_millis(100)));
        assert!(gate.should_flush(base + Duration::from_millis(500)));

        // A later edit pushes the deadline out again.
        gate.mark_dirty(base + Duration::from_millis(100));
        assert!(!gate.should_flush(base + Duration::from_millis(500)));
        assert!(gate.should_flush(base + Duration::from_millis(600)));

        gate.clear();
        assert!(!gate.is_dirty());
        assert!(!gate.should_flush(base + Duration::from_millis(999_999)));
    }

    #[test]
    fn debounce_gate_flushes_at_max_wait_even_under_continuous_edits() {
        let base = Instant::now();
        let mut gate = DebounceGate::new(Duration::from_millis(500), Duration::from_secs(2));
        gate.mark_dirty(base);

        // Keep re-dirtying faster than `delay` apart, every 300ms up to
        // (but not past) `max_wait` — on its own this would push the
        // debounce deadline out forever.
        for step in 1..=5 {
            let now = base + Duration::from_millis(300 * step);
            gate.mark_dirty(now);
            assert!(
                !gate.should_flush(now),
                "max_wait hasn't elapsed yet, and the debounce keeps getting pushed out"
            );
        }

        // `max_wait` since the *first* mark_dirty in this burst (`base`)
        // forces a flush even though edits are still arriving under
        // `delay` apart.
        let now = base + Duration::from_millis(2_100);
        gate.mark_dirty(now);
        assert!(
            gate.should_flush(now),
            "max_wait since the burst's first edit must force a flush"
        );
    }

    #[test]
    fn debounce_gate_max_wait_restarts_after_a_clear() {
        let base = Instant::now();
        let mut gate = DebounceGate::new(Duration::from_millis(500), Duration::from_secs(2));
        gate.mark_dirty(base);
        gate.clear();

        // A fresh burst gets its own max_wait window, not one measured
        // from the previous burst's first edit.
        let restart = base + Duration::from_secs(10);
        gate.mark_dirty(restart);
        assert!(!gate.should_flush(restart + Duration::from_millis(100)));
    }

    #[test]
    fn save_with_layout_then_load_round_trips_the_pane_tree() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut layout = PaneLayout::new(vec![0, 1], 0);
        let root = layout.panes()[0].id;
        layout
            .split_pane(root, 1, crate::layout::SplitDirection::Horizontal, false)
            .unwrap();

        store.save_with_layout(
            &[pending(0, "left"), pending(1, "right")],
            0,
            2,
            Some(&layout),
        );

        let loaded = store.load();
        assert_eq!(
            loaded.layout.as_ref(),
            Some(&layout),
            "the saved pane tree, tab lists and active tabs must round-trip exactly"
        );
    }

    #[test]
    fn save_with_no_layout_round_trips_as_no_layout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&[pending(0, "only tab")], 0, 1);

        let loaded = store.load();
        assert_eq!(
            loaded.layout, None,
            "plain save() never names a layout, so there is none to restore"
        );
    }

    #[test]
    fn a_v1_index_with_no_layout_key_loads_as_not_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        fs::create_dir_all(dir.path().join(BUFFERS_DIR)).unwrap();
        fs::write(dir.path().join(BUFFERS_DIR).join("0.txt"), b"first").unwrap();
        fs::write(dir.path().join(BUFFERS_DIR).join("1.txt"), b"second").unwrap();

        // Shaped exactly like an index written before `layout` existed:
        // `format_version: 1` and no `layout` key at all.
        let v1_index = serde_json::json!({
            "format_version": 1,
            "active": 1,
            "next_id": 2,
            "tabs": [
                {
                    "id": 0,
                    "encoding": "utf8",
                    "line_ending_default": "lf",
                    "line_ending_observed": ["lf"],
                    "cursor_line": 1,
                    "cursor_col": 2,
                    "scroll_top": 3,
                    "scroll_left": 4,
                },
                {
                    "id": 1,
                    "encoding": "utf8",
                    "line_ending_default": "lf",
                    "line_ending_observed": ["lf"],
                    "cursor_line": 0,
                    "cursor_col": 0,
                    "scroll_top": 0,
                    "scroll_left": 0,
                },
            ],
        });
        fs::write(dir.path().join(INDEX_FILE), v1_index.to_string()).unwrap();

        let loaded = store.load();
        assert!(
            !loaded.index_recovered,
            "a v1 index deserializes cleanly into the v2 shape, so this isn't a recovery"
        );
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.tabs[0].text, "first");
        assert_eq!(loaded.tabs[0].cursor, (1, 2));
        assert_eq!(loaded.tabs[1].text, "second");
        assert_eq!(loaded.layout, None, "a v1 index never named a layout");
    }

    #[test]
    fn a_corrupt_index_recovers_buffers_with_no_layout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let layout = PaneLayout::new(vec![0], 0);
        store.save_with_layout(&[pending(0, "alpha")], 0, 1, Some(&layout));

        fs::write(dir.path().join(INDEX_FILE), b"not json at all").unwrap();

        let loaded = store.load();
        assert!(loaded.index_recovered);
        assert_eq!(
            loaded.layout, None,
            "a layout can't be recovered from buffer files alone"
        );
    }
}

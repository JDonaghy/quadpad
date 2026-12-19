//! quadpad's app skeleton: one window, a tab strip of scratchpads, VS
//! Code keys.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Instant;

use quadraui::app::{
    Command, EditorInput, EditorWidget, Node, Run, View, column, row, status_bar, text, widget,
};
use quadraui::{
    Accelerator, AcceleratorId, AcceleratorScope, AppLogic, Backend, Color, DialogSeverity,
    FR_PANEL_WIDTH, FileDialogOptions, FindReplaceEvent, FindReplaceField, FindReplacePanel,
    FindReplaceToggle, FrameTree, Key, KeyBinding, Markdown, MessageDialogButton,
    MessageDialogOptions, Modifiers, NamedKey, Reaction, Rect, ScreenLayout, StatusBarEvent,
    StatusBarSegment, Surface, TabBar, TabBarEvent, TabBarGlyphs, TabItem, TextDisplayEvent,
    UiEvent, WidgetId, Workspace,
};
use quadraui_editor::{Keymap, UndoKind, VimKeymap, VsCodeKeymap};
use quadraui_text::{Edit, Pos, Selection, Selections};

use crate::encoding::{DecodedText, Encoding, LineEndings};
use crate::find;
use crate::persistence::{self, DebounceGate, Loaded, PendingTab, Store};
use crate::settings::{self, KeymapSetting, LoadOutcome, Settings};

/// Shown above the tab strip when [`Scratchpad::from_restored`] had to
/// fall back to scanning `buffers/` directly — see
/// [`persistence::Loaded::index_recovered`]'s doc for when that
/// happens. Stays up for the rest of the session; there is no dismiss
/// flow yet.
const RECOVERY_NOTICE: &str = "Your tab layout couldn't be restored (the saved index was damaged), but your text was recovered.";

/// Shown above the tab strip while the active tab's [`Tab::conflict`] is
/// set — a focus check found its file changed on disk while it still
/// had unsaved edits, so per CLAUDE.md's "never overwrite either side"
/// neither this tab's text nor the file was touched. Stays up until the
/// next save (which overwrites the disk copy) or the next focus check
/// that finds the file unchanged again.
const EXTERNAL_CHANGE_WARNING: &str = "This file changed on disk since you opened it, and this tab has unsaved edits — neither has been touched. Save to overwrite the disk copy with yours.";

/// Whether `event` is a tab-bar click (activate or close) that
/// [`quadraui`]'s runtime already moved keyboard focus away from the
/// editor for — see [`QuadpadApp::handle`].
fn moves_focus_off_editor(event: &UiEvent) -> bool {
    matches!(
        event,
        UiEvent::TabBar(id, TabBarEvent::TabActivated { .. } | TabBarEvent::TabClosed { .. })
            if *id == WidgetId::new(TAB_BAR_ID)
    )
}

/// Whether `a` and `b` name the same file, for deduping an open request
/// against an already-open tab (see [`Scratchpad::tab_index_for_path`]).
/// Canonicalising both sides handles a relative argument against a
/// restored tab's absolute path, and a `..`/symlink detour either might
/// take; when either side can't be canonicalised (the file is gone, or
/// was never written — [`Tab::missing`], or a brand new path that
/// doesn't exist yet), falls back to plain equality so two identical
/// not-yet-existing paths still match.
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Resolves `path` against the current working directory before it is
/// ever stored in a [`Tab`] or persisted by [`persistence::Store`] — a
/// relative command-line argument like `notes.txt` must not survive as
/// relative, because [`Store::save`] writes it into the index verbatim
/// and the next launch's cwd (or a restore after the index is read back)
/// has no reason to match the one it was opened from. [`std::path::absolute`]
/// resolves `.`/`..` lexically against the cwd without touching the
/// filesystem, so it works for a path that doesn't exist yet and never
/// fails on a sane cwd; an already-absolute `path` passes back through
/// essentially unchanged. Falls back to the original `path` on the one
/// remaining failure mode (the cwd itself is gone) rather than refusing
/// to open the file at all.
fn absolute_path(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Addresses the editor widget for whichever tab is active. Every tab's
/// `EditorWidget` is built with this same id: only the active tab's is
/// ever placed in the view tree, so there is never a collision, and
/// reusing one id means the backend's keyboard focus (set once, in
/// [`QuadpadApp::setup`]) survives a Ctrl+Tab/Ctrl+N tab switch untouched
/// — the newly active tab is already the widget that id resolves to on
/// the next frame. A tab-bar *click* is the one case this doesn't cover
/// on its own: `TabBar::handle` moves keyboard focus to the tab strip
/// itself, so [`QuadpadApp::handle`] hands it back to this id after
/// every `TabActivated`/`TabClosed`.
const EDITOR_ID: &str = "quadpad:editor";

/// Addresses the tab strip shown above the editor — exported so a
/// black-box test can locate it for `TuiDriver`/`GtkDriver`'s
/// `tab_center`/`tab_close_center`.
pub const TAB_BAR_ID: &str = "quadpad:tabs";

/// Addresses the status bar shown below the editor.
const STATUS_BAR_ID: &str = "quadpad:status-bar";

/// Addresses the Ctrl+F/Ctrl+H find/replace overlay.
const FIND_REPLACE_ID: &str = "quadpad:find-replace";

/// Addresses the Ctrl+Shift+V markdown preview pane shown beside the
/// editor — one [`quadraui::Markdown`] widget, rebuilt every frame from
/// the active tab's own text, so it never needs a manual refresh.
const PREVIEW_ID: &str = "quadpad:preview";

/// Id of the Ctrl+Shift+V accelerator [`QuadpadApp::setup`] registers —
/// see that registration's doc for why this toggle has to go through
/// [`quadraui::Backend::register_accelerator`] rather than a bespoke
/// `KeyPressed`-matching method like every other shortcut in this file.
const PREVIEW_ACCELERATOR_ID: &str = "quadpad.togglePreview";

/// Addresses the status bar's line-ending segment: clicking it cycles
/// the active tab's line ending (CRLF → LF → CR → CRLF).
const LINE_ENDING_ACTION_ID: &str = "quadpad:status:line-ending";

/// Addresses the status bar's keymap segment: clicking it switches
/// between the VS Code and Vim keymaps and writes the choice to the
/// settings file.
const KEYMAP_ACTION_ID: &str = "quadpad:status:keymap";

/// Shown above the tab strip while the settings file can't be read or
/// parsed; `{}` is the reason. Cleared the next time the file reads
/// cleanly (on window focus) or the keymap is switched from the status
/// bar, which rewrites the file.
fn settings_notice(reason: &str) -> String {
    format!(
        "Your settings file couldn't be read ({reason}), so defaults are in use. Your text is unaffected."
    )
}

/// Button ids for [`QuadpadApp::confirm_close`]'s Save/Don't Save/Cancel
/// prompt — compared against [`quadraui::MessageDialogChoice`] rather
/// than matched by label, so a future relabel can't desync the choice.
const CLOSE_SAVE_BUTTON_ID: &str = "quadpad:dialog:close:save";
const CLOSE_DONT_SAVE_BUTTON_ID: &str = "quadpad:dialog:close:dont-save";
const CLOSE_CANCEL_BUTTON_ID: &str = "quadpad:dialog:close:cancel";

/// Foreground/background used for every status bar segment. Flat colours
/// for now; a themed status bar is a follow-up.
const STATUS_FG: Color = Color::rgb(220, 220, 220);
const STATUS_BG: Color = Color::rgb(0, 90, 158);

/// The label every scratchpad tab shows. Ctrl+N opens an unnamed
/// scratchpad, and there is no save flow yet to give one a real name.
const UNTITLED: &str = "Untitled";

/// Ctrl+Plus/Ctrl+Minus's step size, in points, for
/// [`QuadpadApp::apply_zoom`].
const ZOOM_STEP_PT: f32 = 1.0;

/// [`QuadpadApp::apply_zoom`]'s floor — small enough to still read as
/// "zoomed out", never all the way to an unreadable sliver.
const ZOOM_MIN_PT: f32 = 6.0;

/// [`QuadpadApp::apply_zoom`]'s ceiling — generous, but not so large a
/// repeated Ctrl+Plus could grow the font past what any real window
/// could usefully show a line of.
const ZOOM_MAX_PT: f32 = 96.0;

/// One scratchpad tab's own editing session, independent of every other
/// tab's.
struct Tab {
    /// Stable across this tab's whole lifetime — [`persistence::Store`]
    /// uses it as the buffer file's name, so renaming it is not an
    /// option once a tab has ever been saved. Assigned by
    /// [`Scratchpad::next_id`], never reused within one run.
    id: u64,
    editor: EditorWidget,
    /// The encoding this tab's text was decoded as (or `Utf8`, for a
    /// plain scratchpad) — [`Self::encode_bytes`] writes it back the same
    /// way on save.
    encoding: Encoding,
    /// This tab's line-ending state. Kept in sync with the document's
    /// line count after every edit — see [`Scratchpad::update`].
    line_endings: LineEndings,
    /// The file this tab is backed by, if it was opened from (or saved
    /// to) one — `None` for a plain scratchpad. Drives the tab strip's
    /// label (see [`Self::display_name`]) and, via
    /// [`Scratchpad::snapshot`], what [`persistence::Store`] saves it
    /// under.
    path: Option<PathBuf>,
    /// `path` is `Some` but the file is gone from disk — set from
    /// [`Self::from_restored`] (see [`persistence::RestoredTab::missing`]'s
    /// doc for when) and re-checked on every `WindowFocused(true)` by
    /// [`Self::check_external_change`], which clears it the moment the
    /// file can be read again, reloaded or not (a conflict still clears
    /// it too, since the file existing with different content is not
    /// "missing" either). Also cleared the next time this tab saves
    /// successfully (see [`Self::mark_saved`]), which writes the file
    /// back into existence at that same path.
    missing: bool,
    /// Set by [`Self::check_external_change`] when a focus check finds
    /// the file changed on disk while this tab still has unsaved edits —
    /// neither side is safe to overwrite automatically, so this just
    /// flags it for [`Scratchpad::view`]'s warning banner. Cleared by
    /// [`Self::mark_saved`] (saving resolves the conflict by overwriting
    /// the disk copy) and by the next focus check that finds the file
    /// unchanged again.
    conflict: bool,
    /// This tab's text as of the last time it was known to match the
    /// real file at [`Self::path`] — set on open ([`Self::from_opened`]),
    /// restore ([`Self::from_restored`] — the persisted snapshot itself,
    /// for an unmodified tab, since that snapshot *is* the last known
    /// disk text; see that function's doc for the modified case, which
    /// has no such baseline), save ([`Self::mark_saved`]) and reload
    /// ([`Self::check_external_change`]). `None` for a plain scratchpad,
    /// a restored tab that was modified when the app last closed, or
    /// whenever the file can't currently be read.
    /// [`Self::check_external_change`] compares this against a fresh
    /// read to tell "the file changed since quadpad last looked" from
    /// "this tab merely has unsaved edits", which a straight
    /// buffer-vs-disk comparison can't: a modified buffer always differs
    /// from disk, changed or not.
    known_disk_text: Option<String>,
    /// The document's own undo-tree position (see
    /// [`quadraui_editor::Document::undo_tree_current_id`]) as of the
    /// last successful save — [`Self::is_modified`]'s clean point.
    /// Normalised against `None` (no edit has ever committed, so there
    /// is no tree yet) comparing equal to `Some(0)` (the tree's root),
    /// since both represent this tab's content before its first edit:
    /// a tab saved before ever being edited, then edited and undone all
    /// the way back, is clean again either way.
    saved_node_id: Option<usize>,
    /// Set from a restored tab's persisted modified flag (see
    /// [`persistence::RestoredTab::modified`]) when there is no undo
    /// tree at all yet to compare [`Self::saved_node_id`] against —
    /// restoring undo history is out of scope, so a tab whose text
    /// differed from its file when the app last closed has nothing in
    /// [`Self::document`] to show that. Cleared by the next successful
    /// [`Self::mark_saved`].
    restored_dirty: bool,
    /// Whether Ctrl+Shift+V's markdown preview pane is open for this tab
    /// (#16) — per tab, like [`Self::line_endings`], so switching tabs
    /// doesn't carry one tab's preview state onto another's. Not
    /// persisted: a restored tab always starts with the preview closed.
    preview_visible: bool,
    /// The preview pane's own scroll offset (lines scrolled off the
    /// top), for [`Scratchpad::preview_node`] — [`quadraui::Markdown`]'s
    /// `scroll_offset` is app-owned, so this is where the host keeps it
    /// between frames.
    preview_scroll: usize,
}

/// A fresh keymap of kind `keymap`, for a new editor or a runtime switch.
fn make_keymap(keymap: KeymapSetting) -> Box<dyn Keymap> {
    match keymap {
        KeymapSetting::Vscode => Box::new(VsCodeKeymap::new(Default::default())),
        KeymapSetting::Vim => Box::new(VimKeymap::new(Default::default())),
    }
}

/// The [`KeymapSetting`] matching `editor`'s active keymap.
fn keymap_of(editor: &EditorWidget) -> KeymapSetting {
    match editor.keymap_name() {
        "vim" => KeymapSetting::Vim,
        _ => KeymapSetting::Vscode,
    }
}

/// A fresh editor session on `text` driven by `keymap`, with
/// [`UndoKind::Tree`] rather than [`EditorWidget::vscode`]'s own
/// [`UndoKind::Linear`] default: `Ctrl+Z`/`Ctrl+Y` behave identically
/// either way (both just step [`quadraui_editor::Document::undo`]/
/// [`redo`](quadraui_editor::Document::redo)), but only the tree backend
/// keeps every node — including ones a later edit abandons — reachable
/// by a stable id, which is what lets [`Tab::is_modified`] compare the
/// document's position across a save without [`Tab::mark_saved`] ever
/// having to clear undo history to fake a clean state.
fn new_editor(text: &str, keymap: KeymapSetting) -> EditorWidget {
    EditorWidget::new_with_undo_kind(EDITOR_ID, text, make_keymap(keymap), UndoKind::Tree)
}

impl Tab {
    fn new(id: u64, keymap: KeymapSetting) -> Self {
        Self {
            id,
            editor: new_editor("", keymap),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
            path: None,
            missing: false,
            conflict: false,
            known_disk_text: None,
            saved_node_id: None,
            restored_dirty: false,
            preview_visible: false,
            preview_scroll: 0,
        }
    }

    /// A new tab opened from a real file: `decoded`'s text, encoding and
    /// line endings seeded straight in, with no undo history — like
    /// [`Self::new`]'s empty document, so the tab starts out clean (see
    /// [`Self::is_modified`]) until the user actually edits it.
    /// [`Self::known_disk_text`] starts out as this same text, since it
    /// is, right now, exactly what's on disk.
    fn from_opened(id: u64, path: PathBuf, decoded: DecodedText, keymap: KeymapSetting) -> Self {
        let editor = new_editor(&decoded.text, keymap);
        Self {
            id,
            editor,
            encoding: decoded.encoding,
            line_endings: decoded.endings,
            path: Some(path),
            missing: false,
            conflict: false,
            known_disk_text: Some(decoded.text),
            saved_node_id: None,
            restored_dirty: false,
            preview_visible: false,
            preview_scroll: 0,
        }
    }

    /// Rebuilds a tab from what [`persistence::Store::load`] restored:
    /// the document seeded with its saved text (so, like
    /// [`Self::new`]'s empty document, it starts with no undo history —
    /// restoring that is explicitly out of scope), then its cursor and
    /// scroll position put back, both clamped to the restored text in
    /// case it shrank somehow between saves. [`Self::restored_dirty`]
    /// carries over whether this tab still had unsaved edits when the
    /// app last closed, since the fresh document here has no undo tree
    /// of its own to show that.
    ///
    /// [`Self::known_disk_text`] comes from the snapshot itself, *not* a
    /// fresh disk read, when `restored.modified` is false: an unmodified
    /// tab was clean when it was last persisted, so its saved text
    /// already equals what was on disk at that moment, and is exactly
    /// the baseline the first post-restore [`Self::check_external_change`]
    /// needs to notice a change made while quadpad wasn't running at
    /// all. Reading the file fresh here instead would make that read
    /// the baseline, and the very next focus check would then compare
    /// disk against itself and always find "unchanged" — silently
    /// missing the most common real case, editing the file in another
    /// program while quadpad is closed.
    ///
    /// A *modified* snapshot has no such baseline: its text is this
    /// tab's own unsaved edit, not what was on disk, and nothing persists
    /// what was last known to be on disk at the time it was written. So
    /// `known_disk_text` stays `None` here, and this tab can't detect an
    /// external change until it next saves or is edited back to clean —
    /// an accepted gap, not fixed by this function.
    fn from_restored(restored: persistence::RestoredTab, keymap: KeymapSetting) -> Self {
        let known_disk_text = (!restored.modified).then(|| restored.text.clone());
        let mut tab = Self {
            id: restored.id,
            editor: new_editor(&restored.text, keymap),
            encoding: restored.encoding,
            line_endings: restored.line_endings,
            path: restored.path,
            missing: restored.missing,
            conflict: false,
            known_disk_text,
            saved_node_id: None,
            restored_dirty: restored.modified,
            preview_visible: false,
            preview_scroll: 0,
        };
        let (line, col) = tab.clamp_pos(restored.cursor);
        let (scroll_top, scroll_left) = tab.clamp_pos(restored.scroll);
        let view_id = tab.editor.view_id();
        if let Some(view) = tab.editor.session_mut().view_mut(view_id) {
            view.set_selections(Selections::cursor(Pos::new(line, col)));
            view.set_scroll(scroll_top, scroll_left);
        }
        tab
    }

    /// Clamps `pos` to a line/column this tab's current document can
    /// actually hold.
    fn clamp_pos(&self, pos: (usize, usize)) -> (usize, usize) {
        let Some(doc) = self.document() else {
            return (0, 0);
        };
        let line = pos.0.min(doc.line_count().saturating_sub(1));
        let col_limit = doc.line(line).map(|l| l.chars().count()).unwrap_or(0);
        (line, pos.1.min(col_limit))
    }

    /// This tab's cursor position, for [`Scratchpad::snapshot`].
    fn cursor(&self) -> (usize, usize) {
        self.editor
            .selections()
            .map(|s| {
                let head = s.primary().head;
                (head.line, head.col)
            })
            .unwrap_or((0, 0))
    }

    /// This tab's scroll position, for [`Scratchpad::snapshot`].
    fn scroll(&self) -> (usize, usize) {
        self.editor
            .session()
            .view(self.editor.view_id())
            .map(|v| (v.scroll_top(), v.scroll_left()))
            .unwrap_or((0, 0))
    }

    /// Whether this tab has unsaved edits, for the tab strip's modified
    /// marker and [`Scratchpad::close_tab`]'s refusal to discard one:
    /// true from the first edit since the last save until undone all
    /// the way back to it — comparing the document's own undo-tree
    /// position to [`Self::saved_node_id`] (see its doc for the `None`/
    /// `Some(0)` normalisation) rather than
    /// [`quadraui_editor::Document::can_undo`], which only ever answers
    /// "since this tab opened", not "since it was last saved".
    /// [`Self::restored_dirty`] overrides this when there's no tree yet
    /// to compare at all.
    fn is_modified(&self) -> bool {
        if self.restored_dirty {
            return true;
        }
        let current = self.document().and_then(|doc| doc.undo_tree_current_id());
        current.unwrap_or(0) != self.saved_node_id.unwrap_or(0)
    }

    /// The active document behind this tab's single view, if the session
    /// still holds both — always `Some` in practice, since nothing in
    /// this crate ever removes a tab's own view or document.
    fn document(&self) -> Option<&quadraui_editor::Document> {
        let session = self.editor.session();
        session
            .view(self.editor.view_id())
            .and_then(|view| session.document(view.document()))
    }

    /// [`Self::document`], mutable — for a find/replace edit
    /// [`EditorWidget`] has no method of its own for, the same seam
    /// [`EditorWidget::session_mut`]'s own doc points a host at.
    fn document_mut(&mut self) -> Option<&mut quadraui_editor::Document> {
        let view_id = self.editor.view_id();
        let doc_id = self.editor.session().view(view_id)?.document();
        self.editor.session_mut().document_mut(doc_id)
    }

    /// This tab's primary cursor position, for the find/replace overlay's
    /// own search-from point.
    fn cursor_pos(&self) -> Pos {
        let (line, col) = self.cursor();
        Pos::new(line, col)
    }

    /// Selects `range` and scrolls just far enough to show its start —
    /// how the find/replace overlay highlights and moves to a match.
    fn select_range(&mut self, start: Pos, end: Pos) {
        let view_id = self.editor.view_id();
        let Some(view) = self.editor.session_mut().view_mut(view_id) else {
            return;
        };
        view.set_selections(Selections::single(Selection::new(start, end)));
        let (rows, cols) = view.viewport_size();
        let top = quadraui::behaviour::scroll::ensure_visible(view.scroll_top(), rows, start.line);
        let left = quadraui::behaviour::scroll::ensure_visible(view.scroll_left(), cols, start.col);
        view.set_scroll(top, left);
    }

    /// F5's "insert date/time" (#13): inserts `text` at the cursor as
    /// one undo step (a single [`Edit::insert`] already commits as one,
    /// unlike [`find::replace_all`]'s multi-edit group), then moves the
    /// cursor to just past it — `text` is never multi-line here (a
    /// timestamp has no newline), so only the column moves. A no-op if
    /// the insert itself fails (e.g. [`Self::document_mut`] somehow
    /// finds nothing to edit).
    fn insert_text_at_cursor(&mut self, text: &str) {
        let pos = self.cursor_pos();
        let Some(doc) = self.document_mut() else {
            return;
        };
        if doc.apply(Edit::insert(pos, text)).is_err() {
            return;
        }
        let chars = text.chars().count();
        let view_id = self.editor.view_id();
        if let Some(view) = self.editor.session_mut().view_mut(view_id) {
            view.set_selections(Selections::cursor(Pos::new(pos.line, pos.col + chars)));
        }
        self.resync_line_endings();
    }

    /// Keeps [`Self::line_endings`]'s per-break count matching the
    /// document's current line count — called after every edit.
    fn resync_line_endings(&mut self) {
        let line_count = self.document().map(|doc| doc.line_count()).unwrap_or(1);
        self.line_endings.sync_line_breaks(line_count);
    }

    /// The tab strip's label: [`UNTITLED`] for a plain scratchpad, else
    /// [`Self::path`]'s file name — with a `(missing)` marker appended
    /// while [`Self::missing`] is set, so a tab whose file disappeared
    /// between launches still reads as exactly that rather than a dead
    /// end the user has to discover by trying to save.
    fn display_name(&self) -> String {
        let Some(path) = &self.path else {
            return UNTITLED.to_string();
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        if self.missing {
            format!("{name} (missing)")
        } else {
            name
        }
    }

    /// This tab's current text, encoded back into the bytes
    /// [`persistence::save_file`] writes — [`Self::encoding`] and
    /// [`Self::line_endings`] put back exactly what [`crate::encoding::decode`]
    /// stripped off on open, so a round trip through Ctrl+O then Ctrl+S
    /// changes nothing it didn't itself edit.
    fn encode_bytes(&self) -> Vec<u8> {
        crate::encoding::encode(&DecodedText {
            encoding: self.encoding,
            text: self.editor.text(),
            endings: self.line_endings.clone(),
        })
    }

    /// Ctrl+S/Ctrl+Shift+S, once the bytes are actually on disk at
    /// `path`: records it as this tab's file (so the next Ctrl+S has
    /// somewhere to go with no dialog), clears [`Self::restored_dirty`]
    /// and records the document's current undo-tree position as the new
    /// clean point for [`Self::is_modified`] — never touching undo
    /// history itself, so everything typed before this save stays
    /// undoable after it, unlike clearing it to fake a clean state would
    /// — and clears [`Self::missing`] and [`Self::conflict`], since a
    /// save just wrote the file back into existence at that same path,
    /// resolving any conflict by overwriting whatever was there.
    fn mark_saved(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.missing = false;
        self.conflict = false;
        self.restored_dirty = false;
        self.saved_node_id = self.document().and_then(|doc| doc.undo_tree_current_id());
        self.known_disk_text = Some(self.editor.text());
    }

    /// `QuadpadApp::handle`'s `WindowFocused(true)` response, for one
    /// tab: does nothing for a plain scratchpad ([`Self::path`] is
    /// `None`) or a file this process can't currently read (treated the
    /// same as [`Self::missing`] — a transient read error reads the same
    /// as "gone" either way, and the next focus check tries again).
    /// Otherwise compares a fresh decode against [`Self::known_disk_text`]:
    /// unchanged clears [`Self::conflict`] too (a reverted external edit
    /// is unchanged again, by this same comparison, so the warning banner
    /// should not outlive it); changed while this tab has no unsaved
    /// edits reloads it in place (the new text becomes both the live
    /// document and the new clean point, like [`Self::from_opened`],
    /// with the cursor and scroll clamped back to where they were rather
    /// than reset to the top, same as [`Self::from_restored`]); changed
    /// while this tab has unsaved edits leaves both sides alone and only
    /// sets [`Self::conflict`], per CLAUDE.md's "never overwrite either
    /// side".
    fn check_external_change(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Ok(bytes) = persistence::read_file(&path) else {
            self.missing = true;
            return;
        };
        let Ok(decoded) = crate::encoding::decode(&bytes) else {
            // Nothing safe to do with content `decode` now refuses —
            // Ctrl+O's own failure dialog is where a user discovers why,
            // if they go looking for this file again.
            return;
        };
        if self.known_disk_text.as_deref() == Some(decoded.text.as_str()) {
            self.missing = false;
            self.conflict = false;
            return;
        }
        if self.is_modified() {
            self.missing = false;
            self.conflict = true;
            return;
        }
        let cursor = self.cursor();
        let scroll = self.scroll();
        self.editor = new_editor(&decoded.text, keymap_of(&self.editor));
        self.encoding = decoded.encoding;
        self.line_endings = decoded.endings;
        self.missing = false;
        self.conflict = false;
        self.saved_node_id = None;
        self.restored_dirty = false;
        self.known_disk_text = Some(decoded.text);
        let (line, col) = self.clamp_pos(cursor);
        let (scroll_top, scroll_left) = self.clamp_pos(scroll);
        let view_id = self.editor.view_id();
        if let Some(view) = self.editor.session_mut().view_mut(view_id) {
            view.set_selections(Selections::cursor(Pos::new(line, col)));
            view.set_scroll(scroll_top, scroll_left);
        }
    }
}

/// One message the view's handlers report.
enum ScratchpadMsg {
    /// An input for the active tab's editor.
    Editor(EditorInput),
    /// Clicking a tab (or its own keyboard focus moving) made it active.
    TabActivated(usize),
    /// Clicking a tab's close button.
    TabClosed(usize),
    /// Ctrl+N: a new unnamed scratchpad.
    NewTab,
    /// Ctrl+W: close the active tab.
    CloseActiveTab,
    /// Ctrl+Tab / Ctrl+Shift+Tab: cycle the active tab by this many
    /// positions, wrapping at both ends.
    CycleTab(isize),
    /// Clicking the status bar's line-ending segment: cycles the active
    /// tab's ending CRLF → LF → CR → CRLF.
    CycleLineEnding,
    /// The markdown preview pane reported a scroll — see
    /// [`Tab::preview_scroll`].
    PreviewScrolled(usize),
}

/// The tab strip and editor shown in the window: one [`Tab`] per
/// scratchpad, exactly one active, switched/closed/created with
/// Ctrl+Tab/clicking/Ctrl+W/Ctrl+N. [`Scratchpad::close_tab`] refuses a
/// modified tab outright — [`QuadpadApp::request_close_tab`] is what
/// asks to save first instead, so no text is ever discarded silently.
struct Scratchpad {
    tabs: Vec<Tab>,
    active: usize,
    /// The id [`Tab::new`] gives the next tab opened, scratchpad- or
    /// restore-created alike — never reused within one run, even across
    /// closes, so a stale [`persistence::Store`] write racing a close
    /// can't ever land on a freshly reused id.
    next_id: u64,
    /// Set once, from [`Self::from_restored`], when the saved index
    /// couldn't be read — see [`RECOVERY_NOTICE`] and
    /// [`persistence::Loaded::index_recovered`]'s doc.
    recovery_notice: Option<&'static str>,
    /// The keymap every tab's editor is driven by — new tabs start with
    /// it, and [`Self::set_keymap`] switches every open tab to a new one.
    keymap: KeymapSetting,
    /// Set while the settings file can't be read — see
    /// [`settings_notice`].
    settings_notice: Option<String>,
}

impl Scratchpad {
    fn new(keymap: KeymapSetting) -> Self {
        Self {
            tabs: vec![Tab::new(0, keymap)],
            active: 0,
            next_id: 1,
            recovery_notice: None,
            keymap,
            settings_notice: None,
        }
    }

    /// Rebuilds from [`persistence::Store::load`]'s result — falls back
    /// to [`Self::new`]'s single empty tab if `loaded` found nothing to
    /// restore (a brand new data directory).
    fn from_restored(loaded: Loaded, keymap: KeymapSetting) -> Self {
        if loaded.tabs.is_empty() {
            return Self::new(keymap);
        }
        let tabs: Vec<Tab> = loaded
            .tabs
            .into_iter()
            .map(|restored| Tab::from_restored(restored, keymap))
            .collect();
        let active = loaded.active.min(tabs.len() - 1);
        Self {
            tabs,
            active,
            next_id: loaded.next_id,
            recovery_notice: loaded.index_recovered.then_some(RECOVERY_NOTICE),
            keymap,
            settings_notice: None,
        }
    }

    /// Switches every open tab (and every tab opened from now on) to
    /// `keymap`. [`EditorWidget::set_keymap`] keeps each view's own
    /// selections, so no tab's cursor or text moves; a tab already on
    /// `keymap` is left alone so a vim tab's mode isn't reset.
    fn set_keymap(&mut self, keymap: KeymapSetting) {
        self.keymap = keymap;
        for tab in &mut self.tabs {
            if keymap_of(&tab.editor) != keymap {
                tab.editor.set_keymap(make_keymap(keymap));
            }
        }
    }

    /// A snapshot of every tab's persisted state, in tab order, for
    /// [`persistence::Store::save`] — along with the active tab and the
    /// next id to hand out, so a restore after this snapshot picks up
    /// exactly where this run left off.
    fn snapshot(&self) -> (Vec<PendingTab>, usize, u64) {
        let tabs = self
            .tabs
            .iter()
            .map(|tab| PendingTab {
                id: tab.id,
                text: tab.editor.text(),
                encoding: tab.encoding,
                line_endings: tab.line_endings.clone(),
                cursor: tab.cursor(),
                scroll: tab.scroll(),
                path: tab.path.clone(),
                modified: tab.is_modified(),
            })
            .collect();
        (tabs, self.active, self.next_id)
    }

    fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Ctrl+N: opens a new unnamed scratchpad right after the active tab
    /// and makes it active. It starts empty — Notepad never carries the
    /// previous tab's text into a new one.
    fn open_tab(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.insert(self.active + 1, Tab::new(id, self.keymap));
        self.active += 1;
    }

    /// Ctrl+O, once a file was actually picked and decoded: opens it in
    /// a new tab right after the active one and makes it active — same
    /// placement as [`Self::open_tab`], just seeded with the file's
    /// content instead of starting empty.
    fn open_file_tab(&mut self, path: PathBuf, decoded: DecodedText) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.insert(
            self.active + 1,
            Tab::from_opened(id, path, decoded, self.keymap),
        );
        self.active += 1;
    }

    /// `QuadpadApp::handle`'s `WindowFocused(true)` response: checks
    /// every file-backed tab against its own file, not just the active
    /// one — see [`Tab::check_external_change`] for what each tab does
    /// with what it finds.
    fn check_external_changes(&mut self) {
        for tab in &mut self.tabs {
            tab.check_external_change();
        }
    }

    /// Makes the tab at `index` active, if it exists.
    fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// The index of the tab backed by `path`, if one is already open —
    /// via [`same_file`], so a relative argument and the absolute path a
    /// restored or previously-opened tab carries still match. Used by
    /// [`QuadpadApp::open_path`] so opening a file that's already open
    /// activates its tab instead of adding a duplicate.
    fn tab_index_for_path(&self, path: &std::path::Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.path.as_deref().is_some_and(|p| same_file(p, path)))
    }

    /// Activates the tab `delta` positions from the active one, wrapping
    /// at both ends.
    fn cycle(&mut self, delta: isize) {
        let len = self.tabs.len() as isize;
        if len == 0 {
            return;
        }
        let next = (self.active as isize + delta).rem_euclid(len);
        self.active = next as usize;
    }

    /// Whether the tab at `index` exists and has unsaved edits —
    /// [`QuadpadApp::request_close_tab`]'s check for whether a close
    /// needs to ask first. `false` for an out-of-range `index`, the same
    /// as [`Self::close_tab`]'s own bounds check, so a caller never has
    /// to check bounds twice.
    fn tab_is_modified(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(Tab::is_modified)
    }

    /// Closes the tab at `index`, unless it is the last remaining tab or
    /// its buffer has unsaved edits — refusing a modified close is what
    /// sends a click or Ctrl+W through
    /// [`QuadpadApp::request_close_tab`]'s save prompt instead, rather
    /// than discarding text silently. Returns whether the tab closed.
    ///
    /// Closing the active tab activates whichever tab slid into its
    /// index (its right-hand neighbour, or — when it was last — the new
    /// last tab, its left-hand neighbour), the same close-neighbour rule
    /// `quadraui::Workspace` documents.
    fn close_tab(&mut self, index: usize) -> bool {
        self.close_tab_inner(index, false)
    }

    /// [`Self::close_tab`], but closes a modified tab too — for after
    /// [`QuadpadApp::request_close_tab`]'s save prompt has already
    /// resolved (Don't Save discards the edit outright; Save calls this
    /// only once the write itself succeeded). Unlike [`Self::close_tab`],
    /// this never refuses the last remaining tab: closing it would leave
    /// zero tabs open, so it is replaced in place with a fresh, empty
    /// Untitled tab instead, which still discards the old text (and, on
    /// `Save`, leaves the just-written file's tab gone too) without ever
    /// going tabless.
    fn force_close_tab(&mut self, index: usize) -> bool {
        self.close_tab_inner(index, true)
    }

    /// [`Self::close_tab`]/[`Self::force_close_tab`]'s shared body —
    /// `force` skips the modified check the plain, prompt-free close
    /// still enforces, and also lets the last remaining tab be replaced
    /// by a fresh one in place rather than refused outright.
    fn close_tab_inner(&mut self, index: usize, force: bool) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        if self.tabs.len() <= 1 {
            if !force {
                return false;
            }
            let id = self.next_id;
            self.next_id += 1;
            self.tabs[index] = Tab::new(id, self.keymap);
            return true;
        }
        if !force && self.tabs[index].is_modified() {
            return false;
        }
        self.tabs.remove(index);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if self.active > index {
            self.active -= 1;
        }
        true
    }

    /// Display name of the active keymap, for the status bar's left
    /// segment: [`EditorWidget::keymap_name`] reports `"vscode"`/`"vim"`,
    /// matched here to the display spelling the status bar shows.
    fn keymap_display_name(&self) -> &'static str {
        match self.active_tab().editor.keymap_name() {
            "vim" => "Vim",
            _ => "VS Code",
        }
    }

    /// The tab strip shown above the editor: one [`TabItem`] per open
    /// tab, the active one flagged and the modified marker set from
    /// [`Tab::is_modified`].
    fn tab_bar_node(&self) -> Node<ScratchpadMsg> {
        let bar = TabBar {
            id: WidgetId::new(TAB_BAR_ID),
            tabs: self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, tab)| TabItem {
                    label: tab.display_name(),
                    is_active: i == self.active,
                    is_dirty: tab.is_modified(),
                    is_preview: false,
                    is_closable: true,
                })
                .collect(),
            // The default dirty/close glyphs are Nerd Font codicon
            // codepoints on every pixel backend (TUI alone already
            // falls back to plain `●`/`×`) — overridden here so the
            // modified marker and close button read the same way with
            // no font requirement, on any backend.
            glyphs: TabBarGlyphs::new()
                .with_dirty_glyph("●")
                .with_close_glyph("×"),
            ..Default::default()
        };
        widget(bar)
            .on(|id, event| match event {
                UiEvent::TabBar(bar_id, TabBarEvent::TabActivated { index }) if *bar_id == id => {
                    Some(ScratchpadMsg::TabActivated(*index))
                }
                UiEvent::TabBar(bar_id, TabBarEvent::TabClosed { index }) if *bar_id == id => {
                    Some(ScratchpadMsg::TabClosed(*index))
                }
                UiEvent::KeyPressed { key, modifiers, .. } => {
                    Self::global_shortcut(key, *modifiers)
                }
                _ => None,
            })
            .content()
    }

    /// Ctrl+N, Ctrl+W and Ctrl+Tab/Ctrl+Shift+Tab, matched here — on the
    /// tab strip's own leaf, which [`Scratchpad::view`] places ahead of
    /// the editor's in [`Run::handle`]'s sibling-leaf scan — because a
    /// focused [`EditorWidget::node`] claims every `KeyPressed` event
    /// outright, so a handler placed after it in that scan never sees
    /// these at all. It also fires while the tab bar itself is focused,
    /// which is a plus, not just a workaround for the scan order.
    fn global_shortcut(key: &Key, modifiers: Modifiers) -> Option<ScratchpadMsg> {
        if let Some(delta) = Workspace::cycle_delta(key, modifiers) {
            return Some(ScratchpadMsg::CycleTab(delta));
        }
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        if !ctrl {
            return None;
        }
        match key {
            Key::Char(c) if c.eq_ignore_ascii_case(&'n') => Some(ScratchpadMsg::NewTab),
            Key::Char(c) if c.eq_ignore_ascii_case(&'w') => Some(ScratchpadMsg::CloseActiveTab),
            _ => None,
        }
    }

    /// Ctrl+Shift+V (#16): flips the active tab's own preview pane open
    /// or closed — see [`Tab::preview_visible`].
    fn toggle_preview(&mut self) {
        let tab = self.active_tab_mut();
        tab.preview_visible = !tab.preview_visible;
    }

    /// The markdown preview pane shown beside the editor while
    /// [`Tab::preview_visible`] is set: a read-only [`quadraui::Markdown`]
    /// rendering the active tab's own current text through
    /// `quadraui::compose::markdown::render_markdown_to_styled` — rebuilt
    /// from [`Self::view`] every frame, so typing in the editor updates
    /// it with no refresh step of its own.
    fn preview_node(&self) -> Node<ScratchpadMsg> {
        let tab = self.active_tab();
        let mut preview = Markdown::new(WidgetId::new(PREVIEW_ID), tab.editor.text());
        preview.scroll_offset = tab.preview_scroll;
        widget(preview)
            .on(|id, event| match event {
                UiEvent::TextDisplay(widget_id, TextDisplayEvent::Scrolled { new_offset })
                    if *widget_id == id =>
                {
                    Some(ScratchpadMsg::PreviewScrolled(*new_offset))
                }
                _ => None,
            })
            .content()
    }

    /// The status bar shown below the editor: on the left the active
    /// keymap (click to switch it — see [`QuadpadApp::toggle_keymap`])
    /// followed, while the keymap reports one, by its mode (Vim's
    /// `Normal`/`Insert`/…); on the right — least important first, most important
    /// (the cursor position) last, so a narrow window drops the encoding
    /// and line-ending segments before ever touching `Ln`/`Col` —
    /// encoding, the (clickable) line-ending summary, and `Ln N, Col M`.
    ///
    /// While Ctrl+G's built-in `:` command line is open (see
    /// [`QuadpadApp::goto_line_shortcut`]), the right side shows its
    /// glyph plus whatever has been typed so far instead — the same
    /// full-replacement `examples/common/editor_widget.rs` itself uses
    /// for `EditorWidget::prompt_kind`/`prompt_input`, since the prompt
    /// and the cursor position are never both relevant at once (the
    /// prompt hasn't moved the cursor yet).
    fn status_bar_node(&self) -> Node<ScratchpadMsg> {
        let tab = self.active_tab();
        let segment = |text: String, action_id: Option<WidgetId>| StatusBarSegment {
            text,
            fg: STATUS_FG,
            bg: STATUS_BG,
            bold: false,
            action_id,
        };
        let mut left = vec![segment(
            format!(" {} ", self.keymap_display_name()),
            Some(WidgetId::new(KEYMAP_ACTION_ID)),
        )];
        let mode = tab.editor.mode_label();
        if !mode.is_empty() {
            left.push(segment(format!(" {mode} "), None));
        }
        let right = if let (Some(kind), Some(input)) =
            (tab.editor.prompt_kind(), tab.editor.prompt_input())
        {
            vec![segment(format!(" {}{input} ", kind.glyph()), None)]
        } else {
            let pos = tab
                .editor
                .selections()
                .map(|s| s.primary().head)
                .unwrap_or_default();
            vec![
                segment(format!(" {} ", tab.encoding.label()), None),
                segment(
                    format!(" {} ", tab.line_endings.summary().label()),
                    Some(WidgetId::new(LINE_ENDING_ACTION_ID)),
                ),
                segment(format!(" Ln {}, Col {} ", pos.line + 1, pos.col + 1), None),
            ]
        };
        status_bar(left, right)
            .id(STATUS_BAR_ID)
            .on(|id, event| match event {
                UiEvent::StatusBar(bar_id, StatusBarEvent::SegmentClicked { id: seg_id })
                    if *bar_id == id && *seg_id == WidgetId::new(LINE_ENDING_ACTION_ID) =>
                {
                    Some(ScratchpadMsg::CycleLineEnding)
                }
                _ => None,
            })
            .content()
    }
}

impl View for Scratchpad {
    type Msg = ScratchpadMsg;

    fn view(&self) -> Node<Self::Msg> {
        let mut rows = Vec::with_capacity(6);
        if let Some(notice) = self.recovery_notice {
            rows.push(text(notice));
        }
        if let Some(notice) = &self.settings_notice {
            rows.push(text(notice.clone()));
        }
        if self.active_tab().conflict {
            rows.push(text(EXTERNAL_CHANGE_WARNING));
        }
        rows.push(self.tab_bar_node());
        let editor = self.active_tab().editor.node(ScratchpadMsg::Editor);
        if self.active_tab().preview_visible {
            rows.push(row([editor, self.preview_node()]));
        } else {
            rows.push(editor);
        }
        rows.push(self.status_bar_node());
        column(rows)
    }

    fn update(&mut self, msg: Self::Msg) -> Command {
        match msg {
            ScratchpadMsg::Editor(input) => {
                let tab = self.active_tab_mut();
                tab.editor.update(input);
                tab.resync_line_endings();
            }
            ScratchpadMsg::TabActivated(index) => self.activate(index),
            ScratchpadMsg::TabClosed(index) => {
                self.close_tab(index);
            }
            ScratchpadMsg::NewTab => self.open_tab(),
            ScratchpadMsg::CloseActiveTab => {
                self.close_tab(self.active);
            }
            ScratchpadMsg::CycleTab(delta) => self.cycle(delta),
            ScratchpadMsg::PreviewScrolled(offset) => {
                self.active_tab_mut().preview_scroll = offset;
            }
            ScratchpadMsg::CycleLineEnding => {
                let tab = self.active_tab_mut();
                let next = tab.line_endings.default_ending().next();
                tab.line_endings.convert_to(next);
            }
        }
        Command::None
    }
}

/// Ctrl+F/Ctrl+H's find/replace overlay and its live search results.
///
/// Lives on [`QuadpadApp`] rather than inside [`Scratchpad`]'s own
/// [`View`] tree: [`FindReplacePanel`] is a floating primitive —
/// `quadraui`'s own `find_replace` example composites it directly over a
/// plain [`AppLogic`] host's `ScreenLayout`/`FrameTree`, not through the
/// declarative `column`/`widget` tree every leaf in [`Scratchpad::view`]
/// uses — so [`QuadpadApp::render`]/[`QuadpadApp::frame_tree`] composite
/// it the same way, on top of whatever [`Run::render`] already painted.
struct FindState {
    panel: FindReplacePanel,
    /// Whether the overlay is shown. A hidden panel paints and routes
    /// nothing, and keeps whatever query/replacement it last had.
    visible: bool,
    /// Every match of [`FindReplacePanel::query`] in the active tab's
    /// document, in reading order — recomputed by [`QuadpadApp::search`]/
    /// [`QuadpadApp::step`] whenever the query changes, the
    /// case-sensitivity toggle flips, or a nav/replace action runs.
    /// Typing into the editor, or switching tabs, does *not* recompute
    /// it on its own — [`QuadpadApp::replace_current`]/
    /// [`QuadpadApp::replace_all`] re-validate against the active tab's
    /// document right before touching it rather than trusting this
    /// field blindly.
    matches: Vec<find::Match>,
    /// Index into [`Self::matches`] the cursor is currently parked on.
    current: Option<usize>,
    /// Where the cursor was when the overlay last opened (or last had
    /// its query edited) — [`QuadpadApp::search`]'s own "search as you
    /// type" reference point, so retyping the query always searches from
    /// the same spot instead of drifting from wherever the previous
    /// keystroke's match landed.
    anchor: Pos,
}

impl FindState {
    fn new() -> Self {
        let mut panel = FindReplacePanel {
            id: WidgetId::new(FIND_REPLACE_ID),
            query: String::new(),
            replacement: String::new(),
            show_replace: false,
            focus: 0,
            cursor: 0,
            sel_anchor: None,
            match_info: String::new(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            preserve_case: false,
            in_selection: false,
            group_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            panel_width: FR_PANEL_WIDTH,
            replace_one_glyph: "R1".to_string(),
            replace_all_glyph: "R*".to_string(),
            hit_regions: Vec::new(),
            // Only match case ships for #12 — whole word, regex and
            // preserve case have no search engine behind them yet, so
            // their buttons stay hidden rather than paint a control that
            // does nothing.
            hidden_toggles: vec![
                FindReplaceToggle::WholeWord,
                FindReplaceToggle::Regex,
                FindReplaceToggle::PreserveCase,
                FindReplaceToggle::InSelection,
            ],
        };
        panel.rebuild_hit_regions();
        Self {
            panel,
            visible: false,
            matches: Vec::new(),
            current: None,
            anchor: Pos::new(0, 0),
        }
    }
}

/// What [`QuadpadApp::confirm_close`]'s Save/Don't Save/Cancel prompt
/// resolved to, for [`QuadpadApp::request_close_tab`] to act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveChoice {
    Save,
    DontSave,
    Cancel,
}

/// `quadpad-core`'s `quadraui::AppLogic`: one window, one tab strip.
///
/// Wraps [`Run`] (the adapter that turns any [`View`] into an
/// [`AppLogic`]) instead of handing `Run::new(Scratchpad::new())`
/// straight to a runner, so [`AppLogic::setup`] can give the active
/// editor keyboard focus before the first frame paints. `View` itself has
/// no setup hook, and without this a brand new window would need a click
/// or a Tab press before the editor took a single key — unlike Notepad,
/// which is ready to type into as soon as it opens.
pub struct QuadpadApp {
    run: Run<Scratchpad>,
    /// `None` for [`Self::new`] — no persistence at all, which is also
    /// what keeps every pre-existing black-box test free of filesystem
    /// side effects, since they all build a `QuadpadApp` this way.
    /// `Some` for [`Self::with_persistence`].
    store: Option<Store>,
    /// Tracks whether anything has changed since the last save, and how
    /// long to wait before the next one — see [`Self::tick`].
    debounce: DebounceGate,
    /// Ctrl+F/Ctrl+H's own overlay and search state.
    find: FindState,
    /// The box [`Self::render`] last painted the find/replace overlay
    /// in — [`Self::frame_tree`] reads it back since, unlike
    /// [`Run::frame_tree`], it has no backend to recompute the overlay's
    /// anchored rect from scratch. Between opening the overlay and its
    /// first paint this still holds the previous (or default) rect, so
    /// hit-testing the overlay relies on a render having happened since
    /// it opened, which every runner does before delivering more input.
    find_rect: Cell<Rect>,
    /// Files a command-line launch asked opened, not yet processed —
    /// set by [`Self::with_cli_args`], drained by [`Self::setup`] once a
    /// [`Backend`] exists to show an open-failure dialog through. Empty
    /// once `setup` has run.
    cli_open: Vec<PathBuf>,
    /// Ctrl+Plus/Ctrl+Minus/Ctrl+0's zoom level, in [`ZOOM_STEP_PT`]
    /// steps away from the backend's own default editor font size — see
    /// [`Self::apply_zoom`]. `0` is that default, matching Ctrl+0's
    /// reset.
    zoom_steps: i32,
    /// The settings in effect — [`Settings::default`] unless a settings
    /// file was read cleanly.
    settings: Settings,
    /// Where `settings.json` lives: the same data directory as
    /// [`Self::store`], `None` alongside it for [`Self::new`].
    data_dir: Option<PathBuf>,
}

impl Default for QuadpadApp {
    fn default() -> Self {
        Self::new()
    }
}

impl QuadpadApp {
    /// No persistence: every tab lives only as long as this process
    /// does. Platform binaries use [`Self::with_persistence`] instead;
    /// this constructor stays the default for anything that doesn't
    /// want a data directory touched at all — every test in this crate
    /// included.
    pub fn new() -> Self {
        let settings = Settings::default();
        Self {
            run: Run::new(Scratchpad::new(settings.keymap)),
            store: None,
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
            find: FindState::new(),
            find_rect: Cell::new(Rect::default()),
            cli_open: Vec::new(),
            zoom_steps: 0,
            settings,
            data_dir: None,
        }
    }

    /// Restores every tab [`persistence::Store::load`] finds under
    /// `data_dir` (a fresh, empty scratchpad if there's nothing to
    /// restore), and from then on saves shortly after each edit — see
    /// [`Self::tick`] and [`persistence`]'s module doc for the on-disk
    /// layout and its atomic-write guarantee.
    ///
    /// `data_dir` is resolved by the caller, not here —
    /// `quadpad-core` stays backend-neutral (no `quadraui` backend
    /// feature enabled in its own `Cargo.toml`), so it can't call
    /// `quadraui::paths::resolve` itself; a platform binary, which
    /// already depends on a concrete backend feature, resolves
    /// `AppPathKind::UserData` and hands the result here. A test hands
    /// in a temporary directory instead.
    ///
    /// Settings come from `settings.json` in the same directory (see
    /// [`crate::settings`]). A missing file is written out with the
    /// defaults, so there is a file to edit; a malformed one is left
    /// untouched, the defaults are used instead, and a notice says so.
    /// Either way every buffer is restored exactly as it would be with a
    /// good settings file.
    pub fn with_persistence(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let (settings, notice) = match settings::load(&data_dir) {
            LoadOutcome::Loaded(settings) => (settings, None),
            LoadOutcome::Missing => {
                let settings = Settings::default();
                // Best-effort, like every other persistence write: a
                // failure here still leaves the defaults in effect.
                let _ = settings::save(&data_dir, &settings);
                (settings, None)
            }
            LoadOutcome::Malformed(reason) => (Settings::default(), Some(settings_notice(&reason))),
        };
        let store = Store::new(data_dir.clone());
        let mut scratchpad = Scratchpad::from_restored(store.load(), settings.keymap);
        scratchpad.settings_notice = notice;
        Self {
            run: Run::new(scratchpad),
            store: Some(store),
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
            find: FindState::new(),
            find_rect: Cell::new(Rect::default()),
            cli_open: Vec::new(),
            zoom_steps: 0,
            settings,
            data_dir: Some(data_dir),
        }
    }

    /// The status bar's keymap segment was clicked: switches to the other
    /// keymap and writes it to the settings file (when there is one),
    /// keeping the rest of the settings as they are. Rewriting the file
    /// replaces a malformed one, so the notice about it is cleared too.
    fn toggle_keymap(&mut self) {
        self.settings.keymap = self.settings.keymap.toggled();
        self.run.set_keymap(self.settings.keymap);
        if let Some(dir) = &self.data_dir
            && settings::save(dir, &self.settings).is_ok()
        {
            self.run.settings_notice = None;
        }
    }

    /// Re-reads the settings file on `WindowFocused(true)`, so an edit
    /// made to it in another program applies on return — switching the
    /// keymap in place if it changed. A file that has gone missing
    /// changes nothing; a malformed one keeps the current settings and
    /// shows the notice.
    fn reload_settings(&mut self) {
        let Some(dir) = &self.data_dir else { return };
        match settings::load(dir) {
            LoadOutcome::Loaded(settings) => {
                self.run.set_keymap(settings.keymap);
                self.run.settings_notice = None;
                self.settings = settings;
            }
            LoadOutcome::Missing => {}
            LoadOutcome::Malformed(reason) => {
                self.run.settings_notice = Some(settings_notice(&reason));
            }
        }
    }

    /// Queues `paths` (`quadpad file.txt`'s `argv`, classified by the
    /// caller) to open at startup — [`Self::setup`] processes them once
    /// a [`Backend`] exists. Each lands in a new tab alongside whatever
    /// [`Self::with_persistence`] already restored, in order, with the
    /// last one active; one already open (by [`same_file`]) activates
    /// its existing tab instead of duplicating it. A platform binary
    /// calls this before handing the app to its runner.
    pub fn with_cli_args(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.cli_open = paths.into_iter().collect();
        self
    }

    /// Writes the current state now, regardless of the debounce
    /// deadline — [`Self::drop`] calls this so closing the window or
    /// quitting never discards whatever hasn't been auto-saved yet, and
    /// [`Self::tick`] calls it once the deadline has actually passed.
    fn flush(&mut self) {
        let Some(store) = &self.store else { return };
        let (tabs, active, next_id) = self.run.snapshot();
        store.save(&tabs, active, next_id);
        self.debounce.clear();
    }

    /// The active editor's own placed rect, for anchoring the find/
    /// replace overlay at its top-right corner — `()` is `Run`'s own
    /// `AreaId`, cheap to rebuild from [`AppLogic::frame_tree`] the same
    /// way [`Run::render`] already does for painting.
    fn find_group_bounds(&self) -> Rect {
        AppLogic::frame_tree(&self.run, ())
            .find(&WidgetId::new(EDITOR_ID))
            .map(|node| node.rect)
            .unwrap_or_default()
    }

    /// Ctrl+F (`show_replace = false`) or Ctrl+H (`true`): shows the
    /// overlay, selects whatever query it already had (so typing starts
    /// fresh), gives it keyboard focus, and re-anchors the search on the
    /// cursor's current position.
    fn open_find(&mut self, show_replace: bool, backend: &mut dyn Backend) -> Reaction {
        self.find.panel.show_replace = show_replace;
        self.find.panel.focus = 0;
        self.find.panel.cursor = self.find.panel.query.chars().count();
        self.find.panel.sel_anchor = (!self.find.panel.query.is_empty()).then_some(0);
        self.find.panel.rebuild_hit_regions();
        self.find.visible = true;
        self.find.anchor = self.run.active_tab().cursor_pos();
        backend.set_focus(Some(self.find.panel.id));
        self.search();
        Reaction::Redraw
    }

    /// F3 (`forward`) / Shift+F3: steps even while the overlay is
    /// closed, as long as it still has a query from a previous search —
    /// Notepad's own Find Next. Opens the overlay instead of searching
    /// blind when there's nothing to search for yet.
    fn find_next(&mut self, forward: bool, backend: &mut dyn Backend) -> Reaction {
        if self.find.panel.query.is_empty() {
            return self.open_find(false, backend);
        }
        self.step(forward);
        Reaction::Redraw
    }

    /// Recomputes [`FindState::matches`] from the panel's current query
    /// and case-sensitivity against the active tab's document.
    fn recompute_matches(&mut self) {
        let case_sensitive = self.find.panel.case_sensitive;
        let query = self.find.panel.query.clone();
        self.find.matches = self
            .run
            .active_tab()
            .document()
            .map(|doc| find::find_all(doc, &query, case_sensitive))
            .unwrap_or_default();
    }

    /// "Search as you type": recomputes every match and parks on the
    /// nearest one at/after [`FindState::anchor`] — the position the
    /// cursor was at when the overlay opened or the query last started
    /// changing — wrapping to the first match past the end. Every
    /// keystroke in the find field (and the case-sensitivity toggle)
    /// searches from that same fixed point rather than drifting from
    /// wherever the previous keystroke's match landed.
    fn search(&mut self) {
        self.recompute_matches();
        self.find.current = find::nearest_match(&self.find.matches, self.find.anchor, true);
        self.sync_match_info();
        self.jump_to_current();
    }

    /// F3/Shift+F3 and the overlay's own nav buttons: advances from the
    /// match currently selected (or [`FindState::anchor`], before any
    /// match has been found yet) to the next/previous one, wrapping —
    /// continuing the sequence rather than restarting it, unlike
    /// [`Self::search`].
    fn step(&mut self, forward: bool) {
        let from = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i))
            .map_or(self.find.anchor, |m| m.start);
        self.step_from(from, forward);
    }

    /// [`Self::step`]'s body, taking the position to step from
    /// explicitly rather than deriving it from [`FindState::current`] —
    /// what [`Self::replace_current`] needs to continue past the match it
    /// just replaced instead of re-landing on it.
    fn step_from(&mut self, from: Pos, forward: bool) {
        self.recompute_matches();
        self.find.current = find::nearest_match(&self.find.matches, from, forward);
        self.sync_match_info();
        self.jump_to_current();
    }

    /// Re-validates [`FindState::current`] against the active tab's
    /// document right before a replace touches it, and returns the match
    /// to replace if it's still genuinely there.
    ///
    /// [`FindState::matches`] can be stale in two ways neither
    /// [`Self::search`] nor [`Self::step`] catches on their own: the user
    /// may have edited the document (typing before the match shifts its
    /// real position without ever re-running a search), or the active
    /// tab may have changed since the overlay last searched (switching
    /// tabs doesn't close it). Recomputing matches fresh against whatever
    /// tab is active *now* and keeping only the previously-selected match
    /// if it's still in that fresh list, position and text both, makes
    /// both cases safe: an edited-around match or a different tab's
    /// matches won't coincidentally reappear at the exact same
    /// `[start, end)`, so a mismatch here means there's nothing safe to
    /// replace rather than a guess at what moved where.
    fn current_match_for_replace(&mut self) -> Option<find::Match> {
        let stale = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i))
            .copied();
        self.recompute_matches();
        let found = stale.filter(|m| self.find.matches.contains(m))?;
        self.find.current = self.find.matches.iter().position(|m| m == &found);
        self.sync_match_info();
        Some(found)
    }

    /// Selects [`FindState::current`]'s match in the active tab and
    /// scrolls it into view, if there is one.
    fn jump_to_current(&mut self) {
        if let Some(m) = self.find.current.and_then(|i| self.find.matches.get(i)) {
            self.run.active_tab_mut().select_range(m.start, m.end);
        }
    }

    /// Writes "N of M" / "No results" / empty into the panel's
    /// `match_info` from [`FindState::matches`]/[`FindState::current`],
    /// and rebuilds the panel's hit regions — its doc requires a rebuild
    /// whenever `match_info`'s length changes the layout.
    fn sync_match_info(&mut self) {
        self.find.panel.match_info = match (self.find.current, self.find.matches.len()) {
            _ if self.find.panel.query.is_empty() => String::new(),
            (Some(i), n) => format!("{} of {}", i + 1, n),
            (None, _) => "No results".to_string(),
        };
        self.find.panel.rebuild_hit_regions();
    }

    /// Replaces the current match with the replacement text, as one
    /// undo step, then steps forward from right past it so the match
    /// after it (shifted, if the replacement is a different length, and
    /// even if the replacement itself contains the query) becomes
    /// current rather than re-matching inside what was just inserted.
    fn replace_current(&mut self) {
        let Some(m) = self.current_match_for_replace() else {
            return;
        };
        let replacement = self.find.panel.replacement.clone();
        let tab = self.run.active_tab_mut();
        if let Some(doc) = tab.document_mut() {
            find::replace_one(doc, m, &replacement);
        }
        tab.resync_line_endings();
        let after = Pos::new(m.start.line, m.start.col + replacement.chars().count());
        self.step_from(after, true);
    }

    /// Replaces every match with the replacement text, as a single undo
    /// step covering the whole document. Recomputes matches fresh
    /// against the active tab's document first — see
    /// [`Self::current_match_for_replace`]'s doc for why
    /// [`FindState::matches`] alone can't be trusted here either.
    fn replace_all(&mut self) {
        self.recompute_matches();
        if self.find.matches.is_empty() {
            return;
        }
        let replacement = self.find.panel.replacement.clone();
        let matches = self.find.matches.clone();
        let tab = self.run.active_tab_mut();
        if let Some(doc) = tab.document_mut() {
            find::replace_all(doc, &matches, &replacement);
        }
        tab.resync_line_endings();
        self.find.current = None;
        self.step(true);
    }

    /// Applies one [`FindReplaceEvent`] the overlay reported: writes it
    /// back onto the panel (`apply_event`'s own job), then performs
    /// whatever search/replace side effect the event asks for.
    fn handle_find_replace(&mut self, event: FindReplaceEvent, backend: &mut dyn Backend) {
        self.find.panel.apply_event(&event);
        match event {
            FindReplaceEvent::FieldEdited {
                field: FindReplaceField::Find,
                ..
            } => self.search(),
            FindReplaceEvent::Toggled {
                toggle: FindReplaceToggle::CaseSensitive,
                ..
            } => self.search(),
            FindReplaceEvent::NextMatch => self.step(true),
            FindReplaceEvent::PrevMatch => self.step(false),
            FindReplaceEvent::ReplaceCurrent => self.replace_current(),
            FindReplaceEvent::ReplaceAll => self.replace_all(),
            FindReplaceEvent::Close => {
                self.find.visible = false;
                backend.set_focus(Some(WidgetId::new(EDITOR_ID)));
            }
            FindReplaceEvent::FieldEdited { .. } | FindReplaceEvent::Toggled { .. } => {}
        }
    }

    /// Ctrl+F opens the overlay; Ctrl+H opens it with the replace row
    /// shown; F3/Shift+F3 step to the next/previous match. `None` for
    /// every other key, so the caller falls back to its normal dispatch.
    fn find_shortcut(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Option<Reaction> {
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        match key {
            Key::Char(c) if ctrl && c.eq_ignore_ascii_case(&'f') => {
                Some(self.open_find(false, backend))
            }
            Key::Char(c) if ctrl && c.eq_ignore_ascii_case(&'h') => {
                Some(self.open_find(true, backend))
            }
            Key::Named(NamedKey::F(3)) => Some(self.find_next(!modifiers.shift, backend)),
            _ => None,
        }
    }

    /// Ctrl+O opens a file; Ctrl+S saves the active tab (Save As, if it
    /// has no file yet); Ctrl+Shift+S always asks for a destination.
    /// `None` for every other key, so the caller falls back to its
    /// normal dispatch — matching [`Self::find_shortcut`]'s own shape,
    /// since both intercept ahead of [`Scratchpad`]'s own key handling
    /// for the same reason: neither the tab strip's
    /// [`Scratchpad::global_shortcut`] nor a focused [`EditorWidget`]
    /// has a [`Backend`] to show a dialog through.
    fn file_shortcut(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Option<Reaction> {
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        if !ctrl {
            return None;
        }
        match key {
            Key::Char(c) if c.eq_ignore_ascii_case(&'o') => Some(self.open_file(backend)),
            Key::Char(c) if modifiers.shift && c.eq_ignore_ascii_case(&'s') => {
                self.save_active_as(backend);
                Some(Reaction::Redraw)
            }
            Key::Char(c) if c.eq_ignore_ascii_case(&'s') => {
                self.save_active(backend);
                Some(Reaction::Redraw)
            }
            _ => None,
        }
    }

    /// Ctrl+W on a modified tab: asks whether to save, through
    /// [`Self::request_close_tab`]. `None` for every other key (including
    /// Ctrl+W on a tab with no unsaved edits), so the caller falls back
    /// to [`Scratchpad::global_shortcut`]'s own unconditional close —
    /// intercepted here, ahead of it, for the same reason
    /// [`Self::file_shortcut`]/[`Self::find_shortcut`] already are:
    /// neither the tab strip nor a focused [`EditorWidget`] has a
    /// [`Backend`] to show a dialog through.
    fn close_shortcut(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Option<Reaction> {
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        if !ctrl {
            return None;
        }
        match key {
            Key::Char(c)
                if c.eq_ignore_ascii_case(&'w') && self.run.tab_is_modified(self.run.active) =>
            {
                Some(self.request_close_tab(self.run.active, backend))
            }
            _ => None,
        }
    }

    /// Ctrl+G (#13): opens the active tab's built-in `:` command line —
    /// [`quadraui::app::EditorWidget::open_command_line`] — rather than a
    /// bespoke dialog: a bare line number there
    /// ([`quadraui_editor::ex::BuiltinSet::GOTO_LINE`], on by default)
    /// already moves the cursor to it in one submit, and `EditorWidget`
    /// itself closes the prompt and applies the jump — nothing left for
    /// this crate to do once it's open. [`Scratchpad::status_bar_node`]
    /// shows the prompt's own glyph and typed-so-far text while it's
    /// open, in place of the usual `Ln N, Col M`. `None` for every other
    /// key, matching [`Self::find_shortcut`]/[`Self::file_shortcut`]'s
    /// shape, though unlike them this needs no [`Backend`] — opening the
    /// prompt is the already-focused [`quadraui::app::EditorWidget`]'s
    /// own state, not a new widget to focus.
    fn goto_line_shortcut(&mut self, key: &Key, modifiers: Modifiers) -> Option<Reaction> {
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        match key {
            Key::Char(c) if ctrl && c.eq_ignore_ascii_case(&'g') => {
                self.run.active_tab_mut().editor.open_command_line();
                Some(Reaction::Redraw)
            }
            _ => None,
        }
    }

    /// F5 (#13): inserts the current local date and time at the cursor,
    /// as one undo step — Notepad's own F5, which fires on its own with
    /// no modifier.
    fn datetime_shortcut(&mut self, key: &Key, modifiers: Modifiers) -> Option<Reaction> {
        if modifiers != Modifiers::default() || !matches!(key, Key::Named(NamedKey::F(5))) {
            return None;
        }
        let text = jiff::ZonedDateTime::now()
            .strftime("%I:%M %p %m/%d/%Y")
            .to_string();
        self.run.active_tab_mut().insert_text_at_cursor(&text);
        Some(Reaction::Redraw)
    }

    /// Ctrl+Plus/Ctrl+Minus/Ctrl+0 (#13): steps [`Self::zoom_steps`] and
    /// re-applies it — see [`Self::apply_zoom`]. `=`/`+` share a key on
    /// every keyboard this binds against (US layout's `+` is Shift+`=`,
    /// and other layouts vary too), so both chars zoom in; likewise
    /// `-`/`_` both zoom out. `None` for every other key.
    fn zoom_shortcut(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Option<Reaction> {
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        if !ctrl {
            return None;
        }
        match key {
            Key::Char('=') | Key::Char('+') => self.zoom_steps += 1,
            Key::Char('-') | Key::Char('_') => self.zoom_steps -= 1,
            Key::Char('0') => self.zoom_steps = 0,
            _ => return None,
        }
        self.apply_zoom(backend);
        Some(Reaction::Redraw)
    }

    /// Applies [`Self::zoom_steps`] on top of `backend`'s own default
    /// editor font size, through
    /// [`quadraui::Backend::set_editor_font`] — the seam that trait's own
    /// doc names for exactly this ("a zoom-in keybinding"). Re-reads
    /// [`quadraui::Backend::default_fonts`] fresh each call rather than
    /// caching it: that doc promises a static per-backend answer, so
    /// re-reading costs nothing and needs no field of its own to go
    /// stale. A no-op on a backend with no font concept at all (TUI's
    /// `editor_family` comes back empty) — `set_editor_font`'s own
    /// default body is already a no-op there, but skipping the call
    /// avoids handing it a meaningless empty family name.
    fn apply_zoom(&mut self, backend: &mut dyn Backend) {
        let defaults = backend.default_fonts();
        if defaults.editor_family.is_empty() {
            return;
        }
        let size = (defaults.editor_size_pt + self.zoom_steps as f32 * ZOOM_STEP_PT)
            .clamp(ZOOM_MIN_PT, ZOOM_MAX_PT);
        backend.set_editor_font(&defaults.editor_family, size);
    }

    /// Ctrl+O: shows a file-open dialog and, if a path was chosen, hands
    /// it to [`Self::open_path`]. A cancelled dialog leaves the tab
    /// strip untouched with no message.
    fn open_file(&mut self, backend: &mut dyn Backend) -> Reaction {
        let Some(path) = backend
            .services()
            .show_file_open_dialog(FileDialogOptions::default())
        else {
            return Reaction::Redraw;
        };
        self.open_path(path, backend);
        Reaction::Redraw
    }

    /// Opens `path` — a command-line argument (at launch, via
    /// [`Self::cli_open`]/[`Self::setup`]) or a running instance's
    /// [`UiEvent::OpenRequested`] — the same way Ctrl+O's dialog does:
    /// reads and decodes it (through [`persistence::read_file`]/
    /// [`crate::encoding::decode`]) and opens it in a new tab right
    /// after the active one, making it active. If `path` is already
    /// open (by [`same_file`]), activates that tab instead of adding a
    /// duplicate — neither reads the file again nor disturbs its
    /// existing content. An unreadable file or one
    /// [`crate::encoding::decode`] refuses (binary content, bad
    /// encoding) leaves the tab strip untouched, but shows a message
    /// dialog saying why, per CLAUDE.md's "a file that fails to decode
    /// shows a clear message and is not opened". `path` is made absolute
    /// (see [`absolute_path`]) before anything else happens, so a
    /// relative command-line argument or `UiEvent::OpenRequested` entry
    /// is never the one that ends up stored on the resulting [`Tab`].
    fn open_path(&mut self, path: PathBuf, backend: &mut dyn Backend) {
        let path = absolute_path(path);
        if let Some(index) = self.run.tab_index_for_path(&path) {
            self.run.activate(index);
            return;
        }
        let bytes = match persistence::read_file(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                show_error_dialog(
                    backend,
                    "Can't open file",
                    format!("{} couldn't be opened: {err}", path.display()),
                );
                return;
            }
        };
        match crate::encoding::decode(&bytes) {
            Ok(decoded) => self.run.open_file_tab(path, decoded),
            Err(err) => show_error_dialog(
                backend,
                "Can't open file",
                format!("{} couldn't be opened: {err}", path.display()),
            ),
        }
    }

    /// Ctrl+S: writes the active tab straight to its own file if it has
    /// one, else falls back to [`Self::save_active_as`] — there is
    /// nowhere else a brand new scratchpad could save to. Returns
    /// whether the write actually happened — [`Self::request_close_tab`]'s
    /// Save choice needs to know, since a failed write or a cancelled
    /// Save As must leave the tab open rather than close over a save
    /// that never landed.
    fn save_active(&mut self, backend: &mut dyn Backend) -> bool {
        match self.run.active_tab().path.clone() {
            Some(path) => self.write_active_to(backend, path),
            None => self.save_active_as(backend),
        }
    }

    /// Ctrl+Shift+S: always shows a save dialog, seeded with the active
    /// tab's current file name if it has one, and writes to wherever the
    /// user picks — even a tab that already has a file. A cancelled
    /// dialog leaves the tab untouched and returns `false`, the same as
    /// a write that failed.
    fn save_active_as(&mut self, backend: &mut dyn Backend) -> bool {
        let initial_filename = self
            .run
            .active_tab()
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let opts = FileDialogOptions {
            initial_filename,
            ..Default::default()
        };
        match backend.services().show_file_save_dialog(opts) {
            Some(path) => self.write_active_to(backend, path),
            None => false,
        }
    }

    /// [`Self::save_active`]/[`Self::save_active_as`]'s shared write: a
    /// failed write (parent directory gone, permissions) leaves the
    /// tab's own state untouched rather than claiming a save that
    /// didn't happen, and shows a message dialog so the user isn't left
    /// guessing why Ctrl+S did nothing. Returns whether the write
    /// succeeded.
    fn write_active_to(&mut self, backend: &mut dyn Backend, path: PathBuf) -> bool {
        let bytes = self.run.active_tab().encode_bytes();
        match persistence::save_file(&path, &bytes) {
            Ok(()) => {
                self.run.active_tab_mut().mark_saved(path);
                true
            }
            Err(err) => {
                show_error_dialog(
                    backend,
                    "Can't save file",
                    format!("{} couldn't be saved: {err}", path.display()),
                );
                false
            }
        }
    }

    /// Ctrl+W/a tab-bar close click on a modified tab: asks Save/Don't
    /// Save/Cancel through a native message dialog, per CLAUDE.md's
    /// "closing a tab asks whether to save". `Save` is the default
    /// button (Enter alone resolves it) and `Cancel` is the cancel
    /// button (Escape resolves to it too), matching Notepad's own
    /// three-way prompt. Returns `Cancel` for a dismissed dialog with no
    /// recognizable choice — the same safe default as an explicit
    /// Cancel click.
    fn confirm_close(&self, backend: &mut dyn Backend, tab_name: &str) -> SaveChoice {
        let save_id = WidgetId::new(CLOSE_SAVE_BUTTON_ID);
        let dont_save_id = WidgetId::new(CLOSE_DONT_SAVE_BUTTON_ID);
        let choice = backend
            .services()
            .show_message_dialog(MessageDialogOptions {
                title: "Save changes?".to_string(),
                body: format!("Do you want to save changes to {tab_name}?"),
                buttons: vec![
                    MessageDialogButton {
                        id: save_id,
                        label: "Save".to_string(),
                        is_default: true,
                        is_cancel: false,
                        spec: None,
                    },
                    MessageDialogButton {
                        id: dont_save_id,
                        label: "Don't Save".to_string(),
                        is_default: false,
                        is_cancel: false,
                        spec: None,
                    },
                    MessageDialogButton {
                        id: WidgetId::new(CLOSE_CANCEL_BUTTON_ID),
                        label: "Cancel".to_string(),
                        is_default: false,
                        is_cancel: true,
                        spec: None,
                    },
                ],
                severity: None,
            });
        match choice {
            Some(id) if id == save_id => SaveChoice::Save,
            Some(id) if id == dont_save_id => SaveChoice::DontSave,
            _ => SaveChoice::Cancel,
        }
    }

    /// Ctrl+W (via [`Self::close_shortcut`]) or a tab-bar close click
    /// (via [`Self::handle`]'s own `TabBarEvent::TabClosed` interception)
    /// on the tab at `index`: both callers only reach this once
    /// [`Scratchpad::tab_is_modified`] is already true, but it is
    /// checked again here too, so closing a tab that turns out to be
    /// clean (or already gone) just closes it outright with no prompt.
    ///
    /// Activates `index` before prompting, so the prompt's `tab_name`
    /// and — on `Save` — [`Self::save_active`]'s own target are both
    /// this tab, not whatever was active before the close was requested.
    /// `Cancel` restores whichever tab was active beforehand (so clicking
    /// × on an inactive modified tab and cancelling doesn't leave that
    /// tab active) and otherwise leaves everything exactly as it was;
    /// `Don't Save` discards the edit — permanently, since nothing but a
    /// save ever wrote it anywhere durable — via
    /// [`Scratchpad::force_close_tab`], which replaces the tab in place
    /// with a fresh Untitled one rather than refusing when it's the only
    /// tab left, so the discard always happens even from the default
    /// one-tab state; `Save` only closes once [`Self::save_active`]
    /// reports the write actually landed, so a failed write or a
    /// cancelled Save As (an unnamed scratchpad with nowhere else to go)
    /// leaves the tab open rather than discarding it on a save that
    /// never happened.
    fn request_close_tab(&mut self, index: usize, backend: &mut dyn Backend) -> Reaction {
        if !self.run.tab_is_modified(index) {
            self.run.close_tab(index);
            return Reaction::Redraw;
        }
        let previously_active = self.run.active;
        self.run.activate(index);
        let tab_name = self.run.active_tab().display_name();
        match self.confirm_close(backend, &tab_name) {
            SaveChoice::Cancel => {
                self.run.activate(previously_active);
            }
            SaveChoice::DontSave => {
                self.run.force_close_tab(index);
            }
            SaveChoice::Save => {
                if self.save_active(backend) {
                    self.run.force_close_tab(index);
                }
            }
        }
        Reaction::Redraw
    }
}

/// Shows a modal "OK"-only alert through [`quadraui`]'s native
/// [`quadraui::PlatformServices::show_message_dialog`] — what
/// [`QuadpadApp::open_file`]/[`QuadpadApp::write_active_to`] report an
/// open or save failure through, per CLAUDE.md's "shows a clear
/// message" requirement. A free function rather than a method: it reads
/// nothing off `QuadpadApp` itself, only the backend it's handed.
fn show_error_dialog(backend: &mut dyn Backend, title: &str, body: String) {
    backend
        .services()
        .show_message_dialog(MessageDialogOptions {
            title: title.to_string(),
            body,
            buttons: vec![MessageDialogButton {
                id: WidgetId::new("quadpad:dialog:ok"),
                label: "OK".to_string(),
                is_default: true,
                is_cancel: true,
                spec: None,
            }],
            severity: Some(DialogSeverity::Error),
        });
}

impl AppLogic for QuadpadApp {
    type AreaId = ();

    fn setup(&mut self, backend: &mut dyn Backend) {
        backend.set_focus(Some(WidgetId::new(EDITOR_ID)));
        // Ctrl+Shift+V (#16): registering it as a `Global` accelerator is
        // what makes it reach `Self::handle` as `UiEvent::Accelerator` at
        // all — `crate::runtime::preprocess_event`'s own built-in
        // Ctrl+V/Ctrl+Shift+V paste interception (shift-tolerant by
        // design, so it swallows *both*) runs ahead of a focused
        // `EditorWidget`'s own key handling and claims a raw
        // `UiEvent::KeyPressed` for this exact chord unconditionally,
        // before a bespoke `KeyPressed`-matching shortcut method (the
        // shape every other shortcut in this file uses) would ever see
        // it. A registered accelerator pre-empts that: accelerator
        // matching runs *before* the paste interception in the same
        // pipeline, rewriting the key press to `UiEvent::Accelerator`
        // first, so the paste step's own `if let UiEvent::KeyPressed`
        // check no longer matches.
        backend.register_accelerator(&Accelerator {
            id: AcceleratorId::new(PREVIEW_ACCELERATOR_ID),
            binding: KeyBinding::Literal("Ctrl+Shift+V".to_string()),
            scope: AcceleratorScope::Global,
            label: Some("Toggle Markdown Preview".to_string()),
        });
        // Establishes the real zoom-reset baseline [`Self::apply_zoom`]
        // computes from: `quadraui::Backend::set_editor_font`'s own doc
        // calls for exactly this ("call once from setup() for a static
        // font"), and skipping it would leave painting on whatever
        // `quadraui::Backend::default_fonts` promises is only a
        // *documented* convention, not already applied — `GtkBackend`,
        // for one, boots with its own internal placeholder size until a
        // host calls this.
        self.apply_zoom(backend);
        // `quadpad file.txt`'s argument, queued by `with_cli_args`
        // before this app was handed to its runner — opened directly
        // rather than waiting for a `UiEvent::OpenRequested` a backend
        // may or may not also deliver for this same launch, so every
        // platform behaves identically regardless of whether its
        // runner happens to echo the launch `argv` back as that event.
        for path in std::mem::take(&mut self.cli_open) {
            self.open_path(path, backend);
        }
    }

    fn render(&self, backend: &mut dyn Backend, area: Self::AreaId) {
        AppLogic::render(&self.run, backend, area);
        if !self.find.visible {
            return;
        }
        // Painted as its own `ScreenLayout`, on top of whatever `Run`
        // just drew — `ScreenLayout::draw` only ever paints the surfaces
        // it's given, never clearing the rest of the frame, so this
        // can't disturb the tab strip/editor/status bar underneath it.
        let mut panel = self.find.panel.clone();
        panel.group_bounds = self.find_group_bounds();
        let rect = panel.anchored_rect(backend, panel.group_bounds);
        self.find_rect.set(rect);
        let mut layer = ScreenLayout::new();
        layer.push(Surface::Widget {
            rect,
            widget: Box::new(panel),
        });
        layer.draw(backend);
    }

    fn frame_tree(&self, area: Self::AreaId) -> FrameTree {
        let mut tree = AppLogic::frame_tree(&self.run, area);
        if self.find.visible {
            tree.push(
                self.find.panel.id,
                self.find_rect.get(),
                Box::new(self.find.panel.clone()),
            );
        }
        tree
    }

    fn handle(&mut self, event: UiEvent, backend: &mut dyn Backend) -> Reaction {
        let restore_focus = moves_focus_off_editor(&event);
        // `WindowClose` dispatch must flush before the event even
        // reaches `self.run` — see the comment on the `flush_now` call
        // below for why the real runners never run `Drop`, which makes
        // this the only place left that can still save synchronously
        // before the window actually closes.
        let is_window_close = matches!(event, UiEvent::WindowClose);
        let before = self.store.as_ref().map(|_| self.run.snapshot());
        let reaction = if let UiEvent::FindReplace(id, fr_event) = event {
            if id == self.find.panel.id {
                self.handle_find_replace(fr_event, backend);
                Reaction::Redraw
            } else {
                AppLogic::handle(&mut self.run, UiEvent::FindReplace(id, fr_event), backend)
            }
        } else if let UiEvent::KeyPressed {
            key,
            modifiers,
            repeat,
        } = event
        {
            match self
                .close_shortcut(&key, modifiers, backend)
                .or_else(|| self.file_shortcut(&key, modifiers, backend))
                .or_else(|| self.find_shortcut(&key, modifiers, backend))
                .or_else(|| self.zoom_shortcut(&key, modifiers, backend))
                .or_else(|| self.goto_line_shortcut(&key, modifiers))
                .or_else(|| self.datetime_shortcut(&key, modifiers))
            {
                Some(reaction) => reaction,
                None => AppLogic::handle(
                    &mut self.run,
                    UiEvent::KeyPressed {
                        key,
                        modifiers,
                        repeat,
                    },
                    backend,
                ),
            }
        } else if let UiEvent::TabBar(id, TabBarEvent::TabClosed { index }) = event {
            // A click on a *modified* tab's close button needs the same
            // save prompt Ctrl+W gets from `Self::close_shortcut` — ahead
            // of `Scratchpad::close_tab`'s own silent refusal, for the
            // same reason that shortcut intercepts ahead of
            // `Scratchpad::global_shortcut`. A clean tab (or one that
            // turns out not to exist) falls straight through to
            // `Scratchpad`'s own unconditional `TabClosed` handling,
            // unchanged from before this prompt existed.
            if id == WidgetId::new(TAB_BAR_ID) && self.run.tab_is_modified(index) {
                self.request_close_tab(index, backend)
            } else {
                AppLogic::handle(
                    &mut self.run,
                    UiEvent::TabBar(id, TabBarEvent::TabClosed { index }),
                    backend,
                )
            }
        } else if matches!(
            &event,
            UiEvent::StatusBar(id, StatusBarEvent::SegmentClicked { id: seg_id })
                if *id == WidgetId::new(STATUS_BAR_ID) && *seg_id == WidgetId::new(KEYMAP_ACTION_ID)
        ) {
            self.toggle_keymap();
            Reaction::Redraw
        } else if matches!(
            &event,
            UiEvent::Accelerator(id, _) if id.as_str() == PREVIEW_ACCELERATOR_ID
        ) {
            // Ctrl+Shift+V (#16) — see `Self::setup`'s registration for
            // why this arrives as `Accelerator`, never a raw `KeyPressed`.
            self.run.toggle_preview();
            Reaction::Redraw
        } else if let UiEvent::OpenRequested { files, .. } = event {
            // `urls` is ignored — quadpad opens files, not links. A
            // second launch forwarding its own `argv` here is what
            // "activates it" instead of duplicating it: each already-open
            // path just activates its existing tab via `open_path`.
            for path in files {
                self.open_path(path, backend);
            }
            Reaction::Redraw
        } else if matches!(event, UiEvent::WindowFocused(true)) {
            // The window regained focus: check every file-backed tab
            // against its own file now, rather than on some polling
            // cadence — see `Tab::check_external_change` for what each
            // tab does with what it finds.
            self.run.check_external_changes();
            self.reload_settings();
            Reaction::Redraw
        } else {
            AppLogic::handle(&mut self.run, event, backend)
        };
        if restore_focus {
            backend.set_focus(Some(WidgetId::new(EDITOR_ID)));
        }
        if let Some(before) = before {
            // Only the document, cursor, scroll or tab set moving the
            // debounce deadline — not every `UiEvent` (mouse motion,
            // focus changes, resizes) — keeps a quiet window from
            // pushing the save out indefinitely while still catching
            // every real edit.
            if self.run.snapshot() != before {
                self.debounce.mark_dirty(Instant::now());
            }
        }
        // Neither the real GTK nor macOS runner ever drops `QuadpadApp`
        // (GTK keeps an `Rc` alive inside its idle-poll closure; macOS's
        // `NSApp.run()` exits through `exit()`), so `Drop` alone would
        // silently discard whatever the debounce window was still
        // waiting out. Flushing synchronously here — on the window
        // actually closing, and on any reaction that ends the run loop
        // — is what makes "closing the window or quitting never
        // discards" true outside the test drivers, which do drop the
        // app by value. `Drop` stays as a backstop for anything that
        // reaches it (tests, a future headless host).
        if is_window_close || reaction == Reaction::Exit {
            self.flush();
        }
        reaction
    }

    /// Writes the debounced save once `SAVE_DEBOUNCE` has elapsed since
    /// the last edit, and otherwise asks to be woken right when it will
    /// have — so a save happens promptly after the user stops typing
    /// rather than waiting on a backend's own idle-poll cadence (up to
    /// 250ms longer per [`AppLogic::tick`]'s own doc table).
    fn tick(&mut self, backend: &mut dyn Backend) -> Reaction {
        let reaction = AppLogic::tick(&mut self.run, backend);
        if self.store.is_none() {
            return reaction;
        }
        let now = Instant::now();
        if self.debounce.should_flush(now) {
            self.flush();
            return reaction;
        }
        match self.debounce.remaining(now) {
            Some(remaining) => reaction.merge(Reaction::RedrawAfter(remaining)),
            None => reaction,
        }
    }

    fn extra_tab_stops(&self, area: Self::AreaId) -> Vec<(WidgetId, Rect)> {
        AppLogic::extra_tab_stops(&self.run, area)
    }
}

impl Drop for QuadpadApp {
    /// Closing the window or quitting never discards an edit still
    /// waiting out the debounce window — see [`Self::flush`].
    fn drop(&mut self) {
        if self.debounce.is_dirty() {
            self.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn opened(id: u64, path: &str, text: &str) -> Tab {
        Tab::from_opened(
            id,
            PathBuf::from(path),
            crate::encoding::decode(text.as_bytes()).unwrap(),
            KeymapSetting::Vscode,
        )
    }

    #[test]
    fn a_freshly_opened_file_shows_its_name_and_text_and_is_unmodified() {
        let tab = opened(0, "/tmp/notes.txt", "hello from disk");
        assert_eq!(tab.display_name(), "notes.txt");
        assert_eq!(tab.editor.text(), "hello from disk");
        assert!(!tab.is_modified(), "opening a file is not itself an edit");
    }

    #[test]
    fn a_missing_tabs_display_name_says_so() {
        let mut tab = opened(0, "/tmp/gone.txt", "text");
        tab.missing = true;
        assert_eq!(tab.display_name(), "gone.txt (missing)");
    }

    #[test]
    fn mark_saved_clears_modified_and_missing_and_adopts_the_new_path() {
        let mut tab = Tab::new(0, KeymapSetting::Vscode);
        tab.editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        tab.missing = true;
        assert!(tab.is_modified());

        tab.mark_saved(PathBuf::from("/tmp/saved.txt"));
        assert!(!tab.is_modified(), "a save clears the modified marker");
        assert!(!tab.missing, "a save writes the file back into existence");
        assert_eq!(tab.path.as_deref(), Some(Path::new("/tmp/saved.txt")));
    }

    /// Ctrl+Z (undo) for `tab` — a free helper rather than literal
    /// `Key::Char('z')`/`Modifiers { ctrl: true, .. }` repeated at every
    /// call site below.
    fn ctrl_z(tab: &mut Tab) {
        tab.editor.update(EditorInput::key(
            Key::Char('z'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        ));
    }

    #[test]
    fn a_save_does_not_clear_undo_history() {
        let mut tab = Tab::new(0, KeymapSetting::Vscode);
        tab.editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        assert_eq!(tab.editor.text(), "x");

        tab.mark_saved(PathBuf::from("/tmp/saved.txt"));
        assert!(!tab.is_modified(), "a save clears the modified marker");

        ctrl_z(&mut tab);
        assert_eq!(
            tab.editor.text(),
            "",
            "undo must still reach back past a save, unlike clearing undo \
             history on every save would allow"
        );
    }

    #[test]
    fn undoing_past_a_save_point_reports_modified_again() {
        let mut tab = Tab::new(0, KeymapSetting::Vscode);
        tab.editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        tab.mark_saved(PathBuf::from("/tmp/saved.txt"));
        assert!(!tab.is_modified());

        ctrl_z(&mut tab);
        assert!(
            tab.is_modified(),
            "undoing past the save point means the live text no longer \
             matches what was last written to disk"
        );
    }

    /// A clean, file-backed tab (`modified: false`) restored from a
    /// store, whose file then changes while quadpad isn't running at
    /// all: the next focus check must still catch it. Regression test
    /// for `Tab::from_restored` once trusting a fresh disk read as the
    /// baseline instead of the snapshot made this undetectable — the
    /// fresh read already matched the new disk text by the time
    /// `check_external_change` looked.
    #[test]
    fn a_restored_unmodified_tab_detects_a_change_made_while_quadpad_was_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "original text").unwrap();

        let restored = persistence::RestoredTab {
            id: 0,
            text: "original text".to_string(),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
            cursor: (0, 0),
            scroll: (0, 0),
            path: Some(path.clone()),
            missing: false,
            modified: false,
        };
        let mut tab = Tab::from_restored(restored, KeymapSetting::Vscode);
        assert!(!tab.is_modified());

        // Edited by another program while quadpad was closed, before
        // this run's first `WindowFocused(true)`.
        std::fs::write(&path, "edited while quadpad was closed").unwrap();

        tab.check_external_change();
        assert_eq!(tab.editor.text(), "edited while quadpad was closed");
        assert!(
            !tab.is_modified(),
            "an external reload is not itself an unsaved edit"
        );
    }

    #[test]
    fn check_external_change_does_nothing_when_the_file_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut tab = opened(0, path.to_str().unwrap(), "hello");

        tab.check_external_change();
        assert_eq!(tab.editor.text(), "hello");
        assert!(!tab.conflict);
        assert!(!tab.missing);
    }

    #[test]
    fn check_external_change_flags_missing_then_clears_it_when_the_file_reappears() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut tab = opened(0, path.to_str().unwrap(), "hello");

        std::fs::remove_file(&path).unwrap();
        tab.check_external_change();
        assert!(tab.missing);

        std::fs::write(&path, "hello").unwrap();
        tab.check_external_change();
        assert!(
            !tab.missing,
            "the file reappearing with its known content clears the marker"
        );
    }

    #[test]
    fn check_external_change_sets_conflict_on_a_modified_tab_and_clears_it_once_reverted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut tab = opened(0, path.to_str().unwrap(), "hello");
        tab.editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        assert!(tab.is_modified());

        std::fs::write(&path, "changed on disk").unwrap();
        tab.check_external_change();
        assert!(
            tab.conflict,
            "neither side is safe to overwrite automatically"
        );
        assert_eq!(
            tab.editor.text(),
            "xhello",
            "a conflict never touches the live buffer"
        );

        std::fs::write(&path, "hello").unwrap();
        tab.check_external_change();
        assert!(
            !tab.conflict,
            "the disk change reverting back to the known text clears the conflict"
        );
    }

    #[test]
    fn check_external_change_leaves_the_tab_alone_when_the_new_content_fails_to_decode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut tab = opened(0, path.to_str().unwrap(), "hello");

        std::fs::write(&path, [0u8, 1, 2, 3, 0]).unwrap();
        tab.check_external_change();
        assert_eq!(
            tab.editor.text(),
            "hello",
            "nothing safe to do with content decode refuses, so the buffer is untouched"
        );
        assert!(!tab.conflict);
    }

    #[test]
    fn a_restored_tabs_persisted_modified_flag_survives_with_no_undo_tree() {
        let restored = persistence::RestoredTab {
            id: 0,
            text: "unsaved edit".to_string(),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
            cursor: (0, 0),
            scroll: (0, 0),
            path: Some(PathBuf::from("/tmp/restored.txt")),
            missing: false,
            modified: true,
        };
        let mut tab = Tab::from_restored(restored, KeymapSetting::Vscode);
        assert!(
            tab.is_modified(),
            "a restored tab's persisted modified flag must report dirty even \
             though its freshly built document has no undo tree to show that"
        );

        tab.mark_saved(PathBuf::from("/tmp/restored.txt"));
        assert!(
            !tab.is_modified(),
            "saving the restored edit clears the modified marker"
        );
    }

    #[test]
    fn a_restored_modified_tab_refuses_to_close() {
        let restored = persistence::RestoredTab {
            id: 0,
            text: "unsaved edit".to_string(),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
            cursor: (0, 0),
            scroll: (0, 0),
            path: Some(PathBuf::from("/tmp/restored.txt")),
            missing: false,
            modified: true,
        };
        let mut pad = Scratchpad::from_restored(
            Loaded {
                tabs: vec![restored],
                active: 0,
                next_id: 1,
                index_recovered: false,
                layout: None,
            },
            KeymapSetting::Vscode,
        );
        pad.open_tab(); // a second, clean tab — closing the last tab is refused regardless.
        assert!(
            !pad.close_tab(0),
            "a restored tab with unsaved edits must refuse to close, the same \
             as a modified tab edited live this run"
        );
        assert_eq!(pad.tabs.len(), 2);
    }

    #[test]
    fn open_file_tab_inserts_right_after_the_active_tab_and_activates_it() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_file_tab(
            PathBuf::from("/tmp/opened.txt"),
            crate::encoding::decode(b"content").unwrap(),
        );
        assert_eq!(pad.tabs.len(), 2);
        assert_eq!(pad.active, 1);
        assert_eq!(pad.active_tab().editor.text(), "content");
        assert_eq!(pad.active_tab().display_name(), "opened.txt");
    }

    #[test]
    fn new_app_has_no_panics_building_its_view() {
        // A display-free smoke check that construction alone (no
        // backend) doesn't panic; the black-box tests under `tests/`
        // exercise the real behaviour through `TuiDriver`/`GtkDriver`.
        let app = QuadpadApp::new();
        let _ = AppLogic::frame_tree(&app, ());
    }

    #[test]
    fn new_scratchpad_has_one_clean_tab() {
        let pad = Scratchpad::new(KeymapSetting::Vscode);
        assert_eq!(pad.tabs.len(), 1);
        assert_eq!(pad.active, 0);
        assert!(!pad.active_tab().is_modified());
    }

    #[test]
    fn open_tab_adds_and_activates_a_new_empty_tab() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_tab();
        assert_eq!(pad.tabs.len(), 2);
        assert_eq!(pad.active, 1);
        assert_eq!(pad.active_tab().editor.text(), "");
    }

    #[test]
    fn close_tab_refuses_a_modified_tab_but_allows_a_clean_one() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_tab();
        pad.active_tab_mut()
            .editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        assert!(pad.active_tab().is_modified());
        assert!(!pad.close_tab(1), "a modified tab must stay open");
        assert_eq!(pad.tabs.len(), 2);

        assert!(pad.close_tab(0), "an unmodified tab closes");
        assert_eq!(pad.tabs.len(), 1);
        assert_eq!(pad.active, 0);
    }

    #[test]
    fn close_tab_refuses_the_last_remaining_tab() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        assert!(!pad.close_tab(0));
        assert_eq!(pad.tabs.len(), 1);
    }

    #[test]
    fn force_close_tab_resets_the_last_remaining_tab_instead_of_refusing() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        let original_id = pad.tabs[0].id;
        pad.active_tab_mut()
            .editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        assert!(pad.active_tab().is_modified());

        assert!(
            pad.force_close_tab(0),
            "the only tab must still report as closed"
        );
        assert_eq!(pad.tabs.len(), 1, "quadpad always keeps one tab open");
        assert_eq!(pad.active, 0);
        assert!(
            !pad.active_tab().is_modified(),
            "the reset tab must be a fresh, unmodified one"
        );
        assert_eq!(pad.active_tab().editor.text(), "");
        assert_ne!(
            pad.tabs[0].id, original_id,
            "the reset tab must be a genuinely new tab, not the old one left in place"
        );
    }

    #[test]
    fn cycle_wraps_at_both_ends() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_tab();
        pad.open_tab();
        assert_eq!(pad.active, 2);
        pad.cycle(1);
        assert_eq!(
            pad.active, 0,
            "cycling past the last tab wraps to the first"
        );
        pad.cycle(-1);
        assert_eq!(
            pad.active, 2,
            "cycling before the first tab wraps to the last"
        );
    }

    #[test]
    fn typing_enter_grows_the_tracked_line_breaks() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        assert_eq!(pad.active_tab().line_endings.observed().len(), 0);
        pad.update(ScratchpadMsg::Editor(EditorInput::key(
            Key::Named(quadraui::NamedKey::Enter),
            Modifiers::default(),
        )));
        assert_eq!(
            pad.active_tab().line_endings.observed().len(),
            1,
            "a typed Enter should be tracked as one line break"
        );
    }

    #[test]
    fn cycle_line_ending_message_converts_the_active_tab() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        let before = pad.active_tab().line_endings.summary();
        pad.update(ScratchpadMsg::CycleLineEnding);
        let after = pad.active_tab().line_endings.summary();
        assert_ne!(before, after, "cycling should change the summary");
    }

    #[test]
    fn an_event_that_changes_nothing_does_not_mark_the_debounce_dirty() {
        // Same-module access to `QuadpadApp::debounce` (private) lets
        // this inspect the gate directly instead of needing a real
        // elapsed `SAVE_DEBOUNCE` wait to observe the effect.
        use quadraui::testing::ConformanceDriver;

        let dir = tempfile::tempdir().expect("temp data dir");
        let mut tui =
            quadraui::tui::testing::TuiDriver::new(QuadpadApp::with_persistence(dir.path()), 20, 5);
        assert!(
            !tui.app().debounce.is_dirty(),
            "a freshly restored app has nothing unsaved yet"
        );

        tui.dispatch(UiEvent::MouseMoved {
            position: quadraui::Point::new(1.0, 1.0),
            buttons: quadraui::ButtonMask::default(),
        });
        assert!(
            !tui.app().debounce.is_dirty(),
            "mouse motion alone changes no document/cursor/scroll/tab state, \
             so it must not push the save deadline out"
        );

        tui.type_text("x");
        assert!(
            tui.app().debounce.is_dirty(),
            "an actual edit must still mark the debounce dirty"
        );
    }

    #[test]
    fn opening_a_relative_cli_argument_stores_an_absolute_path() {
        // Same-module access to `QuadpadApp::run`/`Tab::path` (both
        // private) lets this inspect the stored path directly, rather
        // than only the file name a black-box screen assertion can see.
        let cwd = std::env::current_dir().expect("current dir");
        let fixture_dir = tempfile::Builder::new()
            .prefix("quadpad_test_")
            .tempdir_in(&cwd)
            .expect("temp dir under cwd");
        let absolute = fixture_dir.path().join("relative_arg.txt");
        std::fs::write(&absolute, "opened via a relative argument").expect("write fixture");
        let relative = absolute
            .strip_prefix(&cwd)
            .expect("fixture lives under cwd")
            .to_path_buf();
        assert!(
            relative.is_relative(),
            "test setup must hand `with_cli_args` a relative path"
        );

        let app = QuadpadApp::new().with_cli_args(vec![relative]);
        let tui = quadraui::tui::testing::TuiDriver::new(app, 20, 5);
        let stored = tui
            .app()
            .run
            .active_tab()
            .path
            .clone()
            .expect("the CLI argument should have opened a file-backed tab");
        assert!(
            stored.is_absolute(),
            "a relative command-line argument must be resolved to an absolute \
             path before it is ever stored on a tab, so a later save to the \
             same `Store` persists it in a form that still resolves after a \
             launch from a different cwd: {stored:?}"
        );
        assert_eq!(
            stored, absolute,
            "the resolved path should name the exact fixture the relative \
             argument pointed at"
        );
    }
}

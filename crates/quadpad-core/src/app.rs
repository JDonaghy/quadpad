//! quadpad's app skeleton: one window, a tab strip of scratchpads, VS
//! Code keys.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use quadraui::app::{EditorInput, EditorWidget};
use quadraui::compose::TabDropInstruction;
use quadraui::{
    Accelerator, AcceleratorId, AcceleratorScope, AppLogic, AppMenu, AppMenuEvent, AppMenuState,
    Backend, Color, CommandLine, DROP_OVERLAY_ZONE_ID, DialogSeverity, DrawsPrimitives, DropEdge,
    EditorEvent, EditorHit, FR_PANEL_WIDTH, FileDialogOptions, FindReplaceEvent, FindReplaceField,
    FindReplacePanel, FindReplaceToggle, FrameTree, GroupLayout, Handled, Key, KeyBinding,
    Markdown, MessageDialogButton, MessageDialogOptions, Modifiers, MouseButton, PointerKind,
    Reaction, Rect, ScreenLayout, StatusBarEvent, StatusBarSegment, Surface, TabGroup,
    TabGroupEvent, TabGroupPane, TabGroupPrimitiveLayout, TabGroupState, TabGroupTab, TextDisplay,
    TextDisplayEvent, TextDisplayLine, UiEvent, WidgetId, resolve_bar_height,
};
use quadraui_editor::keymap::{KeymapCommand, VIM_KEYMAP_NAME};
use quadraui_editor::view_option::{ViewOption, ViewOptionCommand};
use quadraui_editor::{EditorHost, Keymap, UndoKind, VimKeymap, VsCodeKeymap};
use quadraui_syntax::{Syntax, SyntaxLanguage};
use quadraui_text::{Edit, Effect, Pos, Selection, Selections};

use crate::command::Command;
use crate::encoding::{DecodedText, Encoding, LineEndings};
use crate::ex::ExCommand;
use crate::find;
use crate::layout::{Pane, PaneId, PaneLayout};
use crate::menu;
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
/// relative, because [`Store::save_with_layout`] writes it into the index verbatim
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

/// The largest buffer, in bytes, that gets syntax highlighting. Every
/// edit past this size would spend its whole parse budget and leave the
/// colours trailing behind the typing, so plain text is the better trade.
const MAX_HIGHLIGHTED_BYTES: usize = 1024 * 1024;

/// How long [`QuadpadApp::tick`] leaves the event loop free between two
/// slices of an unfinished parse, so typing stays ahead of it.
const SYNTAX_SLICE_GAP: Duration = Duration::from_millis(10);

/// What [`Scratchpad::continue_syntax`] did.
enum SyntaxProgress {
    /// No tab has an unfinished parse.
    Idle,
    /// The parse needs more slices.
    Pending,
    /// The parse is complete, so that tab's colours are current.
    Finished,
}

/// The file a `:` command's argument names: a leading `~/` is the home
/// directory, and a relative path is resolved by [`absolute_path`].
fn typed_path(typed: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match (typed.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => absolute_path(PathBuf::from(typed)),
    }
}

/// Prefix for a pane's own editor widget id — [`pane_editor_id`] appends
/// the pane's own stable key, since every open pane shows its active
/// tab's editor at once now (not just one tab, window-wide, the way a
/// single `EditorWidget` id could be reused for before split groups
/// existed). The backend's keyboard focus (set once, in
/// [`QuadpadApp::setup`]) names one of these ids directly; a pane's own
/// tab-strip click moves focus to the pane's own sub-target instead
/// (`TabGroup::press`'s own `cx.request_focus`), so [`QuadpadApp::handle`]
/// hands it back to that pane's editor id after every
/// `TabActivated`/`TabClosed`.
const EDITOR_ID: &str = "quadpad:editor";

/// A pane's own editor widget id — see [`EDITOR_ID`].
fn pane_editor_id(pane: PaneId) -> WidgetId {
    WidgetId::new(format!("{EDITOR_ID}:{}", pane.as_u64()))
}

/// Addresses quadpad's split editor groups — exported so a black-box
/// test can locate a pane's own tab strip
/// (`"{TAB_GROUP_ID}:pane{k}:tabs"`, [`quadraui::TabGroup::pane_tab_bar`]'s
/// own id scheme) for `TuiDriver`/`GtkDriver`'s
/// `tab_center`/`tab_close_center`.
pub const TAB_GROUP_ID: &str = "quadpad:tabgroup";

/// Addresses the status bar shown below the editor.
const STATUS_BAR_ID: &str = "quadpad:status-bar";

/// The `:`/`/`/`?` prompt and message row — see
/// [`Scratchpad::command_line_descriptor`].
const COMMAND_LINE_ID: &str = "quadpad:command-line";

/// Addresses the Ctrl+F/Ctrl+H find/replace overlay.
const FIND_REPLACE_ID: &str = "quadpad:find-replace";

/// Prefix for a pane's own markdown preview widget id — see
/// [`EDITOR_ID`]'s doc for why a pane needs its own, rather than one
/// window-wide id, now that more than one pane can be open (and showing
/// a preview) at once. Rebuilt every frame from that pane's active tab's
/// own text, so it never needs a manual refresh.
const PREVIEW_ID: &str = "quadpad:preview";

/// A pane's own markdown preview widget id — see [`PREVIEW_ID`].
fn pane_preview_id(pane: PaneId) -> WidgetId {
    WidgetId::new(format!("{PREVIEW_ID}:{}", pane.as_u64()))
}

/// The rect [`QuadpadApp::menu`]'s bar paints into and is routed
/// against: the full window width, above everything else, one
/// [`resolve_bar_height`] row tall — computed fresh from the caller's
/// own viewport width and chrome line height rather than cached, since
/// both [`QuadpadApp::render`] and [`QuadpadApp::handle`] already have
/// those in hand. Note this is the *requested* bar height; under a
/// native menu style, `MenuBar::present` installs the platform bar
/// instead of painting here and reports a zero-height layout, so
/// callers that lay out content below the bar must use what `present`
/// actually returns, not this rect's height.
fn menu_bar_rect(viewport_width: f32, chrome_line_height: f32) -> Rect {
    Rect::new(
        0.0,
        0.0,
        viewport_width,
        resolve_bar_height(chrome_line_height),
    )
}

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

/// The Settings menu's "Font" item steps through this list on every
/// click — `None` is the backend's own default family, matching
/// [`Settings::font`]'s own `None`. A short, common, monospace set
/// until quadpad has a real font-choice dialog to pick from every
/// family the platform has installed.
const FONT_CHOICES: &[Option<&str>] = &[
    None,
    Some("Cascadia Code"),
    Some("Fira Code"),
    Some("JetBrains Mono"),
    Some("Consolas"),
];

/// One scratchpad tab's own editing session — independent of every
/// other tab's, except a [`Self::duplicate_view`] sibling, which aliases
/// the same `quadraui_editor::Editor` session and document (see that
/// method's own doc) and is kept describing the same document by
/// [`Scratchpad::sync_shared_tab_state`].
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
    /// This tab's text as of the last point it was known clean — the
    /// real file at [`Self::path`] for a file-backed tab, or just its own
    /// starting text for a plain scratchpad with none — set on new
    /// ([`Self::new`]), open ([`Self::from_opened`]), restore
    /// ([`Self::from_restored`] — the persisted snapshot itself, for an
    /// unmodified tab, since that snapshot *is* the last known disk text;
    /// see that function's doc for the modified case, which has no such
    /// baseline), save ([`Self::mark_saved`]) and reload
    /// ([`Self::check_external_change`]). `None` only for a restored tab
    /// that was modified when the app last closed, where
    /// [`Self::restored_dirty`] carries the same fact instead.
    /// [`Self::check_external_change`] compares this against a fresh
    /// read to tell "the file changed since quadpad last looked" from
    /// "this tab merely has unsaved edits", which a straight
    /// buffer-vs-disk comparison can't: a modified buffer always differs
    /// from disk, changed or not. [`Self::is_modified`] also compares
    /// this against the live buffer, as a check the undo tree alone can
    /// lag behind.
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

/// The fields that describe a [`Tab`]'s *document* rather than its own
/// view of it — path, encoding, line endings, and the disk/save/conflict
/// bookkeeping. [`Tab::duplicate_view`] seeds these once onto a second
/// tab aliasing the same document; [`Tab::shared_state`]/
/// [`Tab::apply_shared_state`] are how [`Scratchpad::sync_shared_tab_state`]
/// keeps every such pair equal afterwards too, since nothing here is true
/// of one tab without being equally true of every other tab describing
/// the same underlying buffer.
struct SharedTabState {
    path: Option<PathBuf>,
    encoding: Encoding,
    line_endings: LineEndings,
    missing: bool,
    conflict: bool,
    known_disk_text: Option<String>,
    saved_node_id: Option<usize>,
    restored_dirty: bool,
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

/// The host [`Tab::document_mut`] closes a typing burst through. Closing
/// one only ends a document undo group, which needs nothing from a host,
/// so every [`EditorHost`] method keeps its default.
struct BurstHost;

impl EditorHost for BurstHost {}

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
            known_disk_text: Some(String::new()),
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
        let mut tab = Self {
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
        };
        tab.sync_language();
        tab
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
        tab.sync_language();
        let (line, col) = tab.clamp_pos(restored.cursor);
        let (scroll_top, scroll_left) = tab.clamp_pos(restored.scroll);
        let view_id = tab.editor.view_id();
        if let Some(view) = tab.editor.session_mut().view_mut(view_id) {
            view.set_selections(Selections::cursor(Pos::new(line, col)));
            view.set_scroll(scroll_top, scroll_left);
        }
        tab
    }

    /// A second [`Tab`] over the same document as `self`, for
    /// [`Scratchpad::split_editor`]'s "same buffer in two groups at
    /// once": a fresh `quadraui_editor::View` on `self`'s own document, routed
    /// through a new [`EditorWidget::from_shared_session`] that aliases
    /// `self.editor`'s session rather than owning a new one. An edit
    /// applied through either tab's [`EditorWidget::update`] (or any
    /// other mutating method) is therefore visible through the other
    /// immediately — the consistency `quadraui_editor::Editor::new_view`
    /// already keeps for several views of one document, now spanning
    /// two [`Tab`]s instead of needing both views inside a single one.
    ///
    /// `id` is the new tab's own id. The new view starts with `self`'s
    /// own cursor, selection and scroll already carried over (so the
    /// split opens showing exactly what was on screen, VS Code's own
    /// "Split Editor" convention), but is independent from that point
    /// on. Every other field this copies out of `self` — path, encoding,
    /// line endings, disk baseline, save point — describes the document,
    /// not this view, so it only starts out identical: nothing here keeps
    /// it that way afterwards. [`Scratchpad::sync_shared_tab_state`] is
    /// what does, every time one of these fields changes on either tab;
    /// see [`Self::shared_state`]'s own doc. Only the view and the
    /// preview pane's own visibility (reset to closed) are genuinely
    /// per-tab, never synced.
    fn duplicate_view(&self, id: u64, keymap: KeymapSetting) -> Self {
        let source_view = self.editor.view_id();
        let (doc_id, selections, scroll_top, scroll_left) = {
            let session = self.editor.session();
            let view = session
                .view(source_view)
                .expect("a tab's own view is always open on its session");
            (
                view.document(),
                view.selections().clone(),
                view.scroll_top(),
                view.scroll_left(),
            )
        };
        let shared = self.editor.shared_session();
        let new_view = shared.borrow_mut().new_view(doc_id, make_keymap(keymap));
        if let Some(view) = shared.borrow_mut().view_mut(new_view) {
            view.set_selections(selections);
            view.set_scroll(scroll_top, scroll_left);
        }
        let editor = EditorWidget::from_shared_session(EDITOR_ID, shared, new_view);
        let mut tab = Self {
            id,
            editor,
            encoding: self.encoding,
            line_endings: self.line_endings.clone(),
            path: None,
            missing: false,
            conflict: false,
            known_disk_text: None,
            saved_node_id: None,
            restored_dirty: false,
            preview_visible: false,
            preview_scroll: 0,
        };
        tab.apply_shared_state(&self.shared_state());
        tab
    }

    /// This tab's own document, within its session — [`Self::shares_document_with`]'s
    /// own identity, alongside the session itself.
    fn doc_id(&self) -> quadraui_editor::DocumentId {
        let view_id = self.editor.view_id();
        self.editor
            .session()
            .view(view_id)
            .map(|view| view.document())
            .expect("a tab's own view is always open on its session")
    }

    /// Whether `self` and `other` are two [`Self::duplicate_view`] views
    /// of the very same document: their editors alias the same
    /// [`EditorWidget::shared_session`] *and* point at the same document
    /// within it. Nothing but [`Self::duplicate_view`] ever hands two
    /// tabs the same session, so the session check alone already rules
    /// out every unrelated tab; the document check on top of it is
    /// belt-and-braces for a session that someday holds more than one.
    fn shares_document_with(&self, other: &Tab) -> bool {
        Rc::ptr_eq(
            &self.editor.shared_session(),
            &other.editor.shared_session(),
        ) && self.doc_id() == other.doc_id()
    }

    /// A snapshot of every field [`Self::duplicate_view`] seeds once from
    /// the tab it copies — for [`Scratchpad::sync_shared_tab_state`] to
    /// push onto every other tab [`Self::shares_document_with`] this one,
    /// so they stay equal for the document's whole lifetime, not just at
    /// split time.
    fn shared_state(&self) -> SharedTabState {
        SharedTabState {
            path: self.path.clone(),
            encoding: self.encoding,
            line_endings: self.line_endings.clone(),
            missing: self.missing,
            conflict: self.conflict,
            known_disk_text: self.known_disk_text.clone(),
            saved_node_id: self.saved_node_id,
            restored_dirty: self.restored_dirty,
        }
    }

    /// Applies a sibling's [`Self::shared_state`] onto this tab.
    fn apply_shared_state(&mut self, state: &SharedTabState) {
        self.path = state.path.clone();
        self.encoding = state.encoding;
        self.line_endings = state.line_endings.clone();
        self.missing = state.missing;
        self.conflict = state.conflict;
        self.known_disk_text = state.known_disk_text.clone();
        self.saved_node_id = state.saved_node_id;
        self.restored_dirty = state.restored_dirty;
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

    /// Whether the primary selection spans any text — the Edit menu's
    /// Cut/Copy items (see [`menu::edit_menu`]) disable themselves
    /// without one, the same `Selection::is_cursor` check either keymap's
    /// own rendering already uses to tell a bare cursor from a real
    /// selection.
    fn has_selection(&self) -> bool {
        self.editor
            .selections()
            .is_some_and(|s| !s.primary().is_cursor())
    }

    /// Whether this tab's editor soft-wraps long lines.
    fn wraps(&self) -> bool {
        let view_id = self.editor.view_id();
        self.editor
            .session()
            .view(view_id)
            .is_some_and(|view| view.wrap())
    }

    /// Turns soft wrap on or off for this tab's editor. Turning it on
    /// also resets the horizontal scroll, since a wrapped view never
    /// scrolls sideways.
    fn set_wrap(&mut self, wrap: bool) {
        let view_id = self.editor.view_id();
        if let Some(view) = self.editor.session_mut().view_mut(view_id) {
            view.set_wrap(wrap);
            if wrap {
                let top = view.scroll_top();
                view.set_scroll(top, 0);
            }
        }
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
    ///
    /// A live text compare against [`Self::known_disk_text`] backs this
    /// up: the tree only gains a node once a VS Code typing burst or a
    /// vim Insert/Replace session's own group commits, which can lag
    /// several keystrokes behind the text already on screen, so a check
    /// run mid-burst would otherwise answer "clean" for a buffer that
    /// plainly isn't. This can only ever turn a `false` the tree
    /// comparison alone would give into `true` — [`Self::known_disk_text`]
    /// is kept exactly in step with [`Self::saved_node_id`] everywhere
    /// both are set, so the two already agree once the group closes.
    fn is_modified(&self) -> bool {
        if self.restored_dirty {
            return true;
        }
        let current = self.document().and_then(|doc| doc.undo_tree_current_id());
        if current.unwrap_or(0) != self.saved_node_id.unwrap_or(0) {
            return true;
        }
        self.known_disk_text.as_deref() != Some(self.editor.text().as_str())
    }

    /// The active document behind this tab's single view, if the session
    /// still holds both — always `Some` in practice, since nothing in
    /// this crate ever removes a tab's own view or document.
    fn document(&self) -> Option<std::cell::Ref<'_, quadraui_editor::Document>> {
        let view_id = self.editor.view_id();
        std::cell::Ref::filter_map(self.editor.session(), |session| {
            session
                .view(view_id)
                .and_then(|view| session.document(view.document()))
        })
        .ok()
    }

    /// [`Self::document`], mutable — for a find/replace edit
    /// [`EditorWidget`] has no method of its own for, the same seam
    /// [`EditorWidget::session_mut`]'s own doc points a host at.
    ///
    /// Closes the view's open VS Code typing burst first
    /// ([`quadraui_editor::Editor::close_undo_burst`]): the burst holds a
    /// document undo group open across keys, so without this an edit made
    /// here would nest inside it and undo together with the typing before
    /// it, instead of as its own step.
    fn document_mut(&mut self) -> Option<std::cell::RefMut<'_, quadraui_editor::Document>> {
        let view_id = self.editor.view_id();
        let _ = self
            .editor
            .session_mut()
            .close_undo_burst(&mut BurstHost, view_id);
        let doc_id = self.editor.session().view(view_id)?.document();
        std::cell::RefMut::filter_map(self.editor.session_mut(), |session| {
            session.document_mut(doc_id)
        })
        .ok()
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
        let mut session = self.editor.session_mut();
        let Some(view) = session.view_mut(view_id) else {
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
        {
            let Some(mut doc) = self.document_mut() else {
                return;
            };
            if doc.apply(Edit::insert(pos, text)).is_err() {
                return;
            }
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

    /// Highlights the buffer as the language its file name says, or not at
    /// all for a scratchpad, an unknown extension or a buffer over
    /// [`MAX_HIGHLIGHTED_BYTES`]. Does nothing when that is already so,
    /// so a plain save never parses again. The document belongs to every
    /// [`Self::duplicate_view`] of it, so the others follow.
    fn sync_language(&mut self) {
        let language = self
            .path
            .as_deref()
            .and_then(|path| SyntaxLanguage::from_path(&path.to_string_lossy()))
            .filter(|_| self.editor.text().len() <= MAX_HIGHLIGHTED_BYTES);
        let Some(mut doc) = self.document_mut() else {
            return;
        };
        if doc.syntax().map(Syntax::language) == language {
            return;
        }
        match language {
            Some(language) => doc.attach_syntax(Syntax::new_for_language(language)),
            None => {
                doc.detach_syntax();
            }
        }
    }

    /// vim's report after a write: `"notes.txt" 12L, 340B written`, for
    /// `path` or else this tab's own file. `None` with neither.
    fn written_message(&self, path: Option<&std::path::Path>) -> Option<String> {
        let name = path.or(self.path.as_deref())?.file_name()?;
        let text = self.editor.text();
        Some(format!(
            "\"{}\" {}L, {}B written",
            name.to_string_lossy(),
            text.lines().count(),
            self.encode_bytes().len()
        ))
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
    /// resolving any conflict by overwriting whatever was there. Updates
    /// only `self` — [`Scratchpad::mark_saved`] is what also pushes this
    /// same state onto every [`Self::shares_document_with`] sibling, so
    /// saving through one view of a split buffer doesn't leave the other
    /// still pointing at a stale path or dirty marker.
    fn mark_saved(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.sync_language();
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
    /// edits reloads it in place via [`EditorWidget::set_text`] — edited
    /// inside this tab's own shared document rather than built as a fresh
    /// [`EditorWidget`], so a [`Self::shares_document_with`] sibling's
    /// view reloads right along with it instead of being left on a
    /// session this tab no longer shares — with the new text becoming
    /// the new clean point, and the cursor and scroll clamped back to
    /// where they were rather than reset to the top, same as
    /// [`Self::from_restored`]; changed while this tab has unsaved edits
    /// leaves both sides alone and only sets [`Self::conflict`], per
    /// CLAUDE.md's "never overwrite either side". Either way,
    /// [`Scratchpad::check_external_changes`] is what pushes the result
    /// onto any sibling's own [`Self::path`]/[`Self::missing`]/
    /// [`Self::conflict`]/[`Self::known_disk_text`]/[`Self::saved_node_id`],
    /// which this method only ever updates for `self`.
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
        self.editor.set_text(&decoded.text);
        self.encoding = decoded.encoding;
        self.line_endings = decoded.endings;
        self.missing = false;
        self.conflict = false;
        self.saved_node_id = self.document().and_then(|doc| doc.undo_tree_current_id());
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

/// The tab strip and editor shown in the window: one [`Tab`] per
/// scratchpad, arranged in a [`PaneLayout`] of one or more split editor
/// groups, switched/closed/created with Ctrl+Tab/clicking/dragging/
/// Ctrl+W/Ctrl+N. [`Scratchpad::close_tab`] refuses a modified tab
/// outright — [`QuadpadApp::request_close_tab`] is what asks to save
/// first instead, so no text is ever discarded silently.
struct Scratchpad {
    /// Every open tab, keyed by [`Tab::id`] — not in any particular
    /// order of its own; [`Self::layout`] is what orders and groups
    /// them.
    tabs: Vec<Tab>,
    /// The split pane tree: where every tab in [`Self::tabs`] sits, and
    /// each pane's own active tab. [`crate::app`]'s rendering reads it
    /// fresh every frame to build a [`quadraui::TabGroup`] — see
    /// [`Self::build_tab_group`].
    layout: PaneLayout,
    /// Which pane holds keyboard focus — [`Self::active_tab`]/
    /// [`Self::active_tab_mut`]'s pane, so every other method in this
    /// crate that means "the" active tab (find/replace, save, the
    /// status bar, …) keeps meaning exactly one tab even with several
    /// panes open.
    focused_pane: PaneId,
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
    /// What the last `:` command quadpad ran itself had to report — an
    /// error, or what `:w` wrote. Shown like the editor's own
    /// [`EditorWidget::message`] and, like it, gone at the next key.
    ex_message: Option<String>,
    /// Whether every tab's editor soft-wraps long lines at the viewport
    /// edge — new tabs start with it, and [`Self::set_word_wrap`]
    /// switches every open tab.
    word_wrap: bool,
    /// Whether every tab's editor shows line numbers, kept the same way
    /// by [`Self::set_line_numbers`].
    line_numbers: bool,
}

impl Scratchpad {
    fn new(keymap: KeymapSetting) -> Self {
        let layout = PaneLayout::new(vec![0], 0);
        let focused_pane = layout.panes()[0].id;
        Self {
            tabs: vec![Tab::new(0, keymap)],
            layout,
            focused_pane,
            next_id: 1,
            recovery_notice: None,
            keymap,
            settings_notice: None,
            ex_message: None,
            word_wrap: false,
            line_numbers: true,
        }
    }

    /// Rebuilds from [`persistence::Store::load`]'s result — falls back
    /// to [`Self::new`]'s single empty tab if `loaded` found nothing to
    /// restore (a brand new data directory). [`persistence::Loaded::layout`]
    /// restores the split tree exactly when it names precisely the tabs
    /// just restored — a stale or hand-edited layout naming a tab that
    /// didn't come back (or missing one that did) falls back to one pane
    /// holding every tab, the same shape a pre-#31 index always was,
    /// rather than risk a [`PaneLayout`] whose tabs don't match reality.
    fn from_restored(loaded: Loaded, keymap: KeymapSetting) -> Self {
        if loaded.tabs.is_empty() {
            return Self::new(keymap);
        }
        let active_id = loaded
            .tabs
            .get(loaded.active)
            .map(|t| t.id)
            .unwrap_or(loaded.tabs[0].id);
        let tabs: Vec<Tab> = loaded
            .tabs
            .into_iter()
            .map(|restored| Tab::from_restored(restored, keymap))
            .collect();
        let ids: Vec<u64> = tabs.iter().map(|t| t.id).collect();
        let active_index = ids.iter().position(|&id| id == active_id).unwrap_or(0);
        let layout = loaded
            .layout
            .filter(|layout| layout_names_exactly(layout, &ids))
            .unwrap_or_else(|| PaneLayout::new(ids, active_index));
        let focused_pane = layout
            .find_tab(active_id)
            .unwrap_or_else(|| layout.panes()[0].id);
        Self {
            tabs,
            layout,
            focused_pane,
            next_id: loaded.next_id,
            recovery_notice: loaded.index_recovered.then_some(RECOVERY_NOTICE),
            keymap,
            settings_notice: None,
            ex_message: None,
            word_wrap: false,
            line_numbers: true,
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

    /// Turns soft word wrap on or off for every open tab and every tab
    /// opened from now on.
    fn set_word_wrap(&mut self, wrap: bool) {
        self.word_wrap = wrap;
        for tab in &mut self.tabs {
            tab.set_wrap(wrap);
        }
    }

    /// Shows or hides line numbers in every open tab, and in every tab
    /// opened after this.
    fn set_line_numbers(&mut self, line_numbers: bool) {
        self.line_numbers = line_numbers;
        for tab in &mut self.tabs {
            tab.editor.set_line_numbers(line_numbers);
        }
    }

    /// Adds `tab` to [`Self::tabs`] with the current word-wrap setting
    /// applied; placing it in [`Self::layout`] is the caller's job.
    fn push_tab(&mut self, mut tab: Tab) {
        tab.set_wrap(self.word_wrap);
        tab.editor.set_line_numbers(self.line_numbers);
        self.tabs.push(tab);
    }

    /// A snapshot of every tab's persisted state, in tab order, for
    /// [`persistence::Store::save_with_layout`] — along with the active
    /// tab's flat index and the next id to hand out, so a restore after
    /// this snapshot picks up exactly where this run left off. The
    /// layout itself is [`Self::layout`] — read directly by the caller,
    /// which already holds `self`.
    fn snapshot(&self) -> (Vec<PendingTab>, usize, u64) {
        let active_id = self.active_tab_id();
        let active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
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
        (tabs, active, self.next_id)
    }

    fn tab_by_id(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_by_id_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// [`Self::focused_pane`]'s own [`Pane`], falling back to the
    /// layout's first pane on a stale id (never actually reached in
    /// practice — every mutation that can remove a pane also re-homes
    /// [`Self::focused_pane`] in the same call — but a fallback is
    /// cheaper to keep correct than an `expect` is to keep proven).
    fn focused_pane(&self) -> &Pane {
        self.layout
            .pane(self.focused_pane)
            .unwrap_or_else(|| self.layout.panes()[0])
    }

    /// The id of [`Self::focused_pane`]'s own active tab — what every
    /// "the active tab" method in this crate (find/replace, save, the
    /// status bar, …) means by that phrase.
    fn active_tab_id(&self) -> u64 {
        let pane = self.focused_pane();
        pane.tabs[pane.active]
    }

    fn active_tab(&self) -> &Tab {
        let id = self.active_tab_id();
        self.tab_by_id(id)
            .expect("every pane's tabs are ids of tabs in Self::tabs")
    }

    fn active_tab_mut(&mut self) -> &mut Tab {
        let id = self.active_tab_id();
        self.tab_by_id_mut(id)
            .expect("every pane's tabs are ids of tabs in Self::tabs")
    }

    /// Gives one unfinished syntax parse its next slice: the active tab's
    /// if it has one, so the text being looked at is coloured first, else
    /// any other tab's.
    fn continue_syntax(&mut self) -> SyntaxProgress {
        let active = self.active_tab_id();
        let Some(tab) = self
            .tabs
            .iter_mut()
            .filter(|tab| tab.editor.pending_syntax())
            .min_by_key(|tab| tab.id != active)
        else {
            return SyntaxProgress::Idle;
        };
        if tab.editor.continue_pending_syntax() {
            SyntaxProgress::Finished
        } else {
            SyntaxProgress::Pending
        }
    }

    /// Ctrl+N: opens a new unnamed scratchpad right after the focused
    /// pane's active tab and makes it active, in that same pane. It
    /// starts empty — Notepad never carries the previous tab's text into
    /// a new one.
    fn open_tab(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        self.push_tab(Tab::new(id, self.keymap));
        let pane = self.focused_pane;
        let position = self.focused_pane().active + 1;
        self.layout.insert_tab(pane, position, id);
    }

    /// Ctrl+O, once a file was actually picked and decoded: opens it in
    /// a new tab right after the focused pane's active one and makes it
    /// active — same placement as [`Self::open_tab`], just seeded with
    /// the file's content instead of starting empty.
    fn open_file_tab(&mut self, path: PathBuf, decoded: DecodedText) {
        let id = self.next_id;
        self.next_id += 1;
        self.push_tab(Tab::from_opened(id, path, decoded, self.keymap));
        let pane = self.focused_pane;
        let position = self.focused_pane().active + 1;
        self.layout.insert_tab(pane, position, id);
    }

    /// Ctrl+\ (VS Code's own "Split Editor" chord): shows the focused
    /// pane's active tab's own buffer a second time, side by side in a
    /// new sibling pane — the same buffer open in two groups at once,
    /// [`Tab::duplicate_view`]'s duplicate rather than
    /// [`Self::open_tab`]'s brand-new empty one. Both tabs share one
    /// document (see that method's own doc for what that means), so an
    /// edit through either view is visible through the other right
    /// away. Always succeeds: the duplicate is inserted into the
    /// focused pane right alongside the tab it copies before being
    /// split off, so that pane always holds the two tabs
    /// [`PaneLayout::split_pane`] requires.
    fn split_editor(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        let keymap = keymap_of(&self.active_tab().editor);
        let duplicate = self.active_tab().duplicate_view(id, keymap);
        self.push_tab(duplicate);
        let pane = self.focused_pane;
        let position = self.focused_pane().active + 1;
        self.layout.insert_tab(pane, position, id);
        let new_pane = self
            .layout
            .split_pane(pane, id, crate::layout::SplitDirection::Horizontal, false)
            .expect("just inserted id into pane, which now holds at least 2 tabs");
        self.focused_pane = new_pane;
    }

    /// Every other open tab [`Tab::shares_document_with`] `tab_id` —
    /// empty for a tab with no [`Tab::duplicate_view`] of its own.
    fn sibling_ids(&self, tab_id: u64) -> Vec<u64> {
        let Some(source) = self.tab_by_id(tab_id) else {
            return Vec::new();
        };
        self.tabs
            .iter()
            .filter(|t| t.id != tab_id && t.shares_document_with(source))
            .map(|t| t.id)
            .collect()
    }

    /// Pushes `tab_id`'s own [`Tab::shared_state`] onto every tab
    /// [`Self::sibling_ids`] names — the fix for every place a plain
    /// per-`Tab` field update (a save, an external reload, …) would
    /// otherwise leave a [`Tab::duplicate_view`] sibling holding a stale
    /// path, disk baseline or dirty marker for the very same document.
    /// A no-op once `tab_id` has no siblings.
    fn sync_shared_tab_state(&mut self, tab_id: u64) {
        let siblings = self.sibling_ids(tab_id);
        if siblings.is_empty() {
            return;
        }
        let Some(state) = self.tab_by_id(tab_id).map(Tab::shared_state) else {
            return;
        };
        for id in siblings {
            if let Some(tab) = self.tab_by_id_mut(id) {
                tab.apply_shared_state(&state);
            }
        }
    }

    /// [`Self::write_active_to`]'s own save, plus [`Self::sync_shared_tab_state`]
    /// so a [`Tab::duplicate_view`] sibling of `tab_id` picks up the same
    /// path and clean point instead of still showing `●` (or, for an
    /// until-now-`Untitled` buffer, still having no path of its own at
    /// all) for a document that was in fact just saved through its twin.
    fn mark_saved(&mut self, tab_id: u64, path: PathBuf) {
        if let Some(tab) = self.tab_by_id_mut(tab_id) {
            tab.mark_saved(path);
        }
        self.sync_shared_tab_state(tab_id);
    }

    /// `QuadpadApp::handle`'s `WindowFocused(true)` response: checks
    /// every file-backed tab against its own file, not just the active
    /// one — see [`Tab::check_external_change`] for what each tab does
    /// with what it finds. Runs at most once per document: a
    /// [`Tab::duplicate_view`] sibling of a tab already checked this pass
    /// is skipped and instead given the same result via
    /// [`Self::sync_shared_tab_state`], rather than re-reading (and,
    /// on a reload, re-replacing) the same file's content a second time.
    fn check_external_changes(&mut self) {
        let ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        let mut already_checked: Vec<u64> = Vec::new();
        for id in ids {
            if already_checked.contains(&id) {
                continue;
            }
            if let Some(tab) = self.tab_by_id_mut(id) {
                tab.check_external_change();
            }
            already_checked.extend(self.sibling_ids(id));
            already_checked.push(id);
            self.sync_shared_tab_state(id);
        }
    }

    /// Makes `tab_id` active in whichever pane it's open in, and focuses
    /// that pane — a click on an open tab (or [`Self::open_path`]
    /// activating one already open), as opposed to [`Self::open_tab`]/
    /// [`Self::open_file_tab`] (a tab new to the layout). A no-op if
    /// `tab_id` isn't open anywhere.
    fn focus_tab(&mut self, tab_id: u64) {
        let Some(pane) = self.layout.find_tab(tab_id) else {
            return;
        };
        self.layout.activate_tab(pane, tab_id);
        self.focused_pane = pane;
    }

    /// The id of the tab backed by `path`, if one is already open — via
    /// [`same_file`], so a relative argument and the absolute path a
    /// restored or previously-opened tab carries still match. Used by
    /// [`QuadpadApp::open_path`] so opening a file that's already open
    /// activates its tab instead of adding a duplicate.
    fn tab_id_for_path(&self, path: &std::path::Path) -> Option<u64> {
        self.tabs
            .iter()
            .find(|tab| tab.path.as_deref().is_some_and(|p| same_file(p, path)))
            .map(|tab| tab.id)
    }

    /// Activates the tab `delta` positions from the focused pane's
    /// active one, wrapping at both ends of that pane's own tab list —
    /// Ctrl+Tab/Ctrl+Shift+Tab stay within the group being edited, the
    /// same VS Code convention `quadraui::Workspace` follows.
    fn cycle(&mut self, delta: isize) {
        let pane = self.focused_pane;
        let tabs = &self.focused_pane().tabs;
        let len = tabs.len() as isize;
        if len == 0 {
            return;
        }
        let current = self.focused_pane().active as isize;
        let next = (current + delta).rem_euclid(len);
        let tab_id = self.focused_pane().tabs[next as usize];
        self.layout.activate_tab(pane, tab_id);
    }

    /// Whether `tab_id` is open and has unsaved edits —
    /// [`QuadpadApp::request_close_tab`]'s check for whether a close
    /// needs to ask first. `false` if `tab_id` isn't open at all, the
    /// same as [`Self::close_tab`]'s own check, so a caller never has to
    /// check twice.
    fn tab_is_modified(&self, tab_id: u64) -> bool {
        self.tab_by_id(tab_id).is_some_and(Tab::is_modified)
    }

    /// Closes `tab_id`, unless it is the layout's last remaining tab or
    /// its buffer has unsaved edits — refusing a modified close is what
    /// sends a click or Ctrl+W through
    /// [`QuadpadApp::request_close_tab`]'s save prompt instead, rather
    /// than discarding text silently. Returns whether the tab closed.
    ///
    /// Closing the last tab of a pane removes the pane (see
    /// [`PaneLayout::close_tab`]'s own doc); closing the layout's only
    /// remaining tab anywhere is refused here rather than left to that —
    /// a `false` return routes it through the same "nothing to close"
    /// path [`Self::close_tab_inner`]'s `force` case replaces in place
    /// instead.
    fn close_tab(&mut self, tab_id: u64) -> bool {
        self.close_tab_inner(tab_id, false)
    }

    /// [`Self::close_tab`], but closes a modified tab too — for after
    /// [`QuadpadApp::request_close_tab`]'s save prompt has already
    /// resolved (Don't Save discards the edit outright; Save calls this
    /// only once the write itself succeeded). Unlike [`Self::close_tab`],
    /// this never refuses the layout's last remaining tab: closing it
    /// would leave zero tabs open, so it is replaced in place with a
    /// fresh, empty Untitled tab instead, which still discards the old
    /// text (and, on `Save`, leaves the just-written file's tab gone
    /// too) without ever going tabless.
    fn force_close_tab(&mut self, tab_id: u64) -> bool {
        self.close_tab_inner(tab_id, true)
    }

    /// [`Self::close_tab`]/[`Self::force_close_tab`]'s shared body —
    /// `force` skips the modified check the plain, prompt-free close
    /// still enforces, and also lets the layout's last remaining tab be
    /// replaced by a fresh one in place rather than refused outright.
    fn close_tab_inner(&mut self, tab_id: u64, force: bool) -> bool {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return false;
        };
        let last_tab_anywhere = self.tabs.len() <= 1;
        if last_tab_anywhere {
            if !force {
                return false;
            }
            let id = self.next_id;
            self.next_id += 1;
            // Exactly one tab means exactly one pane too — splitting
            // requires at least two tabs to split a pane's own tabs
            // across (see `PaneLayout::split_pane`'s doc).
            let pane = self.layout.panes()[0].id;
            self.push_tab(Tab::new(id, self.keymap));
            self.layout.insert_tab(pane, 0, id);
            self.layout.close_tab(tab_id);
            self.tabs.retain(|t| t.id != tab_id);
            self.focused_pane = pane;
            return true;
        }
        if !force && tab.is_modified() {
            return false;
        }
        self.layout.close_tab(tab_id);
        self.tabs.retain(|t| t.id != tab_id);
        if self.layout.pane(self.focused_pane).is_none() {
            self.focused_pane = self.layout.panes()[0].id;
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

    /// Builds a fresh [`TabGroup`] from [`Self::layout`]/[`Self::tabs`]
    /// — the single source of truth both stay, rather than kept as a
    /// `TabGroup`'s own state across frames. A tab shows a leading `●`
    /// baked into its own label when [`Tab::is_modified`], since
    /// [`TabGroupTab`] carries no separate dirty flag of its own.
    fn build_tab_group(&self) -> TabGroup {
        let panes = self.layout.panes();
        let ids: Vec<PaneId> = panes.iter().map(|p| p.id).collect();
        let group_panes = panes
            .iter()
            .map(|pane| {
                let tabs = pane
                    .tabs
                    .iter()
                    .map(|&tid| {
                        let tab = self
                            .tab_by_id(tid)
                            .expect("every pane's tabs are ids of tabs in Self::tabs");
                        let label = if tab.is_modified() {
                            format!("● {}", tab.display_name())
                        } else {
                            tab.display_name()
                        };
                        TabGroupTab::new(tid.to_string(), label)
                    })
                    .collect();
                let active_id = pane.tabs[pane.active];
                TabGroupPane::new(
                    format!("pane:{}", pane.id.as_u64()),
                    tabs,
                    active_id.to_string(),
                )
            })
            .collect();
        let group_layout = to_group_layout(&self.layout.shape(), &ids);
        TabGroup::from_layout(
            WidgetId::new(TAB_GROUP_ID),
            group_panes,
            group_layout,
            quadraui::SplitDirection::Horizontal,
        )
        .expect("PaneLayout::shape names every pane exactly once, by construction")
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
    /// it with no refresh step of its own. `pane`'s own id is baked into
    /// the returned widget's id (see [`pane_preview_id`]) so two panes
    /// that both have their active tab's preview open paint and route as
    /// two distinct widgets rather than colliding on [`PREVIEW_ID`].
    fn preview_descriptor(&self, pane: PaneId, tab: &Tab) -> Markdown {
        let mut preview = Markdown::new(pane_preview_id(pane), tab.editor.text());
        preview.scroll_offset = tab.preview_scroll;
        preview
    }

    /// The status bar shown below the editor: on the left the active
    /// keymap (click to switch it — see [`QuadpadApp::toggle_keymap`])
    /// followed, while the keymap reports one, by its mode (Vim's
    /// `Normal`/`Insert`/…); on the right — least important first, most important
    /// (the cursor position) last, so a narrow window drops the encoding
    /// and line-ending segments before ever touching `Ln`/`Col` —
    /// encoding, the (clickable) line-ending summary, and `Ln N, Col M`.
    ///
    /// Without a command-line row of its own (see
    /// [`Self::has_command_line_row`]) a message from the editor or a `:`
    /// command follows the keymap on the left.
    fn status_bar_descriptor(&self) -> quadraui::StatusBar {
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
        if !self.has_command_line_row()
            && let Some(message) = self.message()
        {
            left.push(segment(format!(" {message} "), None));
        }
        let pos = tab
            .editor
            .selections()
            .map(|s| s.primary().head)
            .unwrap_or_default();
        let right = vec![
            segment(format!(" {} ", tab.encoding.label()), None),
            segment(
                format!(" {} ", tab.line_endings.summary().label()),
                Some(WidgetId::new(LINE_ENDING_ACTION_ID)),
            ),
            segment(format!(" Ln {}, Col {} ", pos.line + 1, pos.col + 1), None),
        ];
        quadraui::StatusBar {
            id: WidgetId::new(STATUS_BAR_ID),
            left_segments: left,
            right_segments: right,
        }
    }

    /// Whether the window keeps a row below the status bar for the
    /// command line. Vim users look for it there, and a row that is
    /// always present means the text never moves when a prompt opens.
    fn has_command_line_row(&self) -> bool {
        self.active_tab().editor.keymap_name() == VIM_KEYMAP_NAME
    }

    /// Whether an open prompt is painted over the status bar, because
    /// there is no row for it: Go To Line under the VS Code keymap.
    fn command_line_covers_status(&self) -> bool {
        !self.has_command_line_row() && self.active_tab().editor.prompt_kind().is_some()
    }

    /// The message to show: a `:` command quadpad ran itself, else the
    /// active editor's own.
    fn message(&self) -> Option<&str> {
        self.ex_message
            .as_deref()
            .or_else(|| self.active_tab().editor.message())
    }

    /// The active tab's open prompt (its `:`, `/` or `?` and what has
    /// been typed, with the cursor), else the last message.
    fn command_line_descriptor(&self) -> CommandLine {
        let editor = &self.active_tab().editor;
        let (text, cursor_offset) = match (editor.prompt_kind(), editor.prompt_input()) {
            (Some(kind), Some(input)) => {
                let glyph = kind.glyph().to_string();
                let cursor = glyph.len() + editor.prompt_cursor().unwrap_or(input.len());
                (format!("{glyph}{input}"), Some(cursor))
            }
            _ => (self.message().unwrap_or_default().to_string(), None),
        };
        CommandLine {
            id: WidgetId::new(COMMAND_LINE_ID),
            text,
            cursor_offset,
            right_align: false,
            selection: None,
        }
    }
}

/// `shape`'s tree with every [`PaneId`] leaf replaced by its index in
/// `ids` — [`Scratchpad::build_tab_group`]'s own translation from
/// [`PaneLayout::shape`] to the [`GroupLayout`] `TabGroup::from_layout`
/// takes, and [`crate::layout::SplitDirection`] to
/// [`quadraui::SplitDirection`].
fn to_group_layout(shape: &crate::layout::LayoutShape, ids: &[PaneId]) -> GroupLayout {
    match shape {
        crate::layout::LayoutShape::Leaf(id) => {
            let idx = ids
                .iter()
                .position(|x| x == id)
                .expect("shape and Self::panes walk the same tree in the same pre-order");
            GroupLayout::Leaf(idx)
        }
        crate::layout::LayoutShape::Split {
            direction,
            ratio,
            first,
            second,
        } => GroupLayout::Split {
            direction: to_quadraui_direction(*direction),
            ratio: *ratio,
            first: Box::new(to_group_layout(first, ids)),
            second: Box::new(to_group_layout(second, ids)),
        },
    }
}

fn to_quadraui_direction(direction: crate::layout::SplitDirection) -> quadraui::SplitDirection {
    match direction {
        crate::layout::SplitDirection::Horizontal => quadraui::SplitDirection::Horizontal,
        crate::layout::SplitDirection::Vertical => quadraui::SplitDirection::Vertical,
    }
}

fn from_quadraui_direction(direction: quadraui::SplitDirection) -> crate::layout::SplitDirection {
    match direction {
        quadraui::SplitDirection::Horizontal => crate::layout::SplitDirection::Horizontal,
        quadraui::SplitDirection::Vertical => crate::layout::SplitDirection::Vertical,
    }
}

/// Whether `layout`'s panes hold exactly the tab ids in `ids` — each
/// once, no more, no fewer — [`Scratchpad::from_restored`]'s guard
/// against trusting a [`PaneLayout`] that doesn't match the tabs that
/// actually came back (a hand-edited index, or one a future format
/// change pruned tabs out from under).
fn layout_names_exactly(layout: &PaneLayout, ids: &[u64]) -> bool {
    let mut named: Vec<u64> = layout
        .panes()
        .iter()
        .flat_map(|pane| pane.tabs.iter().copied())
        .collect();
    named.sort_unstable();
    let mut want = ids.to_vec();
    want.sort_unstable();
    named == want
}

/// Ctrl+F/Ctrl+H's find/replace overlay and its live search results.
///
/// Lives on [`QuadpadApp`] rather than inside a declarative `View`
/// tree: [`FindReplacePanel`] is a floating primitive —
/// `quadraui`'s own `find_replace` example composites it directly over a
/// plain [`AppLogic`] host's `ScreenLayout`/`FrameTree` — and
/// [`QuadpadApp::render`]/[`QuadpadApp::frame_tree`] composite the whole
/// tab/editor area (not just this overlay) the same way now, for the
/// same reason: quadraui's `TabGroup` paints its own dividers and strips
/// but leaves each pane's body to the host, at a rect only known once
/// `TabGroup`'s own layout runs, which a declarative `column`/`widget`
/// tree has no way to place a leaf at.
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

/// One pane of [`QuadpadApp::render`]'s last `TabGroup` paint, cached
/// for [`QuadpadApp::frame_tree`] (no [`Backend`] of its own) and
/// [`QuadpadApp::handle`] (translating a drop's pane index back to a
/// [`PaneId`]) to read back rather than re-laying `TabGroup` out.
#[derive(Clone)]
struct CachedPane {
    id: PaneId,
    /// The rect [`Scratchpad::active_tab`]'s own editor (or, when that
    /// tab's preview is open, the left half of it) was painted into.
    editor_bounds: Rect,
    /// The right half of the pane's body, while that pane's active
    /// tab's preview is open.
    preview_bounds: Option<Rect>,
}

/// [`QuadpadApp::render`]'s last `TabGroup`/pane-body paint, in pane
/// order — empty until the first [`QuadpadApp::render`] call, the same
/// "relies on a render having happened" caveat [`QuadpadApp::find_rect`]
/// already carries.
#[derive(Clone, Default)]
struct PaneFrame {
    /// The rect `TabGroup` itself was painted into.
    group_rect: Rect,
    /// The rect the status bar was painted into.
    status_rect: Rect,
    panes: Vec<CachedPane>,
    /// `Backend::char_width`/`Backend::line_height` at the last render,
    /// so [`QuadpadApp::frame_tree`] can convert `CachedPane::editor_bounds`
    /// back to rows/columns through
    /// [`quadraui::app::EditorWidget::descriptor_at`] the same way
    /// [`QuadpadApp::render`] just did, without a `Backend` of its own.
    /// Both default to `0.0`, which `descriptor_at` itself clamps to
    /// `1.0`.
    char_width: f32,
    line_height: f32,
}

impl PaneFrame {
    fn pane(&self, id: PaneId) -> Option<&CachedPane> {
        self.panes.iter().find(|p| p.id == id)
    }
}

/// `quadpad-core`'s `quadraui::AppLogic`: one window, split editor
/// groups.
///
/// Drives [`Scratchpad`] directly — a plain state struct with no `View`
/// of its own — rather than through `quadraui::app::Run`: that
/// declarative `column`/`widget` tree has no way to place a leaf at a
/// rect only known once a compose widget's own layout runs, which is
/// exactly [`TabGroup`]'s pane bodies (see [`FindState`]'s doc, which
/// already composited the find/replace overlay the same way for the
/// same reason, before split groups existed). [`Self::render`] paints
/// `TabGroup` and every pane's own body by hand, [`Self::frame_tree`]
/// registers the same widgets at the same rects for routing — cached in
/// [`Self::pane_frame`], since `frame_tree` has no [`Backend`] of its
/// own to lay `TabGroup` out again — and [`Self::handle`] applies the
/// `TabGroup`/`Editor` intents that routing reports back onto
/// [`Scratchpad::layout`]/[`Scratchpad::tabs`], [`Self::setup`] gives
/// the active editor keyboard focus before the first frame paints
/// (there is no setup hook `Run`'s own `View` + `AppLogic::setup` combo
/// relied on, now that nothing here implements `View` at all).
pub struct QuadpadApp {
    pad: Scratchpad,
    /// The File menu bar — driven with raw events through
    /// [`AppMenu::handle_ui_event`] (see [`Self::handle`]) rather than
    /// through the shared widget-contract routing engine, because that
    /// engine only ever delivers a key press to the currently *focused*
    /// widget ([`quadraui::runtime`]'s `route_widget_key`), and quadpad
    /// keeps keyboard focus on the editor at all times — Alt+F needs to
    /// reach the bar regardless of where focus sits, which only this
    /// host-driven surface does.
    menu: AppMenu,
    /// [`Self::menu`]'s own interaction state (its typeahead buffer).
    menu_state: AppMenuState,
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
    /// in — [`Self::frame_tree`] reads it back since it has no backend
    /// of its own to recompute the overlay's anchored rect from
    /// scratch. Between opening the overlay and its first paint this
    /// still holds the previous (or default) rect, so hit-testing the
    /// overlay relies on a render having happened since it opened,
    /// which every runner does before delivering more input.
    find_rect: Cell<Rect>,
    /// What [`Self::render`] last painted the `TabGroup`/pane bodies
    /// into — [`Self::frame_tree`] reads this back for the same reason
    /// [`Self::find_rect`] exists: no backend of its own to lay
    /// `TabGroup` out again. See [`PaneFrame`]'s own doc.
    pane_frame: RefCell<PaneFrame>,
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
            pad: Scratchpad::new(settings.keymap),
            menu: menu::app_menu(menu::MenuState::default()),
            menu_state: AppMenuState::default(),
            store: None,
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
            find: FindState::new(),
            find_rect: Cell::new(Rect::default()),
            pane_frame: RefCell::new(PaneFrame::default()),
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
        scratchpad.set_word_wrap(settings.word_wrap);
        scratchpad.set_line_numbers(settings.line_numbers);
        Self {
            pad: scratchpad,
            menu: menu::app_menu(menu::MenuState::default()),
            menu_state: AppMenuState::default(),
            store: Some(store),
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
            find: FindState::new(),
            find_rect: Cell::new(Rect::default()),
            pane_frame: RefCell::new(PaneFrame::default()),
            cli_open: Vec::new(),
            zoom_steps: 0,
            settings,
            data_dir: Some(data_dir),
        }
    }

    /// Switches every tab to `keymap` and writes it to the settings file
    /// (when there is one), keeping the rest of the settings as they
    /// are. Rewriting the file replaces a malformed one, so the notice
    /// about it is cleared too. Every route that changes the active
    /// keymap lands here: the status bar's keymap segment
    /// ([`Self::toggle_keymap`]), the Settings menu's Vim Mode item
    /// (`Command::ToggleKeymap`), and a `keymap.toggle`/`keymap.set`
    /// [`Effect::HostCommand`] from the active tab's own command line
    /// (`:set keymap=<name>`, `:set keymap!` — see
    /// [`Self::apply_keymap_command`]).
    fn set_keymap(&mut self, keymap: KeymapSetting) {
        self.settings.keymap = keymap;
        self.pad.set_keymap(keymap);
        if let Some(dir) = &self.data_dir
            && settings::save(dir, &self.settings).is_ok()
        {
            self.pad.settings_notice = None;
        }
    }

    /// The status bar's keymap segment was clicked: switches to the
    /// other keymap — see [`Self::set_keymap`].
    fn toggle_keymap(&mut self) {
        self.set_keymap(self.settings.keymap.toggled());
    }

    /// Runs the commands the active tab's editor left for quadpad after
    /// an [`EditorWidget::update`]: `submitted` are what that call
    /// returned (a `:` line the user just entered), and `sent` is what
    /// [`EditorWidget::take_host_commands`] drained (a user mapping that
    /// runs a `:` command, or a key the keymap has no use for). Only a
    /// submitted line reports an unknown name, since nobody typed the
    /// others.
    fn run_host_commands(
        &mut self,
        submitted: Vec<Effect>,
        sent: Vec<(String, Vec<String>)>,
        backend: &mut dyn Backend,
    ) -> Reaction {
        let submitted = submitted.into_iter().filter_map(|effect| match effect {
            Effect::HostCommand(name, args) => Some((name, args, true)),
            _ => None,
        });
        let sent = sent.into_iter().map(|(name, args)| (name, args, false));
        for (name, args, typed) in submitted.chain(sent) {
            if self.apply_keymap_command(&name, &args) || self.adopt_view_option(&name, &args) {
                continue;
            }
            match ExCommand::parse(&name, &args) {
                Ok(command) => {
                    if self.run_ex(command, backend) == Reaction::Exit {
                        return Reaction::Exit;
                    }
                }
                Err(message) if typed => self.pad.ex_message = Some(message),
                Err(_) => {}
            }
        }
        Reaction::Redraw
    }

    /// Parses `name`/`args` as a [`KeymapCommand`] and, if it is one,
    /// runs it: a switch goes through [`Self::set_keymap`], the same as
    /// the status bar and the Settings menu, and `:set keymap?` reports
    /// the current keymap. Returns whether it was a keymap command.
    fn apply_keymap_command(&mut self, name: &str, args: &[String]) -> bool {
        let Some(cmd) = KeymapCommand::from_command(name, args) else {
            return false;
        };
        let current = self.pad.active_tab().editor.keymap_name();
        match cmd.target(current, "vscode") {
            Some(VIM_KEYMAP_NAME) => self.set_keymap(KeymapSetting::Vim),
            Some("vscode") => self.set_keymap(KeymapSetting::Vscode),
            Some(other) => {
                self.pad.ex_message = Some(format!("E474: Invalid argument: keymap={other}"));
            }
            None => self.pad.ex_message = Some(format!("keymap={current}")),
        }
        true
    }

    /// Carries `:set number` and `:set wrap` from the active editor, which
    /// has already applied them to itself, to every other tab and the
    /// settings file. Returns whether `name`/`args` was such a command.
    fn adopt_view_option(&mut self, name: &str, args: &[String]) -> bool {
        let Some(cmd) = ViewOptionCommand::from_command(name, args) else {
            return false;
        };
        if matches!(cmd, ViewOptionCommand::Query(_)) {
            return true;
        }
        let tab = self.pad.active_tab();
        match cmd.option() {
            ViewOption::Number => self.set_line_numbers(tab.editor.line_numbers()),
            ViewOption::Wrap => self.set_word_wrap(tab.wraps()),
        }
        true
    }

    /// Runs the vim chords that act on files: `ZZ` is `:x` and `ZQ` is
    /// `:q!`. `declined` is what [`EditorWidget::take_unhandled_keys`]
    /// drained.
    fn run_unhandled_keys(
        &mut self,
        declined: &[Vec<(Key, Modifiers)>],
        backend: &mut dyn Backend,
    ) -> Reaction {
        for chord in declined {
            let command = match chord.as_slice() {
                [(Key::Char('Z'), _), (Key::Char('Z'), _)] => ExCommand::WriteQuit,
                [(Key::Char('Z'), _), (Key::Char('Q'), _)] => ExCommand::Quit { force: true },
                _ => continue,
            };
            if self.run_ex(command, backend) == Reaction::Exit {
                return Reaction::Exit;
            }
        }
        Reaction::Redraw
    }

    /// Runs one `:` command on the active tab.
    fn run_ex(&mut self, command: ExCommand, backend: &mut dyn Backend) -> Reaction {
        match command {
            ExCommand::Write { path: None, .. } => {
                self.ex_write(backend);
            }
            ExCommand::Write {
                path: Some(path),
                force,
            } => {
                // A buffer that already has a file writes a copy and
                // keeps its own name; a scratchpad takes the new one.
                let adopt = self.pad.active_tab().path.is_none();
                self.ex_write_to(typed_path(&path), force, adopt);
            }
            ExCommand::SaveAs { path, force } => {
                self.ex_write_to(typed_path(&path), force, true);
            }
            ExCommand::WriteAll => {
                self.ex_write_all();
            }
            ExCommand::Quit { force } => return self.ex_quit(force),
            ExCommand::WriteQuit => {
                if self.ex_write(backend) {
                    return self.ex_quit(false);
                }
            }
            // Unsaved buffers come back at the next launch, so quitting
            // never has to ask.
            ExCommand::QuitAll => return Reaction::Exit,
            ExCommand::WriteQuitAll => {
                if self.ex_write_all() {
                    return Reaction::Exit;
                }
            }
            ExCommand::Edit(path) => {
                let path = typed_path(&path);
                if path.exists() {
                    self.open_path(path, backend);
                } else {
                    self.pad.ex_message = Some(format!("Can't find file \"{}\"", path.display()));
                }
            }
            ExCommand::New => return self.run(Command::New, backend),
            ExCommand::NextTab => return self.run(Command::NextTab, backend),
            ExCommand::PrevTab => return self.run(Command::PrevTab, backend),
            ExCommand::SplitRight => return self.run(Command::SplitRight, backend),
        }
        Reaction::Redraw
    }

    /// `:w`: Ctrl+S, plus vim's report of what was written. Returns
    /// whether the write happened.
    fn ex_write(&mut self, backend: &mut dyn Backend) -> bool {
        let saved = self.save_active(backend);
        if saved {
            self.pad.ex_message = self.pad.active_tab().written_message(None);
        }
        saved
    }

    /// `:w file` and `:saveas file`. An existing file other than the
    /// tab's own needs `force`. With `adopt` the tab becomes that file;
    /// without it the tab stays as it was and only a copy is written.
    fn ex_write_to(&mut self, path: PathBuf, force: bool, adopt: bool) {
        let tab = self.pad.active_tab();
        let own = tab.path.as_deref().is_some_and(|p| same_file(p, &path));
        if path.exists() && !own && !force {
            self.pad.ex_message = Some("E13: File exists (add ! to override)".to_string());
            return;
        }
        self.pad.ex_message = match persistence::save_file(&path, &tab.encode_bytes()) {
            Ok(()) => {
                let message = tab.written_message(Some(&path));
                if adopt || own {
                    let id = self.pad.active_tab_id();
                    self.pad.mark_saved(id, path);
                }
                message
            }
            Err(err) => Some(format!("Can't write \"{}\": {err}", path.display())),
        };
    }

    /// `:wa`: writes every tab that has a file and unsaved edits.
    /// Scratchpads have nowhere to go and are kept anyway, so they are
    /// skipped. Returns whether every write succeeded.
    fn ex_write_all(&mut self) -> bool {
        let ids: Vec<u64> = self.pad.tabs.iter().map(|t| t.id).collect();
        let mut written = 0;
        for id in ids {
            let Some(tab) = self.pad.tab_by_id(id) else {
                continue;
            };
            let Some(path) = tab.path.clone().filter(|_| tab.is_modified()) else {
                continue;
            };
            if let Err(err) = persistence::save_file(&path, &tab.encode_bytes()) {
                self.pad.ex_message = Some(format!("Can't write \"{}\": {err}", path.display()));
                return false;
            }
            self.pad.mark_saved(id, path);
            written += 1;
        }
        let files = if written == 1 { "file" } else { "files" };
        self.pad.ex_message = Some(format!("{written} {files} written"));
        true
    }

    /// `:q`: closes the active tab, and quits when it is the only one.
    /// Unsaved edits refuse without `force`, unless another pane still
    /// shows the same buffer. `force` discards them for good, the same
    /// as Don't Save.
    fn ex_quit(&mut self, force: bool) -> Reaction {
        let id = self.pad.active_tab_id();
        let shown_elsewhere = !self.pad.sibling_ids(id).is_empty();
        let discard = self.pad.tab_is_modified(id) && !shown_elsewhere;
        if discard && !force {
            self.pad.ex_message =
                Some("E37: No write since last change (add ! to override)".to_string());
            return Reaction::Redraw;
        }
        let last = self.pad.tabs.len() == 1;
        if !last || discard {
            self.pad.force_close_tab(id);
        }
        if last {
            Reaction::Exit
        } else {
            Reaction::Redraw
        }
    }

    /// Alt+Z (VS Code's "Toggle Word Wrap"): flips soft word wrap for
    /// every tab and writes it to the settings file (when there is one),
    /// like [`Self::toggle_keymap`].
    fn toggle_word_wrap(&mut self) {
        self.set_word_wrap(!self.settings.word_wrap);
    }

    /// Soft wrap on or off for every tab, written to the settings file
    /// (when there is one).
    fn set_word_wrap(&mut self, wrap: bool) {
        self.settings.word_wrap = wrap;
        self.pad.set_word_wrap(wrap);
        if let Some(dir) = &self.data_dir
            && settings::save(dir, &self.settings).is_ok()
        {
            self.pad.settings_notice = None;
        }
    }

    /// View > Line Numbers: flips the gutter for every tab and writes the
    /// choice to the settings file (when there is one).
    fn toggle_line_numbers(&mut self) {
        self.set_line_numbers(!self.settings.line_numbers);
    }

    /// Line numbers on or off for every tab, written to the settings file
    /// (when there is one).
    fn set_line_numbers(&mut self, line_numbers: bool) {
        self.settings.line_numbers = line_numbers;
        self.pad.set_line_numbers(line_numbers);
        if let Some(dir) = &self.data_dir
            && settings::save(dir, &self.settings).is_ok()
        {
            self.pad.settings_notice = None;
        }
    }

    /// Ctrl+Z/Ctrl+Y's own action, run here for the Edit menu's Undo/Redo
    /// items (see [`menu::edit_menu`]): [`quadraui::app::EditorWidget::undo`]/
    /// [`redo`][quadraui::app::EditorWidget::redo] already behave
    /// identically under either keymap (`u`/`Ctrl-R` for vim, `Ctrl-Z`/
    /// `Ctrl-Y` for VS Code both bottom out at the same document step), so
    /// a menu click calls them directly rather than going through either
    /// keymap's own key grammar — and unlike stepping
    /// [`quadraui_editor::Document::undo`]/[`redo`][quadraui_editor::Document::redo]
    /// straight, `EditorWidget`'s own methods already clamp the selection
    /// back inside the restored text and scroll it into view, so no
    /// further clamping is needed here. A no-op when there's nothing to
    /// undo/redo.
    fn step_undo_history(&mut self, undo: bool) {
        let tab = self.pad.active_tab_mut();
        let changed = if undo {
            tab.editor.undo()
        } else {
            tab.editor.redo()
        };
        if !changed {
            return;
        }
        tab.resync_line_endings();
    }

    /// Ctrl+A's own action, run here for the Edit menu's Select All item
    /// (see [`menu::edit_menu`]): [`quadraui::app::EditorWidget::select_all`],
    /// rather than either keymap's own grammar (VS Code's `Ctrl+A`; vim
    /// has none built in).
    fn select_all(&mut self) {
        self.pad.active_tab_mut().editor.select_all();
    }

    /// Ctrl+X's own action, run here for the Edit menu's Cut item (see
    /// [`menu::edit_menu`]): [`quadraui::app::EditorWidget::cut`], a
    /// no-op without a selection. Deleting text can change the line
    /// count, so [`Tab::resync_line_endings`] follows it the same way
    /// [`Self::insert_text_at_cursor`]'s own edit does.
    fn cut(&mut self) {
        let tab = self.pad.active_tab_mut();
        if tab.editor.cut() {
            tab.resync_line_endings();
        }
    }

    /// Ctrl+V's own action, run here for the Edit menu's Paste item (see
    /// [`menu::edit_menu`]): [`quadraui::app::EditorWidget::paste`], a
    /// no-op with nothing on the clipboard — see [`Self::cut`] for why
    /// [`Tab::resync_line_endings`] follows a change.
    fn paste(&mut self) {
        let tab = self.pad.active_tab_mut();
        if tab.editor.paste() {
            tab.resync_line_endings();
        }
    }

    /// Rebuilds [`Self::menu`]'s own menus from the active tab's current
    /// undo/redo/selection state and the app's own word-wrap/preview/
    /// keymap settings — called after every event [`Self::handle`]
    /// processes (and once more from [`Self::setup`], the earliest point
    /// a real active tab exists), so the Edit menu's Undo/Redo/Cut/Copy
    /// items and the View/Settings menus' checkmarks are never more than
    /// one event stale by the time a user opens the dropdown or a
    /// backend paints it. Only
    /// [`quadraui::AppMenu::menus`] is replaced, never the whole
    /// [`AppMenu`]: it also carries which menu is open and where its
    /// highlight sits, which an event just before this call
    /// ([`Self::handle`]'s own `self.menu.handle_ui_event`) may have
    /// changed — rebuilding the whole value here would silently close
    /// the dropdown a click just opened.
    fn refresh_menu(&mut self) {
        let tab = self.pad.active_tab();
        let state = menu::MenuState {
            can_undo: tab.editor.can_undo(),
            can_redo: tab.editor.can_redo(),
            has_selection: tab.has_selection(),
            word_wrap: self.pad.word_wrap,
            line_numbers: self.pad.line_numbers,
            markdown_preview: tab.preview_visible,
            vim_mode: self.settings.keymap == KeymapSetting::Vim,
        };
        self.menu.menus = vec![
            menu::file_menu(),
            menu::edit_menu(state),
            menu::search_menu(),
            menu::view_menu(state),
            menu::settings_menu(state),
        ];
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
                self.pad.set_keymap(settings.keymap);
                if settings.word_wrap != self.pad.word_wrap {
                    self.pad.set_word_wrap(settings.word_wrap);
                }
                self.pad.set_line_numbers(settings.line_numbers);
                self.pad.settings_notice = None;
                self.settings = settings;
            }
            LoadOutcome::Missing => {}
            LoadOutcome::Malformed(reason) => {
                self.pad.settings_notice = Some(settings_notice(&reason));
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
    /// [`Self::save_if_due`] calls it once the deadline has actually passed.
    fn flush(&mut self) {
        let Some(store) = &self.store else { return };
        let (tabs, active, next_id) = self.pad.snapshot();
        store.save_with_layout(&tabs, active, next_id, Some(&self.pad.layout));
        self.debounce.clear();
    }

    /// Writes the debounced save once `SAVE_DEBOUNCE` has elapsed since
    /// the last edit, and otherwise says how long until it will have —
    /// so a save happens promptly after the user stops typing rather
    /// than waiting on a backend's own idle-poll cadence (up to 250ms
    /// longer per [`AppLogic::tick`]'s own doc table). `None` when
    /// nothing is waiting to be saved.
    fn save_if_due(&mut self) -> Option<Duration> {
        self.store.as_ref()?;
        let now = Instant::now();
        if self.debounce.should_flush(now) {
            self.flush();
            return None;
        }
        self.debounce.remaining(now)
    }

    /// The focused pane's own editor rect, for anchoring the find/
    /// replace overlay at its top-right corner — [`Self::pane_frame`]'s
    /// cache of [`Self::render`]'s last paint, the only place that rect
    /// is known (no backend of its own here to lay `TabGroup` out
    /// again).
    fn find_group_bounds(&self) -> Rect {
        self.pane_frame
            .borrow()
            .pane(self.pad.focused_pane)
            .map(|p| p.editor_bounds)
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
        self.find.anchor = self.pad.active_tab().cursor_pos();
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
            .pad
            .active_tab()
            .document()
            .map(|doc| find::find_all(&doc, &query, case_sensitive))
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
            self.pad.active_tab_mut().select_range(m.start, m.end);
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
        let tab = self.pad.active_tab_mut();
        if let Some(mut doc) = tab.document_mut() {
            find::replace_one(&mut doc, m, &replacement);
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
        let tab = self.pad.active_tab_mut();
        if let Some(mut doc) = tab.document_mut() {
            find::replace_all(&mut doc, &matches, &replacement);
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
                backend.set_focus(Some(pane_editor_id(self.pad.focused_pane)));
            }
            FindReplaceEvent::FieldEdited { .. } | FindReplaceEvent::Toggled { .. } => {}
        }
    }

    /// Runs one [`Command`] — the single place each user action is
    /// implemented, whether a key chord ([`Self::key_command`]), the
    /// markdown-preview accelerator, a status bar click or a menu item
    /// asked for it.
    ///
    /// Undo, redo, cut, copy, paste and select-all all call
    /// [`quadraui::app::EditorWidget`]'s own keymap-neutral
    /// `undo`/`redo`/`cut`/`copy`/`paste`/`select_all` through
    /// [`Self::step_undo_history`]/[`Self::cut`]/[`Self::paste`]/
    /// [`Self::select_all`] (copy is the one short enough to inline
    /// here), rather than synthesizing a key: a chord typed on their
    /// behalf would mean something else under the Vim keymap, and
    /// `EditorWidget`'s own methods act the same way under either one —
    /// the same reason [`Command::InsertDateTime`] bypasses the keymap
    /// for its own edit.
    pub fn run(&mut self, command: Command, backend: &mut dyn Backend) -> Reaction {
        match command {
            Command::New => self.pad.open_tab(),
            Command::Open => return self.open_file(backend),
            Command::Save => {
                self.save_active(backend);
            }
            Command::SaveAs => {
                self.save_active_as(backend);
            }
            Command::CloseTab => {
                return self.request_close_tab(self.pad.active_tab_id(), backend);
            }
            Command::Undo => self.step_undo_history(true),
            Command::Redo => self.step_undo_history(false),
            Command::SelectAll => self.select_all(),
            Command::Cut => self.cut(),
            Command::Copy => {
                self.pad.active_tab_mut().editor.copy();
            }
            Command::Paste => self.paste(),
            Command::Find => return self.open_find(false, backend),
            Command::Replace => return self.open_find(true, backend),
            Command::FindNext => return self.find_next(true, backend),
            Command::FindPrevious => return self.find_next(false, backend),
            // Opens the active tab's built-in `:` command line rather
            // than a dialog of its own: a bare line number there
            // (`quadraui_editor::ex::BuiltinSet::GOTO_LINE`, on by
            // default) moves the cursor in one submit, and the editor
            // closes the prompt itself.
            Command::GoToLine => self.pad.active_tab_mut().editor.open_command_line(),
            // Notepad's own format, inserted as one undo step.
            Command::InsertDateTime => {
                let text = jiff::ZonedDateTime::now()
                    .strftime("%I:%M %p %m/%d/%Y")
                    .to_string();
                self.pad.active_tab_mut().insert_text_at_cursor(&text);
            }
            Command::ToggleWordWrap => self.toggle_word_wrap(),
            Command::ToggleLineNumbers => self.toggle_line_numbers(),
            Command::ZoomIn => {
                self.zoom_steps += 1;
                self.apply_zoom(backend);
            }
            Command::ZoomOut => {
                self.zoom_steps -= 1;
                self.apply_zoom(backend);
            }
            Command::ZoomReset => {
                self.zoom_steps = 0;
                self.apply_zoom(backend);
            }
            Command::ToggleMarkdownPreview => self.pad.toggle_preview(),
            Command::SplitRight => self.pad.split_editor(),
            Command::NextTab => self.pad.cycle(1),
            Command::PrevTab => self.pad.cycle(-1),
            Command::CycleLineEnding => {
                let tab = self.pad.active_tab_mut();
                let next = tab.line_endings.default_ending().next();
                tab.line_endings.convert_to(next);
            }
            Command::ToggleKeymap => self.toggle_keymap(),
            Command::CycleFont => self.cycle_font(backend),
            // Never asks, never discards (CLAUDE.md's "close versus
            // quit"): `Self::handle`'s own flush-before-exit step below
            // covers the save, same as a real window close does.
            Command::Quit => return Reaction::Exit,
        }
        Reaction::Redraw
    }

    /// A key press quadpad itself claims ahead of the focused editor —
    /// [`Command::from_key`]'s chord, run through [`Self::run`] — or
    /// `None` to leave the key to the editor.
    fn key_command(
        &mut self,
        key: &Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Option<Reaction> {
        Command::from_key(key, modifiers).map(|command| self.run(command, backend))
    }

    /// Applies [`Self::zoom_steps`] and [`Settings::font`] on top of
    /// `backend`'s own default editor font, through
    /// [`quadraui::Backend::set_editor_font`] — the seam that trait's own
    /// doc names for exactly this ("a zoom-in keybinding"), and the same
    /// one call it names for a runtime font-preference change, which
    /// covers [`Self::cycle_font`] too. Re-reads
    /// [`quadraui::Backend::default_fonts`] fresh each call rather than
    /// caching it: that doc promises a static per-backend answer, so
    /// re-reading costs nothing and needs no field of its own to go
    /// stale. A no-op on a backend with no font concept at all (TUI's
    /// `editor_family` comes back empty) — `set_editor_font`'s own
    /// default body is already a no-op there, but skipping the call
    /// avoids handing it a meaningless empty family name. Since
    /// `set_editor_font` sets the one family/size every open tab paints
    /// through, every tab picks up the change on the next repaint with
    /// no per-tab loop of its own.
    fn apply_zoom(&mut self, backend: &mut dyn Backend) {
        let defaults = backend.default_fonts();
        if defaults.editor_family.is_empty() {
            return;
        }
        let family = self
            .settings
            .font
            .as_deref()
            .unwrap_or(&defaults.editor_family);
        let size = (defaults.editor_size_pt + self.zoom_steps as f32 * ZOOM_STEP_PT)
            .clamp(ZOOM_MIN_PT, ZOOM_MAX_PT);
        backend.set_editor_font(family, size);
    }

    /// The Settings menu's "Font" item: steps [`Settings::font`] to the
    /// next entry in [`FONT_CHOICES`] (wrapping back to the backend's own
    /// default), applies it immediately through [`Self::apply_zoom`] and
    /// writes it to the settings file, like [`Self::toggle_keymap`].
    fn cycle_font(&mut self, backend: &mut dyn Backend) {
        let idx = FONT_CHOICES
            .iter()
            .position(|choice| *choice == self.settings.font.as_deref())
            .unwrap_or(0);
        self.settings.font = FONT_CHOICES[(idx + 1) % FONT_CHOICES.len()].map(str::to_owned);
        self.apply_zoom(backend);
        if let Some(dir) = &self.data_dir
            && settings::save(dir, &self.settings).is_ok()
        {
            self.pad.settings_notice = None;
        }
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
    /// A directory is refused with its own message dialog: quadpad is
    /// not folder-aware.
    fn open_path(&mut self, path: PathBuf, backend: &mut dyn Backend) {
        let path = absolute_path(path);
        if let Some(tab_id) = self.pad.tab_id_for_path(&path) {
            self.pad.focus_tab(tab_id);
            return;
        }
        if path.is_dir() {
            show_error_dialog(
                backend,
                "Can't open folder",
                format!(
                    "{} is a folder. quadpad opens files, not folders.",
                    path.display()
                ),
            );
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
            Ok(decoded) => self.pad.open_file_tab(path, decoded),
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
        match self.pad.active_tab().path.clone() {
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
            .pad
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
    /// succeeded. Goes through [`Scratchpad::mark_saved`], not
    /// [`Tab::mark_saved`] directly, so a [`Tab::duplicate_view`] sibling
    /// of the active tab is marked saved right along with it.
    fn write_active_to(&mut self, backend: &mut dyn Backend, path: PathBuf) -> bool {
        let bytes = self.pad.active_tab().encode_bytes();
        match persistence::save_file(&path, &bytes) {
            Ok(()) => {
                let tab_id = self.pad.active_tab_id();
                self.pad.mark_saved(tab_id, path);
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

    /// [`Command::CloseTab`] (Ctrl+W) or a tab-strip close click (via
    /// [`Self::handle`]'s own `TabGroupEvent::TabClosed` interception)
    /// on `tab_id`. A tab with unsaved edits asks first; a clean tab (or
    /// one already gone) just closes outright with no prompt.
    ///
    /// Focuses `tab_id` before prompting, so the prompt's `tab_name` and
    /// — on `Save` — [`Self::save_active`]'s own target are both this
    /// tab, not whatever was active before the close was requested.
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
    fn request_close_tab(&mut self, tab_id: u64, backend: &mut dyn Backend) -> Reaction {
        if !self.pad.tab_is_modified(tab_id) {
            self.pad.close_tab(tab_id);
            return Reaction::Redraw;
        }
        let previously_active = self.pad.active_tab_id();
        self.pad.focus_tab(tab_id);
        let tab_name = self.pad.active_tab().display_name();
        match self.confirm_close(backend, &tab_name) {
            SaveChoice::Cancel => {
                self.pad.focus_tab(previously_active);
            }
            SaveChoice::DontSave => {
                self.pad.force_close_tab(tab_id);
            }
            SaveChoice::Save => {
                if self.save_active(backend) {
                    self.pad.force_close_tab(tab_id);
                }
            }
        }
        Reaction::Redraw
    }

    /// The id [`Scratchpad::layout`] gave pane `pane_idx` as of the last
    /// `TabGroup` this app built — the same pre-order
    /// [`PaneLayout::panes`] walks, which is the index a `TabGroup`
    /// intent names it by. `None` once the index is stale (the layout
    /// reshaped between that build and this event, which a drop that
    /// already applied once can't actually do to itself again, but the
    /// lookup stays a plain `Option` rather than an `expect` because
    /// nothing upstream promises it never happens).
    fn pane_id_at(&self, pane_idx: usize) -> Option<PaneId> {
        self.pad.layout.panes().get(pane_idx).map(|p| p.id)
    }

    /// The pane whose own editor widget id (see [`pane_editor_id`]) is
    /// `id`, if any.
    fn pane_for_editor_id(&self, id: WidgetId) -> Option<PaneId> {
        self.pad
            .layout
            .panes()
            .iter()
            .map(|p| p.id)
            .find(|&pane| pane_editor_id(pane) == id)
    }

    /// The pane whose own markdown preview widget id (see
    /// [`pane_preview_id`]) is `id`, if any.
    fn pane_for_preview_id(&self, id: WidgetId) -> Option<PaneId> {
        self.pad
            .layout
            .panes()
            .iter()
            .map(|p| p.id)
            .find(|&pane| pane_preview_id(pane) == id)
    }

    /// Applies one `TabGroup` intent — [`UiEvent::TabGroup`] routed
    /// through the generic engine's dispatch into `TabGroup`'s own
    /// `Interactive::handle` — onto [`Scratchpad::layout`]/
    /// [`Scratchpad::tabs`], which stay the single source of truth the
    /// `TabGroup` this app paints is rebuilt from every frame (see
    /// [`Scratchpad::build_tab_group`]).
    fn handle_tab_group_event(
        &mut self,
        intent: TabGroupEvent,
        backend: &mut dyn Backend,
    ) -> Reaction {
        match intent {
            TabGroupEvent::TabActivated { pane_idx, tab_id } => {
                let (Some(pane), Ok(tab_id)) = (self.pane_id_at(pane_idx), tab_id.parse::<u64>())
                else {
                    return Reaction::Continue;
                };
                self.pad.layout.activate_tab(pane, tab_id);
                self.pad.focused_pane = pane;
                backend.set_focus(Some(pane_editor_id(pane)));
                Reaction::Redraw
            }
            TabGroupEvent::TabClosed { tab_id, .. } => {
                let Ok(tab_id) = tab_id.parse::<u64>() else {
                    return Reaction::Continue;
                };
                // A click on a *modified* tab's close button needs the
                // same save prompt Ctrl+W gets from
                // `Command::CloseTab`. A clean tab (or one that turns
                // out not to exist) just closes outright.
                let reaction = if self.pad.tab_is_modified(tab_id) {
                    self.request_close_tab(tab_id, backend)
                } else {
                    self.pad.close_tab(tab_id);
                    Reaction::Redraw
                };
                backend.set_focus(Some(pane_editor_id(self.pad.focused_pane)));
                reaction
            }
            TabGroupEvent::DividerResized { divider_idx, ratio } => {
                self.pad.layout.set_divider_ratio(divider_idx, ratio);
                Reaction::Redraw
            }
            TabGroupEvent::PaneFocused { pane_idx } => {
                let Some(pane) = self.pane_id_at(pane_idx) else {
                    return Reaction::Continue;
                };
                self.pad.focused_pane = pane;
                backend.set_focus(Some(pane_editor_id(pane)));
                Reaction::Redraw
            }
            TabGroupEvent::TabDropped {
                tab_id,
                instruction,
            } => {
                self.apply_tab_drop(&tab_id, instruction);
                backend.set_focus(Some(pane_editor_id(self.pad.focused_pane)));
                Reaction::Redraw
            }
            // `NewTabRequested`/the applied-drop events: `TabGroup`
            // only ever reports these from `TabGroup::apply`, which
            // this app never calls — it applies drops itself, onto
            // `PaneLayout`, through the `TabDropped` arm above.
            _ => Reaction::Continue,
        }
    }

    /// Translates a dragged tab's drop — [`TabDropInstruction`], the
    /// instruction `TabGroup` itself resolved from where the pointer
    /// was released — into the matching [`PaneLayout`] mutation: the
    /// same translation [`quadraui::TabGroup::apply`] does onto its own
    /// internal pane list, done here onto [`Scratchpad::layout`]
    /// instead, which is what this app actually persists and rebuilds
    /// `TabGroup` from.
    fn apply_tab_drop(&mut self, tab_id: &str, instruction: TabDropInstruction) {
        let Ok(tab_id) = tab_id.parse::<u64>() else {
            return;
        };
        match instruction {
            TabDropInstruction::NoOp => {}
            TabDropInstruction::Reorder {
                pane_idx, to_idx, ..
            } => {
                if let Some(pane) = self.pane_id_at(pane_idx) {
                    self.pad.layout.move_tab(tab_id, pane, to_idx);
                }
            }
            TabDropInstruction::MoveToPane {
                to_pane_idx,
                insert_idx,
                ..
            } => {
                if let Some(pane) = self.pane_id_at(to_pane_idx) {
                    self.pad.layout.move_tab(tab_id, pane, insert_idx);
                    self.pad.focused_pane = pane;
                }
            }
            TabDropInstruction::SplitToNewPane {
                target_pane_idx,
                edge,
                split_direction,
                ..
            } => {
                if let Some(target) = self.pane_id_at(target_pane_idx) {
                    let new_first = matches!(edge, DropEdge::Left | DropEdge::Top);
                    let direction = from_quadraui_direction(split_direction);
                    if let Some(new_pane) = self
                        .pad
                        .layout
                        .split_tab_into(target, tab_id, direction, new_first)
                    {
                        self.pad.focused_pane = new_pane;
                    }
                }
            }
        }
    }

    /// One `UiEvent::Editor` reported by a pane's own editor body —
    /// focuses that pane, the same way a tab-strip click does, then
    /// translates the gesture into an [`EditorInput`] and applies it to
    /// that pane's own active tab, the same translation
    /// [`quadraui::app::EditorWidget::node`]'s own (private) `input_for`
    /// runs for a `View`-hosted editor: a left press (or a drag, which
    /// reports as a `Move` while the press is captured) places the
    /// cursor, extending the selection instead of replacing it when
    /// Shift is held (a press) or always (a drag); a double-click
    /// selects the word, whitespace or punctuation run under it; and a
    /// non-zero wheel `dy` scrolls three lines, the same direction and
    /// step `input_for` uses. A scrollbar-track gesture
    /// (`EditorEvent::Scrollbar`) has no `EditorInput` of its own either
    /// way — `EditorWidget::update` never handles it — so it only
    /// focuses the pane, same as before this translated anything.
    fn handle_editor_event(
        &mut self,
        id: WidgetId,
        event: EditorEvent,
        backend: &mut dyn Backend,
    ) -> Reaction {
        let Some(pane) = self.pane_for_editor_id(id) else {
            return Reaction::Continue;
        };
        self.pad.focused_pane = pane;
        backend.set_focus(Some(id));
        let Some(input) = editor_input_for(&event) else {
            return Reaction::Redraw;
        };
        let tab = self.pad.active_tab_mut();
        let effects = tab.editor.update(input);
        let host_commands = tab.editor.take_host_commands();
        tab.resync_line_endings();
        self.run_host_commands(effects, host_commands, backend)
    }

    /// Tells every pane's active editor the size, in cells, of the body
    /// rect [`Self::render`] last painted it into (see
    /// [`Self::pane_frame`]) — [`quadraui::app::EditorWidget::set_viewport_size`]'s
    /// own doc names exactly this case ("a host that drives
    /// `EditorInput`s with no viewport of their own"). That size is what
    /// [`quadraui::app::EditorWidget::update`]'s scroll-to-cursor tracks
    /// and what a word-wrapped view wraps at, so this runs ahead of every
    /// event, not just keys bound for the editor.
    fn sync_editor_viewports(&mut self, backend: &dyn Backend) {
        let line_height = backend.line_height().max(1.0);
        let char_width = backend.char_width().max(1.0);
        let frame = self.pane_frame.borrow();
        for cached in &frame.panes {
            let Some(tab_id) = self.pad.layout.pane(cached.id).map(|p| p.tabs[p.active]) else {
                continue;
            };
            let rect = cached.editor_bounds;
            let rows = (rect.height / line_height).floor().max(0.0) as usize;
            let cols = (rect.width / char_width).floor().max(0.0) as usize;
            if let Some(tab) = self.pad.tab_by_id_mut(tab_id) {
                tab.editor.set_viewport_size(rows, cols);
            }
        }
    }

    /// Every key the shortcut chain and every other registered widget
    /// left unclaimed: the same translation
    /// [`quadraui::app::EditorWidget::node`]'s own (private) `input_for`
    /// applies for a `View`-hosted editor, done by hand here since
    /// nothing in this app is `View`-hosted. A `:` command the key
    /// submitted that the editor doesn't run itself goes on to
    /// [`Self::run_host_commands`].
    fn forward_key_to_editor(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        backend: &mut dyn Backend,
    ) -> Reaction {
        let tab = self.pad.active_tab_mut();
        let effects = tab.editor.update(EditorInput::key(key, modifiers));
        let host_commands = tab.editor.take_host_commands();
        let declined = tab.editor.take_unhandled_keys();
        tab.resync_line_endings();
        if self.run_host_commands(effects, host_commands, backend) == Reaction::Exit {
            return Reaction::Exit;
        }
        self.run_unhandled_keys(&declined, backend)
    }
}

/// `event`'s own [`quadraui::app::EditorInput`], if it has one — the
/// same `EditorEvent::Pointer`/`EditorEvent::Wheel` translation
/// [`quadraui::app::EditorWidget::node`]'s own (private) `input_for`
/// runs for a `View`-hosted editor, built here with the public
/// [`EditorInput::place`]/[`EditorInput::select_word`]/[`EditorInput::scroll`]
/// constructors instead, since a `TabGroup` pane body is not a `View`.
/// `EditorEvent::Scrollbar` has no `EditorInput` either way (`input_for`
/// itself never maps it, so `EditorWidget::update` never scrolls from
/// one), so this returns `None` for it, same as a hit outside the text
/// area or gutter ([`EditorHit::VScrollbar`]/[`EditorHit::HScrollbar`]/
/// [`EditorHit::Empty`]) and every `PointerKind` but a left press, a
/// drag's `Move`, or a left double-click.
fn editor_input_for(event: &EditorEvent) -> Option<EditorInput> {
    match event {
        EditorEvent::Pointer {
            hit,
            col,
            kind: PointerKind::DoubleClick(MouseButton::Left),
            mods,
        } => {
            let line = match hit {
                EditorHit::BufferPos { line, .. } => *line,
                EditorHit::Gutter { line_idx, .. } => *line_idx,
                _ => return None,
            };
            let col = if matches!(hit, EditorHit::Gutter { .. }) {
                0
            } else {
                *col
            };
            Some(EditorInput::select_word(line, col, mods.shift))
        }
        EditorEvent::Pointer {
            hit,
            col,
            kind,
            mods,
        } => {
            let line = match hit {
                EditorHit::BufferPos { line, .. } => *line,
                EditorHit::Gutter { line_idx, .. } => *line_idx,
                _ => return None,
            };
            let extend = match kind {
                PointerKind::Down(MouseButton::Left) => mods.shift,
                PointerKind::Move => true,
                _ => return None,
            };
            let col = if matches!(hit, EditorHit::Gutter { .. }) {
                0
            } else {
                *col
            };
            Some(EditorInput::place(line, col, extend))
        }
        EditorEvent::Wheel { dy, .. } if *dy != 0.0 => {
            Some(EditorInput::scroll(if *dy > 0.0 { -3 } else { 3 }))
        }
        _ => None,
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

/// Rows `text` needs to show in full, word-wrapped at `cols` display
/// columns — the same wrap math [`quadraui::primitives::text_display::cell_layout`]
/// resolves a real [`TextDisplay`] paint against, run here with a
/// generously tall probe rect purely to measure, never to paint.
/// [`paint_notice`] uses this to size its rect so the real paint never
/// needs to clip or scroll.
fn notice_row_count(text: &str, cols: usize) -> usize {
    let mut display = TextDisplay::new(WidgetId::new("quadpad:notice:measure"));
    display.lines = vec![TextDisplayLine::plain(text.to_string())];
    let probe = quadraui::primitives::text_display::cell_layout(
        &display,
        Rect::new(0.0, 0.0, cols.max(1) as f32, 1000.0),
    );
    probe
        .layout
        .visible_lines
        .first()
        .map(|line| (line.bounds.height.round() as usize).max(1))
        .unwrap_or(1)
}

/// Paints one notice line above the split groups ([`RECOVERY_NOTICE`],
/// [`settings_notice`] or [`EXTERNAL_CHANGE_WARNING`]) — `idx` keeps two
/// notices shown at once from colliding on the same widget id. `rect`
/// must already be tall enough for every wrapped row (see
/// [`notice_row_count`]); `auto_scroll` is off so a line that still runs
/// past `rect`'s bottom shows its start, not its end.
fn paint_notice(backend: &mut dyn Backend, rect: Rect, idx: usize, text: &str) {
    let mut display = TextDisplay::new(WidgetId::new(format!("quadpad:notice:{idx}")));
    display.auto_scroll = false;
    display.lines = vec![TextDisplayLine::plain(text.to_string())];
    backend.draw_dyn(rect, &display, &());
}

impl AppLogic for QuadpadApp {
    type AreaId = ();

    fn setup(&mut self, backend: &mut dyn Backend) {
        backend.set_focus(Some(pane_editor_id(self.pad.focused_pane)));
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
        // `Self::new`/`Self::with_persistence` build the Edit menu
        // before there's a real active tab to read, so both construct it
        // all-disabled; this is the earliest point a real one exists to
        // refresh it from.
        self.refresh_menu();
    }

    /// Paints, top to bottom: the File menu bar (above everything else,
    /// on every backend — see [`Self::menu`]'s own doc), every active
    /// notice (one row each — the recovery/settings notices, then the
    /// focused pane's active tab's own external-change warning), the
    /// split groups themselves (see [`Self::pane_frame`]'s own doc for
    /// why this app paints `TabGroup` and each pane's body by hand
    /// rather than through a `View` tree), the status bar, and under the
    /// Vim keymap the command line below it. The
    /// find/replace overlay, when [`FindState::visible`], paints last,
    /// as its own [`ScreenLayout`] on top — [`ScreenLayout::draw`] only
    /// ever paints the surfaces it's given, never clearing the rest of
    /// the frame, so it can't disturb anything underneath.
    fn render(&self, backend: &mut dyn Backend, _area: Self::AreaId) {
        let viewport = backend.viewport();
        let lh = backend.line_height();
        let bar_rect = menu_bar_rect(viewport.width, backend.chrome_line_height());
        // The bar strip only, here — its dropdown cascade can spatially
        // overlap the tab strip/editor body painted below, so it has to
        // land *after* everything else or they'd paint over it (see
        // [`quadraui::AppMenu::render_dropdown`]'s own doc on this exact
        // hazard); it paints last, below.
        // `present` returns the layout it actually used, not `bar_rect`
        // back unchanged: on a native menu style (the macOS default) it
        // installs the platform menu bar and hands back a zero-height
        // layout, since nothing is painted in the window for it (see
        // quadraui's `native_layout`, `primitives/menu_bar.rs`). Using
        // `bar_rect.height` here instead would leave an empty strip above
        // the tab strip on macOS, so content is pushed down by whatever
        // height `present` reports, not by the requested bar height.
        let bar_height = self
            .menu
            .build_menu_bar()
            .present(backend, bar_rect)
            .bounds
            .height;
        let mut notices: Vec<&str> = Vec::new();
        if let Some(notice) = self.pad.recovery_notice {
            notices.push(notice);
        }
        if let Some(notice) = self.pad.settings_notice.as_deref() {
            notices.push(notice);
        }
        if self.pad.active_tab().conflict {
            notices.push(EXTERNAL_CHANGE_WARNING);
        }
        let cols = (viewport.width / backend.char_width().max(1.0))
            .floor()
            .max(1.0) as usize;
        let mut y = bar_rect.y + bar_height;
        for (idx, notice) in notices.into_iter().enumerate() {
            let height = notice_row_count(notice, cols) as f32 * lh;
            paint_notice(
                backend,
                Rect::new(0.0, y, viewport.width, height),
                idx,
                notice,
            );
            y += height;
        }

        let command_line_height = if self.pad.has_command_line_row() {
            lh
        } else {
            0.0
        };
        let status_rect = Rect::new(
            0.0,
            (viewport.height - command_line_height - lh).max(y),
            viewport.width,
            lh,
        );
        let group_rect = Rect::new(0.0, y, viewport.width, (status_rect.y - y).max(0.0));
        let group = self.pad.build_tab_group();
        let painted = backend
            .draw_dyn(group_rect, &group, &())
            .downcast_ref::<TabGroupPrimitiveLayout>()
            .cloned();

        let char_width = backend.char_width();
        let mut frame = PaneFrame {
            group_rect,
            status_rect,
            panes: Vec::new(),
            char_width,
            line_height: lh,
        };
        if let Some(layout) = &painted {
            // Each pane's own active tab paints its own body, at the rect
            // `TabGroup` left for it — the same `content_bounds` contract
            // `examples/common/tab_group_demo.rs` paints its own bodies
            // through.
            for (pane, pane_layout) in self.pad.layout.panes().iter().zip(&layout.panes) {
                let content = pane_layout.content_bounds;
                let tab_id = pane.tabs[pane.active];
                let tab = self
                    .pad
                    .tab_by_id(tab_id)
                    .expect("every pane's active tab is one of Scratchpad::tabs");
                let (editor_bounds, preview_bounds) = if tab.preview_visible {
                    let half = (content.width / 2.0).max(0.0);
                    (
                        Rect::new(content.x, content.y, half, content.height),
                        Some(Rect::new(
                            content.x + half,
                            content.y,
                            content.width - half,
                            content.height,
                        )),
                    )
                } else {
                    (content, None)
                };
                if editor_bounds.width > 0.0 && editor_bounds.height > 0.0 {
                    let mut descriptor = tab.editor.descriptor_at(editor_bounds, char_width, lh);
                    descriptor.id = pane_editor_id(pane.id);
                    backend.draw_dyn(editor_bounds, &descriptor, &());
                }
                if let Some(preview_rect) = preview_bounds
                    && preview_rect.width > 0.0
                    && preview_rect.height > 0.0
                {
                    let preview = self.pad.preview_descriptor(pane.id, tab);
                    backend.draw_dyn(preview_rect, &preview, &());
                }
                frame.panes.push(CachedPane {
                    id: pane.id,
                    editor_bounds,
                    preview_bounds,
                });
            }
            // The drop overlay paints no text of its own: registering
            // its zone is what makes the frame inventory attribute it
            // while a tab drag hovers a drop zone — the same
            // registration `examples/common/tab_group_demo.rs` does.
            let overlay = quadraui::with_widget_states(|store| {
                store
                    .get(&group.id)
                    .and_then(|state| state.downcast_ref::<TabGroupState>())
                    .and_then(|state| group.drop_overlay(state, layout))
            });
            if let Some(overlay) = overlay {
                backend.register_zone(WidgetId::new(DROP_OVERLAY_ZONE_ID), overlay.bounds());
            }
        }
        *self.pane_frame.borrow_mut() = frame;

        let covers_status = self.pad.command_line_covers_status();
        if !covers_status {
            let status = self.pad.status_bar_descriptor();
            backend.draw_dyn(status_rect, &status, &());
        }
        if covers_status || self.pad.has_command_line_row() {
            let rect = Rect {
                y: status_rect.y + command_line_height,
                ..status_rect
            };
            backend.draw_dyn(rect, &self.pad.command_line_descriptor(), &());
        }

        if self.find.visible {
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

        // Last of all, on top of everything above (the find/replace
        // overlay included) — see the comment on this bar's own strip
        // paint, near the top of this method, for why.
        self.menu.render_dropdown(backend, bar_rect);
    }

    /// Registers the `TabGroup`, every pane's own editor (and, where
    /// open, preview) body, the status bar and the find/replace overlay
    /// for routing — the rects [`Self::render`] last painted them into,
    /// cached in [`Self::pane_frame`]/[`Self::find_rect`] since this has
    /// no [`Backend`] of its own to lay `TabGroup` out again.
    fn frame_tree(&self, _area: Self::AreaId) -> FrameTree {
        let mut tree = FrameTree::new();
        let frame = self.pane_frame.borrow();
        tree.push(
            WidgetId::new(TAB_GROUP_ID),
            frame.group_rect,
            Box::new(self.pad.build_tab_group()),
        );
        for pane in &frame.panes {
            let Some(p) = self.pad.layout.pane(pane.id) else {
                continue;
            };
            let Some(tab) = self.pad.tab_by_id(p.tabs[p.active]) else {
                continue;
            };
            let mut descriptor =
                tab.editor
                    .descriptor_at(pane.editor_bounds, frame.char_width, frame.line_height);
            descriptor.id = pane_editor_id(pane.id);
            tree.push(
                pane_editor_id(pane.id),
                pane.editor_bounds,
                Box::new(descriptor),
            );
            if let Some(preview_rect) = pane.preview_bounds {
                tree.push(
                    pane_preview_id(pane.id),
                    preview_rect,
                    Box::new(self.pad.preview_descriptor(pane.id, tab)),
                );
            }
        }
        if !self.pad.command_line_covers_status() {
            tree.push(
                WidgetId::new(STATUS_BAR_ID),
                frame.status_rect,
                Box::new(self.pad.status_bar_descriptor()),
            );
        }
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
        self.sync_editor_viewports(backend);
        // `WindowClose` dispatch must flush before anything below even
        // runs — see the comment on the `flush` call below for why the
        // real runners never run `Drop`, which makes this the only
        // place left that can still save synchronously before the
        // window actually closes.
        let is_window_close = matches!(event, UiEvent::WindowClose);
        if matches!(event, UiEvent::KeyPressed { .. } | UiEvent::CharTyped(_)) {
            self.pad.ex_message = None;
        }
        // `Scratchpad::snapshot` alone misses a pane split/move/merge or
        // a divider drag — none of those touch a tab's text, order or
        // active index. The layout is cloned alongside it so that
        // mutation also moves the debounce deadline, same as any other
        // edit (`tests/splits.rs`'s `a_divider_drag_survives_a_restart_
        // with_no_other_edit` is the regression this guards).
        let before = self
            .store
            .as_ref()
            .map(|_| (self.pad.snapshot(), self.pad.layout.clone()));
        // The menu bar sees every event first, through the same
        // host-driven surface its own doc on [`Self::menu`] explains —
        // `Handled::Ignored` means the event isn't the bar's (closed and
        // off its labels, or neither an Alt mnemonic nor a click/key
        // reaching an open dropdown), so it falls through to the rest of
        // this app's own dispatch unchanged.
        let bar_rect = menu_bar_rect(backend.viewport().width, backend.chrome_line_height());
        let menu_handled =
            self.menu
                .handle_ui_event(&mut self.menu_state, &event, backend, bar_rect);
        let reaction = match menu_handled {
            Handled::Event(AppMenuEvent::Activated(id)) => match menu::command_for_item(id) {
                Some(command) => self.run(command, backend),
                None => Reaction::Redraw,
            },
            // `AppMenuEvent` is `#[non_exhaustive]`; every variant this
            // crate's own `quadraui` pin defines is `Activated` (above)
            // or a view change, which never needs anything beyond a
            // repaint.
            Handled::Event(_) | Handled::Consumed => Reaction::Redraw,
            Handled::Ignored => match event {
                UiEvent::FindReplace(id, fr_event) if id == self.find.panel.id => {
                    self.handle_find_replace(fr_event, backend);
                    Reaction::Redraw
                }
                UiEvent::TabGroup(_, intent) => self.handle_tab_group_event(intent, backend),
                UiEvent::Editor(id, editor_event) => {
                    self.handle_editor_event(id, editor_event, backend)
                }
                UiEvent::TextDisplay(id, TextDisplayEvent::Scrolled { new_offset }) => {
                    match self
                        .pane_for_preview_id(id)
                        .and_then(|pane| self.pad.layout.pane(pane).map(|p| p.tabs[p.active]))
                    {
                        Some(tab_id) => {
                            if let Some(tab) = self.pad.tab_by_id_mut(tab_id) {
                                tab.preview_scroll = new_offset;
                            }
                            Reaction::Redraw
                        }
                        None => Reaction::Continue,
                    }
                }
                UiEvent::KeyPressed {
                    key,
                    modifiers,
                    repeat: _,
                } => match self.key_command(&key, modifiers, backend) {
                    Some(reaction) => reaction,
                    // No command claimed the chord, and nothing else
                    // registered in `Self::frame_tree` claimed it either
                    // (`TabGroup`/the status bar take no keys of their own;
                    // `FindReplacePanel` would have arrived as its own
                    // `UiEvent::FindReplace` above instead, ahead of ever
                    // reaching here, while it's focused): the focused pane's
                    // own editor gets it.
                    None => self.forward_key_to_editor(key, modifiers, backend),
                },
                UiEvent::CharTyped(c) => {
                    self.forward_key_to_editor(Key::Char(c), Modifiers::default(), backend)
                }
                UiEvent::StatusBar(id, StatusBarEvent::SegmentClicked { id: seg_id })
                    if id == WidgetId::new(STATUS_BAR_ID) =>
                {
                    if seg_id == WidgetId::new(KEYMAP_ACTION_ID) {
                        self.run(Command::ToggleKeymap, backend)
                    } else if seg_id == WidgetId::new(LINE_ENDING_ACTION_ID) {
                        self.run(Command::CycleLineEnding, backend)
                    } else {
                        Reaction::Redraw
                    }
                }
                UiEvent::Accelerator(id, _) if id.as_str() == PREVIEW_ACCELERATOR_ID => {
                    // Ctrl+Shift+V (#16) — see `Self::setup`'s registration
                    // for why this arrives as `Accelerator`, never a raw
                    // `KeyPressed`.
                    self.run(Command::ToggleMarkdownPreview, backend)
                }
                UiEvent::OpenRequested { files, .. } => {
                    // `urls` is ignored — quadpad opens files, not links. A
                    // second launch forwarding its own `argv` here is what
                    // "activates it" instead of duplicating it: each
                    // already-open path just activates its existing tab via
                    // `open_path`.
                    for path in files {
                        self.open_path(path, backend);
                    }
                    Reaction::Redraw
                }
                UiEvent::FilesDropped { paths, .. } => {
                    // Files dropped on the window open exactly like Ctrl+O,
                    // in the order given, so the last one ends up active.
                    // Where it was dropped (tab strip, pane body, preview)
                    // makes no difference, so `position` is ignored.
                    for path in paths {
                        self.open_path(path, backend);
                    }
                    Reaction::Redraw
                }
                UiEvent::WindowFocused(true) => {
                    // The window regained focus: check every file-backed tab
                    // against its own file now, rather than on some polling
                    // cadence — see `Tab::check_external_change` for what
                    // each tab does with what it finds.
                    self.pad.check_external_changes();
                    self.reload_settings();
                    Reaction::Redraw
                }
                _ => Reaction::Continue,
            },
        };
        if let Some(before) = before {
            // Only the document, cursor, scroll or tab set moving the
            // debounce deadline — not every `UiEvent` (mouse motion,
            // focus changes, resizes) — keeps a quiet window from
            // pushing the save out indefinitely while still catching
            // every real edit.
            if (self.pad.snapshot(), self.pad.layout.clone()) != before {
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
        // After, not before: a command this event just ran (Undo
        // clearing the last entry, a pointer click dropping the
        // selection) is what the Edit menu's next open should reflect,
        // not what it looked like walking in.
        self.refresh_menu();
        reaction
    }

    /// Gives an unfinished syntax parse its next slice and writes the
    /// debounced save once it is due, then asks to be woken for whichever
    /// of the two needs it first.
    fn tick(&mut self, _backend: &mut dyn Backend) -> Reaction {
        let save = self.save_if_due();
        match self.pad.continue_syntax() {
            SyntaxProgress::Finished => Reaction::Redraw,
            SyntaxProgress::Pending => Reaction::RedrawAfter(
                save.map_or(SYNTAX_SLICE_GAP, |save| save.min(SYNTAX_SLICE_GAP)),
            ),
            SyntaxProgress::Idle => save.map_or(Reaction::Continue, Reaction::RedrawAfter),
        }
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

    /// A notice longer than the viewport's width still shows its opening
    /// words at the top row: [`TextDisplay`] always word-wraps an
    /// over-long line, and [`paint_notice`] turns off `auto_scroll` so a
    /// one-row rect shows the wrapped line's first row rather than
    /// auto-scrolling to its last.
    #[test]
    fn a_conflict_notice_wider_than_the_viewport_still_shows_its_start() {
        use quadraui::testing::ConformanceDriver;
        let mut app = QuadpadApp::new();
        app.pad.active_tab_mut().conflict = true;
        let tui = quadraui::tui::testing::TuiDriver::new(app, 120, 20);
        assert!(tui.screen_has("changed on disk since you opened it"));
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
        assert_eq!(pad.active_tab_id(), 1);
        assert_eq!(pad.active_tab().editor.text(), "content");
        assert_eq!(pad.active_tab().display_name(), "opened.txt");
    }

    #[test]
    fn new_app_has_no_panics_building_its_view() {
        // A display-free smoke check that construction alone (no
        // backend) doesn't panic; the black-box tests under `tests/`
        // exercise the real behaviour through `TuiDriver`/`GtkDriver`.
        let app = QuadpadApp::new();
        let _ = app.pad.build_tab_group();
    }

    #[test]
    fn new_scratchpad_has_one_clean_tab() {
        let pad = Scratchpad::new(KeymapSetting::Vscode);
        assert_eq!(pad.tabs.len(), 1);
        assert_eq!(pad.active_tab_id(), 0);
        assert!(!pad.active_tab().is_modified());
    }

    #[test]
    fn open_tab_adds_and_activates_a_new_empty_tab() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_tab();
        assert_eq!(pad.tabs.len(), 2);
        assert_eq!(pad.active_tab_id(), 1);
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
        assert_eq!(
            pad.active_tab_id(),
            1,
            "the still-modified tab stays active once its neighbour closes"
        );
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
        assert!(
            !pad.active_tab().is_modified(),
            "the reset tab must be a fresh, unmodified one"
        );
        assert_eq!(pad.active_tab().editor.text(), "");
        assert_ne!(
            pad.tabs[0].id, original_id,
            "the reset tab must be a genuinely new tab, not the old one left in place"
        );
        assert_eq!(
            pad.active_tab_id(),
            pad.tabs[0].id,
            "the reset tab must be the one left active"
        );
    }

    /// Regression test for a [`Tab::duplicate_view`] sibling left dirty
    /// and pathless after a save through the other tab: saving via
    /// [`Scratchpad::mark_saved`] (what [`QuadpadApp::write_active_to`]
    /// goes through) must clear `is_modified` and adopt the new path for
    /// both tabs, not just the one Ctrl+S was pressed in.
    #[test]
    fn saving_one_split_view_clears_modified_and_adopts_the_path_on_the_other_too() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.split_editor();
        assert_eq!(pad.tabs.len(), 2);
        let original_id = pad.tabs.iter().find(|t| t.id == 0).unwrap().id;
        let duplicate_id = pad.tabs.iter().find(|t| t.id != 0).unwrap().id;

        pad.active_tab_mut()
            .editor
            .update(EditorInput::key(Key::Char('x'), Modifiers::default()));
        assert!(
            pad.tab_by_id(original_id).unwrap().is_modified(),
            "editing through either view dirties both, since they share one document"
        );
        assert!(pad.tab_by_id(duplicate_id).unwrap().is_modified());

        pad.mark_saved(pad.active_tab_id(), PathBuf::from("/tmp/split.txt"));

        assert!(
            !pad.tab_by_id(original_id).unwrap().is_modified(),
            "a save through one view must clear the other view's modified marker too"
        );
        assert!(!pad.tab_by_id(duplicate_id).unwrap().is_modified());
        assert_eq!(
            pad.tab_by_id(original_id).unwrap().path.as_deref(),
            Some(Path::new("/tmp/split.txt")),
            "both tabs must adopt the saved path, even the one Ctrl+S wasn't pressed in"
        );
        assert_eq!(
            pad.tab_by_id(duplicate_id).unwrap().path.as_deref(),
            Some(Path::new("/tmp/split.txt"))
        );
    }

    /// Regression test for an external reload through one
    /// [`Tab::duplicate_view`] sibling leaving the other pointed at a
    /// session it no longer shares: [`Scratchpad::check_external_changes`]
    /// must keep both tabs' editors aliasing the same
    /// `quadraui_editor::Editor`, with the reloaded text and a clean
    /// modified marker on both sides.
    #[test]
    fn an_external_reload_through_one_split_view_reaches_the_other_without_breaking_the_alias() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.txt");
        std::fs::write(&path, "hello").unwrap();

        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.tabs[0] = opened(0, path.to_str().unwrap(), "hello");
        pad.split_editor();
        let original_id = pad.tabs.iter().find(|t| t.id == 0).unwrap().id;
        let duplicate_id = pad.tabs.iter().find(|t| t.id != 0).unwrap().id;
        assert!(
            pad.tab_by_id(original_id)
                .unwrap()
                .shares_document_with(pad.tab_by_id(duplicate_id).unwrap()),
            "the split must start out aliasing one document"
        );

        std::fs::write(&path, "changed on disk").unwrap();
        pad.check_external_changes();

        assert_eq!(
            pad.tab_by_id(original_id).unwrap().editor.text(),
            "changed on disk"
        );
        assert_eq!(
            pad.tab_by_id(duplicate_id).unwrap().editor.text(),
            "changed on disk",
            "the reload must land in the shared document, reaching the other view too"
        );
        assert!(
            pad.tab_by_id(original_id)
                .unwrap()
                .shares_document_with(pad.tab_by_id(duplicate_id).unwrap()),
            "the reload must not sever the alias by rebuilding one tab's own session"
        );
        assert!(!pad.tab_by_id(original_id).unwrap().is_modified());
        assert!(!pad.tab_by_id(duplicate_id).unwrap().is_modified());
    }

    #[test]
    fn cycle_wraps_at_both_ends() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        pad.open_tab();
        pad.open_tab();
        assert_eq!(pad.active_tab_id(), 2);
        pad.cycle(1);
        assert_eq!(
            pad.active_tab_id(),
            0,
            "cycling past the last tab wraps to the first"
        );
        pad.cycle(-1);
        assert_eq!(
            pad.active_tab_id(),
            2,
            "cycling before the first tab wraps to the last"
        );
    }

    #[test]
    fn typing_enter_grows_the_tracked_line_breaks() {
        let mut pad = Scratchpad::new(KeymapSetting::Vscode);
        assert_eq!(pad.active_tab().line_endings.observed().len(), 0);
        let tab = pad.active_tab_mut();
        tab.editor.update(EditorInput::key(
            Key::Named(quadraui::NamedKey::Enter),
            Modifiers::default(),
        ));
        tab.resync_line_endings();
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
        let tab = pad.active_tab_mut();
        let next = tab.line_endings.default_ending().next();
        tab.line_endings.convert_to(next);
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
        // Same-module access to `QuadpadApp::pad`/`Tab::path` (both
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
            .pad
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

    fn language(tab: &Tab) -> Option<SyntaxLanguage> {
        tab.document()?.syntax().map(Syntax::language)
    }

    #[test]
    fn a_tab_is_highlighted_as_its_file_name_says() {
        assert_eq!(
            language(&opened(1, "/w/a.rs", "fn f() {}")),
            Some(SyntaxLanguage::Rust)
        );
        assert_eq!(
            language(&opened(1, "/w/A.JSON", "{}")),
            Some(SyntaxLanguage::Json)
        );
        assert_eq!(language(&opened(1, "/w/notes.txt", "plain")), None);
        assert_eq!(language(&Tab::new(1, KeymapSetting::Vscode)), None);
    }

    #[test]
    fn saving_under_a_new_name_changes_the_language() {
        let mut tab = Tab::new(1, KeymapSetting::Vscode);
        tab.mark_saved(PathBuf::from("/w/a.py"));
        assert_eq!(language(&tab), Some(SyntaxLanguage::Python));
        tab.mark_saved(PathBuf::from("/w/a.txt"));
        assert_eq!(language(&tab), None);
    }

    #[test]
    fn a_huge_file_opens_as_plain_text() {
        let text = "x\n".repeat(MAX_HIGHLIGHTED_BYTES / 2 + 1);
        assert_eq!(language(&opened(1, "/w/a.rs", &text)), None);
    }
}

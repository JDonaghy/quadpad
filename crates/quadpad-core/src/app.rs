//! quadpad's app skeleton: one window, a tab strip of scratchpads, VS
//! Code keys.

use std::path::PathBuf;
use std::time::Instant;

use quadraui::app::{
    Command, EditorInput, EditorWidget, Node, Run, View, column, status_bar, text, widget,
};
use quadraui::{
    AppLogic, Backend, Color, FrameTree, Key, Modifiers, Reaction, Rect, StatusBarEvent,
    StatusBarSegment, TabBar, TabBarEvent, TabBarGlyphs, TabItem, UiEvent, WidgetId, Workspace,
};
use quadraui_text::{Pos, Selections};

use crate::encoding::{Encoding, LineEndings};
use crate::persistence::{self, DebounceGate, Loaded, PendingTab, Store};

/// Shown above the tab strip when [`Scratchpad::from_restored`] had to
/// fall back to scanning `buffers/` directly — see
/// [`persistence::Loaded::index_recovered`]'s doc for when that
/// happens. Stays up for the rest of the session; there is no dismiss
/// flow yet.
const RECOVERY_NOTICE: &str = "Your tab layout couldn't be restored (the saved index was damaged), but your text was recovered.";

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

/// Addresses the status bar's line-ending segment: clicking it cycles
/// the active tab's line ending (CRLF → LF → CR → CRLF).
const LINE_ENDING_ACTION_ID: &str = "quadpad:status:line-ending";

/// Foreground/background used for every status bar segment. Flat colours
/// for now; a themed status bar is a follow-up.
const STATUS_FG: Color = Color::rgb(220, 220, 220);
const STATUS_BG: Color = Color::rgb(0, 90, 158);

/// The label every scratchpad tab shows. Ctrl+N opens an unnamed
/// scratchpad, and there is no save flow yet to give one a real name.
const UNTITLED: &str = "Untitled";

/// One scratchpad tab's own editing session, independent of every other
/// tab's.
struct Tab {
    /// Stable across this tab's whole lifetime — [`persistence::Store`]
    /// uses it as the buffer file's name, so renaming it is not an
    /// option once a tab has ever been saved. Assigned by
    /// [`Scratchpad::next_id`], never reused within one run.
    id: u64,
    editor: EditorWidget,
    /// UTF-8 for every tab today — there is no open-file flow yet to hand
    /// this a decoded [`crate::encoding::DecodedText::encoding`].
    encoding: Encoding,
    /// This tab's line-ending state. Kept in sync with the document's
    /// line count after every edit — see [`Scratchpad::update`].
    line_endings: LineEndings,
}

impl Tab {
    fn new(id: u64) -> Self {
        Self {
            id,
            editor: EditorWidget::vscode(EDITOR_ID, ""),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
        }
    }

    /// Rebuilds a tab from what [`persistence::Store::load`] restored:
    /// the document seeded with its saved text (so, like
    /// [`Self::new`]'s empty document, it starts with no undo history —
    /// restoring that is explicitly out of scope), then its cursor and
    /// scroll position put back, both clamped to the restored text in
    /// case it shrank somehow between saves.
    fn from_restored(restored: persistence::RestoredTab) -> Self {
        let mut tab = Self {
            id: restored.id,
            editor: EditorWidget::vscode(EDITOR_ID, &restored.text),
            encoding: restored.encoding,
            line_endings: restored.line_endings,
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

    /// Whether this tab's document has unsaved edits, for the tab strip's
    /// modified marker: true from the first edit until undone back to
    /// the tab's opening state. [`quadraui_editor::Document::can_undo`]
    /// is exactly that — no undo history means no edit has stuck.
    fn is_modified(&self) -> bool {
        self.document().is_some_and(|doc| doc.can_undo())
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

    /// Keeps [`Self::line_endings`]'s per-break count matching the
    /// document's current line count — called after every edit.
    fn resync_line_endings(&mut self) {
        let line_count = self.document().map(|doc| doc.line_count()).unwrap_or(1);
        self.line_endings.sync_line_breaks(line_count);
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
}

/// The tab strip and editor shown in the window: one [`Tab`] per
/// scratchpad, exactly one active, switched/closed/created with
/// Ctrl+Tab/clicking/Ctrl+W/Ctrl+N. Closing a modified tab is refused —
/// see [`Scratchpad::close_tab`] — until a save prompt exists, so no
/// text is ever discarded silently.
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
}

impl Scratchpad {
    fn new() -> Self {
        Self {
            tabs: vec![Tab::new(0)],
            active: 0,
            next_id: 1,
            recovery_notice: None,
        }
    }

    /// Rebuilds from [`persistence::Store::load`]'s result — falls back
    /// to [`Self::new`]'s single empty tab if `loaded` found nothing to
    /// restore (a brand new data directory).
    fn from_restored(loaded: Loaded) -> Self {
        if loaded.tabs.is_empty() {
            return Self::new();
        }
        let tabs: Vec<Tab> = loaded.tabs.into_iter().map(Tab::from_restored).collect();
        let active = loaded.active.min(tabs.len() - 1);
        Self {
            tabs,
            active,
            next_id: loaded.next_id,
            recovery_notice: loaded.index_recovered.then_some(RECOVERY_NOTICE),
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
        self.tabs.insert(self.active + 1, Tab::new(id));
        self.active += 1;
    }

    /// Makes the tab at `index` active, if it exists.
    fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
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

    /// Closes the tab at `index`, unless it is the last remaining tab or
    /// its buffer has unsaved edits — refusing a modified close is
    /// deliberate until a save prompt exists, so no text is ever
    /// discarded silently. Returns whether the tab closed.
    ///
    /// Closing the active tab activates whichever tab slid into its
    /// index (its right-hand neighbour, or — when it was last — the new
    /// last tab, its left-hand neighbour), the same close-neighbour rule
    /// `quadraui::Workspace` documents.
    fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || self.tabs.len() <= 1 || self.tabs[index].is_modified() {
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
                    label: UNTITLED.to_string(),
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

    /// The status bar shown below the editor: the active keymap on the
    /// left, and on the right — least important first, most important
    /// (the cursor position) last, so a narrow window drops the encoding
    /// and line-ending segments before ever touching `Ln`/`Col` —
    /// encoding, the (clickable) line-ending summary, and `Ln N, Col M`.
    fn status_bar_node(&self) -> Node<ScratchpadMsg> {
        let tab = self.active_tab();
        let pos = tab
            .editor
            .selections()
            .map(|s| s.primary().head)
            .unwrap_or_default();
        let segment = |text: String, action_id: Option<WidgetId>| StatusBarSegment {
            text,
            fg: STATUS_FG,
            bg: STATUS_BG,
            bold: false,
            action_id,
        };
        status_bar(
            [segment(format!(" {} ", self.keymap_display_name()), None)],
            [
                segment(format!(" {} ", tab.encoding.label()), None),
                segment(
                    format!(" {} ", tab.line_endings.summary().label()),
                    Some(WidgetId::new(LINE_ENDING_ACTION_ID)),
                ),
                segment(format!(" Ln {}, Col {} ", pos.line + 1, pos.col + 1), None),
            ],
        )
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
        let mut rows = Vec::with_capacity(4);
        if let Some(notice) = self.recovery_notice {
            rows.push(text(notice));
        }
        rows.push(self.tab_bar_node());
        rows.push(self.active_tab().editor.node(ScratchpadMsg::Editor));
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
            ScratchpadMsg::CycleLineEnding => {
                let tab = self.active_tab_mut();
                let next = tab.line_endings.default_ending().next();
                tab.line_endings.convert_to(next);
            }
        }
        Command::None
    }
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
        Self {
            run: Run::new(Scratchpad::new()),
            store: None,
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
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
    pub fn with_persistence(data_dir: impl Into<PathBuf>) -> Self {
        let store = Store::new(data_dir.into());
        let scratchpad = Scratchpad::from_restored(store.load());
        Self {
            run: Run::new(scratchpad),
            store: Some(store),
            debounce: DebounceGate::new(persistence::SAVE_DEBOUNCE, persistence::SAVE_MAX_WAIT),
        }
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
}

impl AppLogic for QuadpadApp {
    type AreaId = ();

    fn setup(&mut self, backend: &mut dyn Backend) {
        backend.set_focus(Some(WidgetId::new(EDITOR_ID)));
    }

    fn render(&self, backend: &mut dyn Backend, area: Self::AreaId) {
        AppLogic::render(&self.run, backend, area);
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
        let reaction = AppLogic::handle(&mut self.run, event, backend);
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

    fn frame_tree(&self, area: Self::AreaId) -> FrameTree {
        AppLogic::frame_tree(&self.run, area)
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
        let pad = Scratchpad::new();
        assert_eq!(pad.tabs.len(), 1);
        assert_eq!(pad.active, 0);
        assert!(!pad.active_tab().is_modified());
    }

    #[test]
    fn open_tab_adds_and_activates_a_new_empty_tab() {
        let mut pad = Scratchpad::new();
        pad.open_tab();
        assert_eq!(pad.tabs.len(), 2);
        assert_eq!(pad.active, 1);
        assert_eq!(pad.active_tab().editor.text(), "");
    }

    #[test]
    fn close_tab_refuses_a_modified_tab_but_allows_a_clean_one() {
        let mut pad = Scratchpad::new();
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
        let mut pad = Scratchpad::new();
        assert!(!pad.close_tab(0));
        assert_eq!(pad.tabs.len(), 1);
    }

    #[test]
    fn cycle_wraps_at_both_ends() {
        let mut pad = Scratchpad::new();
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
        let mut pad = Scratchpad::new();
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
        let mut pad = Scratchpad::new();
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
}

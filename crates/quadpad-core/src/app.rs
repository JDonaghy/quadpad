//! quadpad's app skeleton: one window, a tab strip of scratchpads, VS
//! Code keys.

use quadraui::app::{
    Command, EditorInput, EditorWidget, Node, Run, View, column, status_bar, widget,
};
use quadraui::{
    AppLogic, Backend, Color, FrameTree, Key, Modifiers, Reaction, Rect, StatusBarEvent,
    StatusBarSegment, TabBar, TabBarEvent, TabBarGlyphs, TabItem, UiEvent, WidgetId, Workspace,
};

use crate::encoding::{Encoding, LineEndings};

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
    editor: EditorWidget,
    /// UTF-8 for every tab today — there is no open-file flow yet to hand
    /// this a decoded [`crate::encoding::DecodedText::encoding`].
    encoding: Encoding,
    /// This tab's line-ending state. Kept in sync with the document's
    /// line count after every edit — see [`Scratchpad::update`].
    line_endings: LineEndings,
}

impl Tab {
    fn new() -> Self {
        Self {
            editor: EditorWidget::vscode(EDITOR_ID, ""),
            encoding: Encoding::Utf8,
            line_endings: LineEndings::new_for_platform(),
        }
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
}

impl Scratchpad {
    fn new() -> Self {
        Self {
            tabs: vec![Tab::new()],
            active: 0,
        }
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
        self.tabs.insert(self.active + 1, Tab::new());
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
        column([
            self.tab_bar_node(),
            self.active_tab().editor.node(ScratchpadMsg::Editor),
            self.status_bar_node(),
        ])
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
}

impl Default for QuadpadApp {
    fn default() -> Self {
        Self::new()
    }
}

impl QuadpadApp {
    pub fn new() -> Self {
        Self {
            run: Run::new(Scratchpad::new()),
        }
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
        let reaction = AppLogic::handle(&mut self.run, event, backend);
        if restore_focus {
            backend.set_focus(Some(WidgetId::new(EDITOR_ID)));
        }
        reaction
    }

    fn frame_tree(&self, area: Self::AreaId) -> FrameTree {
        AppLogic::frame_tree(&self.run, area)
    }

    fn extra_tab_stops(&self, area: Self::AreaId) -> Vec<(WidgetId, Rect)> {
        AppLogic::extra_tab_stops(&self.run, area)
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
}

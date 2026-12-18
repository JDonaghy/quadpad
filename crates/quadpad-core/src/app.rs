//! quadpad's app skeleton: one window, one unnamed scratchpad document,
//! one view, VS Code keys.

use quadraui::app::{Command, EditorInput, EditorWidget, Node, Run, View, column, status_bar};
use quadraui::{
    AppLogic, Backend, Color, FrameTree, Reaction, Rect, StatusBarSegment, UiEvent, WidgetId,
};

/// Addresses the one editor widget quadpad shows.
const EDITOR_ID: &str = "quadpad:editor";

/// Addresses the status bar shown below the editor.
const STATUS_BAR_ID: &str = "quadpad:status-bar";

/// Foreground/background used for every status bar segment. Flat colours
/// for now; a themed status bar is a follow-up.
const STATUS_FG: Color = Color::rgb(220, 220, 220);
const STATUS_BG: Color = Color::rgb(0, 90, 158);

/// The scratchpad shown in the window: [`EditorWidget::vscode`] owns the
/// `quadraui_editor::Editor` session — its one document (opened through
/// `Editor::open_document`), its one view (opened through
/// `Editor::new_view` with a `VsCodeKeymap`) — and drives every key
/// through `Editor::handle_key`.
struct Scratchpad {
    editor: EditorWidget,
}

impl Scratchpad {
    fn new() -> Self {
        Self {
            editor: EditorWidget::vscode(EDITOR_ID, ""),
        }
    }

    /// Display name of the active keymap, for the status bar's left
    /// segment: [`EditorWidget::keymap_name`] reports `"vscode"`/`"vim"`,
    /// matched here to the display spelling the status bar shows.
    fn keymap_display_name(&self) -> &'static str {
        match self.editor.keymap_name() {
            "vim" => "Vim",
            _ => "VS Code",
        }
    }

    /// The status bar shown below the editor: the active keymap on the
    /// left, and on the right — least important first, most important
    /// (the cursor position) last, so a narrow window drops the line
    /// ending and encoding placeholders before ever touching `Ln`/`Col`
    /// — an empty encoding segment, an empty line-ending segment (both
    /// reserved for the encoding/line-ending status to fill in) and
    /// `Ln N, Col M`.
    fn status_bar_node<M: 'static>(&self) -> Node<M> {
        let pos = self
            .editor
            .selections()
            .map(|s| s.primary().head)
            .unwrap_or_default();
        let segment = |text: String| StatusBarSegment {
            text,
            fg: STATUS_FG,
            bg: STATUS_BG,
            bold: false,
            action_id: None,
        };
        status_bar(
            [segment(format!(" {} ", self.keymap_display_name()))],
            [
                segment(String::new()),
                segment(String::new()),
                segment(format!(" Ln {}, Col {} ", pos.line + 1, pos.col + 1)),
            ],
        )
        .id(STATUS_BAR_ID)
        .content()
    }
}

impl View for Scratchpad {
    type Msg = EditorInput;

    fn view(&self) -> Node<Self::Msg> {
        column([self.editor.node(|input| input), self.status_bar_node()])
    }

    fn update(&mut self, msg: Self::Msg) -> Command {
        self.editor.update(msg);
        Command::None
    }
}

/// `quadpad-core`'s `quadraui::AppLogic`: one window, one scratchpad.
///
/// Wraps [`Run`] (the adapter that turns any [`View`] into an
/// [`AppLogic`]) instead of handing `Run::new(Scratchpad::new())`
/// straight to a runner, so [`AppLogic::setup`] can give the lone editor
/// keyboard focus before the first frame paints. `View` itself has no
/// setup hook, and without this a brand new window would need a click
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
        AppLogic::handle(&mut self.run, event, backend)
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
}

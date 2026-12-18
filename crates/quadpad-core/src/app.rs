//! quadpad's app skeleton: one window, one unnamed scratchpad document,
//! one view, VS Code keys.

use quadraui::app::{Command, EditorInput, EditorWidget, Node, Run, View};
use quadraui::{AppLogic, Backend, FrameTree, Reaction, Rect, UiEvent, WidgetId};

/// Addresses the one editor widget quadpad shows.
const EDITOR_ID: &str = "quadpad:editor";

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
}

impl View for Scratchpad {
    type Msg = EditorInput;

    fn view(&self) -> Node<Self::Msg> {
        self.editor.node(|input| input)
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

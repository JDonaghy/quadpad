//! quadpad's menu bar: File, Edit and Search, each built from
//! [`Command`]'s own label/shortcut table rather than a parallel one of
//! its own, so a menu item and its key chord can never drift apart.

use quadraui::compose::AppMenu;
use quadraui::{ContextMenuItem, MenuDef, StyledText, WidgetId};

use crate::command::Command;

/// Id of the one [`quadraui::AppMenu`] quadpad shows.
pub const MENU_BAR_ID: &str = "quadpad:menu-bar";

/// The live editor state the Edit menu's Undo/Redo/Cut/Copy items
/// disable themselves against — the active tab's own
/// [`quadraui_editor::Document::can_undo`]/[`can_redo`][quadraui_editor::Document::can_redo]
/// and whether its primary selection spans any text. `Default` (every
/// field `false`) is every item but Paste/Select All/Insert Date-Time
/// disabled, which is right for a tab with no history and no selection
/// yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditMenuState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
}

/// The one [`AppMenu`] quadpad shows, built fresh from `edit`'s current
/// state. Every constructor/refresh that needs a menu bar calls this,
/// rather than repeating the `AppMenu::new(...)` expression, so they
/// can't drift apart.
pub fn app_menu(edit: EditMenuState) -> AppMenu {
    AppMenu::new(
        WidgetId::new(MENU_BAR_ID),
        vec![file_menu(), edit_menu(edit), search_menu()],
    )
}

/// The File menu's own commands, in the order the dropdown shows them —
/// `None` is a separator. [`file_menu`] and [`command_for_item`] both
/// walk this same table, so adding a command here is the only place
/// that needs to change to add it to the menu.
const FILE_ITEMS: &[Option<Command>] = &[
    Some(Command::New),
    Some(Command::Open),
    Some(Command::Save),
    Some(Command::SaveAs),
    Some(Command::CloseTab),
    None,
    Some(Command::Quit),
];

/// The Edit menu's own commands — see [`FILE_ITEMS`]'s own doc.
const EDIT_ITEMS: &[Option<Command>] = &[
    Some(Command::Undo),
    Some(Command::Redo),
    None,
    Some(Command::Cut),
    Some(Command::Copy),
    Some(Command::Paste),
    None,
    Some(Command::SelectAll),
    None,
    Some(Command::InsertDateTime),
];

/// The Search menu's own commands — see [`FILE_ITEMS`]'s own doc.
const SEARCH_ITEMS: &[Option<Command>] = &[
    Some(Command::Find),
    Some(Command::Replace),
    None,
    Some(Command::GoToLine),
];

/// Every menu's own item table, for [`command_for_item`] to search
/// across all three without repeating itself per menu.
const MENUS: &[&[Option<Command>]] = &[FILE_ITEMS, EDIT_ITEMS, SEARCH_ITEMS];

/// The [`WidgetId`] a menu item for `command` activates under —
/// shared across every menu, since each [`Command`] variant appears in
/// at most one of [`MENUS`]. [`command_for_item`] reverses this.
fn item_id(command: Command) -> WidgetId {
    WidgetId::new(format!("quadpad:menu:{command:?}"))
}

/// Whether `command`'s own item should show disabled, given `edit`'s
/// current state — every command outside the Edit menu is always
/// enabled, so this only has real cases for the ones [`EDIT_ITEMS`]
/// lists that can't always act.
fn disabled_for(command: Command, edit: EditMenuState) -> bool {
    match command {
        Command::Undo => !edit.can_undo,
        Command::Redo => !edit.can_redo,
        Command::Cut | Command::Copy => !edit.has_selection,
        _ => false,
    }
}

/// Builds one top-level menu from `items`, with each item's label and
/// keybinding hint straight from [`Command::label`]/[`Command::shortcut_label`]
/// and its disabled state from `edit`. [`file_menu`]/[`edit_menu`]/
/// [`search_menu`] are thin wrappers over this, so the three can't drift
/// in how they build an item.
fn menu_def(
    id: &str,
    label: &str,
    items: &'static [Option<Command>],
    edit: EditMenuState,
) -> MenuDef {
    let platform = Command::host_platform();
    MenuDef {
        id: WidgetId::new(id),
        label: label.into(),
        disabled: false,
        items: items
            .iter()
            .map(|entry| match entry {
                Some(command) => ContextMenuItem {
                    id: Some(item_id(*command)),
                    label: StyledText::plain(command.label()),
                    detail: command.shortcut_label(platform).map(StyledText::plain),
                    disabled: disabled_for(*command, edit),
                    ..Default::default()
                },
                None => ContextMenuItem::default(),
            })
            .collect(),
    }
}

/// The File menu.
pub fn file_menu() -> MenuDef {
    menu_def(
        "quadpad:menu:file",
        "&File",
        FILE_ITEMS,
        EditMenuState::default(),
    )
}

/// The Edit menu, with Undo/Redo/Cut/Copy disabled per `edit`.
pub fn edit_menu(edit: EditMenuState) -> MenuDef {
    menu_def("quadpad:menu:edit", "&Edit", EDIT_ITEMS, edit)
}

/// The Search menu.
pub fn search_menu() -> MenuDef {
    menu_def(
        "quadpad:menu:search",
        "&Search",
        SEARCH_ITEMS,
        EditMenuState::default(),
    )
}

/// The [`Command`] a menu item's activated [`WidgetId`] names, or `None`
/// for an id no menu ever issued.
pub fn command_for_item(id: WidgetId) -> Option<Command> {
    MENUS
        .iter()
        .flat_map(|items| items.iter())
        .flatten()
        .copied()
        .find(|&command| item_id(command) == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_menu() -> Vec<MenuDef> {
        vec![
            file_menu(),
            edit_menu(EditMenuState {
                can_undo: true,
                can_redo: true,
                has_selection: true,
            }),
            search_menu(),
        ]
    }

    #[test]
    fn every_item_round_trips_through_its_own_id() {
        for menu in every_menu() {
            for item in &menu.items {
                if let Some(id) = item.id {
                    assert!(
                        command_for_item(id).is_some(),
                        "{id:?} doesn't resolve back to a command"
                    );
                }
            }
        }
    }

    #[test]
    fn an_unknown_id_resolves_to_no_command() {
        assert_eq!(command_for_item(WidgetId::new("not-a-menu-item")), None);
    }

    #[test]
    fn every_non_separator_item_has_a_label() {
        for menu in every_menu() {
            for item in &menu.items {
                if item.id.is_some() {
                    assert!(item.label.visible_width() > 0);
                }
            }
        }
    }

    #[test]
    fn no_command_appears_in_more_than_one_menu() {
        let mut seen = std::collections::HashSet::new();
        for items in MENUS {
            for &command in items.iter().flatten() {
                assert!(
                    seen.insert(command),
                    "{command:?} listed in more than one menu"
                );
            }
        }
    }

    #[test]
    fn undo_redo_cut_copy_disable_without_history_or_a_selection() {
        let menu = edit_menu(EditMenuState::default());
        let disabled = |command: Command| {
            menu.items
                .iter()
                .find(|item| item.id == Some(item_id(command)))
                .expect("item present")
                .disabled
        };
        assert!(disabled(Command::Undo));
        assert!(disabled(Command::Redo));
        assert!(disabled(Command::Cut));
        assert!(disabled(Command::Copy));
        assert!(!disabled(Command::Paste));
        assert!(!disabled(Command::SelectAll));
        assert!(!disabled(Command::InsertDateTime));
    }

    #[test]
    fn undo_redo_cut_copy_enable_with_history_and_a_selection() {
        let menu = edit_menu(EditMenuState {
            can_undo: true,
            can_redo: true,
            has_selection: true,
        });
        for command in [Command::Undo, Command::Redo, Command::Cut, Command::Copy] {
            let item = menu
                .items
                .iter()
                .find(|item| item.id == Some(item_id(command)))
                .expect("item present");
            assert!(!item.disabled, "{command:?} should be enabled");
        }
    }
}

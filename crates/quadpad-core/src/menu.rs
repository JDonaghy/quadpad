//! quadpad's menu bar: the File menu, built from [`Command`]'s own
//! label/shortcut table rather than a parallel one of its own, so a menu
//! item and its key chord can never drift apart.

use quadraui::compose::AppMenu;
use quadraui::{ContextMenuItem, MenuDef, StyledText, WidgetId};

use crate::command::Command;

/// Id of the one [`quadraui::AppMenu`] quadpad shows.
pub const MENU_BAR_ID: &str = "quadpad:menu-bar";

/// The one [`AppMenu`] quadpad shows, built fresh. Every constructor
/// that needs a menu bar calls this, rather than repeating the
/// `AppMenu::new(...)` expression, so they can't drift apart.
pub fn app_menu() -> AppMenu {
    AppMenu::new(WidgetId::new(MENU_BAR_ID), vec![file_menu()])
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

/// The [`WidgetId`] a File-menu item for `command` activates under.
/// [`command_for_item`] reverses this.
fn item_id(command: Command) -> WidgetId {
    WidgetId::new(format!("quadpad:menu:{command:?}"))
}

/// The File menu, with each item's label and keybinding hint straight
/// from [`Command::label`]/[`Command::shortcut_label`].
pub fn file_menu() -> MenuDef {
    let platform = Command::host_platform();
    MenuDef {
        id: WidgetId::new("quadpad:menu:file"),
        label: "&File".into(),
        disabled: false,
        items: FILE_ITEMS
            .iter()
            .map(|entry| match entry {
                Some(command) => ContextMenuItem {
                    id: Some(item_id(*command)),
                    label: StyledText::plain(command.label()),
                    detail: command.shortcut_label(platform).map(StyledText::plain),
                    ..Default::default()
                },
                None => ContextMenuItem::default(),
            })
            .collect(),
    }
}

/// The [`Command`] a File-menu item's activated [`WidgetId`] names, or
/// `None` for an id this menu never issued.
pub fn command_for_item(id: WidgetId) -> Option<Command> {
    FILE_ITEMS
        .iter()
        .flatten()
        .copied()
        .find(|&command| item_id(command) == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_item_round_trips_through_its_own_id() {
        let menu = file_menu();
        for item in &menu.items {
            if let Some(id) = item.id {
                assert!(
                    command_for_item(id).is_some(),
                    "{id:?} doesn't resolve back to a command"
                );
            }
        }
    }

    #[test]
    fn an_unknown_id_resolves_to_no_command() {
        assert_eq!(command_for_item(WidgetId::new("not-a-menu-item")), None);
    }

    #[test]
    fn every_non_separator_item_has_a_label() {
        for item in &file_menu().items {
            if item.id.is_some() {
                assert!(item.label.visible_width() > 0);
            }
        }
    }
}

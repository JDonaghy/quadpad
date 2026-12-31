//! quadpad's menu bar: File, Edit, Search, View and Settings, each built
//! from [`Command`]'s own label/shortcut table rather than a parallel
//! one of its own, so a menu item and its key chord can never drift
//! apart.

use quadraui::compose::AppMenu;
use quadraui::{ContextMenuItem, MenuDef, StyledText, WidgetId};

use crate::command::Command;

/// Id of the one [`quadraui::AppMenu`] quadpad shows.
pub const MENU_BAR_ID: &str = "quadpad:menu-bar";

/// The live app/editor state every menu's items check themselves
/// against: the Edit menu's Undo/Redo/Cut/Copy disable without history
/// or a selection, and the View/Settings menus' checkable items
/// (Word Wrap, Line Numbers, Markdown Preview, Vim Mode) show their current on/off
/// state. `Default` (every field `false`) is right for a fresh tab with
/// no history, no selection, and every toggle off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub markdown_preview: bool,
    pub vim_mode: bool,
}

/// The one [`AppMenu`] quadpad shows, built fresh from `state`'s current
/// values. Every constructor/refresh that needs a menu bar calls this,
/// rather than repeating the `AppMenu::new(...)` expression, so they
/// can't drift apart.
pub fn app_menu(state: MenuState) -> AppMenu {
    AppMenu::new(
        WidgetId::new(MENU_BAR_ID),
        vec![
            file_menu(),
            edit_menu(state),
            search_menu(),
            view_menu(state),
            settings_menu(state),
        ],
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

/// The View menu's own commands — see [`FILE_ITEMS`]'s own doc. Line
/// Ending's item runs the same [`Command::CycleLineEnding`] the status
/// bar's own line-ending segment does, so the two can never disagree on
/// what "convert" means.
const VIEW_ITEMS: &[Option<Command>] = &[
    Some(Command::ToggleWordWrap),
    Some(Command::ToggleLineNumbers),
    None,
    Some(Command::ZoomIn),
    Some(Command::ZoomOut),
    Some(Command::ZoomReset),
    None,
    Some(Command::ToggleMarkdownPreview),
    None,
    Some(Command::SplitRight),
    None,
    Some(Command::CycleLineEnding),
];

/// The Settings menu's own commands — see [`FILE_ITEMS`]'s own doc. Vim
/// Mode runs the same [`Command::ToggleKeymap`] the status bar's own
/// keymap segment does.
const SETTINGS_ITEMS: &[Option<Command>] =
    &[Some(Command::ToggleKeymap), None, Some(Command::CycleFont)];

/// Every menu's own item table, for [`command_for_item`] to search
/// across all of them without repeating itself per menu.
const MENUS: &[&[Option<Command>]] = &[
    FILE_ITEMS,
    EDIT_ITEMS,
    SEARCH_ITEMS,
    VIEW_ITEMS,
    SETTINGS_ITEMS,
];

/// The [`WidgetId`] a menu item for `command` activates under —
/// shared across every menu, since each [`Command`] variant appears in
/// at most one of [`MENUS`]. [`command_for_item`] reverses this.
fn item_id(command: Command) -> WidgetId {
    WidgetId::new(format!("quadpad:menu:{command:?}"))
}

/// Whether `command`'s own item should show disabled, given `state`'s
/// current values — every command outside the Edit menu is always
/// enabled, so this only has real cases for the ones [`EDIT_ITEMS`]
/// lists that can't always act.
fn disabled_for(command: Command, state: MenuState) -> bool {
    match command {
        Command::Undo => !state.can_undo,
        Command::Redo => !state.can_redo,
        Command::Cut | Command::Copy => !state.has_selection,
        _ => false,
    }
}

/// `command`'s checkbox state, given `state`'s current values, or `None`
/// for a command with no on/off state of its own — every command
/// outside Word Wrap/Line Numbers/Markdown Preview/Vim Mode.
fn checked_for(command: Command, state: MenuState) -> Option<bool> {
    match command {
        Command::ToggleWordWrap => Some(state.word_wrap),
        Command::ToggleLineNumbers => Some(state.line_numbers),
        Command::ToggleMarkdownPreview => Some(state.markdown_preview),
        Command::ToggleKeymap => Some(state.vim_mode),
        _ => None,
    }
}

/// Builds one top-level menu from `items`, with each item's label and
/// keybinding hint straight from [`Command::label`]/[`Command::shortcut_label`]
/// and its disabled/checked state from `state`. [`file_menu`]/[`edit_menu`]/
/// [`search_menu`]/[`view_menu`]/[`settings_menu`] are thin wrappers over
/// this, so none of them can drift in how they build an item.
fn menu_def(id: &str, label: &str, items: &'static [Option<Command>], state: MenuState) -> MenuDef {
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
                    disabled: disabled_for(*command, state),
                    checked: checked_for(*command, state),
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
        MenuState::default(),
    )
}

/// The Edit menu, with Undo/Redo/Cut/Copy disabled per `state`.
pub fn edit_menu(state: MenuState) -> MenuDef {
    menu_def("quadpad:menu:edit", "&Edit", EDIT_ITEMS, state)
}

/// The Search menu.
pub fn search_menu() -> MenuDef {
    menu_def(
        "quadpad:menu:search",
        "&Search",
        SEARCH_ITEMS,
        MenuState::default(),
    )
}

/// The View menu, with Word Wrap, Line Numbers and Markdown Preview checked per
/// `state`.
pub fn view_menu(state: MenuState) -> MenuDef {
    menu_def("quadpad:menu:view", "&View", VIEW_ITEMS, state)
}

/// The Settings menu, with Vim Mode checked per `state`.
pub fn settings_menu(state: MenuState) -> MenuDef {
    menu_def("quadpad:menu:settings", "&Settings", SETTINGS_ITEMS, state)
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
        let state = MenuState {
            can_undo: true,
            can_redo: true,
            has_selection: true,
            word_wrap: true,
            line_numbers: true,
            markdown_preview: true,
            vim_mode: true,
        };
        vec![
            file_menu(),
            edit_menu(state),
            search_menu(),
            view_menu(state),
            settings_menu(state),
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
        let menu = edit_menu(MenuState::default());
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
        let menu = edit_menu(MenuState {
            can_undo: true,
            can_redo: true,
            has_selection: true,
            ..MenuState::default()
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

    /// The item for `command` in `menu`, panicking if it's missing —
    /// shared by the checked-state tests below so they can't drift in
    /// how they look an item up.
    fn item_for(menu: &MenuDef, command: Command) -> &ContextMenuItem {
        menu.items
            .iter()
            .find(|item| item.id == Some(item_id(command)))
            .expect("item present")
    }

    #[test]
    fn word_wrap_and_markdown_preview_show_unchecked_when_off() {
        let menu = view_menu(MenuState::default());
        assert_eq!(
            item_for(&menu, Command::ToggleWordWrap).checked,
            Some(false)
        );
        assert_eq!(
            item_for(&menu, Command::ToggleMarkdownPreview).checked,
            Some(false)
        );
    }

    #[test]
    fn word_wrap_and_markdown_preview_show_checked_when_on() {
        let menu = view_menu(MenuState {
            word_wrap: true,
            markdown_preview: true,
            ..MenuState::default()
        });
        assert_eq!(item_for(&menu, Command::ToggleWordWrap).checked, Some(true));
        assert_eq!(
            item_for(&menu, Command::ToggleMarkdownPreview).checked,
            Some(true)
        );
    }

    #[test]
    fn line_numbers_shows_checked_only_when_on() {
        let off = view_menu(MenuState::default());
        assert_eq!(
            item_for(&off, Command::ToggleLineNumbers).checked,
            Some(false)
        );
        let on = view_menu(MenuState {
            line_numbers: true,
            ..MenuState::default()
        });
        assert_eq!(
            item_for(&on, Command::ToggleLineNumbers).checked,
            Some(true)
        );
    }

    #[test]
    fn vim_mode_shows_checked_only_when_on() {
        let off = settings_menu(MenuState::default());
        assert_eq!(item_for(&off, Command::ToggleKeymap).checked, Some(false));

        let on = settings_menu(MenuState {
            vim_mode: true,
            ..MenuState::default()
        });
        assert_eq!(item_for(&on, Command::ToggleKeymap).checked, Some(true));
    }

    #[test]
    fn view_and_settings_items_carry_their_shortcut_or_are_menu_only() {
        let platform = Command::host_platform();
        for command in [
            Command::ToggleWordWrap,
            Command::ZoomIn,
            Command::ZoomOut,
            Command::ZoomReset,
            Command::ToggleMarkdownPreview,
            Command::SplitRight,
        ] {
            assert!(command.shortcut_label(platform).is_some(), "{command:?}");
        }
        for command in [
            Command::CycleLineEnding,
            Command::ToggleKeymap,
            Command::CycleFont,
        ] {
            assert!(command.is_menu_only(), "{command:?}");
        }
    }
}

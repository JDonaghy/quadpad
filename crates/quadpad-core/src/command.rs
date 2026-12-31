//! Every user action quadpad has, as one [`Command`] value.
//!
//! A key chord and a menu item reach the same action the same way: they
//! name a [`Command`] and hand it to [`crate::QuadpadApp::run`], the one
//! place each action is implemented. This module owns the two tables
//! around that: [`Command::from_key`] (which chord triggers which
//! command, with quadpad's own shortcuts taking precedence over the
//! focused editor) and [`Command::binding`]/[`Command::shortcut_label`]
//! (what a menu shows next to each command).

use quadraui::{Key, KeyBinding, Modifiers, NamedKey, Platform, render_binding};

/// One user action. See the module doc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// A new, empty scratchpad tab.
    New,
    /// Pick a file and open it in a new tab.
    Open,
    /// Write the active tab to its file, asking for one if it has none.
    Save,
    /// Write the active tab to a file the user picks.
    SaveAs,
    /// Close the active tab, asking first if it has unsaved edits.
    CloseTab,
    /// Undo the active tab's last edit.
    Undo,
    /// Redo the active tab's last undone edit.
    Redo,
    /// Cut the selection to the clipboard.
    Cut,
    /// Copy the selection to the clipboard.
    Copy,
    /// Paste the clipboard at the cursor.
    Paste,
    /// Select the whole buffer.
    SelectAll,
    /// Show the find overlay.
    Find,
    /// Show the find overlay with its replace row.
    Replace,
    /// Step to the next match of the find query.
    FindNext,
    /// Step to the previous match of the find query.
    FindPrevious,
    /// Open the go-to-line prompt.
    GoToLine,
    /// Insert the current local date and time at the cursor.
    InsertDateTime,
    /// Turn soft word wrap on or off for every tab.
    ToggleWordWrap,
    /// Show or hide the line-number gutter in every tab.
    ToggleLineNumbers,
    /// Make the editor font one step larger.
    ZoomIn,
    /// Make the editor font one step smaller.
    ZoomOut,
    /// Return the editor font to its default size.
    ZoomReset,
    /// Show or hide the focused pane's markdown preview.
    ToggleMarkdownPreview,
    /// Open the active buffer again in a new group to the right.
    SplitRight,
    /// Activate the focused pane's next tab.
    NextTab,
    /// Activate the focused pane's previous tab.
    PrevTab,
    /// Convert the active buffer to the next line ending (LF, CRLF, CR).
    CycleLineEnding,
    /// Switch between the VS Code and Vim keymaps.
    ToggleKeymap,
    /// Step the editor font family to the next entry in a small curated
    /// list (the backend's own default first).
    CycleFont,
    /// Exit the application. Menu-only: Notepad itself has no default
    /// chord for it, and per CLAUDE.md's "close versus quit" rule this
    /// never asks and never discards — [`crate::app::QuadpadApp::run`]
    /// answers it with [`quadraui::Reaction::Exit`] directly.
    Quit,
}

impl Command {
    /// Every command, in menu order.
    pub const ALL: &'static [Command] = &[
        Command::New,
        Command::Open,
        Command::Save,
        Command::SaveAs,
        Command::CloseTab,
        Command::Undo,
        Command::Redo,
        Command::Cut,
        Command::Copy,
        Command::Paste,
        Command::SelectAll,
        Command::Find,
        Command::Replace,
        Command::FindNext,
        Command::FindPrevious,
        Command::GoToLine,
        Command::InsertDateTime,
        Command::ToggleWordWrap,
        Command::ToggleLineNumbers,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::ZoomReset,
        Command::ToggleMarkdownPreview,
        Command::SplitRight,
        Command::NextTab,
        Command::PrevTab,
        Command::CycleLineEnding,
        Command::ToggleKeymap,
        Command::CycleFont,
        Command::Quit,
    ];

    /// The command's display name, as a menu item shows it.
    pub fn label(self) -> &'static str {
        match self {
            Command::New => "New",
            Command::Open => "Open…",
            Command::Save => "Save",
            Command::SaveAs => "Save As…",
            Command::CloseTab => "Close Tab",
            Command::Undo => "Undo",
            Command::Redo => "Redo",
            Command::Cut => "Cut",
            Command::Copy => "Copy",
            Command::Paste => "Paste",
            Command::SelectAll => "Select All",
            Command::Find => "Find…",
            Command::Replace => "Replace…",
            Command::FindNext => "Find Next",
            Command::FindPrevious => "Find Previous",
            Command::GoToLine => "Go To Line…",
            Command::InsertDateTime => "Time/Date",
            Command::ToggleWordWrap => "Word Wrap",
            Command::ToggleLineNumbers => "Line Numbers",
            Command::ZoomIn => "Zoom In",
            Command::ZoomOut => "Zoom Out",
            Command::ZoomReset => "Restore Default Zoom",
            Command::ToggleMarkdownPreview => "Markdown Preview",
            Command::SplitRight => "Split Editor Right",
            Command::NextTab => "Next Tab",
            Command::PrevTab => "Previous Tab",
            Command::CycleLineEnding => "Change Line Ending",
            Command::ToggleKeymap => "Vim Mode",
            Command::CycleFont => "Font",
            Command::Quit => "Exit",
        }
    }

    /// The default chord, in plus-style
    /// ([`quadraui::parse_key_binding`]'s grammar), with `Mod` standing
    /// for the platform's primary modifier (Cmd on macOS, Ctrl
    /// elsewhere — [`Command::from_key`] accepts either). `None` marks a
    /// menu-only command, one with no default chord.
    fn chord(self, platform: Platform) -> Option<&'static str> {
        Some(match self {
            Command::New => "Mod+N",
            Command::Open => "Mod+O",
            Command::Save => "Mod+S",
            Command::SaveAs => "Mod+Shift+S",
            Command::CloseTab => "Mod+W",
            Command::Undo => "Mod+Z",
            Command::Redo if platform == Platform::Macos => "Mod+Shift+Z",
            Command::Redo => "Mod+Y",
            Command::Cut => "Mod+X",
            Command::Copy => "Mod+C",
            Command::Paste => "Mod+V",
            Command::SelectAll => "Mod+A",
            Command::Find => "Mod+F",
            Command::Replace => "Mod+H",
            Command::FindNext => "F3",
            Command::FindPrevious => "Shift+F3",
            Command::GoToLine => "Mod+G",
            Command::InsertDateTime => "F5",
            Command::ToggleWordWrap => "Alt+Z",
            Command::ZoomIn => "Mod+=",
            Command::ZoomOut => "Mod+-",
            Command::ZoomReset => "Mod+0",
            // A registered accelerator, matched on Ctrl itself — see
            // `QuadpadApp::setup`.
            Command::ToggleMarkdownPreview => "Ctrl+Shift+V",
            Command::SplitRight => "Mod+\\",
            // `quadraui::Workspace::cycle_delta` matches Ctrl itself,
            // not the platform's primary modifier.
            Command::NextTab => "Ctrl+Tab",
            Command::PrevTab => "Ctrl+Shift+Tab",
            Command::CycleLineEnding
            | Command::ToggleLineNumbers
            | Command::ToggleKeymap
            | Command::CycleFont
            | Command::Quit => return None,
        })
    }

    /// The command's default key binding on `platform`, or `None` for a
    /// menu-only command.
    pub fn binding(self, platform: Platform) -> Option<KeyBinding> {
        let chord = self.chord(platform)?;
        let primary = if platform == Platform::Macos {
            "Cmd"
        } else {
            "Ctrl"
        };
        Some(KeyBinding::Literal(chord.replacen("Mod", primary, 1)))
    }

    /// The command's default chord as a menu shows it on `platform`
    /// (`Ctrl+O` on Windows and Linux, `⌘O` on macOS), or `None` for a
    /// menu-only command.
    pub fn shortcut_label(self, platform: Platform) -> Option<String> {
        self.binding(platform).map(|b| render_binding(&b, platform))
    }

    /// Whether this command is reachable only from a menu or the status
    /// bar, with no default chord.
    pub fn is_menu_only(self) -> bool {
        matches!(
            self,
            Command::CycleLineEnding
                | Command::ToggleLineNumbers
                | Command::ToggleKeymap
                | Command::CycleFont
                | Command::Quit
        )
    }

    /// The platform this build runs on, for a menu bar's own shortcut
    /// hints — built from table data before any [`Backend`][quadraui::Backend]
    /// is in scope to ask. Mirrors the `cfg!(target_os)` check
    /// `quadraui`'s own menu-paint path keys its built-in accelerator
    /// hints off internally (private to that crate, so duplicated here
    /// rather than reused).
    pub fn host_platform() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Macos
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    /// The command a key press triggers ahead of the focused editor, or
    /// `None` to leave the key to the editor. Undo, redo, the clipboard
    /// and select-all are never returned: their chords belong to the
    /// editor's own keymap, which differs between VS Code and Vim mode.
    /// Every other chord here wins over the editor in either keymap.
    pub fn from_key(key: &Key, modifiers: Modifiers) -> Option<Command> {
        if let Some(delta) = quadraui::Workspace::cycle_delta(key, modifiers) {
            return Some(if delta < 0 {
                Command::PrevTab
            } else {
                Command::NextTab
            });
        }
        let ctrl = (modifiers.ctrl || modifiers.cmd) && !modifiers.alt;
        let alt_only = modifiers.alt && !modifiers.ctrl && !modifiers.cmd;
        match key {
            Key::Named(NamedKey::F(3)) if modifiers.shift => Some(Command::FindPrevious),
            Key::Named(NamedKey::F(3)) => Some(Command::FindNext),
            Key::Named(NamedKey::F(5)) if modifiers == Modifiers::default() => {
                Some(Command::InsertDateTime)
            }
            Key::Char(c) if alt_only && c.eq_ignore_ascii_case(&'z') => {
                Some(Command::ToggleWordWrap)
            }
            Key::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'n' => Some(Command::New),
                'o' => Some(Command::Open),
                's' if modifiers.shift => Some(Command::SaveAs),
                's' => Some(Command::Save),
                'w' => Some(Command::CloseTab),
                'f' => Some(Command::Find),
                'h' => Some(Command::Replace),
                'g' => Some(Command::GoToLine),
                '=' | '+' => Some(Command::ZoomIn),
                '-' | '_' => Some(Command::ZoomOut),
                '0' => Some(Command::ZoomReset),
                '\\' => Some(Command::SplitRight),
                _ => None,
            },
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLATFORMS: [Platform; 4] = [
        Platform::Linux,
        Platform::Windows,
        Platform::Macos,
        Platform::Tui,
    ];

    #[test]
    fn every_command_has_a_binding_label_or_is_menu_only() {
        for &cmd in Command::ALL {
            for platform in PLATFORMS {
                let label = cmd.shortcut_label(platform);
                if cmd.is_menu_only() {
                    assert_eq!(label, None, "{cmd:?} is menu-only but has a label");
                } else {
                    let label = label.unwrap_or_default();
                    assert!(
                        !label.is_empty(),
                        "{cmd:?} has neither a binding label nor a menu-only mark on {platform:?}"
                    );
                }
            }
            assert!(!cmd.label().is_empty(), "{cmd:?} has no display label");
        }
    }

    #[test]
    fn all_lists_each_command_once() {
        let mut seen = std::collections::HashSet::new();
        for &cmd in Command::ALL {
            assert!(seen.insert(cmd), "{cmd:?} listed twice");
        }
        assert_eq!(seen.len(), Command::ALL.len());
    }

    #[test]
    fn labels_use_ctrl_off_macos_and_cmd_glyphs_on_it() {
        assert_eq!(
            Command::Open.shortcut_label(Platform::Windows).as_deref(),
            Some("Ctrl+O")
        );
        assert_eq!(
            Command::Open.shortcut_label(Platform::Linux).as_deref(),
            Some("Ctrl+O")
        );
        assert_eq!(
            Command::Open.shortcut_label(Platform::Macos).as_deref(),
            Some("⌘O")
        );
        assert_eq!(
            Command::SaveAs.shortcut_label(Platform::Linux).as_deref(),
            Some("Ctrl+Shift+S")
        );
        assert_eq!(
            Command::SaveAs.shortcut_label(Platform::Macos).as_deref(),
            Some("⇧⌘S")
        );
        assert_eq!(
            Command::InsertDateTime
                .shortcut_label(Platform::Linux)
                .as_deref(),
            Some("F5")
        );
        assert_eq!(
            Command::ToggleWordWrap
                .shortcut_label(Platform::Windows)
                .as_deref(),
            Some("Alt+Z")
        );
    }

    /// The key [`Command::binding`] describes, as a backend would report
    /// a press of it.
    fn press_for(binding: &KeyBinding) -> (Key, Modifiers) {
        let parsed = quadraui::parse_key_binding(match binding {
            KeyBinding::Literal(s) => s,
            other => panic!("unexpected universal binding {other:?}"),
        })
        .expect("binding parses");
        let key = match parsed.key.as_str() {
            "Tab" => Key::Named(NamedKey::Tab),
            name if name.starts_with('F') && name.len() > 1 => {
                Key::Named(NamedKey::F(name[1..].parse().expect("F-key number")))
            }
            name => Key::Char(name.chars().next().expect("non-empty key")),
        };
        (key, parsed.modifiers)
    }

    #[test]
    fn every_dispatched_binding_maps_back_to_its_own_command() {
        let editor_owned = [
            Command::Undo,
            Command::Redo,
            Command::Cut,
            Command::Copy,
            Command::Paste,
            Command::SelectAll,
            // Arrives as `UiEvent::Accelerator`, never a raw key press.
            Command::ToggleMarkdownPreview,
        ];
        for &cmd in Command::ALL {
            if cmd.is_menu_only() || editor_owned.contains(&cmd) {
                continue;
            }
            for platform in [Platform::Linux, Platform::Macos] {
                let binding = cmd.binding(platform).expect("bound");
                let (key, modifiers) = press_for(&binding);
                assert_eq!(
                    Command::from_key(&key, modifiers),
                    Some(cmd),
                    "{binding:?} on {platform:?}"
                );
            }
        }
    }

    #[test]
    fn editor_owned_chords_are_left_to_the_editor() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        for c in ['z', 'y', 'x', 'c', 'v', 'a'] {
            assert_eq!(Command::from_key(&Key::Char(c), ctrl), None, "Ctrl+{c}");
        }
        assert_eq!(
            Command::from_key(&Key::Char('o'), Modifiers::default()),
            None
        );
    }

    #[test]
    fn plus_and_underscore_zoom_like_equals_and_minus() {
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            Command::from_key(&Key::Char('+'), ctrl_shift),
            Some(Command::ZoomIn)
        );
        assert_eq!(
            Command::from_key(&Key::Char('_'), ctrl_shift),
            Some(Command::ZoomOut)
        );
    }
}

//! The user's settings: a small `settings.json` in the same data
//! directory [`crate::persistence::Store`] writes to.
//!
//! The file holds the keymap (`"vscode"` or `"vim"`), word wrap, zoom and
//! font. Any field left out takes its default, so a file naming only
//! `{"keymap": "vim"}` is valid. A file that isn't valid JSON, or names a
//! value no field accepts (`"keymap": "emacs"`), is malformed: the caller
//! falls back to defaults and tells the user, and never overwrites it on
//! its own.
//!
//! No `quadraui` types reach this module, so it stays testable with no
//! display, like [`crate::persistence`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The settings file's name inside the data directory.
pub(crate) const SETTINGS_FILE: &str = "settings.json";

/// Bumped whenever [`Settings`]' shape changes in a way an older reader
/// can't take. A file with a different version is treated as malformed.
const FORMAT_VERSION: u32 = 1;

/// Which keymap drives every editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeymapSetting {
    /// VS Code-style keys: the default.
    #[default]
    Vscode,
    /// Vim keys, with Normal/Insert/Visual modes.
    Vim,
}

impl KeymapSetting {
    /// The other keymap, for the status bar's click-to-toggle.
    pub fn toggled(self) -> Self {
        match self {
            Self::Vscode => Self::Vim,
            Self::Vim => Self::Vscode,
        }
    }
}

/// Everything `settings.json` holds. Unknown keys are ignored and missing
/// keys take their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The file's format version — see [`FORMAT_VERSION`].
    pub format_version: u32,
    /// Which keymap drives every editor.
    pub keymap: KeymapSetting,
    /// Whether long lines wrap at the window edge.
    pub word_wrap: bool,
    /// Whether every editor shows line numbers.
    pub line_numbers: bool,
    /// Text zoom, in percent of the default size.
    pub zoom: u32,
    /// The editor font's family name; `None` uses the backend's default
    /// monospace font.
    pub font: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            keymap: KeymapSetting::default(),
            word_wrap: false,
            line_numbers: true,
            zoom: 100,
            font: None,
        }
    }
}

/// What reading `settings.json` found.
#[derive(Debug, PartialEq)]
pub(crate) enum LoadOutcome {
    /// The file parsed.
    Loaded(Settings),
    /// There is no file yet.
    Missing,
    /// The file exists but couldn't be read or parsed; the string says
    /// why, for the notice the caller shows.
    Malformed(String),
}

/// The path of `settings.json` under `data_dir`.
pub(crate) fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE)
}

/// Reads `settings.json` under `data_dir`.
pub(crate) fn load(data_dir: &Path) -> LoadOutcome {
    let path = settings_path(data_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return LoadOutcome::Missing,
        Err(err) => return LoadOutcome::Malformed(err.to_string()),
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(settings) if settings.format_version != FORMAT_VERSION => LoadOutcome::Malformed(
            format!("unsupported format_version {}", settings.format_version),
        ),
        Ok(settings) => LoadOutcome::Loaded(settings),
        Err(err) => LoadOutcome::Malformed(err.to_string()),
    }
}

/// Writes `settings` to `settings.json` under `data_dir`, atomically,
/// creating `data_dir` first if it doesn't exist yet.
pub(crate) fn save(data_dir: &Path, settings: &Settings) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let mut json = serde_json::to_vec_pretty(settings).map_err(io::Error::other)?;
    json.push(b'\n');
    crate::persistence::save_file(&settings_path(data_dir), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), LoadOutcome::Missing);
    }

    #[test]
    fn save_then_load_round_trips_every_field() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            keymap: KeymapSetting::Vim,
            word_wrap: true,
            line_numbers: false,
            zoom: 150,
            font: Some("Fira Code".to_string()),
            ..Settings::default()
        };
        save(dir.path(), &settings).unwrap();
        assert_eq!(load(dir.path()), LoadOutcome::Loaded(settings));
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(settings_path(dir.path()), r#"{"keymap": "vim"}"#).unwrap();
        assert_eq!(
            load(dir.path()),
            LoadOutcome::Loaded(Settings {
                keymap: KeymapSetting::Vim,
                ..Settings::default()
            })
        );
    }

    #[test]
    fn invalid_json_is_malformed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(settings_path(dir.path()), "{ not json").unwrap();
        assert!(matches!(load(dir.path()), LoadOutcome::Malformed(_)));
    }

    #[test]
    fn an_unknown_keymap_is_malformed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(settings_path(dir.path()), r#"{"keymap": "emacs"}"#).unwrap();
        assert!(matches!(load(dir.path()), LoadOutcome::Malformed(_)));
    }

    #[test]
    fn a_newer_format_version_is_malformed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(settings_path(dir.path()), r#"{"format_version": 99}"#).unwrap();
        assert!(matches!(load(dir.path()), LoadOutcome::Malformed(_)));
    }

    #[test]
    fn save_creates_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("not-yet");
        save(&nested, &Settings::default()).unwrap();
        assert_eq!(load(&nested), LoadOutcome::Loaded(Settings::default()));
    }
}

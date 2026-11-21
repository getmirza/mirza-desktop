//! The user's settings, kept as a small JSON file in the app's config directory.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_SHORTCUT: &str = "Ctrl+Alt+Space";
pub const SETTINGS_FILE: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The global shortcut that starts and stops a dictation.
    pub shortcut: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_SHORTCUT.to_string(),
        }
    }
}

impl Settings {
    /// A missing or damaged file gives the defaults.
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(SETTINGS_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str::<Settings>(&raw).ok())
            .map(|mut settings| {
                if settings.shortcut.trim().is_empty() {
                    settings.shortcut = DEFAULT_SHORTCUT.to_string();
                }
                settings
            })
            .unwrap_or_default()
    }

    /// Writes to a temporary file first, so a crash midway keeps the old settings.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let temporary = dir.join(format!("{SETTINGS_FILE}.tmp"));
        fs::write(&temporary, raw).map_err(|e| e.to_string())?;
        fs::rename(&temporary, dir.join(SETTINGS_FILE)).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_shortcut_is_ctrl_alt_space() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).shortcut, "Ctrl+Alt+Space");
    }

    #[test]
    fn a_changed_shortcut_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            shortcut: "Ctrl+Shift+D".into(),
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
    }

    #[test]
    fn a_damaged_or_empty_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SETTINGS_FILE), "{not json").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        fs::write(dir.path().join(SETTINGS_FILE), r#"{"shortcut":"  "}"#).unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        // A file from a newer version with fields this one does not know.
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"shortcut":"F9","offline":true}"#,
        )
        .unwrap();
        assert_eq!(Settings::load(dir.path()).shortcut, "F9");
    }
}

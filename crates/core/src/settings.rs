//! The user's settings, kept as a small JSON file in the app's config directory.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_SHORTCUT: &str = "Ctrl+Alt+Space";
pub const SETTINGS_FILE: &str = "settings.json";

/// The language the user speaks: the hint the live recogniser gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum SpokenLanguage {
    #[default]
    PersianAndEnglish,
    Persian,
    English,
}

impl SpokenLanguage {
    pub const ALL: [Self; 3] = [Self::PersianAndEnglish, Self::Persian, Self::English];

    /// The name in the settings file and in the log.
    pub fn code(self) -> &'static str {
        match self {
            Self::PersianAndEnglish => "fa_en",
            Self::Persian => "fa",
            Self::English => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|language| language.code() == code)
    }

    pub fn title_fa(self) -> &'static str {
        match self {
            Self::PersianAndEnglish => "فارسی و انگلیسی",
            Self::Persian => "فقط فارسی",
            Self::English => "فقط انگلیسی",
        }
    }

    /// `language_hints` of the live socket's config.
    pub fn hints(self) -> &'static [&'static str] {
        match self {
            Self::PersianAndEnglish => &["fa", "en"],
            Self::Persian => &["fa"],
            Self::English => &["en"],
        }
    }
}

/// A value this version does not know (a file of a newer one) is the default.
impl From<String> for SpokenLanguage {
    fn from(code: String) -> Self {
        Self::from_code(&code).unwrap_or_default()
    }
}

impl From<SpokenLanguage> for String {
    fn from(language: SpokenLanguage) -> Self {
        language.code().to_string()
    }
}

/// «مرتب‌سازی متن»: whether the service puts the spelling and the sentences of a dictation
/// right before it is inserted, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum CleanupMode {
    Off,
    #[default]
    Speed,
    Accuracy,
}

impl CleanupMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Speed, Self::Accuracy];

    /// The name in the settings file and in the log; for the other two also the `mode`
    /// of the cleanup request.
    pub fn code(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Speed => "speed",
            Self::Accuracy => "accuracy",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.code() == code)
    }

    pub fn title_fa(self) -> &'static str {
        match self {
            Self::Off => "خاموش",
            Self::Speed => "سریع",
            Self::Accuracy => "دقیق",
        }
    }
}

impl From<String> for CleanupMode {
    fn from(code: String) -> Self {
        Self::from_code(&code).unwrap_or_default()
    }
}

impl From<CleanupMode> for String {
    fn from(mode: CleanupMode) -> Self {
        mode.code().to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The global shortcut that starts and stops a dictation.
    pub shortcut: String,
    pub language: SpokenLanguage,
    pub cleanup: CleanupMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_SHORTCUT.to_string(),
            language: SpokenLanguage::default(),
            cleanup: CleanupMode::default(),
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

    /// Changes one thing in the saved settings and keeps the rest.
    pub fn update(dir: &Path, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut settings = Self::load(dir);
        change(&mut settings);
        settings.save(dir)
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
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
    }

    #[test]
    fn the_spoken_language_is_persian_and_english_until_changed() {
        let dir = tempfile::tempdir().unwrap();
        let language = Settings::load(dir.path()).language;
        assert_eq!(language, SpokenLanguage::PersianAndEnglish);
        assert_eq!(language.hints(), ["fa", "en"]);

        Settings::update(dir.path(), |settings| {
            settings.language = SpokenLanguage::Persian
        })
        .unwrap();
        assert_eq!(Settings::load(dir.path()).language.hints(), ["fa"]);
        assert_eq!(SpokenLanguage::English.hints(), ["en"]);
    }

    #[test]
    fn cleanup_is_fast_until_changed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).cleanup, CleanupMode::Speed);
        let codes: Vec<&str> = CleanupMode::ALL.iter().map(|mode| mode.code()).collect();
        assert_eq!(codes, ["off", "speed", "accuracy"]);

        Settings::update(dir.path(), |settings| settings.cleanup = CleanupMode::Off).unwrap();
        assert_eq!(Settings::load(dir.path()).cleanup, CleanupMode::Off);
        // A value this version does not know is the default.
        fs::write(dir.path().join(SETTINGS_FILE), r#"{"cleanup":"deep"}"#).unwrap();
        assert_eq!(Settings::load(dir.path()).cleanup, CleanupMode::Speed);
    }

    #[test]
    fn changing_one_setting_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        Settings::update(dir.path(), |settings| settings.shortcut = "F9".into()).unwrap();
        Settings::update(dir.path(), |settings| {
            settings.language = SpokenLanguage::English
        })
        .unwrap();
        let settings = Settings::load(dir.path());
        assert_eq!(settings.shortcut, "F9");
        assert_eq!(settings.language, SpokenLanguage::English);
        let raw = fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(raw.contains(r#""language": "en""#), "{raw}");
    }

    #[test]
    fn a_language_this_version_does_not_know_is_the_default_and_the_rest_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"shortcut":"F9","language":"tr"}"#,
        )
        .unwrap();
        let settings = Settings::load(dir.path());
        assert_eq!(settings.shortcut, "F9");
        assert_eq!(settings.language, SpokenLanguage::PersianAndEnglish);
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

//! The user's offline choices, kept in their own small JSON file in the app's config
//! directory (beside `settings.json`, so the two never overwrite each other).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::catalog::{self, ModelSpec};

pub const OFFLINE_FILE: &str = "offline.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfflinePrefs {
    /// «آفلاین» is chosen: dictate on this machine whenever a model is ready.
    pub prefer_offline: bool,
    /// The spoken language; `None` until the user picks one.
    pub language: Option<String>,
    /// The model in use per language.
    pub models: BTreeMap<String, String>,
}

impl OfflinePrefs {
    /// A missing or damaged file gives the defaults.
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(OFFLINE_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Writes to a temporary file first, so a crash midway keeps the old choices.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let temporary = dir.join(format!("{OFFLINE_FILE}.tmp"));
        fs::write(&temporary, raw).map_err(|e| e.to_string())?;
        fs::rename(&temporary, dir.join(OFFLINE_FILE)).map_err(|e| e.to_string())
    }

    pub fn language(&self) -> &'static str {
        catalog::pick_language(self.language.as_deref())
    }

    /// The model in use for `language`.
    pub fn model_for(&self, language: &str) -> &'static ModelSpec {
        catalog::resolve(language, self.models.get(language).map(String::as_str))
    }

    /// The model offline dictation uses now.
    pub fn current(&self) -> &'static ModelSpec {
        self.model_for(self.language())
    }

    pub fn set_model(&mut self, model: &ModelSpec) {
        self.models
            .insert(model.language.to_string(), model.id.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_user_dictates_online_and_would_get_the_light_persian_model() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = OfflinePrefs::load(dir.path());
        assert!(!prefs.prefer_offline);
        assert_eq!(prefs.language(), "fa");
        assert_eq!(prefs.current().id, "shenava-stream-32m");
    }

    #[test]
    fn the_choices_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = OfflinePrefs {
            prefer_offline: true,
            language: Some("en".into()),
            ..OfflinePrefs::default()
        };
        prefs.set_model(catalog::by_id("koochik").unwrap());
        prefs.set_model(catalog::by_id("en-conformer-medium").unwrap());
        prefs.save(dir.path()).unwrap();
        let loaded = OfflinePrefs::load(dir.path());
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.current().id, "en-conformer-medium");
        assert_eq!(loaded.model_for("fa").id, "koochik");
    }

    #[test]
    fn a_damaged_file_or_an_unknown_model_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(OFFLINE_FILE), "{not json").unwrap();
        assert_eq!(OfflinePrefs::load(dir.path()), OfflinePrefs::default());
        fs::write(
            dir.path().join(OFFLINE_FILE),
            r#"{"prefer_offline":true,"language":"xx","models":{"fa":"gone-model"},"later":1}"#,
        )
        .unwrap();
        let prefs = OfflinePrefs::load(dir.path());
        assert!(prefs.prefer_offline);
        assert_eq!(prefs.language(), "fa");
        assert_eq!(prefs.current().id, "shenava-stream-32m");
    }

    #[test]
    fn saving_does_not_touch_the_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join(crate::settings::SETTINGS_FILE);
        fs::write(settings, r#"{"shortcut":"F9"}"#).unwrap();
        OfflinePrefs::default().save(dir.path()).unwrap();
        assert_eq!(crate::settings::Settings::load(dir.path()).shortcut, "F9");
    }
}

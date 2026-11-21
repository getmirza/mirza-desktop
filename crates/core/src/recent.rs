//! «نوشته‌های اخیر»: the last dictations kept on this machine (the text only), and the
//! ones the account has on the server (`GET /dictation/history`).

use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::Value;

pub const RECENT_FILE: &str = "recent.json";
/// How many dictations are kept on this machine.
pub const RECENT_KEPT: usize = 10;
/// How many dictations of the account are asked for.
pub const HISTORY_ASKED: usize = 30;

/// The dictations kept on this machine, newest first. A missing or damaged file is "none".
pub fn load(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join(RECENT_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .map(|mut texts| {
            texts.truncate(RECENT_KEPT);
            texts
        })
        .unwrap_or_default()
}

/// Puts `text` in front of the kept dictations and drops the oldest past [`RECENT_KEPT`].
/// Returns the new list. The file is the user's own text: only they may read it.
pub fn add(dir: &Path, text: &str) -> Result<Vec<String>, String> {
    let text = text.trim();
    let mut texts = load(dir);
    if text.is_empty() {
        return Ok(texts);
    }
    texts.insert(0, text.to_string());
    texts.truncate(RECENT_KEPT);
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let raw = serde_json::to_string(&texts).map_err(|e| e.to_string())?;
    // A temporary file first, so a crash midway keeps the old list.
    let temporary = dir.join(format!("{RECENT_FILE}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&temporary)
        .and_then(|mut file| file.write_all(raw.as_bytes()))
        .map_err(|e| e.to_string())?;
    fs::rename(&temporary, dir.join(RECENT_FILE)).map_err(|e| e.to_string())?;
    Ok(texts)
}

/// «پاک کردن»: nothing of the kept dictations stays on the disk.
pub fn clear(dir: &Path) -> Result<(), String> {
    match fs::remove_file(dir.join(RECENT_FILE)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// One past dictation of the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub uid: String,
    /// The text as it was inserted (cleaned).
    pub text: String,
    pub raw_text: String,
    /// ISO time.
    pub created_at: String,
}

/// Reads the history answer: a bare array, or an object with the array under `items`,
/// `results` or `data`. Entries without a text are left out. `None` when it is neither.
pub fn parse_history(raw: &str) -> Option<Vec<HistoryItem>> {
    let json: Value = serde_json::from_str(raw).ok()?;
    let entries = match &json {
        Value::Array(entries) => entries.as_slice(),
        Value::Object(object) => ["items", "results", "data"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_array))
            .map(Vec::as_slice)
            .unwrap_or_default(),
        _ => return None,
    };
    let field = |entry: &Value, key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Some(
        entries
            .iter()
            .filter(|entry| entry.is_object())
            .map(|entry| HistoryItem {
                uid: field(entry, "uid"),
                text: field(entry, "text"),
                raw_text: field(entry, "raw_text"),
                created_at: field(entry, "created_at"),
            })
            .filter(|item| !item.text.trim().is_empty())
            .collect(),
    )
}

/// The account's dictations without the ones already shown from this machine.
pub fn not_shown_yet(history: &[HistoryItem], local: &[String]) -> Vec<HistoryItem> {
    history
        .iter()
        .filter(|item| !local.iter().any(|text| text.trim() == item.text.trim()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_ten_dictations_are_kept_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Vec::<String>::new());
        for n in 1..=12 {
            add(dir.path(), &format!("  نوشتهٔ {n}\n")).unwrap();
        }
        let kept = load(dir.path());
        assert_eq!(kept.len(), RECENT_KEPT);
        assert_eq!(kept[0], "نوشتهٔ 12");
        assert_eq!(kept[9], "نوشتهٔ 3");
        // Nothing said: nothing kept.
        assert_eq!(add(dir.path(), "   ").unwrap(), kept);
        assert_eq!(load(dir.path()), kept);
    }

    #[test]
    fn the_file_holds_the_text_only() {
        let dir = tempfile::tempdir().unwrap();
        add(dir.path(), "سلام دنیا").unwrap();
        add(dir.path(), "متن دوم").unwrap();
        let raw = fs::read_to_string(dir.path().join(RECENT_FILE)).unwrap();
        assert_eq!(raw, r#"["متن دوم","سلام دنیا"]"#);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_may_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        add(dir.path(), "سلام").unwrap();
        let mode = fs::metadata(dir.path().join(RECENT_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn clearing_leaves_nothing_on_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        add(dir.path(), "سلام دنیا").unwrap();
        clear(dir.path()).unwrap();
        assert!(!dir.path().join(RECENT_FILE).exists());
        assert_eq!(load(dir.path()), Vec::<String>::new());
        // Clearing twice is not an error.
        clear(dir.path()).unwrap();
    }

    #[test]
    fn a_damaged_file_is_an_empty_list_and_the_next_dictation_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(RECENT_FILE), "{not json").unwrap();
        assert_eq!(load(dir.path()), Vec::<String>::new());
        assert_eq!(add(dir.path(), "تازه").unwrap(), ["تازه"]);
    }

    fn item(uid: &str, text: &str) -> HistoryItem {
        HistoryItem {
            uid: uid.into(),
            text: text.into(),
            raw_text: String::new(),
            created_at: String::new(),
        }
    }

    #[test]
    fn history_is_read_from_a_bare_array_or_a_wrapped_one() {
        let entries = r#"[{"uid":"h1","text":"متن یک","raw_text":"متن یک خام","created_at":"2026-11-20T08:00:00Z","type":"dictation"},{"uid":"h2","text":"  "},"x",{"uid":"h3","text":"متن سه"}]"#;
        let expected = vec![
            HistoryItem {
                uid: "h1".into(),
                text: "متن یک".into(),
                raw_text: "متن یک خام".into(),
                created_at: "2026-11-20T08:00:00Z".into(),
            },
            item("h3", "متن سه"),
        ];
        assert_eq!(parse_history(entries), Some(expected.clone()));
        for key in ["items", "results", "data"] {
            let wrapped = format!(r#"{{"{key}":{entries},"total":3}}"#);
            assert_eq!(parse_history(&wrapped), Some(expected.clone()), "{key}");
        }
        assert_eq!(parse_history(r#"{"total":0}"#), Some(vec![]));
        assert_eq!(parse_history("[]"), Some(vec![]));
        assert_eq!(parse_history("<html>"), None);
        assert_eq!(parse_history("3"), None);
    }

    #[test]
    fn a_dictation_kept_on_this_machine_is_not_shown_twice() {
        let history = [item("h1", "متن یک "), item("h2", "متن دو")];
        let local = ["متن یک".to_string()];
        assert_eq!(not_shown_yet(&history, &local), [item("h2", "متن دو")]);
        assert_eq!(not_shown_yet(&history, &[]), history);
    }
}

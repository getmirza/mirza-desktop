//! The local event log: one JSON object per line, in a file on the user's machine.
//!
//! Every event of one dictation carries the same `session_id`, so support can follow a
//! dictation from the shortcut to the paste. The log never holds what the user said:
//! a field is a number, a flag, a fixed name, or a short technical detail of a failure
//! (an OS or network error). There is no way to pass dictated text or audio.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

pub const LOG_FILE: &str = "events.jsonl";
/// The file is renamed to `events.jsonl.1` at this size, so the log stays under twice this.
pub const MAX_LOG_BYTES: u64 = 1_000_000;
const MAX_DETAIL_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// A value of a log field.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    Int(i64),
    Bool(bool),
    /// A fixed name from the code (a state, an error code).
    Name(&'static str),
    /// A technical description of a failure from the OS or a library. Cut to 200
    /// characters. Never pass anything the user said or typed.
    Detail(String),
}

impl From<&Field> for Value {
    fn from(field: &Field) -> Self {
        match field {
            Field::Int(n) => Value::from(*n),
            Field::Bool(b) => Value::from(*b),
            Field::Name(name) => Value::from(*name),
            Field::Detail(detail) => {
                Value::from(detail.chars().take(MAX_DETAIL_CHARS).collect::<String>())
            }
        }
    }
}

struct Sink {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

pub struct EventLog {
    sink: Mutex<Option<Sink>>,
    max_bytes: u64,
}

impl EventLog {
    /// Logs to `dir/events.jsonl`. A directory that cannot be used gives a log that drops
    /// everything: logging never stops the app.
    pub fn open(dir: &Path) -> Self {
        Self::with_limit(dir, MAX_LOG_BYTES)
    }

    pub fn with_limit(dir: &Path, max_bytes: u64) -> Self {
        let sink = fs::create_dir_all(dir).ok().map(|()| {
            let path = dir.join(LOG_FILE);
            let written = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Sink {
                path,
                file: None,
                written,
            }
        });
        Self {
            sink: Mutex::new(sink),
            max_bytes,
        }
    }

    /// A log that drops everything.
    pub fn disabled() -> Self {
        Self {
            sink: Mutex::new(None),
            max_bytes: MAX_LOG_BYTES,
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.sink
            .lock()
            .ok()?
            .as_ref()
            .map(|sink| sink.path.clone())
    }

    pub fn info(
        &self,
        event: &'static str,
        session_id: Option<&str>,
        fields: &[(&'static str, Field)],
    ) {
        self.event(Level::Info, event, session_id, fields);
    }

    pub fn warn(
        &self,
        event: &'static str,
        session_id: Option<&str>,
        fields: &[(&'static str, Field)],
    ) {
        self.event(Level::Warn, event, session_id, fields);
    }

    pub fn error(
        &self,
        event: &'static str,
        session_id: Option<&str>,
        fields: &[(&'static str, Field)],
    ) {
        self.event(Level::Error, event, session_id, fields);
    }

    pub fn event(
        &self,
        level: Level,
        event: &'static str,
        session_id: Option<&str>,
        fields: &[(&'static str, Field)],
    ) {
        let line = render(SystemTime::now(), level, event, session_id, fields);
        let Ok(mut guard) = self.sink.lock() else {
            return;
        };
        let Some(sink) = guard.as_mut() else { return };
        if sink.written + line.len() as u64 > self.max_bytes && sink.written > 0 {
            sink.file = None;
            let _ = fs::rename(&sink.path, sink.path.with_extension("jsonl.1"));
            sink.written = 0;
        }
        if sink.file.is_none() {
            sink.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&sink.path)
                .ok();
        }
        if let Some(file) = sink.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                sink.written += line.len() as u64;
            }
        }
    }
}

fn render(
    at: SystemTime,
    level: Level,
    event: &str,
    session_id: Option<&str>,
    fields: &[(&'static str, Field)],
) -> String {
    let mut object = Map::new();
    object.insert("ts".into(), Value::from(rfc3339_utc(at)));
    object.insert("level".into(), Value::from(level.name()));
    object.insert("event".into(), Value::from(event));
    if let Some(id) = session_id {
        object.insert("session_id".into(), Value::from(id));
    }
    for (key, field) in fields {
        // The fixed keys above are never overwritten by a field.
        object.entry(*key).or_insert_with(|| Value::from(field));
    }
    let mut line = Value::Object(object).to_string();
    line.push('\n');
    line
}

/// `2026-11-16T09:30:05.123Z`.
pub fn rfc3339_utc(at: SystemTime) -> String {
    let since_epoch = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's algorithm), for dates from 1970 on.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        since_epoch.subsec_millis()
    )
}

/// Seconds since 1970, for token expiry checks.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn lines(path: &Path) -> Vec<Value> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn formats_time_as_utc() {
        let at =
            |secs, millis| UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_millis(millis);
        assert_eq!(rfc3339_utc(at(0, 0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            rfc3339_utc(at(1_700_000_000, 123)),
            "2023-11-14T22:13:20.123Z"
        );
        // A leap day and the last second of a year.
        assert_eq!(
            rfc3339_utc(at(1_709_164_800, 0)),
            "2024-02-29T00:00:00.000Z"
        );
        assert_eq!(
            rfc3339_utc(at(1_735_689_599, 999)),
            "2024-12-31T23:59:59.999Z"
        );
    }

    #[test]
    fn writes_one_json_object_per_event_with_the_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let log = EventLog::open(dir.path());
        log.info(
            "dictation_start",
            Some("s-1"),
            &[("sample_rate", Field::Int(48_000))],
        );
        log.error(
            "dictation_failed",
            Some("s-1"),
            &[
                ("failure", Field::Name("no_internet")),
                ("had_text", Field::Bool(false)),
            ],
        );
        log.info("app_start", None, &[]);

        let events = lines(&log.path().unwrap());
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["event"], "dictation_start");
        assert_eq!(events[0]["level"], "info");
        assert_eq!(events[0]["session_id"], "s-1");
        assert_eq!(events[0]["sample_rate"], 48_000);
        assert!(events[0]["ts"].as_str().unwrap().ends_with('Z'));
        assert_eq!(events[1]["level"], "error");
        assert_eq!(events[1]["failure"], "no_internet");
        assert_eq!(events[1]["had_text"], false);
        assert!(events[2].get("session_id").is_none());
    }

    #[test]
    fn a_field_cannot_replace_a_fixed_key_and_details_are_cut() {
        let dir = tempfile::tempdir().unwrap();
        let log = EventLog::open(dir.path());
        log.warn(
            "mic_error",
            Some("s-1"),
            &[
                ("event", Field::Name("fake")),
                ("detail", Field::Detail("x".repeat(500))),
            ],
        );
        let events = lines(&log.path().unwrap());
        assert_eq!(events[0]["event"], "mic_error");
        assert_eq!(events[0]["detail"].as_str().unwrap().len(), 200);
    }

    #[test]
    fn rotates_at_the_size_limit_and_keeps_one_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = EventLog::with_limit(dir.path(), 300);
        for _ in 0..20 {
            log.info("tick", Some("s-1"), &[("n", Field::Int(1))]);
        }
        let current = log.path().unwrap();
        let old = current.with_extension("jsonl.1");
        assert!(old.exists());
        assert!(fs::metadata(&current).unwrap().len() <= 300);
        assert!(fs::metadata(&old).unwrap().len() <= 300);
        // Both files still hold whole lines.
        assert!(!lines(&current).is_empty());
        assert!(!lines(&old).is_empty());
    }

    #[test]
    fn appends_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        EventLog::open(dir.path()).info("first", None, &[]);
        let log = EventLog::open(dir.path());
        log.info("second", None, &[]);
        assert_eq!(lines(&log.path().unwrap()).len(), 2);
    }

    #[test]
    fn a_directory_that_cannot_be_used_does_not_stop_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        fs::write(&file, "x").unwrap();
        let log = EventLog::open(&file.join("logs"));
        log.info("dropped", None, &[]);
        assert!(log.path().is_none());
        EventLog::disabled().info("dropped", None, &[]);
    }
}

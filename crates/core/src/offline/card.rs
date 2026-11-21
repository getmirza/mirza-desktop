//! What the window shows for offline dictation: online or offline, the spoken language,
//! and one row per level with its size, its state and what can be done with it.
//!
//! Words for users only, as on the Android keyboard (`OfflineCard.kt`): a level (light,
//! balanced, accurate), what it gives in everyday words and its size; never a model name.
//! Every sentence is made here, so the window only draws.

use std::collections::HashMap;

use serde::Serialize;

use super::catalog::{self, megabytes, ModelSpec};
use super::itn::persian_digits;
use super::prefs::OfflinePrefs;

/// What is on disk of one model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnDisk {
    pub ready: bool,
    /// Bytes here, finished or half-downloaded.
    pub bytes: u64,
}

/// The download in progress: one at a time for the whole app.
#[derive(Debug, Clone, PartialEq)]
pub struct Downloading {
    pub model_id: &'static str,
    /// 0..1, or `None` while the size is not known yet.
    pub fraction: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    /// On this machine and the one in use.
    Active,
    Downloaded,
    Downloading,
    /// A stopped download has kept a part.
    Partial,
    TooHeavy,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: &'static str,
    /// «سبک», «متعادل», «دقیق».
    pub label: &'static str,
    pub state: RowState,
    /// The state in words: «فعال», «دانلود شده», «٪۴۲», «نیمه‌کاره», «دانلود نشده».
    pub tag: String,
    /// What the level gives and its size: «دقیق‌تر، ۱۳۲ مگابایت».
    pub detail: String,
    /// 0..100 while it downloads and the size is known.
    pub percent: Option<u8>,
    /// Why the last download failed, until it is tried again.
    pub error: Option<String>,
    /// It is here and can be turned on.
    pub can_use: bool,
    pub can_download: bool,
    /// «دانلود» or «ادامهٔ دانلود».
    pub download_label: &'static str,
    pub can_stop: bool,
    pub can_delete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageChoice {
    pub code: &'static str,
    pub name: &'static str,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// «آفلاین» is chosen.
    pub prefer_offline: bool,
    /// The level in use for the spoken language is on this machine.
    pub ready: bool,
    pub languages: Vec<LanguageChoice>,
    pub rows: Vec<Row>,
    /// One line about how dictation runs now.
    pub status: String,
    /// The one thing the user should know now, or nothing.
    pub notice: Option<String>,
    pub can_delete_all: bool,
}

fn mb(bytes: u64) -> String {
    persian_digits(&megabytes(bytes).to_string())
}

fn row(
    model: &'static ModelSpec,
    active: bool,
    disk: OnDisk,
    fits: bool,
    downloading: Option<&Downloading>,
    error: Option<&String>,
) -> Row {
    let coming = downloading.filter(|d| d.model_id == model.id);
    let busy = downloading.is_some();
    let total = model.download_bytes();
    let kept = if disk.ready || coming.is_some() {
        0
    } else {
        megabytes(disk.bytes)
    };
    let fraction = coming.and_then(|d| d.fraction).map(|f| f.clamp(0.0, 1.0));
    let percent = fraction.map(|f| (f * 100.0) as u8);
    let (state, tag) = if disk.ready && active {
        (RowState::Active, "فعال".to_string())
    } else if disk.ready {
        (RowState::Downloaded, "دانلود شده".to_string())
    } else if coming.is_some() {
        let tag = match percent {
            Some(percent) => format!("٪{}", persian_digits(&percent.to_string())),
            None => "در حال دانلود".to_string(),
        };
        (RowState::Downloading, tag)
    } else if kept > 0 {
        (RowState::Partial, "نیمه‌کاره".to_string())
    } else if !fits {
        (RowState::TooHeavy, "برای این دستگاه سنگین است".to_string())
    } else {
        (RowState::Missing, "دانلود نشده".to_string())
    };
    let size = match (fraction, kept) {
        (Some(fraction), _) => format!(
            "{} از {} مگابایت",
            mb((total as f64 * f64::from(fraction)) as u64),
            mb(total)
        ),
        (None, kept) if kept > 0 => format!(
            "{} از {} مگابایت",
            persian_digits(&kept.to_string()),
            mb(total)
        ),
        _ => format!("{} مگابایت", mb(total)),
    };
    Row {
        id: model.id,
        label: model.label_fa,
        state,
        tag,
        detail: format!("{}، {size}", model.note_fa),
        percent,
        error: error.cloned(),
        can_use: disk.ready && !active,
        can_download: !disk.ready && coming.is_none() && fits && !busy,
        download_label: if kept > 0 {
            "ادامهٔ دانلود"
        } else {
            "دانلود"
        },
        can_stop: coming.is_some(),
        // The level in use goes only with «حذف همهٔ فایل‌های آفلاین».
        can_delete: (disk.ready && !active) || (kept > 0 && !busy),
    }
}

/// Builds the card. `on_disk` says what is here of a model; `total_ram_mb` is the
/// machine's memory (0 when unknown); `errors` holds the last failure per model id.
pub fn build(
    prefs: &OfflinePrefs,
    on_disk: impl Fn(&ModelSpec) -> OnDisk,
    total_ram_mb: u64,
    downloading: Option<&Downloading>,
    errors: &HashMap<&'static str, String>,
) -> Card {
    let language = prefs.language();
    let current = prefs.current();
    let ready = on_disk(current).ready;
    let offline = prefs.prefer_offline;
    let rows = if offline {
        catalog::for_language(language)
            .map(|model| {
                row(
                    model,
                    model.id == current.id,
                    on_disk(model),
                    catalog::fits(model, total_ram_mb),
                    downloading,
                    errors.get(model.id),
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let status = match (offline, ready) {
        (true, true) => {
            "دیکته روی همین دستگاه و بدون اینترنت انجام می‌شود. بدون ورود به حساب هم کار می‌کند."
        }
        (true, false) => "",
        (false, true) => {
            "دیکته با اینترنت انجام می‌شود و دقیق‌تر است. اگر اینترنت نباشد، خودکار روی همین دستگاه ادامه می‌دهد."
        }
        (false, false) => {
            "دیکته با اینترنت انجام می‌شود و دقیق‌تر است. برای دیکته بدون اینترنت «آفلاین» را بزنید."
        }
    };
    let notice = (offline && !ready).then(|| {
        "برای این زبان هنوز چیزی دانلود نشده. یکی از سطح‌های زیر را دانلود کنید؛ تا آن موقع دیکته با اینترنت انجام می‌شود."
            .to_string()
    });
    let anything_here = catalog::ALL.iter().any(|model| on_disk(model).bytes > 0);
    Card {
        prefer_offline: offline,
        ready,
        languages: catalog::LANGUAGES
            .iter()
            .map(|code| LanguageChoice {
                code,
                name: catalog::language_name(code),
                selected: *code == language,
            })
            .collect(),
        rows,
        status: status.to_string(),
        notice,
        can_delete_all: offline && anything_here && downloading.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::catalog::by_id;

    const RAM: u64 = 16_000;

    fn offline_prefs() -> OfflinePrefs {
        OfflinePrefs {
            prefer_offline: true,
            ..OfflinePrefs::default()
        }
    }

    fn here(ids: &'static [&'static str]) -> impl Fn(&ModelSpec) -> OnDisk {
        move |model| {
            if ids.contains(&model.id) {
                OnDisk {
                    ready: true,
                    bytes: model.download_bytes(),
                }
            } else {
                OnDisk::default()
            }
        }
    }

    fn card(prefs: &OfflinePrefs, ids: &'static [&'static str]) -> Card {
        build(prefs, here(ids), RAM, None, &HashMap::new())
    }

    #[test]
    fn online_shows_no_levels_and_says_how_to_dictate_without_internet() {
        let shown = card(&OfflinePrefs::default(), &[]);
        assert!(!shown.prefer_offline);
        assert!(shown.rows.is_empty());
        assert!(shown.status.contains("«آفلاین»"));
        assert_eq!(shown.notice, None);
        assert!(!shown.can_delete_all);
        // With a level on the machine, online says it carries on without internet.
        let shown = card(&OfflinePrefs::default(), &["shenava-stream-32m"]);
        assert!(shown.ready);
        assert!(shown.status.contains("اگر اینترنت نباشد"));
    }

    #[test]
    fn offline_with_nothing_downloaded_says_dictation_stays_online() {
        let shown = card(&offline_prefs(), &[]);
        assert!(shown.prefer_offline && !shown.ready);
        assert!(shown
            .notice
            .as_deref()
            .unwrap()
            .contains("دیکته با اینترنت انجام می‌شود"));
        assert_eq!(shown.status, "");
        let labels: Vec<_> = shown.rows.iter().map(|row| row.label).collect();
        assert_eq!(labels, ["سبک", "متعادل", "دقیق"]);
        for row in &shown.rows {
            assert_eq!(row.state, RowState::Missing);
            assert_eq!(row.tag, "دانلود نشده");
            assert!(row.can_download && !row.can_use && !row.can_delete && !row.can_stop);
            assert_eq!(row.download_label, "دانلود");
        }
        assert_eq!(shown.rows[0].detail, "سریع‌ترین و کم‌حجم‌ترین، ۴۳ مگابایت");
        assert_eq!(shown.rows[1].detail, "دقیق‌تر، ۱۳۲ مگابایت");
        assert_eq!(
            shown.rows[2].detail,
            "بیشترین دقت، برای دستگاه‌های قوی، ۱۷۵ مگابایت"
        );
        assert_eq!(
            shown
                .languages
                .iter()
                .map(|l| (l.name, l.selected))
                .collect::<Vec<_>>(),
            [("فارسی", true), ("English", false)]
        );
    }

    #[test]
    fn no_row_names_a_model() {
        for language in ["fa", "en"] {
            let prefs = OfflinePrefs {
                language: Some(language.into()),
                ..offline_prefs()
            };
            let mut value = serde_json::to_value(card(&prefs, &[])).unwrap();
            // The id is how the window names a row in a command; it is not shown.
            for row in value["rows"].as_array_mut().unwrap() {
                row["id"] = "".into();
            }
            let text = value.to_string().to_lowercase();
            for word in ["shenava", "koochik", "conformer", "شنوا", "کوچیک"] {
                assert!(!text.contains(word), "{word} in {text}");
            }
        }
    }

    #[test]
    fn the_level_in_use_is_active_and_another_downloaded_one_can_be_turned_on_or_deleted() {
        let mut prefs = offline_prefs();
        prefs.set_model(by_id("koochik").unwrap());
        let shown = card(&prefs, &["shenava-stream-32m", "koochik"]);
        assert!(shown.ready);
        assert!(shown.status.contains("بدون اینترنت"));
        assert_eq!(shown.notice, None);
        let (light, balanced, accurate) = (&shown.rows[0], &shown.rows[1], &shown.rows[2]);
        assert_eq!(
            (light.state, light.tag.as_str()),
            (RowState::Downloaded, "دانلود شده")
        );
        assert!(light.can_use && light.can_delete && !light.can_download);
        assert_eq!(
            (balanced.state, balanced.tag.as_str()),
            (RowState::Active, "فعال")
        );
        assert!(!balanced.can_use && !balanced.can_delete && !balanced.can_download);
        assert!(accurate.can_download);
        assert!(shown.can_delete_all);
    }

    #[test]
    fn a_download_shows_its_percent_and_blocks_the_other_downloads() {
        let coming = Downloading {
            model_id: "koochik",
            fraction: Some(0.425),
        };
        let shown = build(
            &offline_prefs(),
            here(&[]),
            RAM,
            Some(&coming),
            &HashMap::new(),
        );
        let (light, balanced) = (&shown.rows[0], &shown.rows[1]);
        assert_eq!(balanced.state, RowState::Downloading);
        assert_eq!(balanced.tag, "٪۴۲");
        assert_eq!(balanced.percent, Some(42));
        assert_eq!(balanced.detail, "دقیق‌تر، ۵۶ از ۱۳۲ مگابایت");
        assert!(balanced.can_stop && !balanced.can_download && !balanced.can_delete);
        // One at a time: the others wait.
        assert!(!light.can_download && !light.can_stop);
        assert!(!shown.can_delete_all);
        // Before the size is known.
        let coming = Downloading {
            model_id: "koochik",
            fraction: None,
        };
        let shown = build(
            &offline_prefs(),
            here(&[]),
            RAM,
            Some(&coming),
            &HashMap::new(),
        );
        assert_eq!(shown.rows[1].tag, "در حال دانلود");
        assert_eq!(shown.rows[1].percent, None);
    }

    #[test]
    fn a_stopped_download_is_half_done_and_can_go_on_or_be_deleted() {
        let on_disk = |model: &ModelSpec| OnDisk {
            ready: false,
            bytes: if model.id == "koochik" { 60_000_000 } else { 0 },
        };
        let mut errors = HashMap::new();
        errors.insert("koochik", "دانلود نشد.".to_string());
        let shown = build(&offline_prefs(), on_disk, RAM, None, &errors);
        let balanced = &shown.rows[1];
        assert_eq!(
            (balanced.state, balanced.tag.as_str()),
            (RowState::Partial, "نیمه‌کاره")
        );
        assert_eq!(balanced.detail, "دقیق‌تر، ۶۰ از ۱۳۲ مگابایت");
        assert_eq!(balanced.download_label, "ادامهٔ دانلود");
        assert!(balanced.can_download && balanced.can_delete);
        assert_eq!(balanced.error.as_deref(), Some("دانلود نشد."));
        assert_eq!(shown.rows[0].error, None);
        assert!(shown.can_delete_all);
    }

    #[test]
    fn a_level_too_heavy_for_the_memory_cannot_be_downloaded() {
        let shown = build(&offline_prefs(), here(&[]), 2_800, None, &HashMap::new());
        let accurate = &shown.rows[2];
        assert_eq!(accurate.state, RowState::TooHeavy);
        assert_eq!(accurate.tag, "برای این دستگاه سنگین است");
        assert!(!accurate.can_download);
        assert!(shown.rows[0].can_download && shown.rows[1].can_download);
        // Unknown memory offers everything.
        let shown = build(&offline_prefs(), here(&[]), 0, None, &HashMap::new());
        assert!(shown.rows.iter().all(|row| row.can_download));
    }

    #[test]
    fn english_shows_its_own_levels_and_its_own_readiness() {
        let prefs = OfflinePrefs {
            language: Some("en".into()),
            ..offline_prefs()
        };
        let shown = card(&prefs, &["shenava-stream-32m"]);
        assert!(!shown.ready);
        assert!(shown.notice.is_some());
        assert_eq!(shown.rows[0].id, "en-conformer-small");
        assert_eq!(shown.rows[0].detail, "سریع‌ترین و کم‌حجم‌ترین، ۴۶ مگابایت");
        assert!(shown.languages[1].selected);
        // Files of the other language are still offline files that can be deleted.
        assert!(shown.can_delete_all);
    }

    #[test]
    fn the_window_gets_camel_case_names() {
        let value = serde_json::to_value(card(&offline_prefs(), &[])).unwrap();
        assert_eq!(value["preferOffline"], true);
        assert_eq!(value["canDeleteAll"], false);
        assert_eq!(value["rows"][0]["canDownload"], true);
        assert_eq!(value["rows"][0]["downloadLabel"], "دانلود");
        assert_eq!(value["rows"][0]["state"], "missing");
    }
}

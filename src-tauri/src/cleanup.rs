//! «مرتب‌سازی متن»: after a dictation, the service puts the spelling and the sentences
//! right before the text is inserted. When it fails or is late, the text goes in as it
//! was said.

use std::time::Instant;

use mirza_desktop_core::api::{cleanup_failed_fa, Api, ApiError, CLEANUP_WAIT};
use mirza_desktop_core::log::Field;
use mirza_desktop_core::settings::CleanupMode;
use mirza_desktop_core::transcript::clean_transcript;
use tauri::AppHandle;

use crate::state::Shared;

async fn cleaned(
    shared: &Shared,
    text: &str,
    mode: CleanupMode,
    task_uid: Option<&str>,
) -> Result<String, ApiError> {
    let token = crate::cards::access_token(shared).await?;
    let api = Api {
        http: &shared.http,
        api_base: &shared.api_base,
        token: &token,
    };
    api.cleanup(text, mode.code(), task_uid, CLEANUP_WAIT).await
}

/// Replaces `text` with its cleaned form when the setting is on and the user is signed
/// in. On a failure the text stays as it is and the sentence for the user is returned.
/// The log gets the lengths and the time, never the text.
pub async fn run(
    app: &AppHandle,
    shared: &Shared,
    session_id: &str,
    text: &mut String,
    task_uid: Option<&str>,
) -> Option<String> {
    let mode = crate::cards::cleanup_mode(app);
    if mode == CleanupMode::Off || text.is_empty() || !shared.ui().signed_in {
        return None;
    }
    let started = Instant::now();
    let result = cleaned(shared, text, mode, task_uid).await;
    let mut fields = vec![
        ("mode", Field::Name(mode.code())),
        ("ok", Field::Bool(result.is_ok())),
        ("ms", Field::Int(started.elapsed().as_millis() as i64)),
        ("raw_chars", Field::Int(text.chars().count() as i64)),
    ];
    match result {
        Ok(clean) => {
            // The service may leave a mark of the recogniser in; never an empty text.
            let clean = Some(clean_transcript(&clean))
                .filter(|clean| !clean.is_empty())
                .unwrap_or(clean);
            fields.push(("clean_chars", Field::Int(clean.chars().count() as i64)));
            shared
                .log
                .info("dictation_cleanup", Some(session_id), &fields);
            *text = clean;
            None
        }
        Err(error) => {
            fields.push(("failure", Field::Name(error.failure.code())));
            fields.push(("detail", Field::Detail(error.detail.clone())));
            shared
                .log
                .warn("dictation_cleanup", Some(session_id), &fields);
            Some(cleanup_failed_fa(&error))
        }
    }
}

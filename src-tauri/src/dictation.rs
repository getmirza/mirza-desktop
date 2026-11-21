//! One dictation: the shortcut turns the microphone on, the audio goes to the live
//! socket or to the speech model on this machine, the shortcut again stops it, and the
//! text is put into the focused app.
//!
//! Every log event of one dictation carries its session id. The same id goes to the
//! server as `attempt_id`, so a dictation can be followed on both sides.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mirza_desktop_core::api::{Api, BatchTiming};
use mirza_desktop_core::auth::{TokenError, TokenStore};
use mirza_desktop_core::dictation::{
    run_dictation, DictationEvent, DictationOutcome, NextLink, RECONNECT_DELAY,
};
use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::insert::InsertOutcome;
use mirza_desktop_core::log::Field;
use mirza_desktop_core::offline::choice::Engine;
use mirza_desktop_core::session::{LinkEvent, SessionEvent, SessionParams};
use tauri::AppHandle;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use uuid::Uuid;

use crate::insert;
use crate::mic::Mic;
use crate::state::{notify, publish, shared, show_window, Active, Notice, Phase, Shared};

/// A microphone left on by mistake is turned off after this long, so it cannot run up a bill.
const MAX_DICTATION: Duration = Duration::from_secs(10 * 60);

/// Starts a dictation, or stops the running one. `source` is `shortcut`, `tray`,
/// `window` or `command_line`, for the log.
pub fn toggle(app: &AppHandle, source: &'static str) {
    let app = app.clone();
    // Off the caller's thread: opening the microphone can take a moment.
    tauri::async_runtime::spawn_blocking(move || {
        let shared = shared(&app);
        // One toggle at a time: a second press waits for the first, so two quick presses
        // are a start and then a stop.
        let _in_order = shared
            .toggle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let running = shared
            .dictation()
            .as_ref()
            .map(|active| active.mic.is_some());
        match running {
            None => start(&app, &shared, source),
            Some(true) => stop(&app, &shared, source),
            // Already stopping: the text is on its way.
            Some(false) => {}
        }
    });
}

fn start(app: &AppHandle, shared: &Arc<Shared>, source: &'static str) {
    let session_id = Uuid::new_v4().to_string();
    let id = Some(session_id.as_str());
    // Without a sign-in a dictation can still run on this machine (offline).
    if !shared.ui().signed_in && !crate::offline::can_dictate(app) {
        shared.log.warn(
            "dictation_refused",
            id,
            &[("reason", Field::Name("signed_out"))],
        );
        notify(app, Notice::error(Failure::SignedOut.dictation_message()));
        show_window(app);
        return;
    }

    let (audio, audio_rx) = unbounded_channel();
    let mic = {
        let mut slot = shared.dictation();
        if slot.is_some() {
            return;
        }
        let on_error = {
            let (app, shared, session_id) = (app.clone(), shared.clone(), session_id.clone());
            move |detail: String| {
                shared.log.error(
                    "mic_error",
                    Some(&session_id),
                    &[("detail", Field::Detail(detail))],
                );
                // The capture has stopped by itself; finish with what was heard.
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let shared = crate::state::shared(&app);
                    stop(&app, &shared, "mic_error");
                });
            }
        };
        match Mic::start(audio, on_error) {
            Ok(mic) => {
                let fields = [
                    ("source", Field::Name(source)),
                    ("mic_rate", Field::Int(i64::from(mic.device_rate))),
                    ("mic_channels", Field::Int(i64::from(mic.device_channels))),
                    (
                        "insert",
                        Field::Name(insert::copy_only_reason().unwrap_or("paste")),
                    ),
                ];
                *slot = Some(Active {
                    session_id: session_id.clone(),
                    mic: Some(mic),
                });
                Ok(fields)
            }
            Err(detail) => Err(detail),
        }
    };
    let fields = match mic {
        Ok(fields) => fields,
        Err(detail) => {
            shared.log.error(
                "dictation_failed",
                id,
                &[
                    ("failure", Field::Name(Failure::NoMicrophone.code())),
                    ("detail", Field::Detail(detail)),
                ],
            );
            notify(
                app,
                Notice::error(Failure::NoMicrophone.dictation_message()),
            );
            return;
        }
    };
    shared.log.info("dictation_start", id, &fields);
    {
        let mut ui = shared.ui();
        ui.phase = Phase::Recording;
        ui.live_text.clear();
        ui.notice = None;
    }
    publish(app);

    let task = (app.clone(), shared.clone(), session_id.clone());
    tauri::async_runtime::spawn(async move {
        let (app, shared, session_id) = task;
        let mut outcome = transcribe(&app, &shared, &session_id, audio_rx).await;
        let cleanup_failed = if outcome.may_clean_up() {
            let task_uid = outcome.task_uid.clone();
            let text = &mut outcome.text;
            crate::cleanup::run(&app, &shared, &session_id, text, task_uid.as_deref()).await
        } else {
            None
        };
        let _ = tauri::async_runtime::spawn_blocking(move || {
            finish(&app, &shared, &session_id, outcome, cleanup_failed)
        })
        .await;
    });

    let limit = (app.clone(), shared.clone(), session_id);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(MAX_DICTATION).await;
        let (app, shared, session_id) = limit;
        let still_recording = shared
            .dictation()
            .as_ref()
            .is_some_and(|active| active.session_id == session_id && active.mic.is_some());
        if still_recording {
            let _ = tauri::async_runtime::spawn_blocking(move || stop(&app, &shared, "time_limit"))
                .await;
        }
    });
}

/// Turns the microphone off. The audio channel closes with it, which makes the session
/// send "end" and wait for the last words.
fn stop(app: &AppHandle, shared: &Arc<Shared>, source: &'static str) {
    let stopped = {
        let mut slot = shared.dictation();
        let stopped = slot.as_mut().and_then(|active| {
            active
                .mic
                .take()
                .map(|mic| (mic, active.session_id.clone()))
        });
        if stopped.is_some() {
            // Under the same lock as the take: `finish` sets "idle" only after it has taken
            // the dictation out, so this can never overwrite it.
            shared.ui().phase = Phase::Finishing;
        }
        stopped
    };
    let Some((mic, session_id)) = stopped else {
        return;
    };
    publish(app);
    // Outside the lock: stopping waits for the audio thread.
    drop(mic);
    shared.log.info(
        "dictation_stop",
        Some(&session_id),
        &[("source", Field::Name(source))],
    );
}

/// Runs the dictation to its end. On this machine when the offline engine is the one to
/// use. Else the live link with a valid token, a new link when it breaks while the user
/// speaks, and the whole recording as one file when no link holds.
async fn transcribe(
    app: &AppHandle,
    shared: &Arc<Shared>,
    session_id: &str,
    audio: UnboundedReceiver<Vec<u8>>,
) -> DictationOutcome {
    let started = Instant::now();
    let next_link = || async {
        // Picked again for every new link: with the network gone and a model on this
        // machine, the dictation goes on here.
        if crate::offline::choose(app, shared, session_id).await == Engine::Offline {
            return Ok(NextLink::Offline);
        }
        let token = crate::cards::access_token(shared)
            .await
            .map_err(|error| match error {
                TokenError::SignedOut => (Failure::SignedOut, "token renewal refused".to_string()),
                TokenError::Transient { failure, detail } => (failure, detail),
            })?;
        Ok(NextLink::Online(SessionParams::dictation_in(
            &shared.api_base,
            &token,
            session_id,
            crate::cards::language_hints(app),
        )))
    };
    let offline = |audio| crate::offline::transcribe(app, shared, session_id, audio);
    let whole_audio = |pcm: Vec<u8>| async move {
        let token = crate::cards::access_token(shared).await?;
        let api = Api {
            http: &shared.http,
            api_base: &shared.api_base,
            token: &token,
        };
        api.transcribe_whole_audio(&pcm, session_id, BatchTiming::default())
            .await
    };
    // The user is told once that the live link is gone.
    let mut told = false;
    let on_event = |event| match event {
        DictationEvent::Link(LinkEvent::Session(SessionEvent::Opened)) => shared.log.info(
            "dictation_socket_open",
            Some(session_id),
            &[(
                "connect_ms",
                Field::Int(started.elapsed().as_millis() as i64),
            )],
        ),
        DictationEvent::Link(LinkEvent::Session(SessionEvent::Live(text))) => {
            shared.ui().live_text = text;
            publish(app);
        }
        // Where this dictation is paid from, when that is news to the user.
        DictationEvent::Link(LinkEvent::Paid(paid)) => {
            if let Some(text) = crate::cards::paid_from_notice(app, &paid) {
                notify(app, Notice::info(text));
            }
        }
        DictationEvent::Reconnecting(attempt) => {
            shared.log.warn(
                "dictation_reconnect",
                Some(session_id),
                &[("try", Field::Int(i64::from(attempt)))],
            );
            // The new link hears the recording from its start: its text starts over.
            shared.ui().live_text.clear();
            publish(app);
        }
        DictationEvent::RecordingWithoutLink => {
            shared
                .log
                .warn("dictation_without_link", Some(session_id), &[]);
            told = true;
            notify(
                app,
                Notice::info(
                    "ارتباط قطع شد؛ ضبط ادامه دارد. وقتی دیکته را تمام کنید، همهٔ صدا یک‌جا فرستاده می‌شود.",
                ),
            );
        }
        DictationEvent::SendingWholeAudio => {
            shared
                .log
                .info("dictation_whole_audio", Some(session_id), &[]);
            if !told {
                notify(
                    app,
                    Notice::info(
                        "ارتباط کند بود؛ همهٔ صدا یک‌جا فرستاده می‌شود و متن کمی دیرتر می‌رسد.",
                    ),
                );
            }
        }
    };
    run_dictation(
        next_link,
        offline,
        audio,
        whole_audio,
        RECONNECT_DELAY,
        on_event,
    )
    .await
}

/// Inserts the text and tells the user what happened. Runs on a blocking thread.
/// `cleanup_failed` is the sentence about a cleanup that did not work (the text is raw).
fn finish(
    app: &AppHandle,
    shared: &Arc<Shared>,
    session_id: &str,
    outcome: DictationOutcome,
    cleanup_failed: Option<String>,
) {
    let id = Some(session_id);
    // A session that ended by itself (an error, a refusal) leaves the microphone on: turn it off.
    let active = {
        let mut slot = shared.dictation();
        if slot
            .as_ref()
            .is_some_and(|active| active.session_id == session_id)
        {
            slot.take()
        } else {
            None
        }
    };
    drop(active);

    let fields = outcome.log_fields();
    match outcome.failure {
        Some(_) => shared.log.error("dictation_end", id, &fields),
        None => shared.log.info("dictation_end", id, &fields),
    }

    let used_service = outcome.used_service();
    let failure = outcome.failure;
    if failure == Some(Failure::SignedOut) {
        let _ = shared.tokens.clear();
        let mut ui = shared.ui();
        ui.signed_in = false;
        ui.account = None;
        drop(ui);
        crate::cards::signed_out(app);
    }

    // What the user is told: about the dictation, a cleanup that failed, and the insert.
    let mut said: Vec<String> = outcome.notice().into_iter().chain(cleanup_failed).collect();
    let mut is_error = !said.is_empty();
    if !outcome.text.is_empty() {
        match insert::insert(app, &outcome.text) {
            Ok(InsertOutcome::Pasted { clipboard_restored }) => shared.log.info(
                "dictation_inserted",
                id,
                &[
                    ("how", Field::Name("paste")),
                    ("clipboard_restored", Field::Bool(clipboard_restored)),
                ],
            ),
            Ok(InsertOutcome::Copied { paste_failed }) => {
                shared.log.info(
                    "dictation_inserted",
                    id,
                    &[
                        ("how", Field::Name("copy")),
                        ("paste_failed", Field::Bool(paste_failed)),
                    ],
                );
                said.push(insert::copy_notice().to_string());
            }
            Err(error) => {
                shared.log.error(
                    "dictation_insert_failed",
                    id,
                    &[("detail", Field::Detail(error.0))],
                );
                is_error = true;
                said.push(
                    "متن آماده است ولی در حافظهٔ موقت جا نگرفت؛ آن را از پنجرهٔ برنامه بردارید."
                        .to_string(),
                );
            }
        }
        crate::cards::remember(app, &outcome.text);
    }
    let notice = (!said.is_empty()).then(|| {
        let text = said.join(" ");
        if is_error {
            Notice::error(text)
        } else {
            Notice::info(text)
        }
    });

    {
        let mut ui = shared.ui();
        ui.phase = Phase::Idle;
        ui.live_text = outcome.text;
    }
    match notice {
        Some(notice) => {
            let must_act = failure.is_some_and(|failure| failure.needs_user_action());
            notify(app, notice);
            if must_act {
                show_window(app);
            }
        }
        None => publish(app),
    }
    // The dictation used up some of the subscription. One on this machine did not, and
    // asks the service for nothing.
    if used_service {
        crate::cards::refresh_soon(app);
    }
}

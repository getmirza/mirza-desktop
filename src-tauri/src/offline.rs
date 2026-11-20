//! Offline dictation in the app: the user's choices, the one model download at a time,
//! the loaded speech model, and the choice between the online and the offline engine
//! for each dictation. The rules are in `mirza_desktop_core::offline`; the engine is in
//! `mirza_desktop_engine`.
//!
//! The window gets its picture as the event `offline` (and the command `offline_get`),
//! apart from the main `state` event.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::log::Field;
use mirza_desktop_core::offline::card::{self, Card, Downloading, OnDisk};
use mirza_desktop_core::offline::catalog::{self, ModelSpec};
use mirza_desktop_core::offline::choice::{
    choose_engine, host_port, network_matters, reachable, Engine as Choice,
};
use mirza_desktop_core::offline::download::{Cancel, DownloadError, Downloader};
use mirza_desktop_core::offline::prefs::OfflinePrefs;
use mirza_desktop_core::offline::store::ModelStore;
use mirza_desktop_core::session::{SessionEvent, SessionOutcome};
use mirza_desktop_engine::Engine;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::state::{notify, publish, shared, Notice, Shared};

/// How long the app waits for the server before a dictation that could also run on this
/// machine: longer than a working link needs, short enough not to be felt.
const NETWORK_WAIT: Duration = Duration::from_millis(1500);
const MODELS_DIR: &str = "models";

struct Running {
    model: &'static ModelSpec,
    fraction: Option<f32>,
    cancel: Cancel,
}

pub struct Offline {
    store: ModelStore,
    config_dir: PathBuf,
    /// The machine's memory in MB; 0 when the system does not say (then every level is offered).
    total_ram_mb: u64,
    prefs: Mutex<OfflinePrefs>,
    /// The download in progress: one at a time for the whole app.
    download: Mutex<Option<Running>>,
    /// The last failure of each model, shown on its row until it is tried again.
    errors: Mutex<HashMap<&'static str, String>>,
    /// The level the user last asked for, per language: a download that ends is put to
    /// use only when it is still the wanted one.
    wanted: Mutex<HashMap<&'static str, &'static str>>,
    /// The model in memory. Held for the whole of a dictation, so deleting or switching
    /// waits for the dictation to end.
    engine: Mutex<Engine>,
    last_was_offline: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn total_ram_mb() -> u64 {
    use sysinfo::{MemoryRefreshKind, RefreshKind, System};
    let memory = MemoryRefreshKind::nothing().with_ram();
    System::new_with_specifics(RefreshKind::nothing().with_memory(memory)).total_memory()
        / (1024 * 1024)
}

impl Offline {
    fn on_disk(&self, model: &ModelSpec) -> OnDisk {
        OnDisk {
            ready: self.store.is_ready(model),
            bytes: self.store.bytes_on_disk(model),
        }
    }

    fn card(&self) -> Card {
        let prefs = lock(&self.prefs).clone();
        let downloading = lock(&self.download).as_ref().map(|running| Downloading {
            model_id: running.model.id,
            fraction: running.fraction,
        });
        let errors = lock(&self.errors).clone();
        card::build(
            &prefs,
            |model| self.on_disk(model),
            self.total_ram_mb,
            downloading.as_ref(),
            &errors,
        )
    }

    /// Changes the choices and writes them down. False when they could not be saved
    /// (they still hold until the app closes).
    fn change_prefs(&self, change: impl FnOnce(&mut OfflinePrefs)) -> bool {
        let mut prefs = lock(&self.prefs);
        change(&mut prefs);
        prefs.save(&self.config_dir).is_ok()
    }

    /// The model offline dictation would use now, and whether it is on this machine.
    fn current(&self) -> (&'static ModelSpec, bool, bool) {
        let prefs = lock(&self.prefs);
        let model = prefs.current();
        (model, self.store.is_ready(model), prefs.prefer_offline)
    }
}

/// Call once at startup, before the first dictation.
pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let config_dir = app.path().app_config_dir()?;
    let models_dir = app.path().app_data_dir()?.join(MODELS_DIR);
    let offline = Offline {
        store: ModelStore::new(models_dir),
        prefs: Mutex::new(OfflinePrefs::load(&config_dir)),
        config_dir,
        total_ram_mb: total_ram_mb(),
        download: Mutex::new(None),
        errors: Mutex::new(HashMap::new()),
        wanted: Mutex::new(HashMap::new()),
        engine: Mutex::new(Engine::new()),
        last_was_offline: AtomicBool::new(false),
    };
    let (model, ready, prefer_offline) = offline.current();
    shared(app).log.info(
        "offline_state",
        None,
        &[
            ("prefer_offline", Field::Bool(prefer_offline)),
            ("model", Field::Name(model.id)),
            ("model_ready", Field::Bool(ready)),
            ("ram_mb", Field::Int(offline.total_ram_mb as i64)),
            ("engine", Field::Name(mirza_desktop_engine::ENGINE_VERSION)),
        ],
    );
    app.manage(Arc::new(offline));
    Ok(())
}

fn offline(app: &AppHandle) -> Arc<Offline> {
    app.state::<Arc<Offline>>().inner().clone()
}

/// Sends the offline picture to the window.
fn publish_offline(app: &AppHandle) {
    let _ = app.emit("offline", offline(app).card());
}

/// True when a dictation can run on this machine now: the level in use for the spoken
/// language is downloaded. Then dictation works without a sign-in.
pub fn can_dictate(app: &AppHandle) -> bool {
    offline(app).current().1
}

/// True when the last dictation ran on this machine. Such a dictation takes no server
/// step afterwards (no cleanup): it must work with no network. Nothing reads it yet;
/// the cleanup step (D3) must.
#[allow(dead_code)]
pub fn last_was_offline(app: &AppHandle) -> bool {
    offline(app).last_was_offline.load(Ordering::Relaxed)
}

/// Picks the engine for this dictation and, when it is the offline one, runs the
/// dictation to its end. `Err` gives the audio back: the dictation goes online.
pub async fn try_transcribe(
    app: &AppHandle,
    shared: &Arc<Shared>,
    session_id: &str,
    audio: UnboundedReceiver<Vec<u8>>,
) -> Result<SessionOutcome, UnboundedReceiver<Vec<u8>>> {
    let offline = offline(app);
    let (model, model_ready, prefer_offline) = offline.current();
    let signed_in = shared.ui().signed_in;
    // The network is asked only when its answer changes the engine; the microphone is
    // already on, and what it hears meanwhile waits in the channel.
    let asked = match host_port(&shared.api_base) {
        Some(server) if network_matters(prefer_offline, model_ready, signed_in) => {
            Some(reachable(&server, NETWORK_WAIT).await)
        }
        _ => None,
    };
    // Not asked counts as online, as on Android.
    let engine = choose_engine(
        prefer_offline,
        model_ready,
        signed_in,
        asked.unwrap_or(true),
    );
    offline
        .last_was_offline
        .store(engine == Choice::Offline, Ordering::Relaxed);
    let mut fields = vec![
        ("engine", Field::Name(engine.name())),
        ("prefer_offline", Field::Bool(prefer_offline)),
        ("model", Field::Name(model.id)),
        ("model_ready", Field::Bool(model_ready)),
        ("signed_in", Field::Bool(signed_in)),
    ];
    // Only when the network was asked: `online` is then what it answered.
    if let Some(online) = asked {
        fields.push(("online", Field::Bool(online)));
    }
    shared
        .log
        .info("dictation_engine", Some(session_id), &fields);
    if engine == Choice::Online {
        return Err(audio);
    }
    let task = (app.clone(), shared.clone(), session_id.to_string());
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let (app, shared, session_id) = task;
        dictate(&app, &shared, &offline, &session_id, model, audio)
    })
    .await;
    Ok(outcome.unwrap_or_else(|error| {
        SessionOutcome::not_started(Failure::OfflineEngine, format!("engine task: {error}"))
    }))
}

/// One dictation on this machine. Blocks its thread until the user stops and the last
/// words are decoded.
fn dictate(
    app: &AppHandle,
    shared: &Arc<Shared>,
    offline: &Offline,
    session_id: &str,
    model: &'static ModelSpec,
    audio: UnboundedReceiver<Vec<u8>>,
) -> SessionOutcome {
    let id = Some(session_id);
    let started = Instant::now();
    let dir = offline.store.dir(model);
    let mut engine = lock(&offline.engine);
    if !engine.is_loaded_from(&dir) {
        // The engine ends the whole app when it is given a damaged file, so the files
        // are checked against their hashes before each load.
        if let Err(file) = offline.store.verify(model) {
            offline.store.discard_file(model, file);
            shared.log.error(
                "offline_model_damaged",
                id,
                &[
                    ("model", Field::Name(model.id)),
                    ("file", Field::Name(file)),
                ],
            );
            publish_offline(app);
            return SessionOutcome::not_started(
                Failure::OfflineEngine,
                format!("{file} of {} is missing or damaged", model.id),
            );
        }
    }
    let (loaded, fresh) = match engine.prepare(model, &dir) {
        Ok(loaded) => loaded,
        Err(detail) => {
            shared.log.error(
                "offline_engine_load_failed",
                id,
                &[
                    ("model", Field::Name(model.id)),
                    ("detail", Field::Detail(detail.clone())),
                ],
            );
            return SessionOutcome::not_started(Failure::OfflineEngine, detail);
        }
    };
    if fresh {
        shared.log.info(
            "offline_engine_loaded",
            id,
            &[
                ("model", Field::Name(model.id)),
                ("runtime", Field::Name(model.runtime.name())),
                ("load_ms", Field::Int(started.elapsed().as_millis() as i64)),
            ],
        );
    }
    loaded.dictate(audio, |event| match event {
        SessionEvent::Opened => shared.log.info(
            "dictation_engine_open",
            id,
            &[("ready_ms", Field::Int(started.elapsed().as_millis() as i64))],
        ),
        SessionEvent::Live(text) => {
            shared.ui().live_text = text;
            publish(app);
        }
    })
}

/// Starts the download of `model` (or of its rest). One at a time.
fn start_download(app: &AppHandle, model: &'static ModelSpec) {
    let offline = offline(app);
    let log = &shared(app).log;
    if !catalog::fits(model, offline.total_ram_mb) || offline.store.is_ready(model) {
        return;
    }
    let cancel = Cancel::new();
    {
        let mut slot = lock(&offline.download);
        if slot.is_some() {
            drop(slot);
            notify(app, Notice::info("یک دانلود دیگر در جریان است."));
            return;
        }
        *slot = Some(Running {
            model,
            fraction: None,
            cancel: cancel.clone(),
        });
    }
    lock(&offline.errors).remove(model.id);
    lock(&offline.wanted).insert(model.language, model.id);
    let kept = offline.store.bytes_on_disk(model);
    log.info(
        "offline_download_start",
        None,
        &[
            ("model", Field::Name(model.id)),
            ("kept_bytes", Field::Int(kept as i64)),
        ],
    );
    publish_offline(app);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let result = match Downloader::new() {
            Ok(downloader) => {
                let mut shown = None;
                let progress = (app.clone(), offline.clone());
                offline
                    .store
                    .download(&downloader, model, &cancel, &mut |fraction| {
                        let (app, offline) = &progress;
                        let percent = (fraction * 100.0) as u8;
                        if shown != Some(percent) {
                            shown = Some(percent);
                            if let Some(running) = lock(&offline.download).as_mut() {
                                running.fraction = Some(fraction);
                            }
                            publish_offline(app);
                        }
                    })
                    .await
            }
            Err(detail) => Err(DownloadError::Disk(detail)),
        };
        finish_download(&app, &offline, model, result, started, kept);
    });
}

fn finish_download(
    app: &AppHandle,
    offline: &Offline,
    model: &'static ModelSpec,
    result: Result<(), DownloadError>,
    started: Instant,
    kept: u64,
) {
    let log = &shared(app).log;
    let name = ("model", Field::Name(model.id));
    let mut notice = None;
    match result {
        Ok(()) => {
            log.info(
                "offline_download_done",
                None,
                &[
                    name,
                    ("ms", Field::Int(started.elapsed().as_millis() as i64)),
                    ("kept_bytes", Field::Int(kept as i64)),
                ],
            );
            // Used when the user still wants it, or when the language has nothing else here.
            let wanted = lock(&offline.wanted).get(model.language) == Some(&model.id);
            let in_use = lock(&offline.prefs).model_for(model.language);
            let mut used = in_use.id == model.id;
            if !used && (wanted || !offline.store.is_ready(in_use)) {
                offline.change_prefs(|prefs| prefs.set_model(model));
                log.info(
                    "offline_model_changed",
                    None,
                    &[
                        ("from", Field::Name(in_use.id)),
                        ("to", Field::Name(model.id)),
                    ],
                );
                used = true;
            }
            notice = Some(Notice::info(if used {
                format!("کیفیت «{}» دانلود شد و فعال است.", model.label_fa)
            } else {
                format!(
                    "کیفیت «{}» دانلود شد؛ برای فعال کردن، رویش بزنید.",
                    model.label_fa
                )
            }));
        }
        Err(DownloadError::Cancelled) => log.info(
            "offline_download_stopped",
            None,
            &[
                name,
                (
                    "kept_bytes",
                    Field::Int(offline.store.bytes_on_disk(model) as i64),
                ),
            ],
        ),
        Err(error) => {
            log.error(
                "offline_download_failed",
                None,
                &[
                    name,
                    ("failure", Field::Name(error.code())),
                    ("detail", Field::Detail(error.detail())),
                    (
                        "kept_bytes",
                        Field::Int(offline.store.bytes_on_disk(model) as i64),
                    ),
                ],
            );
            lock(&offline.errors).insert(model.id, error.message_fa());
        }
    }
    *lock(&offline.download) = None;
    publish_offline(app);
    if let Some(notice) = notice {
        notify(app, notice);
    }
}

#[tauri::command]
pub fn offline_get(app: AppHandle) -> Card {
    offline(&app).card()
}

/// «آنلاین» or «آفلاین».
#[tauri::command]
pub fn offline_set_mode(app: AppHandle, offline: bool) {
    let state = self::offline(&app);
    let saved = state.change_prefs(|prefs| prefs.prefer_offline = offline);
    let (model, ready, _) = state.current();
    shared(&app).log.info(
        "processing_mode_changed",
        None,
        &[
            (
                "mode",
                Field::Name(if offline { "offline" } else { "online" }),
            ),
            ("model", Field::Name(model.id)),
            ("engine_ready", Field::Bool(ready)),
            ("saved", Field::Bool(saved)),
        ],
    );
    publish_offline(&app);
}

/// The language the user speaks. Nothing downloads: when none of its levels is here,
/// the card says so and dictation stays online until one is.
#[tauri::command]
pub fn offline_set_language(app: AppHandle, language: String) {
    let state = offline(&app);
    let Some(language) = catalog::LANGUAGES.iter().find(|code| **code == language) else {
        return;
    };
    state.change_prefs(|prefs| prefs.language = Some((*language).to_string()));
    let (model, ready, _) = state.current();
    shared(&app).log.info(
        "offline_language_picked",
        None,
        &[
            ("language", Field::Name(language)),
            ("model", Field::Name(model.id)),
            ("model_ready", Field::Bool(ready)),
        ],
    );
    publish_offline(&app);
}

/// Turns on a level that is on this machine. The next dictation loads it.
#[tauri::command]
pub fn offline_use(app: AppHandle, id: String) {
    let state = offline(&app);
    let Some(model) = catalog::by_id(&id).filter(|model| state.store.is_ready(model)) else {
        return;
    };
    lock(&state.wanted).insert(model.language, model.id);
    let before = lock(&state.prefs).model_for(model.language);
    state.change_prefs(|prefs| prefs.set_model(model));
    shared(&app).log.info(
        "offline_model_changed",
        None,
        &[
            ("from", Field::Name(before.id)),
            ("to", Field::Name(model.id)),
        ],
    );
    publish_offline(&app);
}

#[tauri::command]
pub fn offline_download(app: AppHandle, id: String) {
    if let Some(model) = catalog::by_id(&id) {
        start_download(&app, model);
    }
}

/// Stops the download in progress; what came stays for the next try.
#[tauri::command]
pub fn offline_stop(app: AppHandle) {
    if let Some(running) = lock(&offline(&app).download).as_ref() {
        running.cancel.cancel();
    }
}

/// Deletes one level that is not in use, or what a stopped download has kept. The
/// level in use goes only with [`offline_delete_all`].
#[tauri::command(async)]
pub fn offline_delete(app: AppHandle, id: String) {
    let state = offline(&app);
    let Some(model) = catalog::by_id(&id) else {
        return;
    };
    let in_use = lock(&state.prefs).model_for(model.language).id == model.id;
    let downloading = lock(&state.download)
        .as_ref()
        .is_some_and(|running| running.model.id == model.id);
    if (in_use && state.store.is_ready(model)) || downloading {
        return;
    }
    let deleted = {
        // Waits for a dictation in progress; the model may still be the one in memory.
        let mut engine = lock(&state.engine);
        if engine.is_loaded_from(&state.store.dir(model)) {
            engine.release();
        }
        state.store.delete(model)
    };
    lock(&state.errors).remove(model.id);
    log_deleted(&app, "offline_model_deleted", Some(model), deleted);
    publish_offline(&app);
}

/// «حذف همهٔ فایل‌های آفلاین»: every level of every language, and back to online.
#[tauri::command(async)]
pub fn offline_delete_all(app: AppHandle) {
    let state = offline(&app);
    if lock(&state.download).is_some() {
        return;
    }
    state.change_prefs(|prefs| prefs.prefer_offline = false);
    let deleted = {
        let mut engine = lock(&state.engine);
        engine.release();
        state.store.delete_all()
    };
    lock(&state.errors).clear();
    lock(&state.wanted).clear();
    log_deleted(&app, "offline_files_deleted", None, deleted);
    publish_offline(&app);
}

fn log_deleted(
    app: &AppHandle,
    event: &'static str,
    model: Option<&'static ModelSpec>,
    deleted: std::io::Result<()>,
) {
    let mut fields = Vec::new();
    if let Some(model) = model {
        fields.push(("model", Field::Name(model.id)));
    }
    match deleted {
        Ok(()) => shared(app).log.info(event, None, &fields),
        Err(error) => {
            fields.push(("detail", Field::Detail(error.to_string())));
            shared(app).log.error(event, None, &fields);
            notify(
                app,
                Notice::error("فایل‌ها پاک نشدند؛ برنامه را ببندید و دوباره امتحان کنید."),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_system_says_how_much_memory_this_machine_has() {
        // On the three systems we build for. Any real machine has more than 256 MB.
        assert!(super::total_ram_mb() > 256, "{}", super::total_ram_mb());
    }
}

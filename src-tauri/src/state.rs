//! What the app knows while it runs, and the picture of it the window shows.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use mirza_desktop_core::auth::AuthConfig;
use mirza_desktop_core::http::ReqwestForm;
use mirza_desktop_core::log::EventLog;
use mirza_desktop_core::secret::SecretTokenStore;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::keychain::Keychain;
use crate::mic::Mic;
use crate::{insert, tray};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    /// The microphone is on.
    Recording,
    /// The user stopped; the last words are awaited and the text is inserted.
    Finishing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// `error` or `info`.
    pub kind: &'static str,
    pub text: String,
}

impl Notice {
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            kind: "error",
            text: text.into(),
        }
    }

    pub fn info(text: impl Into<String>) -> Self {
        Self {
            kind: "info",
            text: text.into(),
        }
    }
}

/// A sign-in waiting for the user to confirm the code in the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSignIn {
    pub user_code: String,
    pub verification_uri: String,
    #[serde(skip)]
    pub verification_uri_complete: String,
}

pub struct Ui {
    pub signed_in: bool,
    pub account: Option<String>,
    pub sign_in: Option<PendingSignIn>,
    /// True from the click on "sign in" until the code is shown or the request failed.
    pub sign_in_starting: bool,
    pub phase: Phase,
    /// The text of the running dictation, then of the last one. In memory only.
    pub live_text: String,
    pub notice: Option<Notice>,
    pub shortcut: String,
    pub shortcut_error: Option<String>,
    tray_phase: Phase,
}

impl Ui {
    pub fn new(shortcut: String) -> Self {
        Self {
            signed_in: false,
            account: None,
            sign_in: None,
            sign_in_starting: false,
            phase: Phase::Idle,
            live_text: String::new(),
            notice: None,
            shortcut,
            shortcut_error: None,
            tray_phase: Phase::Idle,
        }
    }
}

/// What the window gets (event `state`, command `get_state`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    signed_in: bool,
    account: Option<String>,
    sign_in: Option<PendingSignIn>,
    sign_in_starting: bool,
    phase: Phase,
    live_text: String,
    notice: Option<Notice>,
    shortcut: String,
    shortcut_error: Option<String>,
    /// Why the text is only copied on this desktop (`wayland`), or null when it is pasted.
    copy_only_reason: Option<&'static str>,
    needs_accessibility: bool,
    platform: &'static str,
    version: &'static str,
}

/// The dictation that is running.
pub struct Active {
    pub session_id: String,
    /// `None` once the user stopped.
    pub mic: Option<Mic>,
}

pub struct Shared {
    pub log: EventLog,
    pub http: ReqwestForm,
    pub auth: AuthConfig,
    pub api_base: String,
    pub tokens: SecretTokenStore<Keychain>,
    /// One token renewal at a time.
    pub renewal: tokio::sync::Mutex<()>,
    pub config_dir: PathBuf,
    pub ui: Mutex<Ui>,
    pub dictation: Mutex<Option<Active>>,
    /// Held while a start or a stop is carried out, so they never overlap.
    pub toggle: Mutex<()>,
    pub sign_in_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl Shared {
    /// The lock is never held across slow work, so a poisoned lock only means a panic
    /// elsewhere; the state is still the best there is.
    pub fn ui(&self) -> MutexGuard<'_, Ui> {
        self.ui
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn dictation(&self) -> MutexGuard<'_, Option<Active>> {
        self.dictation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn snapshot(&self) -> Snapshot {
        let ui = self.ui();
        Snapshot {
            signed_in: ui.signed_in,
            account: ui.account.clone(),
            sign_in: ui.sign_in.clone(),
            sign_in_starting: ui.sign_in_starting,
            phase: ui.phase,
            live_text: ui.live_text.clone(),
            notice: ui.notice.clone(),
            shortcut: ui.shortcut.clone(),
            shortcut_error: ui.shortcut_error.clone(),
            copy_only_reason: insert::copy_only_reason(),
            needs_accessibility: insert::needs_accessibility(),
            platform: std::env::consts::OS,
            version: env!("CARGO_PKG_VERSION"),
        }
    }
}

pub fn shared(app: &AppHandle) -> Arc<Shared> {
    app.state::<Arc<Shared>>().inner().clone()
}

/// Sends the current picture to the window and keeps the tray icon in step.
pub fn publish(app: &AppHandle) {
    let shared = shared(app);
    let _ = app.emit("state", shared.snapshot());
    let phase_change = {
        let mut ui = shared.ui();
        let changed = ui.tray_phase != ui.phase;
        ui.tray_phase = ui.phase;
        changed.then_some(ui.phase)
    };
    if let Some(phase) = phase_change {
        tray::show_phase(app, phase);
    }
}

/// Shows a notice in the window, and as a system notification when the window is not
/// in front (the user is in another app while dictating).
pub fn notify(app: &AppHandle, notice: Notice) {
    let in_front = app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    });
    if !in_front {
        let _ = app
            .notification()
            .builder()
            .title("دیکتهٔ میرزا")
            .body(&notice.text)
            .show();
    }
    shared(app).ui().notice = Some(notice);
    publish(app);
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

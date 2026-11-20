//! The cards of the window that need the Mirza service: what the user has left of the
//! dictation subscription, the packages to buy, the settings of online dictation, and the
//! recent writings; and the button that opens the folder of the event log. The window
//! gets their picture as the event `cards` (and the command `cards_get`), apart from the
//! main `state` event.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use mirza_desktop_core::api::{Api, ApiError};
use mirza_desktop_core::auth::{valid_access_token, TokenError};
use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::log::{now_secs, Field};
use mirza_desktop_core::recent::{self, HistoryItem};
use mirza_desktop_core::session::PaidFrom;
use mirza_desktop_core::settings::{CleanupMode, Settings, SpokenLanguage};
use mirza_desktop_core::subscription::{
    buy_error_fa, jalali_date, PaidFromMemory, Subscription, PLANS,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

use crate::state::{notify, shared, Notice, Shared};

#[derive(Default)]
struct Known {
    subscription: Option<Subscription>,
    /// True while a payment page is being opened.
    buying: bool,
    language: SpokenLanguage,
    cleanup: CleanupMode,
    /// The last dictations kept on this machine, newest first.
    recent: Vec<String>,
    /// The last dictations of the account, as the service gave them.
    history: Vec<HistoryItem>,
    /// True when the last read of the account's dictations failed.
    history_failed: bool,
}

pub struct Cards {
    /// Where the recent writings are kept.
    data_dir: PathBuf,
    known: Mutex<Known>,
    /// How the last dictation of this run was paid. Kept across sign-ins, as on Android.
    paid_from: Mutex<PaidFromMemory>,
    /// One read of the service at a time.
    reading: tokio::sync::Mutex<()>,
}

/// What the window draws. Every sentence is made here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    /// The line of the subscription card, or null when there is nothing to show.
    subscription: Option<String>,
    plans: Vec<PlanButton>,
    buying: bool,
    languages: Vec<Choice>,
    cleanup: Vec<Choice>,
    /// The dictations kept on this machine.
    recent: Vec<String>,
    /// The account's dictations that are not among them.
    history: Vec<Writing>,
    /// A sentence under the lists (nothing yet, or the account's list could not be read).
    writings_note: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct Writing {
    text: String,
    /// «۳۰ آبان ۱۴۰۵», or null when the service gave no date.
    date: Option<String>,
}

/// One of the choices of a setting.
#[derive(Debug, Clone, Serialize)]
struct Choice {
    code: &'static str,
    title: &'static str,
    chosen: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PlanButton {
    sku: &'static str,
    label: String,
}

impl Cards {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn picture(&self) -> Picture {
        let known = self.known();
        let history: Vec<Writing> = recent::not_shown_yet(&known.history, &known.recent)
            .into_iter()
            .map(|item| Writing {
                date: jalali_date(&item.created_at),
                text: item.text,
            })
            .collect();
        let writings_note = if known.history_failed && history.is_empty() {
            Some("نوشته‌های حساب دریافت نشد. بعداً دوباره سر بزنید.")
        } else if known.recent.is_empty() && history.is_empty() {
            Some("هنوز نوشته‌ای نیست. میان‌بر را بزنید و حرف بزنید.")
        } else {
            None
        };
        Picture {
            recent: known.recent.clone(),
            history,
            writings_note,
            subscription: known.subscription.as_ref().map(Subscription::describe),
            plans: PLANS
                .iter()
                .map(|plan| PlanButton {
                    sku: plan.sku,
                    label: format!("خرید {}", plan.label()),
                })
                .collect(),
            buying: known.buying,
            languages: SpokenLanguage::ALL
                .into_iter()
                .map(|language| Choice {
                    code: language.code(),
                    title: language.title_fa(),
                    chosen: language == known.language,
                })
                .collect(),
            cleanup: CleanupMode::ALL
                .into_iter()
                .map(|mode| Choice {
                    code: mode.code(),
                    title: mode.title_fa(),
                    chosen: mode == known.cleanup,
                })
                .collect(),
        }
    }
}

pub fn setup(app: &AppHandle, settings: &Settings, data_dir: PathBuf) {
    app.manage(Cards {
        known: Mutex::new(Known {
            language: settings.language,
            cleanup: settings.cleanup,
            recent: recent::load(&data_dir),
            ..Known::default()
        }),
        data_dir,
        paid_from: Mutex::new(PaidFromMemory::default()),
        reading: tokio::sync::Mutex::new(()),
    });
}

fn cards(app: &AppHandle) -> tauri::State<'_, Cards> {
    app.state::<Cards>()
}

fn publish(app: &AppHandle) {
    let _ = app.emit("cards", cards(app).picture());
}

/// A token for a request of the signed-in user.
pub async fn access_token(shared: &Shared) -> Result<String, TokenError> {
    let _one_at_a_time = shared.renewal.lock().await;
    valid_access_token(&shared.http, &shared.auth, &shared.tokens, now_secs()).await
}

fn log_failure(shared: &Shared, event: &'static str, error: &ApiError) {
    shared.log.warn(
        event,
        None,
        &[
            ("failure", Field::Name(error.failure.code())),
            ("detail", Field::Detail(error.detail.clone())),
        ],
    );
}

/// Reads again what the cards show from the service. Nothing happens while signed out.
/// A failed read keeps what was shown before.
pub async fn refresh(app: &AppHandle) {
    let shared = shared(app);
    let cards = cards(app);
    let _one_at_a_time = cards.reading.lock().await;
    if !shared.ui().signed_in {
        return;
    }
    let token = match access_token(&shared).await {
        Ok(token) => token,
        Err(TokenError::SignedOut) => {
            {
                let mut ui = shared.ui();
                ui.signed_in = false;
                ui.account = None;
                // In the window only: nobody is waiting for this read.
                ui.notice = Some(Notice::error(Failure::SignedOut.why_fa()));
            }
            crate::state::publish(app);
            return signed_out(app);
        }
        Err(TokenError::Transient { failure, detail }) => {
            return shared.log.warn(
                "subscription_failed",
                None,
                &[
                    ("failure", Field::Name(failure.code())),
                    ("detail", Field::Detail(detail)),
                ],
            );
        }
    };
    let api = Api {
        http: &shared.http,
        api_base: &shared.api_base,
        token: &token,
    };
    match api.subscription().await {
        // Still the same account: a sign-out while the request ran wins.
        Ok(subscription) if shared.ui().signed_in => cards.known().subscription = subscription,
        Ok(_) => {}
        Err(error) => log_failure(&shared, "subscription_failed", &error),
    }
    publish(app);
    let history = api.history().await;
    if shared.ui().signed_in {
        let mut known = cards.known();
        known.history_failed = history.is_err();
        match history {
            Ok(history) => known.history = history,
            Err(error) => log_failure(&shared, "history_failed", &error),
        }
    }
    publish(app);
}

/// [`refresh`] in the background.
pub fn refresh_soon(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { refresh(&app).await });
}

/// The user is signed out: nothing of the account stays on the screen.
pub fn signed_out(app: &AppHandle) {
    {
        let cards = cards(app);
        let mut known = cards.known();
        known.subscription = None;
        known.history.clear();
        known.history_failed = false;
    }
    publish(app);
}

/// Gets the payment page of the package from the shop and opens it in the browser.
async fn buy(app: &AppHandle, sku: &'static str) -> Result<(), &'static str> {
    const NOT_OPENED: &str = "صفحهٔ پرداخت اکنون باز نشد. کمی بعد دوباره امتحان کنید.";
    let shared = shared(app);
    let token = access_token(&shared).await.map_err(|error| match error {
        TokenError::SignedOut => "دوباره وارد حساب میرزا شوید.",
        TokenError::Transient { .. } => NOT_OPENED,
    })?;
    let api = Api {
        http: &shared.http,
        api_base: &shared.api_base,
        token: &token,
    };
    let link = api.purchase_link(sku).await.map_err(|error| {
        log_failure(&shared, "purchase_failed", &error);
        buy_error_fa(&error)
    })?;
    // The link is never logged: it lets its holder pay for this purchase.
    shared
        .log
        .info("purchase_page", None, &[("sku", Field::Name(sku))]);
    app.opener()
        .open_url(link, None::<&str>)
        .map_err(|_| "مرورگری برای پرداخت پیدا نشد.")
}

/// «خرید …»: one of the packages of [`PLANS`].
#[tauri::command]
pub fn buy_plan(app: AppHandle, sku: String) {
    let Some(plan) = PLANS.iter().find(|plan| plan.sku == sku) else {
        return;
    };
    {
        let cards = cards(&app);
        let mut known = cards.known();
        if known.buying {
            return;
        }
        known.buying = true;
    }
    publish(&app);
    tauri::async_runtime::spawn(async move {
        let result = buy(&app, plan.sku).await;
        cards(&app).known().buying = false;
        publish(&app);
        if let Err(message) = result {
            notify(&app, Notice::error(message));
        }
    });
}

/// The languages the next dictation tells the server (`language_hints`).
pub fn language_hints(app: &AppHandle) -> &'static [&'static str] {
    cards(app).known().language.hints()
}

/// «زبان گفتار»: one of the codes of [`SpokenLanguage`].
#[tauri::command]
pub fn set_language(app: AppHandle, code: String) {
    let Some(language) = SpokenLanguage::from_code(&code) else {
        return;
    };
    let shared = shared(&app);
    cards(&app).known().language = language;
    // A settings file that cannot be written: the choice still holds until the app closes.
    let saved = Settings::update(&shared.config_dir, |settings| settings.language = language);
    shared.log.info(
        "language_changed",
        None,
        &[
            ("language", Field::Name(language.code())),
            ("saved", Field::Bool(saved.is_ok())),
        ],
    );
    publish(&app);
}

pub fn cleanup_mode(app: &AppHandle) -> CleanupMode {
    cards(app).known().cleanup
}

/// «مرتب‌سازی متن»: one of the codes of [`CleanupMode`].
#[tauri::command]
pub fn set_cleanup(app: AppHandle, code: String) {
    let Some(mode) = CleanupMode::from_code(&code) else {
        return;
    };
    let shared = shared(&app);
    cards(&app).known().cleanup = mode;
    let saved = Settings::update(&shared.config_dir, |settings| settings.cleanup = mode);
    shared.log.info(
        "cleanup_changed",
        None,
        &[
            ("mode", Field::Name(mode.code())),
            ("saved", Field::Bool(saved.is_ok())),
        ],
    );
    publish(&app);
}

/// Keeps a finished dictation among the recent writings of this machine.
pub fn remember(app: &AppHandle, text: &str) {
    let cards = cards(app);
    match recent::add(&cards.data_dir, text) {
        Ok(texts) => cards.known().recent = texts,
        Err(detail) => shared(app).log.warn(
            "recent_not_kept",
            None,
            &[("detail", Field::Detail(detail))],
        ),
    }
    publish(app);
}

/// «پاک کردن»: forgets the dictations kept on this machine. The account's list stays.
#[tauri::command]
pub fn clear_recent(app: AppHandle) {
    let cards = cards(&app);
    let cleared = recent::clear(&cards.data_dir);
    shared(&app).log.info(
        "recent_cleared",
        None,
        &[("ok", Field::Bool(cleared.is_ok()))],
    );
    if cleared.is_ok() {
        cards.known().recent.clear();
    }
    publish(&app);
}

/// «کپی»: one of the recent writings goes to the clipboard.
#[tauri::command(async)]
pub fn copy_text(text: String) -> Result<(), String> {
    crate::insert::copy(&text).map_err(|_| "کپی نشد؛ دوباره امتحان کنید.".to_string())
}

/// «باز کردن پوشهٔ گزارش»: shows the folder of the event log in the system's file manager,
/// so the user can send the file to support. The log never holds text or audio.
#[tauri::command]
pub fn open_log_folder(app: AppHandle) {
    let shared = shared(&app);
    let folder = shared
        .log
        .path()
        .and_then(|file| file.parent().map(|folder| folder.to_path_buf()));
    let opened = folder.is_some_and(|folder| {
        app.opener()
            .open_path(folder.to_string_lossy(), None::<&str>)
            .is_ok()
    });
    shared
        .log
        .info("log_folder_opened", None, &[("ok", Field::Bool(opened))]);
    if !opened {
        notify(&app, Notice::error("پوشهٔ گزارش باز نشد."));
    }
}

/// What to tell the user about how the running dictation is paid, or nothing.
pub fn paid_from_notice(app: &AppHandle, paid: &PaidFrom) -> Option<String> {
    cards(app)
        .paid_from
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .notice(paid)
}

#[tauri::command]
pub fn cards_get(app: AppHandle) -> Picture {
    cards(&app).picture()
}

/// The window came to the front: the user may have bought hours in the browser.
#[tauri::command]
pub fn cards_refresh(app: AppHandle) {
    refresh_soon(&app);
}

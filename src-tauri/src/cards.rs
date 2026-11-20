//! The cards of the window that need the Mirza service: what the user has left of the
//! dictation subscription, the packages to buy, and the settings of online dictation.
//! The window gets their picture as the event `cards` (and the
//! command `cards_get`), apart from the main `state` event.

use std::sync::{Mutex, MutexGuard};

use mirza_desktop_core::api::{Api, ApiError};
use mirza_desktop_core::auth::{valid_access_token, TokenError};
use mirza_desktop_core::log::{now_secs, Field};
use mirza_desktop_core::session::PaidFrom;
use mirza_desktop_core::settings::{CleanupMode, Settings, SpokenLanguage};
use mirza_desktop_core::subscription::{buy_error_fa, PaidFromMemory, Subscription, PLANS};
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
}

pub struct Cards {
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
        Picture {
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

pub fn setup(app: &AppHandle, settings: &Settings) {
    app.manage(Cards {
        known: Mutex::new(Known {
            language: settings.language,
            cleanup: settings.cleanup,
            ..Known::default()
        }),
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

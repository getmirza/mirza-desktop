//! Mirza dictation for the desktop: a tray app that types what the user says into
//! the focused app. The logic that needs no devices is in `mirza-desktop-core`.

mod cards;
mod cleanup;
mod dictation;
pub mod insert;
mod keychain;
mod mic;
mod offline;
mod sign_in;
mod state;
mod tray;

use std::sync::{Arc, Mutex};

use mirza_desktop_core::auth::{display_name, AuthConfig, TokenStore};
use mirza_desktop_core::http::ReqwestForm;
use mirza_desktop_core::log::{EventLog, Field};
use mirza_desktop_core::secret::SecretTokenStore;
use mirza_desktop_core::settings::Settings;
use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_opener::OpenerExt;

use state::{publish, shared, show_window, Shared, Snapshot, Ui};

/// Asks a running instance to start or stop a dictation: `mirza-desktop --toggle`.
/// For desktops where the app cannot own a global shortcut (Wayland): bind this
/// command to a key in the desktop's own keyboard settings.
const TOGGLE_ARGUMENT: &str = "--toggle";

#[tauri::command]
fn get_state(app: AppHandle) -> Snapshot {
    shared(&app).snapshot()
}

#[tauri::command]
fn sign_in_start(app: AppHandle) {
    sign_in::start(&app);
}

#[tauri::command]
fn sign_in_open_page(app: AppHandle) {
    sign_in::open_page(&app);
}

#[tauri::command]
fn sign_in_cancel(app: AppHandle) {
    sign_in::cancel(&app);
}

#[tauri::command]
fn sign_out(app: AppHandle) {
    sign_in::sign_out(&app);
}

#[tauri::command]
fn toggle_dictation(app: AppHandle) {
    dictation::toggle(&app, "window");
}

#[tauri::command]
fn dismiss_notice(app: AppHandle) {
    shared(&app).ui().notice = None;
    publish(&app);
}

/// Opens the macOS settings page where the user allows the app to press keys.
#[tauri::command]
fn open_accessibility_settings(app: AppHandle) {
    let _ = app.opener().open_url(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        None::<&str>,
    );
}

/// Changes the dictation shortcut. On failure the old shortcut stays.
/// Off the main thread: registering a shortcut waits for the main thread.
#[tauri::command(async)]
fn set_shortcut(app: AppHandle, shortcut: String) -> Result<(), String> {
    let shared = shared(&app);
    let wanted = shortcut.trim().to_string();
    let previous = shared.ui().shortcut.clone();
    if wanted.is_empty() {
        return Err("میان‌بر خالی است.".to_string());
    }
    let shortcuts = app.global_shortcut();
    let _ = shortcuts.unregister_all();
    if let Err(error) = shortcuts.register(wanted.as_str()) {
        shared.log.warn(
            "shortcut_refused",
            None,
            &[("detail", Field::Detail(error.to_string()))],
        );
        // Back to the one that worked.
        let _ = shortcuts.register(previous.as_str());
        return Err(
            "این میان‌بر گرفته نشد؛ شاید برنامهٔ دیگری آن را دارد. ترکیب دیگری را امتحان کنید."
                .to_string(),
        );
    }
    let saved = Settings::update(&shared.config_dir, |settings| {
        settings.shortcut = wanted.clone()
    });
    shared.log.info(
        "shortcut_changed",
        None,
        &[("saved", Field::Bool(saved.is_ok()))],
    );
    {
        let mut ui = shared.ui();
        ui.shortcut = wanted;
        ui.shortcut_error = None;
    }
    publish(&app);
    Ok(())
}

/// The endpoints. A debug build can point at another server with `MIRZA_API_BASE`,
/// `MIRZA_USSO_BASE` and `MIRZA_CLIENT_ID`; a release build always uses production.
fn endpoints() -> (String, AuthConfig) {
    let mut api_base = mirza_desktop_core::config::API_BASE.to_string();
    let mut auth = AuthConfig::default();
    if cfg!(debug_assertions) {
        let from_env = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        };
        if let Some(value) = from_env("MIRZA_API_BASE") {
            api_base = value;
        }
        if let Some(value) = from_env("MIRZA_USSO_BASE") {
            auth.usso_base = value;
        }
        if let Some(value) = from_env("MIRZA_CLIENT_ID") {
            auth.client_id = value;
        }
    }
    (api_base, auth)
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    mirza_desktop_core::install_tls_provider();
    let handle = app.handle().clone();
    let log = match app.path().app_log_dir() {
        Ok(dir) => EventLog::open(&dir),
        Err(_) => EventLog::disabled(),
    };
    let config_dir = app.path().app_config_dir()?;
    let settings = Settings::load(&config_dir);
    let (api_base, auth) = endpoints();
    let shared = Arc::new(Shared {
        log,
        http: ReqwestForm::new()?,
        auth,
        api_base,
        tokens: SecretTokenStore::new(keychain::Keychain, keychain::SESSION_ENTRY),
        renewal: tokio::sync::Mutex::new(()),
        config_dir,
        ui: Mutex::new(Ui::new(settings.shortcut.clone())),
        dictation: Mutex::new(None),
        toggle: Mutex::new(()),
        sign_in_task: Mutex::new(None),
    });
    app.manage(shared.clone());
    cards::setup(&handle, &settings, app.path().app_data_dir()?);
    shared.log.info(
        "app_start",
        None,
        &[
            ("version", Field::Name(env!("CARGO_PKG_VERSION"))),
            ("os", Field::Name(std::env::consts::OS)),
            (
                "insert",
                Field::Name(insert::copy_only_reason().unwrap_or("paste")),
            ),
        ],
    );

    offline::setup(&handle)?;
    tray::build(&handle)?;

    if let Err(error) = app.global_shortcut().register(settings.shortcut.as_str()) {
        shared.log.warn(
            "shortcut_refused",
            None,
            &[("detail", Field::Detail(error.to_string()))],
        );
        shared.ui().shortcut_error = Some(
            "میان‌بر گرفته نشد؛ شاید برنامهٔ دیگری آن را دارد یا این میزکار اجازه نمی‌دهد. میان‌بر دیگری بگذارید یا از نشان برنامه کنار ساعت استفاده کنید."
                .to_string(),
        );
    }

    // The keychain can be slow (it may ask the user): read it off the main thread.
    tauri::async_runtime::spawn_blocking(move || {
        let shared = state::shared(&handle);
        match shared.tokens.load() {
            Ok(Some(tokens)) => {
                let mut ui = shared.ui();
                ui.signed_in = true;
                ui.account = display_name(&tokens.access);
            }
            Ok(None) => {}
            Err(detail) => shared.log.warn(
                "keychain_unreadable",
                None,
                &[("detail", Field::Detail(detail))],
            ),
        }
        publish(&handle);
        cards::refresh_soon(&handle);
    });
    Ok(())
}

pub fn run() {
    let app = tauri::Builder::default()
        // First: a second launch only talks to the running app and exits.
        .plugin(tauri_plugin_single_instance::init(
            |app, arguments, _cwd| {
                if arguments.iter().any(|argument| argument == TOGGLE_ARGUMENT) {
                    dictation::toggle(app, "command_line");
                } else {
                    show_window(app);
                }
            },
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        dictation::toggle(app, "shortcut");
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(setup)
        .on_window_event(|window, event| {
            // Closing the window keeps the app in the tray, where the shortcut still works.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            sign_in_start,
            sign_in_open_page,
            sign_in_cancel,
            sign_out,
            toggle_dictation,
            dismiss_notice,
            cards::cards_get,
            cards::cards_refresh,
            cards::buy_plan,
            cards::set_language,
            cards::set_cleanup,
            cards::clear_recent,
            cards::copy_text,
            cards::open_log_folder,
            open_accessibility_settings,
            set_shortcut,
            offline::offline_get,
            offline::offline_set_mode,
            offline::offline_set_language,
            offline::offline_use,
            offline::offline_download,
            offline::offline_stop,
            offline::offline_delete,
            offline::offline_delete_all,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|_app, _event| {}),
        Err(error) => {
            eprintln!("Mirza desktop could not start: {error}");
            std::process::exit(1);
        }
    }
}

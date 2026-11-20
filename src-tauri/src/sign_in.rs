//! Sign-in with the Mirza account: the device flow. The app shows a short code, opens
//! the Mirza page in the browser, and waits until the user confirms the code there.

use std::sync::Arc;

use mirza_desktop_core::auth::{
    display_name, poll_device_token, request_device_code, AuthError, TokenStore,
};
use mirza_desktop_core::log::Field;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::state::{notify, publish, shared, show_window, Notice, PendingSignIn, Shared};

pub fn start(app: &AppHandle) {
    let shared = shared(app);
    let mut task = shared
        .sign_in_task
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if task.is_some() {
        // A sign-in is already waiting: show its page again.
        open_page(app);
        return;
    }
    {
        let mut ui = shared.ui();
        ui.sign_in_starting = true;
        ui.notice = None;
    }
    publish(app);
    let app = app.clone();
    let state = shared.clone();
    *task = Some(tauri::async_runtime::spawn(async move {
        run(&app, &state).await;
        state
            .sign_in_task
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }));
}

async fn run(app: &AppHandle, shared: &Arc<Shared>) {
    shared.log.info("sign_in_start", None, &[]);
    let device = match request_device_code(&shared.http, &shared.auth).await {
        Ok(device) => device,
        Err(error) => return failed(app, shared, &error),
    };
    {
        let mut ui = shared.ui();
        ui.sign_in_starting = false;
        ui.sign_in = Some(PendingSignIn {
            user_code: device.user_code.clone(),
            verification_uri: device.verification_uri.clone(),
            verification_uri_complete: device.verification_uri_complete.clone(),
        });
    }
    publish(app);
    open_page(app);

    match poll_device_token(&shared.http, &shared.auth, &device, tokio::time::sleep).await {
        Ok(tokens) => {
            let kept = shared.tokens.save(&tokens);
            {
                let mut ui = shared.ui();
                ui.sign_in = None;
                ui.signed_in = true;
                ui.account = display_name(&tokens.access);
                ui.notice = None;
            }
            match kept {
                Ok(()) => {
                    shared
                        .log
                        .info("sign_in_ok", None, &[("kept", Field::Bool(true))]);
                    publish(app);
                }
                Err(detail) => {
                    shared.log.warn(
                        "sign_in_ok",
                        None,
                        &[
                            ("kept", Field::Bool(false)),
                            ("detail", Field::Detail(detail)),
                        ],
                    );
                    notify(
                        app,
                        Notice::info(
                            "وارد شدید، ولی این سیستم جای امنی برای نگه‌داشتن ورود ندارد؛ بعد از بستن برنامه باید دوباره وارد شوید.",
                        ),
                    );
                }
            }
            show_window(app);
            crate::cards::refresh_soon(app);
        }
        Err(error) => failed(app, shared, &error),
    }
}

fn failed(app: &AppHandle, shared: &Arc<Shared>, error: &AuthError) {
    let mut fields = vec![("reason", Field::Name(error.code()))];
    match error {
        AuthError::Network { failure, detail } => {
            fields.push(("failure", Field::Name(failure.code())));
            fields.push(("detail", Field::Detail(detail.clone())));
        }
        AuthError::Refused { code, .. } => fields.push(("detail", Field::Detail(code.clone()))),
        _ => {}
    }
    shared.log.warn("sign_in_failed", None, &fields);
    {
        let mut ui = shared.ui();
        ui.sign_in = None;
        ui.sign_in_starting = false;
    }
    notify(app, Notice::error(error.user_message()));
}

/// Opens the confirmation page of the waiting sign-in in the browser.
pub fn open_page(app: &AppHandle) {
    let link = shared(app)
        .ui()
        .sign_in
        .as_ref()
        .map(|p| p.verification_uri_complete.clone());
    if let Some(link) = link {
        let _ = app.opener().open_url(link, None::<&str>);
    }
}

pub fn cancel(app: &AppHandle) {
    let shared = shared(app);
    if let Some(task) = shared
        .sign_in_task
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
    {
        task.abort();
        shared.log.info("sign_in_cancelled", None, &[]);
    }
    {
        let mut ui = shared.ui();
        ui.sign_in = None;
        ui.sign_in_starting = false;
    }
    publish(app);
}

pub fn sign_out(app: &AppHandle) {
    let shared = shared(app);
    let cleared = shared.tokens.clear();
    shared.log.info(
        "sign_out",
        None,
        &[("keychain_cleared", Field::Bool(cleared.is_ok()))],
    );
    {
        let mut ui = shared.ui();
        ui.signed_in = false;
        ui.account = None;
        ui.notice = None;
        ui.live_text.clear();
    }
    publish(app);
    crate::cards::signed_out(app);
}

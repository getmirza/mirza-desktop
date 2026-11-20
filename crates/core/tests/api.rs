//! The requests of online dictation against a local server that answers as the Mirza
//! service does.

mod support;

use std::time::Duration;

use mirza_desktop_core::api::{cleanup_failed_fa, Api, CLEANUP_WAIT};
use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::subscription::{buy_error_fa, Subscription};
use support::{reply, FakeServer, Reply};

#[tokio::test]
async fn the_subscription_is_read_with_the_users_token() {
    let server = FakeServer::start(|_| {
        reply(
            200,
            r#"{"active":true,"seconds_left":15120,"expires_at":"2026-11-21T12:00:00Z","active_sessions":1,"max_sessions":2}"#,
        )
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };

    let subscription = api.subscription().await.unwrap().unwrap();

    assert_eq!(
        subscription,
        Subscription {
            active: true,
            seconds_left: 15_120,
            expires_at: Some("2026-11-21T12:00:00Z".into()),
            active_sessions: 1,
            max_sessions: Some(2),
        }
    );
    assert_eq!(
        subscription.describe(),
        "۴ ساعت و ۱۲ دقیقه دیکتهٔ آنلاین باقی مانده، تا ۳۰ آبان ۱۴۰۵."
    );
    let asked = server.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].method, "GET");
    assert_eq!(asked[0].path, "/api/ai/v1/dictation/subscription");
    assert_eq!(asked[0].header("authorization"), "Bearer tok-1");
}

#[tokio::test]
async fn a_subscription_the_server_cannot_read_now_shows_nothing() {
    let server = FakeServer::start(|_| {
        reply(
            503,
            r#"{"error_code":"subscription_unavailable","detail":"temporarily unavailable"}"#,
        )
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };

    assert_eq!(api.subscription().await, Ok(None));
}

#[tokio::test]
async fn a_failed_subscription_request_says_why_without_the_servers_text() {
    let server = FakeServer::start(|asked| match asked.header("authorization") {
        "Bearer old" => reply(401, r#"{"detail":"secret server detail"}"#),
        "Bearer down" => reply(503, "<html>bad gateway</html>"),
        _ => reply(200, "not json"),
    })
    .await;
    let base = server.api_base();
    let api = |token| Api {
        http: &server.http,
        api_base: &base,
        token,
    };

    let refused = api("old").subscription().await.unwrap_err();
    assert_eq!(refused.failure, Failure::SignedOut);
    assert_eq!(refused.status, Some(401));
    assert!(!format!("{refused:?}").contains("secret"));

    // Another 503 is the server being down, not "no subscription to show".
    let down = api("down").subscription().await.unwrap_err();
    assert_eq!(down.failure, Failure::ServerDown);

    let unread = api("ok").subscription().await.unwrap_err();
    assert_eq!(unread.failure, Failure::ServerDown);
    assert_eq!(unread.status, None);
}

#[tokio::test]
async fn buying_asks_the_shop_for_the_payment_page_of_the_package() {
    let server = FakeServer::start(|_| {
        reply(
            200,
            r#"{"redirect_url":"https://pay.example/StartPay/abc","uid":"p1"}"#,
        )
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };

    let link = api.purchase_link("dictation_5h_monthly").await;

    assert_eq!(link.as_deref(), Ok("https://pay.example/StartPay/abc"));
    let asked = server.asked();
    assert_eq!(asked[0].method, "POST");
    // The shop is beside the API on the same site, not under it.
    assert_eq!(asked[0].path, "/api/shop/v1/keyboard/purchases");
    assert_eq!(asked[0].header("authorization"), "Bearer tok-1");
    assert_eq!(asked[0].header("content-type"), "application/json");
    assert_eq!(
        asked[0].json(),
        serde_json::json!({"sku": "dictation_5h_monthly"})
    );
}

#[tokio::test]
async fn only_a_secure_payment_page_is_opened() {
    let server = FakeServer::start(|asked| match asked.json()["sku"].as_str() {
        Some("plain") => reply(200, r#"{"redirect_url":"http://pay.example/StartPay/abc"}"#),
        Some("file") => reply(200, r#"{"redirect_url":"file:///etc/passwd"}"#),
        Some("none") => reply(200, r#"{"uid":"p1"}"#),
        _ => reply(200, "<html>"),
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };

    for sku in ["plain", "file", "none", "html"] {
        let error = api.purchase_link(sku).await.unwrap_err();
        assert_eq!(error.failure, Failure::ServerDown, "{sku}");
        assert_eq!(
            buy_error_fa(&error),
            "صفحهٔ پرداخت اکنون باز نشد. کمی بعد دوباره امتحان کنید."
        );
        assert!(!error.detail.contains("pay.example"), "{}", error.detail);
    }
}

#[tokio::test]
async fn a_refused_purchase_asks_to_sign_in_again() {
    let server = FakeServer::start(|asked| match asked.header("authorization") {
        "Bearer expired" => reply(401, r#"{"detail":"Not authenticated"}"#),
        "Bearer other" => reply(403, r#"{"detail":"Forbidden"}"#),
        _ => reply(500, "oops"),
    })
    .await;
    let base = server.api_base();
    let api = |token| Api {
        http: &server.http,
        api_base: &base,
        token,
    };

    for token in ["expired", "other"] {
        let error = api(token)
            .purchase_link("dictation_1h_monthly")
            .await
            .unwrap_err();
        assert_eq!(buy_error_fa(&error), "دوباره وارد حساب میرزا شوید.");
    }
    let error = api("ok")
        .purchase_link("dictation_1h_monthly")
        .await
        .unwrap_err();
    assert_eq!(
        buy_error_fa(&error),
        "صفحهٔ پرداخت اکنون باز نشد. کمی بعد دوباره امتحان کنید."
    );
}

#[tokio::test]
async fn cleanup_sends_the_text_the_mode_and_the_task_and_returns_the_clean_text() {
    let server = FakeServer::start(|_| {
        reply(
            200,
            r#"{"text":"فردا ساعت ده با تیم جلسه داریم.","uid":"c-1"}"#,
        )
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };

    let cleaned = api
        .cleanup(
            "فردا ساعت ده با تیم جلسه داریم",
            "speed",
            Some("0193-abc"),
            CLEANUP_WAIT,
        )
        .await;
    assert_eq!(cleaned.as_deref(), Ok("فردا ساعت ده با تیم جلسه داریم."));
    // Without a live transcription (the whole-recording path) no task is named.
    api.cleanup("متن", "accuracy", None, CLEANUP_WAIT)
        .await
        .unwrap();

    let asked = server.asked();
    assert_eq!(asked[0].method, "POST");
    assert_eq!(asked[0].path, "/api/ai/v1/dictation/cleanup");
    assert_eq!(asked[0].header("authorization"), "Bearer tok-1");
    assert_eq!(
        asked[0].json(),
        serde_json::json!({
            "text": "فردا ساعت ده با تیم جلسه داریم",
            "mode": "speed",
            "transcribe_task_uid": "0193-abc",
        })
    );
    assert_eq!(
        asked[1].json(),
        serde_json::json!({"text": "متن", "mode": "accuracy"})
    );
}

#[tokio::test]
async fn a_cleanup_slower_than_the_wait_is_given_up() {
    let server = FakeServer::start(|_| Reply {
        delay: Duration::from_secs(3),
        ..reply(200, r#"{"text":"دیر","uid":"c-1"}"#)
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };
    let started = std::time::Instant::now();

    let error = api
        .cleanup("متن خام", "speed", None, Duration::from_millis(200))
        .await
        .unwrap_err();

    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(error.failure, Failure::Slow);
    assert_eq!(
        cleanup_failed_fa(&error),
        "بازنویسی دیر شد؛ متن خام درج شد."
    );
    assert_eq!(CLEANUP_WAIT, Duration::from_secs(8));
}

#[tokio::test]
async fn a_failed_cleanup_says_why_and_never_keeps_the_text() {
    let server = FakeServer::start(|asked| match asked.json()["mode"].as_str() {
        Some("no-credit") => reply(
            402,
            r#"{"detail":"Insufficient funds","error_code":"insufficient_quota"}"#,
        ),
        Some("down") => reply(502, "<html>متن خام</html>"),
        Some("empty") => reply(200, r#"{"text":"  ","uid":"c-1"}"#),
        _ => reply(200, r#"{"uid":"c-1"}"#),
    })
    .await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };
    let cleanup = |mode: &'static str| api.cleanup("متن خام", mode, None, CLEANUP_WAIT);

    let no_credit = cleanup("no-credit").await.unwrap_err();
    assert_eq!(no_credit.failure, Failure::NoCredit);
    assert_eq!(
        cleanup_failed_fa(&no_credit),
        "بازنویسی نشد و متن خام درج شد. اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید."
    );
    let down = cleanup("down").await.unwrap_err();
    assert_eq!(
        cleanup_failed_fa(&down),
        "بازنویسی نشد و متن خام درج شد. سرور میرزا الان جواب نمی‌دهد؛ چند دقیقهٔ دیگر دوباره امتحان کنید."
    );
    for mode in ["empty", "missing"] {
        let error = cleanup(mode).await.unwrap_err();
        assert_eq!(error.failure, Failure::ServerDown, "{mode}");
    }
    for error in [no_credit, down] {
        assert!(!format!("{error:?}").contains("متن خام"), "{error:?}");
    }
}

#[tokio::test]
async fn the_accounts_last_dictations_are_asked_for() {
    let server = FakeServer::start(|asked| match asked.header("authorization") {
        "Bearer tok-1" => reply(
            200,
            r#"{"items":[{"uid":"h1","text":"متن یک","raw_text":"متن یک","created_at":"2026-11-20T08:00:00Z"}]}"#,
        ),
        "Bearer bare" => reply(200, r#"[{"uid":"h2","text":"متن دو"}]"#),
        "Bearer odd" => reply(200, "<html>متن</html>"),
        _ => reply(401, r#"{"detail":"Not authenticated"}"#),
    })
    .await;
    let base = server.api_base();
    let api = |token| Api {
        http: &server.http,
        api_base: &base,
        token,
    };

    let history = api("tok-1").history().await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].uid, "h1");
    assert_eq!(history[0].text, "متن یک");
    assert_eq!(history[0].created_at, "2026-11-20T08:00:00Z");
    assert_eq!(api("bare").history().await.unwrap()[0].text, "متن دو");

    let asked = server.asked();
    assert_eq!(asked[0].method, "GET");
    assert_eq!(
        asked[0].path,
        "/api/ai/v1/dictation/history?limit=30&scope=dictation"
    );
    assert_eq!(asked[0].header("authorization"), "Bearer tok-1");

    let odd = api("odd").history().await.unwrap_err();
    assert_eq!(odd.failure, Failure::ServerDown);
    assert!(!format!("{odd:?}").contains("متن"));
    let refused = api("old").history().await.unwrap_err();
    assert_eq!(refused.failure, Failure::SignedOut);
}

#[tokio::test]
async fn nothing_listening_is_no_internet() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/ai/v1", listener.local_addr().unwrap());
    drop(listener);
    let http = mirza_desktop_core::http::ReqwestForm::new().unwrap();
    let api = Api {
        http: &http,
        api_base: &base,
        token: "tok-1",
    };

    let error = api.subscription().await.unwrap_err();
    assert_eq!(error.failure, Failure::NoInternet);
    assert!(!error.detail.contains("tok-1"));
}

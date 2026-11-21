//! Sign-in with the Mirza account: the OAuth device flow (RFC 8628) at the sign-in
//! server, the same flow as the browser extension, and renewal with the refresh token.
//!
//! The server answers errors as `{error_code, detail, message: {fa, en} | string}`;
//! RFC servers use `{error}`. Both are read.

use std::future::Future;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{from_http_status, Failure};
use crate::http::HttpForm;

/// An access token is renewed when it has less than this left.
pub const REFRESH_MARGIN_SECS: u64 = 60;
const MIN_POLL_INTERVAL_SECS: u64 = 5;
const SLOW_DOWN_STEP_SECS: u64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthConfig {
    pub usso_base: String,
    pub client_id: String,
    pub scopes: String,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            usso_base: crate::config::USSO_BASE.to_string(),
            client_id: crate::config::CLIENT_ID.to_string(),
            scopes: crate::config::SCOPES.to_string(),
        }
    }
}

impl AuthConfig {
    fn device_url(&self) -> String {
        format!(
            "{}/oauth/device_authorization",
            self.usso_base.trim_end_matches('/')
        )
    }

    fn token_url(&self) -> String {
        format!("{}/oauth/token", self.usso_base.trim_end_matches('/'))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    #[serde(default)]
    pub refresh: String,
}

// Tokens never reach a log through `{:?}`.
impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tokens(..)")
    }
}

/// The pending sign-in: the user types `user_code` on the page at `verification_uri`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// No answer from the sign-in server.
    Network {
        failure: Failure,
        detail: String,
    },
    /// The server said no. `message_fa` is its Persian message when it has one for users.
    Refused {
        code: String,
        message_fa: Option<String>,
    },
    /// The user did not confirm the code in time.
    Expired,
    BadResponse,
}

impl AuthError {
    pub fn user_message(&self) -> String {
        match self {
            AuthError::Network { failure, .. } => failure.sign_in_message(),
            AuthError::Refused {
                message_fa: Some(message),
                ..
            } => message.clone(),
            AuthError::Refused { .. } => "ورود انجام نشد؛ دوباره امتحان کنید.".to_string(),
            AuthError::Expired => "زمان ورود تمام شد؛ دوباره امتحان کنید.".to_string(),
            AuthError::BadResponse => "پاسخ ورود معتبر نبود؛ دوباره امتحان کنید.".to_string(),
        }
    }

    /// Stable name for the event log.
    pub fn code(&self) -> &'static str {
        match self {
            AuthError::Network { .. } => "network",
            AuthError::Refused { .. } => "refused",
            AuthError::Expired => "expired",
            AuthError::BadResponse => "bad_response",
        }
    }
}

/// A server message is shown only when it is plain Persian written for users: no Latin
/// letters and no digits (the rule of the Android app).
pub fn server_text(message: Option<&str>) -> Option<String> {
    let message = message?.trim();
    let has_persian = message
        .chars()
        .any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    let has_latin_or_digit = message
        .chars()
        .any(|c| c.is_ascii_alphanumeric() || ('۰'..='۹').contains(&c) || ('٠'..='٩').contains(&c));
    (has_persian && !has_latin_or_digit).then(|| message.to_string())
}

fn error_code(body: &Value) -> String {
    ["error", "error_code"]
        .iter()
        .find_map(|key| body.get(*key).and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

fn error_message_fa(body: &Value) -> Option<String> {
    let message = body.get("message")?;
    let text = message
        .as_str()
        .or_else(|| message.get("fa").and_then(Value::as_str));
    server_text(text)
}

fn refused(raw: &str) -> AuthError {
    let body: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    AuthError::Refused {
        code: error_code(&body),
        message_fa: error_message_fa(&body),
    }
}

/// Reads tokens from the OAuth answer (`access_token`, `refresh_token`) or the older
/// shape (`tokens.access`, `tokens.refresh`).
pub fn parse_tokens(raw: &str) -> Option<Tokens> {
    let root: Value = serde_json::from_str(raw).ok()?;
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let access = text(root.get("access_token"));
    if !access.is_empty() {
        return Some(Tokens {
            access,
            refresh: text(root.get("refresh_token")),
        });
    }
    let tokens = root.get("tokens")?;
    let access = text(tokens.get("access"));
    (!access.is_empty()).then(|| Tokens {
        access,
        refresh: text(tokens.get("refresh")),
    })
}

/// The payload of a JWT, unverified (the server verifies; the app only reads `exp` and a name).
pub fn jwt_payload(token: &str) -> Option<Value> {
    let part = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The `exp` claim in epoch seconds.
pub fn jwt_expiry(token: &str) -> Option<u64> {
    jwt_payload(token)?
        .get("exp")?
        .as_u64()
        .filter(|exp| *exp > 0)
}

/// A label for the signed-in account: name, phone or email. Shown in the window only.
pub fn display_name(token: &str) -> Option<String> {
    let payload = jwt_payload(token)?;
    ["name", "preferred_username", "phone_number", "email"]
        .iter()
        .filter_map(|key| payload.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

/// Step 1: ask for a code the user confirms in the browser.
pub async fn request_device_code<H: HttpForm>(
    http: &H,
    config: &AuthConfig,
) -> Result<DeviceCode, AuthError> {
    let form = [
        ("client_id", config.client_id.as_str()),
        ("scope", config.scopes.as_str()),
    ];
    let response = http
        .post_form(&config.device_url(), &form)
        .await
        .map_err(|e| AuthError::Network {
            failure: e.failure,
            detail: e.detail,
        })?;
    if !(200..300).contains(&response.status) {
        if response.status >= 500 {
            return Err(AuthError::Network {
                failure: from_http_status(response.status),
                detail: format!("device_authorization status {}", response.status),
            });
        }
        return Err(refused(&response.body));
    }
    let body: Value = serde_json::from_str(&response.body).map_err(|_| AuthError::BadResponse)?;
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let device_code = text("device_code");
    let user_code = text("user_code");
    let verification_uri = text("verification_uri");
    if device_code.is_empty() || user_code.is_empty() || !verification_uri.starts_with("https://") {
        return Err(AuthError::BadResponse);
    }
    let complete = text("verification_uri_complete");
    Ok(DeviceCode {
        device_code,
        user_code,
        verification_uri_complete: if complete.starts_with("https://") {
            complete
        } else {
            verification_uri.clone()
        },
        verification_uri,
        interval_secs: body
            .get("interval")
            .and_then(Value::as_u64)
            .unwrap_or(MIN_POLL_INTERVAL_SECS),
        expires_in_secs: body
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(600),
    })
}

/// Step 2: ask the token endpoint until the user has confirmed, refused, or the code expired.
///
/// `sleep` waits between the questions (injected for tests). `authorization_pending`
/// means "ask again"; `slow_down` adds five seconds to the wait. A network failure is
/// not the end: the next question may get through.
pub async fn poll_device_token<H, S, F>(
    http: &H,
    config: &AuthConfig,
    device: &DeviceCode,
    sleep: S,
) -> Result<Tokens, AuthError>
where
    H: HttpForm,
    S: Fn(Duration) -> F,
    F: Future<Output = ()>,
{
    let form = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("client_id", config.client_id.as_str()),
        ("device_code", device.device_code.as_str()),
    ];
    let mut delay = device.interval_secs.max(MIN_POLL_INTERVAL_SECS);
    let mut waited = 0u64;
    let mut last_network_error = None;
    while waited < device.expires_in_secs {
        sleep(Duration::from_secs(delay)).await;
        waited += delay;
        let response = match http.post_form(&config.token_url(), &form).await {
            Ok(response) => response,
            Err(e) => {
                last_network_error = Some(AuthError::Network {
                    failure: e.failure,
                    detail: e.detail,
                });
                continue;
            }
        };
        if (200..300).contains(&response.status) {
            return parse_tokens(&response.body).ok_or(AuthError::BadResponse);
        }
        if response.status >= 500 {
            last_network_error = Some(AuthError::Network {
                failure: from_http_status(response.status),
                detail: format!("token status {}", response.status),
            });
            continue;
        }
        let error = refused(&response.body);
        match &error {
            AuthError::Refused { code, .. } if code == "authorization_pending" => {}
            AuthError::Refused { code, .. } if code == "slow_down" => delay += SLOW_DOWN_STEP_SECS,
            AuthError::Refused { code, .. } if code == "expired_token" => {
                return Err(AuthError::Expired)
            }
            _ => return Err(error),
        }
    }
    Err(last_network_error.unwrap_or(AuthError::Expired))
}

/// Where the tokens are kept (the OS keychain in the app).
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<Tokens>, String>;
    fn save(&self, tokens: &Tokens) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenError {
    /// There is no usable sign-in: the user must sign in again. The store is cleared.
    SignedOut,
    /// The renewal did not get through; the sign-in is kept and a later try may work.
    Transient { failure: Failure, detail: String },
}

/// An access token good for at least a minute, renewed with the refresh token when needed.
///
/// Only a clear refusal by the sign-in server (400, 401, 403) signs the user out.
/// Network trouble never does.
pub async fn valid_access_token<H: HttpForm>(
    http: &H,
    config: &AuthConfig,
    store: &dyn TokenStore,
    now_secs: u64,
) -> Result<String, TokenError> {
    let transient = |detail: String| TokenError::Transient {
        failure: Failure::Unknown,
        detail,
    };
    let Some(tokens) = store
        .load()
        .map_err(|e| transient(format!("token store: {e}")))?
    else {
        return Err(TokenError::SignedOut);
    };
    let fresh =
        |token: &str| jwt_expiry(token).is_some_and(|exp| exp > now_secs + REFRESH_MARGIN_SECS);
    if fresh(&tokens.access) {
        return Ok(tokens.access);
    }
    if tokens.refresh.is_empty() {
        let _ = store.clear();
        return Err(TokenError::SignedOut);
    }
    let form = [
        ("grant_type", "refresh_token"),
        ("client_id", config.client_id.as_str()),
        ("refresh_token", tokens.refresh.as_str()),
    ];
    let response = http
        .post_form(&config.token_url(), &form)
        .await
        .map_err(|e| TokenError::Transient {
            failure: e.failure,
            detail: e.detail,
        })?;
    if matches!(response.status, 400 | 401 | 403) {
        let _ = store.clear();
        return Err(TokenError::SignedOut);
    }
    if !(200..300).contains(&response.status) {
        return Err(TokenError::Transient {
            failure: from_http_status(response.status),
            detail: format!("token status {}", response.status),
        });
    }
    let mut renewed = parse_tokens(&response.body).ok_or(TokenError::Transient {
        failure: Failure::ServerDown,
        detail: "token answer without an access token".to_string(),
    })?;
    if renewed.refresh.is_empty() {
        renewed.refresh = tokens.refresh;
    }
    // A keychain that cannot be written must not stop this dictation: the token is valid.
    let _ = store.save(&renewed);
    Ok(renewed.access)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{FormResponse, HttpError};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// One request: the URL and the form fields.
    type Asked = (String, Vec<(String, String)>);

    /// Answers in order, and remembers what was asked.
    struct FakeHttp {
        answers: Mutex<VecDeque<Result<FormResponse, HttpError>>>,
        asked: Mutex<Vec<Asked>>,
    }

    impl FakeHttp {
        fn new(answers: Vec<Result<FormResponse, HttpError>>) -> Self {
            Self {
                answers: Mutex::new(answers.into()),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl HttpForm for FakeHttp {
        async fn post_form(
            &self,
            url: &str,
            form: &[(&str, &str)],
        ) -> Result<FormResponse, HttpError> {
            let form = form
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            self.asked.lock().unwrap().push((url.to_string(), form));
            self.answers
                .lock()
                .unwrap()
                .pop_front()
                .expect("an unexpected request")
        }
    }

    fn answer(status: u16, body: &str) -> Result<FormResponse, HttpError> {
        Ok(FormResponse {
            status,
            body: body.to_string(),
        })
    }

    fn offline() -> Result<FormResponse, HttpError> {
        Err(HttpError {
            failure: Failure::NoInternet,
            detail: "dns".into(),
        })
    }

    fn config() -> AuthConfig {
        AuthConfig {
            usso_base: "https://sso.example/api/sso/v1".into(),
            client_id: "client".into(),
            scopes: "openid profile".into(),
        }
    }

    fn device(expires_in_secs: u64) -> DeviceCode {
        DeviceCode {
            device_code: "dev-1".into(),
            user_code: "ABCD-EFGH".into(),
            verification_uri: "https://getmirza.ir/auth/device".into(),
            verification_uri_complete: "https://getmirza.ir/auth/device?user_code=ABCD-EFGH".into(),
            interval_secs: 5,
            expires_in_secs,
        }
    }

    fn jwt(payload: &str) -> String {
        format!("h.{}.s", URL_SAFE_NO_PAD.encode(payload))
    }

    /// Runs the poll and returns its result with the waits it asked for.
    async fn poll(http: &FakeHttp, device: &DeviceCode) -> (Result<Tokens, AuthError>, Vec<u64>) {
        let sleeps = Mutex::new(Vec::new());
        let result = poll_device_token(http, &config(), device, |d| {
            sleeps.lock().unwrap().push(d.as_secs());
            async {}
        })
        .await;
        (result, sleeps.into_inner().unwrap())
    }

    const PENDING: &str = r#"{"message":{"en":"Pending","fa":"در انتظار تأیید"},"error_code":"authorization_pending","detail":"pending"}"#;

    #[tokio::test]
    async fn device_code_request_reads_the_usso_answer() {
        let http = FakeHttp::new(vec![answer(
            200,
            r#"{"device_code":"dev-1","user_code":"NEKS-QRSF","verification_uri":"https://getmirza.ir/auth/device","verification_uri_complete":"https://getmirza.ir/auth/device?user_code=NEKS-QRSF","expires_in":600,"interval":5}"#,
        )]);
        let code = request_device_code(&http, &config()).await.unwrap();
        assert_eq!(code.user_code, "NEKS-QRSF");
        assert_eq!(code.expires_in_secs, 600);
        assert_eq!(
            code.verification_uri_complete,
            "https://getmirza.ir/auth/device?user_code=NEKS-QRSF"
        );
        let (url, form) = &http.asked()[0];
        assert_eq!(
            url,
            "https://sso.example/api/sso/v1/oauth/device_authorization"
        );
        assert!(form.contains(&("client_id".into(), "client".into())));
        assert!(form.contains(&("scope".into(), "openid profile".into())));
    }

    #[tokio::test]
    async fn device_code_refusal_carries_the_persian_message() {
        let http = FakeHttp::new(vec![answer(
            400,
            r#"{"message":{"en":"Client is not allowed to use device code.","fa":"این ابزار اجازه ورود با کد دستگاه را ندارد."},"error_code":"unauthorized_client","detail":"Client is not allowed to use device_code grant"}"#,
        )]);
        let error = request_device_code(&http, &config()).await.unwrap_err();
        assert_eq!(
            error.user_message(),
            "این ابزار اجازه ورود با کد دستگاه را ندارد."
        );
        assert_eq!(error.code(), "refused");
    }

    #[tokio::test]
    async fn a_link_that_is_not_https_is_not_opened() {
        let http = FakeHttp::new(vec![answer(
            200,
            r#"{"device_code":"d","user_code":"u","verification_uri":"file:///etc/passwd","expires_in":600}"#,
        )]);
        assert_eq!(
            request_device_code(&http, &config()).await,
            Err(AuthError::BadResponse)
        );
    }

    #[tokio::test]
    async fn polls_until_the_user_confirms() {
        let http = FakeHttp::new(vec![
            answer(400, PENDING),
            answer(400, r#"{"error":"slow_down"}"#),
            offline(),
            answer(
                200,
                r#"{"access_token":"a","refresh_token":"r","token_type":"Bearer"}"#,
            ),
        ]);
        let (result, sleeps) = poll(&http, &device(600)).await;
        assert_eq!(
            result.unwrap(),
            Tokens {
                access: "a".into(),
                refresh: "r".into()
            }
        );
        // slow_down adds five seconds; a network failure only means "ask again".
        assert_eq!(sleeps, vec![5, 5, 10, 10]);
        let (url, form) = &http.asked()[0];
        assert_eq!(url, "https://sso.example/api/sso/v1/oauth/token");
        assert!(form.contains(&(
            "grant_type".into(),
            "urn:ietf:params:oauth:grant-type:device_code".into()
        )));
        assert!(form.contains(&("device_code".into(), "dev-1".into())));
    }

    #[tokio::test]
    async fn stops_when_the_user_refuses() {
        let http = FakeHttp::new(vec![answer(
            400,
            r#"{"error_code":"access_denied","message":{"fa":"ورود رد شد.","en":"Denied"}}"#,
        )]);
        let (result, _) = poll(&http, &device(600)).await;
        assert_eq!(result.unwrap_err().user_message(), "ورود رد شد.");
    }

    #[tokio::test]
    async fn gives_up_when_the_code_expires() {
        let http = FakeHttp::new(vec![answer(400, PENDING), answer(400, PENDING)]);
        let (result, sleeps) = poll(&http, &device(10)).await;
        assert_eq!(result, Err(AuthError::Expired));
        assert_eq!(sleeps, vec![5, 5]);

        let http = FakeHttp::new(vec![answer(400, r#"{"error":"expired_token"}"#)]);
        assert_eq!(poll(&http, &device(600)).await.0, Err(AuthError::Expired));
    }

    #[tokio::test]
    async fn offline_for_the_whole_wait_says_no_internet() {
        let http = FakeHttp::new(vec![offline(), offline()]);
        let (result, _) = poll(&http, &device(10)).await;
        assert_eq!(
            result.unwrap_err().user_message(),
            "ورود انجام نشد. اینترنت وصل نیست؛ وقتی وصل شد دوباره امتحان کنید."
        );
    }

    #[test]
    fn only_plain_persian_server_text_is_shown() {
        assert_eq!(
            server_text(Some(" ورود رد شد. ")),
            Some("ورود رد شد.".into())
        );
        assert_eq!(server_text(Some("Invalid client_id")), None);
        assert_eq!(server_text(Some("خطای سرور (۴۰۳)")), None);
        assert_eq!(server_text(Some("")), None);
        assert_eq!(server_text(None), None);
    }

    #[test]
    fn reads_both_token_shapes() {
        assert_eq!(
            parse_tokens(r#"{"tokens":{"access":"a","refresh":"r"}}"#),
            Some(Tokens {
                access: "a".into(),
                refresh: "r".into()
            })
        );
        assert_eq!(
            parse_tokens(r#"{"access_token":"a"}"#),
            Some(Tokens {
                access: "a".into(),
                refresh: String::new()
            })
        );
        assert_eq!(parse_tokens(r#"{"detail":"no"}"#), None);
        assert_eq!(parse_tokens("<html>"), None);
    }

    #[test]
    fn reads_expiry_and_a_name_from_the_token() {
        let token =
            jwt(r#"{"exp":1800000000,"sub":"u_1","name":" مهسا ","email":"m@example.com"}"#);
        assert_eq!(jwt_expiry(&token), Some(1_800_000_000));
        assert_eq!(display_name(&token), Some("مهسا".into()));
        assert_eq!(
            display_name(&jwt(r#"{"sub":"u_1","phone_number":"+98912"}"#)),
            Some("+98912".into())
        );
        assert_eq!(display_name(&jwt(r#"{"sub":"u_1"}"#)), None);
        assert_eq!(jwt_expiry("not-a-token"), None);
    }

    #[test]
    fn tokens_do_not_print() {
        let tokens = Tokens {
            access: "secret-a".into(),
            refresh: "secret-r".into(),
        };
        assert_eq!(format!("{tokens:?}"), "Tokens(..)");
    }

    #[derive(Default)]
    struct MemoryStore {
        tokens: Mutex<Option<Tokens>>,
    }

    impl MemoryStore {
        fn with(access: &str, refresh: &str) -> Self {
            let tokens = Tokens {
                access: access.into(),
                refresh: refresh.into(),
            };
            Self {
                tokens: Mutex::new(Some(tokens)),
            }
        }

        fn get(&self) -> Option<Tokens> {
            self.tokens.lock().unwrap().clone()
        }
    }

    impl TokenStore for MemoryStore {
        fn load(&self) -> Result<Option<Tokens>, String> {
            Ok(self.get())
        }
        fn save(&self, tokens: &Tokens) -> Result<(), String> {
            *self.tokens.lock().unwrap() = Some(tokens.clone());
            Ok(())
        }
        fn clear(&self) -> Result<(), String> {
            *self.tokens.lock().unwrap() = None;
            Ok(())
        }
    }

    const NOW: u64 = 1_700_000_000;

    fn token_expiring_in(secs: i64) -> String {
        jwt(&format!(r#"{{"exp":{}}}"#, NOW as i64 + secs))
    }

    #[tokio::test]
    async fn a_fresh_token_is_used_without_a_request() {
        let access = token_expiring_in(600);
        let store = MemoryStore::with(&access, "r");
        let http = FakeHttp::new(vec![]);
        assert_eq!(
            valid_access_token(&http, &config(), &store, NOW).await,
            Ok(access)
        );
    }

    #[tokio::test]
    async fn a_token_about_to_expire_is_renewed_and_saved() {
        let store = MemoryStore::with(&token_expiring_in(30), "r-old");
        let renewed = token_expiring_in(3600);
        let http = FakeHttp::new(vec![answer(
            200,
            &format!(r#"{{"access_token":"{renewed}"}}"#),
        )]);
        assert_eq!(
            valid_access_token(&http, &config(), &store, NOW).await,
            Ok(renewed.clone())
        );
        // The server sent no new refresh token: the old one is kept.
        assert_eq!(
            store.get(),
            Some(Tokens {
                access: renewed,
                refresh: "r-old".into()
            })
        );
        let (url, form) = &http.asked()[0];
        assert_eq!(url, "https://sso.example/api/sso/v1/oauth/token");
        assert!(form.contains(&("grant_type".into(), "refresh_token".into())));
        assert!(form.contains(&("refresh_token".into(), "r-old".into())));
    }

    #[tokio::test]
    async fn a_refused_renewal_signs_out() {
        for status in [400, 401, 403] {
            let store = MemoryStore::with(&token_expiring_in(-10), "r");
            let http = FakeHttp::new(vec![answer(status, r#"{"error":"invalid_grant"}"#)]);
            assert_eq!(
                valid_access_token(&http, &config(), &store, NOW).await,
                Err(TokenError::SignedOut)
            );
            assert_eq!(store.get(), None);
        }
    }

    #[tokio::test]
    async fn network_trouble_keeps_the_sign_in() {
        let store = MemoryStore::with(&token_expiring_in(-10), "r");
        let http = FakeHttp::new(vec![offline(), answer(503, "")]);
        assert!(matches!(
            valid_access_token(&http, &config(), &store, NOW).await,
            Err(TokenError::Transient {
                failure: Failure::NoInternet,
                ..
            })
        ));
        assert!(matches!(
            valid_access_token(&http, &config(), &store, NOW).await,
            Err(TokenError::Transient {
                failure: Failure::ServerDown,
                ..
            })
        ));
        assert!(store.get().is_some());
    }

    #[tokio::test]
    async fn no_tokens_or_no_refresh_token_means_signed_out() {
        let http = FakeHttp::new(vec![]);
        let empty = MemoryStore::default();
        assert_eq!(
            valid_access_token(&http, &config(), &empty, NOW).await,
            Err(TokenError::SignedOut)
        );
        let no_refresh = MemoryStore::with(&token_expiring_in(-10), "");
        assert_eq!(
            valid_access_token(&http, &config(), &no_refresh, NOW).await,
            Err(TokenError::SignedOut)
        );
        assert_eq!(no_refresh.get(), None);
    }
}

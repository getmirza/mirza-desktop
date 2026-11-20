//! The requests of online dictation besides the live socket, with the user's access
//! token. Every request has its own time limit, and no error keeps the server's text.

use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use serde_json::{json, Value};

use crate::auth::server_text;
use crate::errors::{from_http_status, Failure};
use crate::http::{HttpError, ReqwestForm};
use crate::recent::{parse_history, HistoryItem, HISTORY_ASKED};
use crate::subscription::Subscription;

const SHORT_WAIT: Duration = Duration::from_secs(20);
/// The longest wait for the cleaned text; after it the text is inserted as it was said.
pub const CLEANUP_WAIT: Duration = Duration::from_secs(8);

/// A request to the Mirza service failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub failure: Failure,
    /// The HTTP status, when the server answered.
    pub status: Option<u16>,
    /// The server's own Persian sentence, when it wrote one for users.
    pub message_fa: Option<String>,
    /// Technical detail for the log: the request's name and what went wrong.
    pub detail: String,
}

impl ApiError {
    fn answer(name: &str, what: &str) -> Self {
        Self {
            failure: Failure::ServerDown,
            status: None,
            message_fa: None,
            detail: format!("{name}: {what}"),
        }
    }

    /// Why it failed and what to do, for the user.
    pub fn why(&self) -> String {
        self.message_fa
            .clone()
            .unwrap_or_else(|| self.failure.why_fa().to_string())
    }
}

/// What the user reads when the cleanup failed and the text went in as it was said
/// (the Android keyboard's sentences).
pub fn cleanup_failed_fa(error: &ApiError) -> String {
    match error.failure {
        Failure::Slow => "بازنویسی دیر شد؛ متن خام درج شد.".to_string(),
        failure => format!("بازنویسی نشد و متن خام درج شد. {}", failure.why_fa()),
    }
}

/// The Persian sentence of an error answer (`message.fa` or `detail`), when it has one.
fn message_fa(body: &str) -> Option<String> {
    let json: Value = serde_json::from_str(body).ok()?;
    let text = json
        .get("message")
        .and_then(|message| message.get("fa"))
        .and_then(Value::as_str)
        .or_else(|| json.get("detail").and_then(Value::as_str));
    server_text(text)
}

/// An answer with a status outside 200 to 299.
fn refused(name: &str, status: u16, body: &str) -> ApiError {
    ApiError {
        failure: from_http_status(status),
        status: Some(status),
        message_fa: message_fa(body),
        detail: format!("{name}: status {status}"),
    }
}

/// The requests of one signed-in user.
pub struct Api<'a> {
    pub http: &'a ReqwestForm,
    /// `https://getmirza.ir/api/ai/v1`
    pub api_base: &'a str,
    pub token: &'a str,
}

impl Api<'_> {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_base.trim_end_matches('/'))
    }

    /// Sends `request` with the user's token; `Ok` is the status and body of any answer.
    async fn send(
        &self,
        name: &str,
        request: reqwest::RequestBuilder,
        wait: Duration,
    ) -> Result<(u16, String), ApiError> {
        let request = request.bearer_auth(self.token).timeout(wait);
        match self.http.send(request).await {
            Ok(response) => Ok((response.status, response.body)),
            Err(HttpError { failure, detail }) => Err(ApiError {
                failure,
                status: None,
                message_fa: None,
                detail: format!("{name}: {detail}"),
            }),
        }
    }

    /// The same, with every status outside 200 to 299 as an error.
    async fn call(
        &self,
        name: &str,
        request: reqwest::RequestBuilder,
        wait: Duration,
    ) -> Result<String, ApiError> {
        let (status, body) = self.send(name, request, wait).await?;
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(refused(name, status, &body))
        }
    }

    /// `https://getmirza.ir` for an API base of `https://getmirza.ir/api/ai/v1`.
    fn site(&self) -> &str {
        match self.api_base.find("/api/") {
            Some(at) => &self.api_base[..at],
            None => self.api_base.trim_end_matches('/'),
        }
    }

    /// The payment page of one dictation package bought on the site
    /// (`POST /api/shop/v1/keyboard/purchases`). The browser opens it; once paid, the shop
    /// adds the package's hours. Only an `https` link is accepted.
    pub async fn purchase_link(&self, sku: &str) -> Result<String, ApiError> {
        let name = "purchase";
        let request = self
            .http
            .client()
            .post(format!("{}/api/shop/v1/keyboard/purchases", self.site()))
            .header(CONTENT_TYPE, "application/json")
            .body(json!({ "sku": sku }).to_string());
        let body = self.call(name, request, SHORT_WAIT).await?;
        serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|json| json.get("redirect_url")?.as_str().map(str::to_string))
            .filter(|link| link.starts_with("https://"))
            .ok_or_else(|| ApiError::answer(name, "no payment link"))
    }

    /// The dictated text with its spelling and sentences put right
    /// (`POST /dictation/cleanup`). `mode` is `speed` or `accuracy`; `task_uid` is the
    /// live transcription the text came from. An answer later than `wait` is an error
    /// ([`Failure::Slow`]), and so is an empty text: the caller then keeps the raw text.
    pub async fn cleanup(
        &self,
        text: &str,
        mode: &str,
        task_uid: Option<&str>,
        wait: Duration,
    ) -> Result<String, ApiError> {
        let name = "cleanup";
        let mut body = json!({ "text": text, "mode": mode });
        if let Some(task_uid) = task_uid {
            body["transcribe_task_uid"] = Value::from(task_uid);
        }
        let request = self
            .http
            .client()
            .post(self.url("/dictation/cleanup"))
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        let answer = self.call(name, request, wait).await?;
        serde_json::from_str::<Value>(&answer)
            .ok()
            .and_then(|json| {
                json.get("text")?
                    .as_str()
                    .map(|text| text.trim().to_string())
            })
            .filter(|cleaned| !cleaned.is_empty())
            .ok_or_else(|| ApiError::answer(name, "answer without a text"))
    }

    /// The account's last dictations (`GET /dictation/history`).
    pub async fn history(&self) -> Result<Vec<HistoryItem>, ApiError> {
        let name = "history";
        let path = format!("/dictation/history?limit={HISTORY_ASKED}&scope=dictation");
        let request = self.http.client().get(self.url(&path));
        let body = self.call(name, request, SHORT_WAIT).await?;
        parse_history(&body).ok_or_else(|| ApiError::answer(name, "answer not read"))
    }

    /// The dictation subscription: hours left and live dictations. `None` while the
    /// server cannot read it (503 `subscription_unavailable`): the app then shows nothing.
    pub async fn subscription(&self) -> Result<Option<Subscription>, ApiError> {
        let name = "subscription";
        let request = self.http.client().get(self.url("/dictation/subscription"));
        let (status, body) = self.send(name, request, SHORT_WAIT).await?;
        if status == 503 {
            let code = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|json| json.get("error_code")?.as_str().map(str::to_string));
            if code.as_deref() == Some("subscription_unavailable") {
                return Ok(None);
            }
        }
        if !(200..300).contains(&status) {
            return Err(refused(name, status, &body));
        }
        Subscription::parse(&body)
            .map(Some)
            .ok_or_else(|| ApiError::answer(name, "answer not read"))
    }
}

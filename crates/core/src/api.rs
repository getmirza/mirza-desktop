//! The requests of online dictation besides the live socket, with the user's access
//! token. Every request has its own time limit, and no error keeps the server's text.

use std::time::Duration;

use serde_json::Value;

use crate::auth::server_text;
use crate::errors::{from_http_status, Failure};
use crate::http::{HttpError, ReqwestForm};
use crate::subscription::Subscription;

const SHORT_WAIT: Duration = Duration::from_secs(20);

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

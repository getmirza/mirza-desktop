//! Form posts to the sign-in server, behind a trait so the sign-in logic is tested without a network.

use std::future::Future;
use std::time::Duration;

use crate::errors::Failure;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormResponse {
    pub status: u16,
    pub body: String,
}

/// The request did not get an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub failure: Failure,
    /// Technical detail for the log (no user data).
    pub detail: String,
}

pub trait HttpForm: Send + Sync {
    fn post_form(
        &self,
        url: &str,
        form: &[(&str, &str)],
    ) -> impl Future<Output = Result<FormResponse, HttpError>> + Send;
}

/// The real client.
pub struct ReqwestForm {
    client: reqwest::Client,
}

impl ReqwestForm {
    pub fn new() -> Result<Self, String> {
        crate::install_tls_provider();
        let client = reqwest::Client::builder()
            .user_agent(crate::config::USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    pub(crate) fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Sends a request built on [`Self::client`] and reads the whole answer.
    pub(crate) async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<FormResponse, HttpError> {
        let fail = |e: reqwest::Error| HttpError {
            failure: classify(&e),
            detail: e.without_url().to_string(),
        };
        let response = request.send().await.map_err(fail)?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(fail)?;
        Ok(FormResponse { status, body })
    }
}

fn classify(error: &reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Slow
    } else if error.is_connect() {
        Failure::NoInternet
    } else {
        Failure::Cut
    }
}

impl HttpForm for ReqwestForm {
    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<FormResponse, HttpError> {
        let fail = |e: reqwest::Error| HttpError {
            failure: classify(&e),
            // without_url: the detail is logged, and a URL may carry a query.
            detail: e.without_url().to_string(),
        };
        let response = self
            .client
            .post(url)
            .form(form)
            .send()
            .await
            .map_err(fail)?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(fail)?;
        Ok(FormResponse { status, body })
    }
}

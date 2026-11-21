//! One dictation over the live socket: open, send the config, stream the microphone
//! audio, say "end" when the user stops, and collect the text until the server says
//! it is finished.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{sleep_until, timeout, timeout_at, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, USER_AGENT};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::errors::{from_close_code, from_server_error, from_ws_error, Failure};
use crate::log::Field;
use crate::protocol::{
    parse_server_message, realtime_config_json, realtime_url, ServerMessage, BYTES_PER_SECOND,
    END_MESSAGE, SAMPLE_RATE,
};
use crate::transcript::TranscriptAccumulator;

/// Audio is sent in blocks of at least 100 ms, as the Android keyboard does.
pub const FRAME_BYTES: usize = (SAMPLE_RATE as usize / 10) * 2;
/// The longest wait for the last words after the user stops.
pub const FINISH_WAIT_CAP: Duration = Duration::from_secs(30);
const DEFAULT_FINISH_GRACE: Duration = Duration::from_millis(1500);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// After a failed send, how long to look for the server's reason (an error message or a close code).
const CAUSE_WAIT: Duration = Duration::from_millis(500);
const CLOSE_WAIT: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct SessionParams {
    pub url: String,
    pub token: String,
    pub config_json: String,
    pub connect_timeout: Duration,
    /// The shortest wait for `finished` after the user stops; see [`finish_wait`].
    pub finish_grace: Duration,
}

impl SessionParams {
    /// A dictation against `api_base`. `session_id` is sent as `attempt_id`, so the server
    /// charges the dictation once and its records carry the id of the local log.
    pub fn dictation(api_base: &str, token: &str, session_id: &str) -> Self {
        Self::dictation_in(api_base, token, session_id, &[])
    }

    /// [`Self::dictation`] with the languages the user speaks (`language_hints`); none
    /// means Persian and English.
    pub fn dictation_in(
        api_base: &str,
        token: &str,
        session_id: &str,
        language_hints: &[&str],
    ) -> Self {
        Self {
            url: realtime_url(api_base),
            token: token.to_string(),
            config_json: realtime_config_json(SAMPLE_RATE, language_hints, Some(session_id)),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            finish_grace: DEFAULT_FINISH_GRACE,
        }
    }
}

/// What the app shows while the dictation runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// The socket is open and the config is sent.
    Opened,
    /// The text so far (settled words and the tail). For the screen only.
    Live(String),
}

/// How the server said this dictation is paid (its `session` message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidFrom {
    /// `subscription` or `coin`.
    pub billing: String,
    pub seconds_left: Option<u64>,
    /// Why not the subscription: `session_limit`, `no_seconds`, `attempt`, `unavailable`.
    pub reason: Option<String>,
}

/// What one live link reports while it runs: the session events, and how it is paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    Session(SessionEvent),
    Paid(PaidFrom),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// The server turned all the audio into text.
    Finished,
    /// The server did not say `finished` in time; the text so far is used.
    FinishTimeout,
    /// The server closed the socket normally while the last words were awaited.
    Closed,
    Failed(Failure),
}

impl SessionEnd {
    pub fn name(self) -> &'static str {
        match self {
            SessionEnd::Finished => "finished",
            SessionEnd::FinishTimeout => "finish_timeout",
            SessionEnd::Closed => "closed",
            SessionEnd::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutcome {
    /// The dictated text, trimmed. It may hold text even when the session failed:
    /// what was recognised is never thrown away.
    pub text: String,
    pub end: SessionEnd,
    /// Bytes of audio taken from the microphone channel.
    pub audio_bytes: u64,
    /// Whether the socket was opened.
    pub opened: bool,
    /// How the server said the session is paid: `subscription`, `coin`, or nothing.
    pub billing: Option<&'static str>,
    /// Technical detail of a failure, for the log.
    pub detail: Option<String>,
}

impl SessionOutcome {
    /// A dictation that failed before the socket was opened (no sign-in, no network).
    pub fn not_started(failure: Failure, detail: String) -> Self {
        Self {
            text: String::new(),
            end: SessionEnd::Failed(failure),
            audio_bytes: 0,
            opened: false,
            billing: None,
            detail: Some(detail),
        }
    }

    pub fn failure(&self) -> Option<Failure> {
        match self.end {
            SessionEnd::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    /// The fields of the `dictation_end` log event: sizes and names, never the text.
    pub fn log_fields(&self) -> Vec<(&'static str, Field)> {
        let mut fields = vec![
            ("end", Field::Name(self.end.name())),
            ("opened", Field::Bool(self.opened)),
            (
                "audio_ms",
                Field::Int((self.audio_bytes * 1000 / BYTES_PER_SECOND) as i64),
            ),
            ("text_chars", Field::Int(self.text.chars().count() as i64)),
        ];
        if let Some(failure) = self.failure() {
            fields.push(("failure", Field::Name(failure.code())));
        }
        if let Some(billing) = self.billing {
            fields.push(("billing", Field::Name(billing)));
        }
        if let Some(detail) = &self.detail {
            fields.push(("detail", Field::Detail(detail.clone())));
        }
        fields
    }
}

/// The end of one live link: the session's outcome and what only the online service has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkOutcome {
    pub session: SessionOutcome,
    /// The server's id of the transcription (in `finished`), for the cleanup request.
    pub task_uid: Option<String>,
}

impl From<SessionOutcome> for LinkOutcome {
    fn from(session: SessionOutcome) -> Self {
        Self {
            session,
            task_uid: None,
        }
    }
}

/// How long to wait for `finished` after the user stops. Recognition can run seconds
/// behind the microphone on a long dictation, so the wait grows with the recording:
/// the grace plus half the recorded time, at most 30 s (the rule of the Android keyboard).
pub fn finish_wait(grace: Duration, audio_bytes: u64) -> Duration {
    let recorded = Duration::from_millis(audio_bytes * 1000 / BYTES_PER_SECOND);
    (grace + recorded / 2).min(grace.max(FINISH_WAIT_CAP))
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Reader<F> {
    transcript: TranscriptAccumulator,
    on_event: F,
    billing: Option<&'static str>,
    task_uid: Option<String>,
    detail: Option<String>,
    /// True once "end" was sent: a normal close is then an ending, not a break.
    ending: bool,
}

impl<F: FnMut(LinkEvent)> Reader<F> {
    /// Handles one thing read from the socket; `Some` ends the session.
    fn incoming(&mut self, message: Option<Result<Message, WsError>>) -> Option<SessionEnd> {
        match message {
            Some(Ok(Message::Text(raw))) => self.server_message(parse_server_message(raw.as_str())),
            Some(Ok(Message::Close(frame))) => {
                let code = frame.map(|f| u16::from(f.code));
                if let Some(failure) = code.and_then(from_close_code) {
                    self.detail = Some(format!("close code {}", code.unwrap_or_default()));
                    return Some(SessionEnd::Failed(failure));
                }
                Some(self.closed(format!("closed with code {}", code.unwrap_or_default())))
            }
            Some(Ok(_)) => None,
            Some(Err(error)) => {
                self.detail = Some(error.to_string());
                Some(SessionEnd::Failed(from_ws_error(&error, true)))
            }
            None => Some(self.closed("socket ended without a close".to_string())),
        }
    }

    fn closed(&mut self, detail: String) -> SessionEnd {
        if self.ending {
            SessionEnd::Closed
        } else {
            self.detail = Some(detail);
            SessionEnd::Failed(Failure::Cut)
        }
    }

    fn server_message(&mut self, message: ServerMessage) -> Option<SessionEnd> {
        match message {
            ServerMessage::Partial(_) | ServerMessage::Final(_) => {
                self.transcript.apply(&message);
                (self.on_event)(LinkEvent::Session(SessionEvent::Live(
                    self.transcript.live_text(),
                )));
                None
            }
            ServerMessage::Finished { task_uid } => {
                self.task_uid = task_uid;
                Some(SessionEnd::Finished)
            }
            ServerMessage::Session {
                billing,
                seconds_left,
                reason,
            } => {
                self.billing = Some(match billing.as_str() {
                    "subscription" => "subscription",
                    "coin" => "coin",
                    _ => "other",
                });
                (self.on_event)(LinkEvent::Paid(PaidFrom {
                    billing,
                    seconds_left,
                    reason,
                }));
                None
            }
            ServerMessage::Error(error) => {
                self.detail = Some(format!(
                    "server error error_code={} code={} detail={}",
                    error.error_code.as_deref().unwrap_or("-"),
                    error.code.as_deref().unwrap_or("-"),
                    error.detail
                ));
                Some(SessionEnd::Failed(from_server_error(&error)))
            }
            ServerMessage::Unknown => None,
        }
    }

    /// A send failed: the server may already have said why (no credit, sign-in refused)
    /// in a message that is still unread.
    async fn cause_of_break(&mut self, socket: &mut Socket, error: WsError) -> SessionEnd {
        let until = Instant::now() + CAUSE_WAIT;
        // A close here is the break itself, whatever was sent before.
        self.ending = false;
        loop {
            match timeout_at(until, socket.next()).await {
                Ok(message) => {
                    if let Some(end) = self.incoming(message) {
                        return end;
                    }
                }
                Err(_) => {
                    self.detail = Some(error.to_string());
                    return SessionEnd::Failed(Failure::Cut);
                }
            }
        }
    }
}

fn request(
    params: &SessionParams,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, String> {
    let mut request = params
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let bearer = HeaderValue::from_str(&format!("Bearer {}", params.token))
        .map_err(|_| "the token is not a valid header value".to_string())?;
    request.headers_mut().insert(AUTHORIZATION, bearer);
    request.headers_mut().insert(
        USER_AGENT,
        HeaderValue::from_static(crate::config::USER_AGENT),
    );
    Ok(request)
}

/// Runs one dictation to its end.
///
/// `audio` carries PCM s16le 16 kHz mono blocks from the microphone; audio that arrives
/// while the socket is still opening waits in the channel and is sent first. Closing the
/// channel (dropping its sender) means the user stopped. `on_event` is called on the
/// task that runs this future.
pub async fn run_session(
    params: SessionParams,
    audio: UnboundedReceiver<Vec<u8>>,
    mut on_event: impl FnMut(SessionEvent),
) -> SessionOutcome {
    let on_link_event = |event| {
        if let LinkEvent::Session(event) = event {
            on_event(event)
        }
    };
    run_link(params, audio, on_link_event).await.session
}

/// [`run_session`], and also what the online service says besides the words: how the
/// dictation is paid (an event) and the id of the transcription (in the outcome).
pub async fn run_link(
    params: SessionParams,
    mut audio: UnboundedReceiver<Vec<u8>>,
    on_event: impl FnMut(LinkEvent),
) -> LinkOutcome {
    crate::install_tls_provider();
    let request = match request(&params) {
        Ok(request) => request,
        Err(detail) => return SessionOutcome::not_started(Failure::Unknown, detail).into(),
    };
    let mut socket = match timeout(params.connect_timeout, connect_async(request)).await {
        Err(_) => {
            return SessionOutcome::not_started(Failure::Slow, "connect timed out".to_string())
                .into()
        }
        Ok(Err(error)) => {
            return SessionOutcome::not_started(from_ws_error(&error, false), error.to_string())
                .into()
        }
        Ok(Ok((socket, _))) => socket,
    };

    let mut reader = Reader {
        transcript: TranscriptAccumulator::new(),
        on_event,
        billing: None,
        task_uid: None,
        detail: None,
        ending: false,
    };
    let mut audio_bytes = 0u64;
    let mut pending: Vec<u8> = Vec::with_capacity(FRAME_BYTES * 2);
    let mut deadline = Instant::now();

    let end = 'session: {
        if let Err(error) = socket.send(Message::text(params.config_json.clone())).await {
            break 'session reader.cause_of_break(&mut socket, error).await;
        }
        (reader.on_event)(LinkEvent::Session(SessionEvent::Opened));
        loop {
            tokio::select! {
                chunk = audio.recv(), if !reader.ending => {
                    let sent = match chunk {
                        Some(bytes) => {
                            audio_bytes += bytes.len() as u64;
                            pending.extend_from_slice(&bytes);
                            if pending.len() >= FRAME_BYTES {
                                socket.send(Message::binary(std::mem::take(&mut pending))).await
                            } else {
                                Ok(())
                            }
                        }
                        None => {
                            // The user stopped: the rest of the audio, then "end".
                            reader.ending = true;
                            deadline = Instant::now() + finish_wait(params.finish_grace, audio_bytes);
                            let mut sent = Ok(());
                            if !pending.is_empty() {
                                sent = socket.send(Message::binary(std::mem::take(&mut pending))).await;
                            }
                            match sent {
                                Ok(()) => socket.send(Message::text(END_MESSAGE)).await,
                                error => error,
                            }
                        }
                    };
                    if let Err(error) = sent {
                        break 'session reader.cause_of_break(&mut socket, error).await;
                    }
                }
                message = socket.next() => {
                    if let Some(end) = reader.incoming(message) {
                        break 'session end;
                    }
                }
                _ = sleep_until(deadline), if reader.ending => break 'session SessionEnd::FinishTimeout,
            }
        }
    };

    // Best effort: the outcome does not depend on a clean close.
    let _ = timeout(CLOSE_WAIT, socket.close(None)).await;
    LinkOutcome {
        session: SessionOutcome {
            text: reader.transcript.live_text().trim().to_string(),
            end,
            audio_bytes,
            opened: true,
            billing: reader.billing,
            detail: reader.detail,
        },
        task_uid: reader.task_uid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_for_the_last_words_grows_with_the_recording() {
        let grace = Duration::from_millis(1500);
        assert_eq!(finish_wait(grace, 0), grace);
        // 10 s of audio: the grace plus 5 s.
        assert_eq!(
            finish_wait(grace, 10 * BYTES_PER_SECOND),
            Duration::from_millis(6500)
        );
        // Never more than 30 s.
        assert_eq!(
            finish_wait(grace, 600 * BYTES_PER_SECOND),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn a_dictation_sends_its_session_id_as_the_attempt() {
        let params = SessionParams::dictation("https://getmirza.ir/api/ai/v1", "t", "id-1");
        assert_eq!(
            params.url,
            "wss://getmirza.ir/api/ai/v1/transcribes/realtime"
        );
        let config: serde_json::Value = serde_json::from_str(&params.config_json).unwrap();
        assert_eq!(config["attempt_id"], "id-1");
        assert_eq!(config["purpose"], "dictation");
        assert_eq!(config["sample_rate"], 16000);
    }

    #[test]
    fn a_dictation_tells_the_server_the_spoken_language() {
        use crate::settings::SpokenLanguage;
        let hints = |language: SpokenLanguage| {
            let params =
                SessionParams::dictation_in("http://h/api/ai/v1", "t", "id-1", language.hints());
            let config: serde_json::Value = serde_json::from_str(&params.config_json).unwrap();
            assert_eq!(config["attempt_id"], "id-1");
            config["language_hints"].clone()
        };
        assert_eq!(
            hints(SpokenLanguage::PersianAndEnglish),
            serde_json::json!(["fa", "en"])
        );
        assert_eq!(hints(SpokenLanguage::Persian), serde_json::json!(["fa"]));
        assert_eq!(hints(SpokenLanguage::English), serde_json::json!(["en"]));
    }

    #[test]
    fn a_token_that_cannot_be_a_header_is_refused_before_connecting() {
        let params = SessionParams::dictation("http://127.0.0.1:9", "bad\ntoken", "id-1");
        assert!(request(&params).is_err());
    }
}

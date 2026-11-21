//! The live transcription socket (`WS /transcribes/realtime` of the AI toolkit).
//!
//! Client: one JSON config as the first text frame, then raw audio as binary frames,
//! then the text frame `{"type":"end"}`. Server: JSON text frames, see [`ServerMessage`].

use serde_json::{json, Value};

/// The audio the app sends: 16 kHz, mono, signed 16-bit little-endian PCM.
pub const SAMPLE_RATE: u32 = 16_000;
pub const BYTES_PER_SECOND: u64 = SAMPLE_RATE as u64 * 2;
/// Sent when the user stops: the server answers with the last words and `finished`.
pub const END_MESSAGE: &str = r#"{"type":"end"}"#;
/// Tells the server this is a dictation, so it can be paid from the dictation subscription.
pub const PURPOSE_DICTATION: &str = "dictation";
pub const DEFAULT_LANGUAGE_HINTS: [&str; 2] = ["fa", "en"];

/// Close codes of the server.
pub const CLOSE_UNAUTHORIZED: u16 = 4401;
pub const CLOSE_PAYMENT_REQUIRED: u16 = 4402;
pub const CLOSE_FORBIDDEN: u16 = 4403;

/// The session config, the first message on the socket.
///
/// The same fields the Android keyboard sends, plus `"purpose":"dictation"`.
/// `attempt_id` lets the server charge one dictation once; like the keyboard, no
/// `attempt_mode` is sent with it. Empty `language_hints` become `["fa","en"]`.
pub fn realtime_config_json(
    sample_rate: u32,
    language_hints: &[&str],
    attempt_id: Option<&str>,
) -> String {
    let hints: &[&str] = if language_hints.is_empty() {
        &DEFAULT_LANGUAGE_HINTS
    } else {
        language_hints
    };
    let mut config = json!({
        "audio_format": "pcm_s16le",
        "sample_rate": sample_rate,
        "num_channels": 1,
        "language_hints": hints,
        "enable_endpoint_detection": true,
        "purpose": PURPOSE_DICTATION,
    });
    if let Some(id) = attempt_id {
        config["attempt_id"] = Value::from(id);
    }
    config.to_string()
}

/// `https://host/api/ai/v1` becomes `wss://host/api/ai/v1/transcribes/realtime`.
pub fn realtime_url(api_base: &str) -> String {
    let base = api_base.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    };
    format!("{ws}/transcribes/realtime")
}

/// An `error` message. `error_code` is the billing refusal (`insufficient_quota`,
/// `subscription_exhausted`); `code` is the technical kind (`provider_error`,
/// `internal_error`, `audio_buffer_limit`, `invalid_control`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerError {
    pub error_code: Option<String>,
    pub code: Option<String>,
    pub retryable: Option<bool>,
    pub detail: String,
}

/// One message from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMessage {
    /// Words that may still change; each one replaces the previous partial.
    Partial(String),
    /// Words that are settled; they are appended.
    Final(String),
    /// The server has turned all the audio into text.
    Finished {
        task_uid: Option<String>,
    },
    /// How a `purpose: "dictation"` session is paid: `subscription` or `coin`.
    Session {
        billing: String,
        seconds_left: Option<u64>,
        reason: Option<String>,
    },
    Error(ServerError),
    Unknown,
}

fn text_field(json: &Value, key: &str) -> Option<String> {
    json.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn parse_server_message(raw: &str) -> ServerMessage {
    let Ok(json) = serde_json::from_str::<Value>(raw) else {
        return ServerMessage::Unknown;
    };
    let text = || {
        json.get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match json.get("type").and_then(Value::as_str) {
        Some("partial") => ServerMessage::Partial(text()),
        Some("final") => ServerMessage::Final(text()),
        Some("finished") => ServerMessage::Finished {
            task_uid: text_field(&json, "task_uid"),
        },
        Some("session") => ServerMessage::Session {
            billing: text_field(&json, "billing").unwrap_or_default(),
            seconds_left: json.get("seconds_left").and_then(Value::as_u64),
            reason: text_field(&json, "reason"),
        },
        Some("error") => ServerMessage::Error(ServerError {
            error_code: text_field(&json, "error_code"),
            code: text_field(&json, "code"),
            retryable: json.get("retryable").and_then(Value::as_bool),
            detail: text_field(&json, "detail").unwrap_or_else(|| "error".to_string()),
        }),
        _ => ServerMessage::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_has_the_keyboard_fields_plus_purpose() {
        let raw = realtime_config_json(SAMPLE_RATE, &["fa", "en"], Some("a1b2"));
        let json: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            json,
            json!({
                "audio_format": "pcm_s16le",
                "sample_rate": 16000,
                "num_channels": 1,
                "language_hints": ["fa", "en"],
                "enable_endpoint_detection": true,
                "attempt_id": "a1b2",
                "purpose": "dictation",
            })
        );
    }

    #[test]
    fn config_without_attempt_sends_no_attempt_fields() {
        let json: Value =
            serde_json::from_str(&realtime_config_json(SAMPLE_RATE, &[], None)).unwrap();
        let object = json.as_object().unwrap();
        assert!(!object.contains_key("attempt_id"));
        assert!(!object.contains_key("attempt_mode"));
        // Empty hints fall back to Persian and English, as on Android.
        assert_eq!(json["language_hints"], json!(["fa", "en"]));
        assert_eq!(json["purpose"], "dictation");
    }

    #[test]
    fn end_message_is_the_end_control() {
        let json: Value = serde_json::from_str(END_MESSAGE).unwrap();
        assert_eq!(json, json!({"type": "end"}));
    }

    #[test]
    fn url_swaps_the_scheme_and_adds_the_path() {
        assert_eq!(
            realtime_url("https://getmirza.ir/api/ai/v1"),
            "wss://getmirza.ir/api/ai/v1/transcribes/realtime"
        );
        assert_eq!(
            realtime_url("http://127.0.0.1:8000/api/ai/v1/"),
            "ws://127.0.0.1:8000/api/ai/v1/transcribes/realtime"
        );
    }

    // The message shapes below are the ones ai-toolkit's realtime.py sends.

    #[test]
    fn parses_final_and_partial_with_tokens() {
        let raw = r#"{"type":"final","text":"سلام ","tokens":[{"text":"سلام ","is_final":true,"start_ms":120,"end_ms":480}]}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Final("سلام ".into())
        );
        let raw = r#"{"type":"partial","text":"دنیا","tokens":[{"text":"دنیا","is_final":false}]}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Partial("دنیا".into())
        );
    }

    #[test]
    fn parses_finished_with_and_without_a_task() {
        let raw = r#"{"type":"finished","final_audio_proc_ms":5120,"total_audio_proc_ms":5200,"task_uid":"0193-abc","file_url":"https://media.example/x.ogg"}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Finished {
                task_uid: Some("0193-abc".into())
            }
        );
        let raw = r#"{"type":"finished","final_audio_proc_ms":null,"total_audio_proc_ms":null}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Finished { task_uid: None }
        );
    }

    #[test]
    fn parses_the_billing_refusals() {
        let raw =
            r#"{"type":"error","error_code":"insufficient_quota","detail":"Insufficient funds"}"#;
        let ServerMessage::Error(error) = parse_server_message(raw) else {
            panic!("not an error")
        };
        assert_eq!(error.error_code.as_deref(), Some("insufficient_quota"));
        assert_eq!(error.detail, "Insufficient funds");

        let raw = r#"{"type":"error","error_code":"subscription_exhausted","retryable":false,"detail":"The subscription has no seconds left and there are no coins.","task_uid":"0193-abc"}"#;
        let ServerMessage::Error(error) = parse_server_message(raw) else {
            panic!("not an error")
        };
        assert_eq!(error.error_code.as_deref(), Some("subscription_exhausted"));
        assert_eq!(error.retryable, Some(false));
    }

    #[test]
    fn parses_the_technical_errors() {
        let raw = r#"{"type":"error","code":"provider_error","provider":"soniox","reason":"error_503","retryable":true,"detail":"Realtime session failed","task_uid":"0193-abc"}"#;
        let ServerMessage::Error(error) = parse_server_message(raw) else {
            panic!("not an error")
        };
        assert_eq!(error.code.as_deref(), Some("provider_error"));
        assert_eq!(error.error_code, None);
        assert_eq!(error.retryable, Some(true));

        let raw = r#"{"type":"error"}"#;
        let ServerMessage::Error(error) = parse_server_message(raw) else {
            panic!("not an error")
        };
        assert_eq!(error.detail, "error");
    }

    #[test]
    fn parses_the_session_billing_message() {
        let raw = r#"{"type":"session","billing":"subscription","seconds_left":3540}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Session {
                billing: "subscription".into(),
                seconds_left: Some(3540),
                reason: None
            }
        );
        let raw = r#"{"type":"session","billing":"coin","reason":"session_limit"}"#;
        assert_eq!(
            parse_server_message(raw),
            ServerMessage::Session {
                billing: "coin".into(),
                seconds_left: None,
                reason: Some("session_limit".into())
            }
        );
    }

    #[test]
    fn anything_else_is_unknown() {
        assert_eq!(parse_server_message("not json"), ServerMessage::Unknown);
        assert_eq!(
            parse_server_message(r#"{"type":"speaker"}"#),
            ServerMessage::Unknown
        );
        assert_eq!(parse_server_message("[1,2]"), ServerMessage::Unknown);
    }
}

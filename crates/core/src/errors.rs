//! What went wrong, and the Persian sentence the user reads.
//!
//! The sentences say what happened and what to do: never a number, never the server's
//! English. Where the Android keyboard has a sentence for the case, this one is the same.
//! The technical detail goes to the event log.

use std::io;

use tokio_tungstenite::tungstenite;

use crate::protocol::{ServerError, CLOSE_FORBIDDEN, CLOSE_PAYMENT_REQUIRED, CLOSE_UNAUTHORIZED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The sign-in is gone or refused: the user must sign in again.
    SignedOut,
    /// `insufficient_quota`: no coins or credit left.
    NoCredit,
    /// `subscription_exhausted`: the subscription's time ran out and there are no coins.
    SubscriptionExhausted,
    /// `session_over`: the server closed this dictation; a new one can start.
    SessionOver,
    NoInternet,
    /// The connection broke midway.
    Cut,
    Slow,
    ServerDown,
    NotAllowed,
    TooMany,
    NoMicrophone,
    NoSpeech,
    /// The speech model on this machine did not load or failed while decoding.
    OfflineEngine,
    Unknown,
}

impl Failure {
    /// Stable name for the event log.
    pub fn code(self) -> &'static str {
        match self {
            Failure::SignedOut => "signed_out",
            Failure::NoCredit => "insufficient_quota",
            Failure::SubscriptionExhausted => "subscription_exhausted",
            Failure::SessionOver => "session_over",
            Failure::NoInternet => "no_internet",
            Failure::Cut => "connection_cut",
            Failure::Slow => "slow",
            Failure::ServerDown => "server_down",
            Failure::NotAllowed => "not_allowed",
            Failure::TooMany => "too_many",
            Failure::NoMicrophone => "no_microphone",
            Failure::NoSpeech => "no_speech",
            Failure::OfflineEngine => "offline_engine",
            Failure::Unknown => "unknown",
        }
    }

    /// Why it failed and what to do.
    pub fn why_fa(self) -> &'static str {
        match self {
            // Android: UserErrors.SIGNED_OUT
            Failure::SignedOut => "از حساب میرزا بیرون آمده‌اید؛ دوباره وارد شوید.",
            // Android: UserErrors.NO_CREDIT (site build)
            Failure::NoCredit => "اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید.",
            // New on desktop: Android has no sentence for this case yet.
            Failure::SubscriptionExhausted => {
                "زمان اشتراک دیکته تمام شده و اعتباری هم نمانده است؛ اشتراک را تمدید کنید یا از حساب میرزا اعتبار بخرید."
            }
            // New on desktop: the sentence of the iOS keyboard, with the shortcut for its button.
            Failure::SessionOver => {
                "این دیکته روی سرور بسته شد؛ دوباره میان‌بر را بزنید و ادامه دهید."
            }
            // Android: UserErrors.NO_INTERNET
            Failure::NoInternet => "اینترنت وصل نیست؛ وقتی وصل شد دوباره امتحان کنید.",
            // Android: UserErrors.CUT
            Failure::Cut => {
                "اتصال وسط کار قطع شد. اگر فیلترشکن روشن است، شاید از آن باشد؛ دوباره امتحان کنید."
            }
            // Android: UserErrors.SLOW
            Failure::Slow => "اتصال خیلی کند است و جواب دیر رسید؛ دوباره امتحان کنید.",
            // Android: UserErrors.SERVER_DOWN
            Failure::ServerDown => {
                "سرور میرزا الان جواب نمی‌دهد؛ چند دقیقهٔ دیگر دوباره امتحان کنید."
            }
            // Android: UserErrors.NOT_ALLOWED, without the path to a report page the desktop app does not have.
            Failure::NotAllowed => {
                "این کار برای حسابتان باز نیست. یک بار از حساب بیرون بیایید و دوباره وارد شوید."
            }
            // Android: UserErrors.TOO_MANY
            Failure::TooMany => "درخواست‌ها پشت سر هم زیاد بود؛ یک دقیقهٔ دیگر امتحان کنید.",
            // Android: DictationController
            Failure::NoMicrophone => "میکروفون در دسترس نیست",
            Failure::NoSpeech => "صدایی شنیده نشد",
            // New on desktop.
            Failure::OfflineEngine => {
                "دیکتهٔ آفلاین روی این دستگاه کار نکرد؛ دوباره امتحان کنید، یا در تنظیمات «آنلاین» را انتخاب کنید."
            }
            // Android: UserErrors.UNKNOWN, without the report page.
            Failure::Unknown => "کار انجام نشد؛ دوباره امتحان کنید.",
        }
    }

    /// The whole sentence for a failed dictation: «دیکته انجام نشد. …», as on Android.
    pub fn dictation_message(self) -> String {
        match self {
            Failure::NoMicrophone | Failure::NoSpeech => self.why_fa().to_string(),
            _ => format!("دیکته انجام نشد. {}", self.why_fa()),
        }
    }

    /// The whole sentence for a failed sign-in.
    pub fn sign_in_message(self) -> String {
        format!("ورود انجام نشد. {}", self.why_fa())
    }

    /// True when the user has to act on the account (sign in, buy), so the notice is
    /// shown even when some text was recognised and inserted.
    pub fn needs_user_action(self) -> bool {
        matches!(
            self,
            Failure::SignedOut | Failure::NoCredit | Failure::SubscriptionExhausted
        )
    }
}

/// An `error` message of the live socket.
pub fn from_server_error(error: &ServerError) -> Failure {
    match error.error_code.as_deref() {
        Some("insufficient_quota") => return Failure::NoCredit,
        Some("subscription_exhausted") => return Failure::SubscriptionExhausted,
        Some("session_over") => return Failure::SessionOver,
        _ => {}
    }
    match error.code.as_deref() {
        Some("provider_error") | Some("internal_error") => Failure::ServerDown,
        _ => Failure::Unknown,
    }
}

/// A close code of the live socket; `None` for an ordinary close.
pub fn from_close_code(code: u16) -> Option<Failure> {
    match code {
        CLOSE_UNAUTHORIZED => Some(Failure::SignedOut),
        CLOSE_PAYMENT_REQUIRED => Some(Failure::NoCredit),
        CLOSE_FORBIDDEN => Some(Failure::NotAllowed),
        _ => None,
    }
}

/// An HTTP status, as the Android app maps it.
pub fn from_http_status(status: u16) -> Failure {
    match status {
        401 => Failure::SignedOut,
        402 => Failure::NoCredit,
        403 => Failure::NotAllowed,
        408 | 504 => Failure::Slow,
        429 => Failure::TooMany,
        499..=599 => Failure::ServerDown,
        _ => Failure::Unknown,
    }
}

pub fn from_io_error(error: &io::Error) -> Failure {
    use io::ErrorKind::*;
    match error.kind() {
        TimedOut => Failure::Slow,
        ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof | InvalidData => {
            Failure::Cut
        }
        _ => Failure::NoInternet,
    }
}

/// A socket error. `opened` says whether the connection had been set up: after that,
/// every break is "cut midway".
pub fn from_ws_error(error: &tungstenite::Error, opened: bool) -> Failure {
    use tungstenite::Error;
    match error {
        // The server refuses a bad token before the upgrade, so the handshake ends with a status.
        Error::Http(response) if !opened => from_http_status(response.status().as_u16()),
        _ if opened => Failure::Cut,
        Error::Io(io) => from_io_error(io),
        Error::Tls(_) => Failure::Cut,
        Error::Protocol(_) | Error::ConnectionClosed | Error::AlreadyClosed => Failure::Cut,
        _ => Failure::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{parse_server_message, ServerMessage};

    fn server_failure(raw: &str) -> Failure {
        match parse_server_message(raw) {
            ServerMessage::Error(error) => from_server_error(&error),
            other => panic!("not an error: {other:?}"),
        }
    }

    #[test]
    fn billing_refusals_map_to_their_own_sentences() {
        let quota = server_failure(
            r#"{"type":"error","error_code":"insufficient_quota","detail":"Insufficient funds"}"#,
        );
        assert_eq!(quota, Failure::NoCredit);
        assert_eq!(
            quota.dictation_message(),
            "دیکته انجام نشد. اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید."
        );

        let exhausted = server_failure(
            r#"{"type":"error","error_code":"subscription_exhausted","retryable":false,"detail":"The subscription has no seconds left and there are no coins."}"#,
        );
        assert_eq!(exhausted, Failure::SubscriptionExhausted);
        assert!(exhausted.why_fa().contains("اشتراک"));
        assert!(quota.needs_user_action() && exhausted.needs_user_action());
    }

    #[test]
    fn a_dictation_the_server_closed_says_to_start_again() {
        let over = server_failure(
            r#"{"type":"error","error_code":"session_over","retryable":true,"detail":"The session ended on the server; start a new one."}"#,
        );
        assert_eq!(over, Failure::SessionOver);
        assert_eq!(
            over.dictation_message(),
            "دیکته انجام نشد. این دیکته روی سرور بسته شد؛ دوباره میان‌بر را بزنید و ادامه دهید."
        );
        // Nothing to do about the account.
        assert!(!over.needs_user_action());
    }

    #[test]
    fn provider_and_internal_errors_are_the_server_being_down() {
        let raw = r#"{"type":"error","code":"provider_error","provider":"soniox","reason":"error_503","retryable":true,"detail":"Realtime session failed"}"#;
        assert_eq!(server_failure(raw), Failure::ServerDown);
        let raw = r#"{"type":"error","code":"internal_error","retryable":true,"detail":"Realtime session failed"}"#;
        assert_eq!(server_failure(raw), Failure::ServerDown);
        assert_eq!(
            server_failure(r#"{"type":"error","detail":"Invalid JSON config"}"#),
            Failure::Unknown
        );
    }

    #[test]
    fn close_codes() {
        assert_eq!(from_close_code(4401), Some(Failure::SignedOut));
        assert_eq!(from_close_code(4402), Some(Failure::NoCredit));
        assert_eq!(from_close_code(4403), Some(Failure::NotAllowed));
        assert_eq!(from_close_code(1000), None);
        assert_eq!(from_close_code(1006), None);
    }

    #[test]
    fn auth_expiry_asks_to_sign_in_again() {
        assert_eq!(from_http_status(401), Failure::SignedOut);
        assert_eq!(
            Failure::SignedOut.dictation_message(),
            "دیکته انجام نشد. از حساب میرزا بیرون آمده‌اید؛ دوباره وارد شوید."
        );
    }

    #[test]
    fn http_statuses() {
        assert_eq!(from_http_status(402), Failure::NoCredit);
        assert_eq!(from_http_status(403), Failure::NotAllowed);
        assert_eq!(from_http_status(429), Failure::TooMany);
        assert_eq!(from_http_status(504), Failure::Slow);
        assert_eq!(from_http_status(502), Failure::ServerDown);
        assert_eq!(from_http_status(418), Failure::Unknown);
    }

    #[test]
    fn no_network_and_broken_connections() {
        let dns = io::Error::other("failed to lookup address information");
        assert_eq!(from_io_error(&dns), Failure::NoInternet);
        assert_eq!(
            Failure::NoInternet.dictation_message(),
            "دیکته انجام نشد. اینترنت وصل نیست؛ وقتی وصل شد دوباره امتحان کنید."
        );
        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(
            from_ws_error(&tungstenite::Error::Io(refused), false),
            Failure::NoInternet
        );
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert_eq!(from_io_error(&reset), Failure::Cut);
        assert_eq!(
            from_io_error(&io::Error::from(io::ErrorKind::TimedOut)),
            Failure::Slow
        );
        // Once the session runs, any break is "cut midway".
        let late = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(
            from_ws_error(&tungstenite::Error::Io(late), true),
            Failure::Cut
        );
        assert_eq!(
            from_ws_error(&tungstenite::Error::ConnectionClosed, true),
            Failure::Cut
        );
    }

    #[test]
    fn no_sentence_shows_a_number_or_latin_letters() {
        let all = [
            Failure::SignedOut,
            Failure::NoCredit,
            Failure::SubscriptionExhausted,
            Failure::SessionOver,
            Failure::NoInternet,
            Failure::Cut,
            Failure::Slow,
            Failure::ServerDown,
            Failure::NotAllowed,
            Failure::TooMany,
            Failure::NoMicrophone,
            Failure::NoSpeech,
            Failure::Unknown,
        ];
        for failure in all {
            let text = failure.dictation_message();
            assert!(
                !text.chars().any(|c| c.is_ascii_alphanumeric()),
                "{failure:?}: {text}"
            );
        }
    }
}

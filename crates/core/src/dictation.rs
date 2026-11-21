//! A whole dictation, as the Android keyboard does it: the live link, up to three
//! new links when it breaks while the user speaks (the new link gets the whole recording
//! again, under the same attempt id), and when the link cannot be kept, the recording
//! sent as one file once the user stops.
//!
//! The engine is chosen for each link (`DictationEngines.open` on Android): a dictation
//! runs on this machine from its start, or from the moment a new link is due and the
//! service cannot be reached. What ran on this machine never goes to the service.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::api::ApiError;
use crate::errors::Failure;
use crate::log::Field;
use crate::offline::choice::Engine;
use crate::protocol::BYTES_PER_SECOND;
use crate::session::{run_link, LinkEvent, LinkOutcome, SessionEnd, SessionOutcome, SessionParams};
use crate::transcript::clean_transcript;

/// New links allowed in one dictation before the recording is sent as one file.
pub const MAX_RECONNECTS: u32 = 3;
/// A recording longer than this is not sent again over a new link (about two minutes).
pub const REPLAY_LIMIT_BYTES: u64 = 4 * 1024 * 1024;
/// The longest recording kept for the one-file send: ten minutes, the longest dictation.
pub const KEPT_LIMIT_BYTES: usize = 10 * 60 * BYTES_PER_SECOND as usize;
/// Half a second of audio: less than that holds no words.
pub const MIN_SPEECH_BYTES: u64 = BYTES_PER_SECOND / 2;
/// The pause before a new link is opened after a break.
pub const RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// What the app may hear about while the dictation runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictationEvent {
    Link(LinkEvent),
    /// The link broke and a new one is being opened; the number is which try this is.
    Reconnecting(u32),
    /// No link any more: the recording goes on and is sent as one file at the end.
    RecordingWithoutLink,
    /// The whole recording is being sent.
    SendingWholeAudio,
}

/// What the next link of a dictation runs on. Not `Debug`: it holds the token.
pub enum NextLink {
    /// The live service, with these parameters (and a fresh token).
    Online(SessionParams),
    /// The speech model on this machine.
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WholeAudio {
    #[default]
    NotUsed,
    Succeeded,
    Failed,
}

impl WholeAudio {
    pub fn name(self) -> &'static str {
        match self {
            WholeAudio::NotUsed => "not_used",
            WholeAudio::Succeeded => "succeeded",
            WholeAudio::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DictationOutcome {
    /// The engine of the last link: the one the text comes from.
    pub engine: Engine,
    /// The text to insert, without the recogniser's marks. On a failure: the words
    /// recognised so far, which are never thrown away.
    pub text: String,
    /// The server's id of the live transcription, for the cleanup request.
    pub task_uid: Option<String>,
    pub failure: Option<Failure>,
    /// The server's own Persian sentence about a failed whole-recording request.
    pub failure_why: Option<String>,
    pub whole_audio: WholeAudio,
    pub reconnects: u32,
    /// Bytes of audio taken from the microphone.
    pub audio_bytes: u64,
    /// Whether a live link was opened.
    pub opened: bool,
    /// Whether a link to the service was opened (it may have used the subscription), even
    /// when the dictation then went on on this machine.
    pub online_opened: bool,
    pub billing: Option<&'static str>,
    /// How the last live link ended ([`SessionEnd::name`]).
    pub end: &'static str,
    /// Technical detail of the last failure, for the log.
    pub detail: Option<String>,
}

impl DictationOutcome {
    /// What the user is told, or nothing when the text says it all.
    pub fn notice(&self) -> Option<String> {
        if self.whole_audio == WholeAudio::Failed {
            // The live link had already shown some words: they are inserted rather than nothing.
            if !self.text.is_empty() {
                return Some("ارتباط کند بود؛ شاید آخر متن جا افتاده باشد.".to_string());
            }
            let failure = self.failure.unwrap_or(Failure::Unknown);
            let why = self.failure_why.as_deref().unwrap_or(failure.why_fa());
            return Some(format!("ارسال صدا نشد. {why}"));
        }
        match self.failure {
            Some(failure) if self.text.is_empty() => Some(failure.dictation_message()),
            // What was recognised is inserted; the reason is said when the user has to do
            // something: about the account, or start again after the server closed it.
            // The model on this machine stopped mid-way: the text may be cut short.
            Some(failure)
                if failure.needs_user_action()
                    || failure == Failure::SessionOver
                    || failure == Failure::OfflineEngine =>
            {
                Some(failure.why_fa().to_string())
            }
            Some(_) => None,
            None if self.text.is_empty() => Some(Failure::NoSpeech.dictation_message()),
            None => None,
        }
    }

    /// The text is whole, so it is worth tidying up. Not after a dictation on this
    /// machine: the cleanup is a request to the service (Android: `lastWasOffline`).
    pub fn may_clean_up(&self) -> bool {
        self.engine == Engine::Online && self.failure.is_none() && !self.text.is_empty()
    }

    /// The dictation went to the service, so it may have used up some of the subscription.
    pub fn used_service(&self) -> bool {
        self.engine == Engine::Online || self.online_opened
    }

    /// The fields of the `dictation_end` log event: sizes and names, never the text.
    pub fn log_fields(&self) -> Vec<(&'static str, Field)> {
        let mut fields = vec![
            ("engine", Field::Name(self.engine.name())),
            ("end", Field::Name(self.end)),
            ("opened", Field::Bool(self.opened)),
            (
                "audio_ms",
                Field::Int((self.audio_bytes * 1000 / BYTES_PER_SECOND) as i64),
            ),
            ("text_chars", Field::Int(self.text.chars().count() as i64)),
            ("reconnects", Field::Int(i64::from(self.reconnects))),
            ("whole_audio", Field::Name(self.whole_audio.name())),
        ];
        if let Some(failure) = self.failure {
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

/// A dictation that ran as one session with no recovery around it.
impl From<SessionOutcome> for DictationOutcome {
    fn from(session: SessionOutcome) -> Self {
        Self {
            failure: session.failure(),
            end: session.end.name(),
            text: session.text,
            audio_bytes: session.audio_bytes,
            opened: session.opened,
            billing: session.billing,
            detail: session.detail,
            ..Self::default()
        }
    }
}

/// A break that a new link may get past. A refusal (sign-in, credit, a dictation the
/// server closed) is not one.
fn may_retry(failure: Failure) -> bool {
    matches!(
        failure,
        Failure::Cut | Failure::NoInternet | Failure::Slow | Failure::ServerDown
    )
}

#[derive(Default)]
struct Recording {
    kept: Vec<u8>,
    total: u64,
    ended: bool,
    /// The audio channel of the link that is open now.
    feed: Option<UnboundedSender<Vec<u8>>>,
}

/// Keeps the recording of one dictation and hands the microphone's audio to the link
/// that is open.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Recording>>);

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, Recording> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, chunk: Vec<u8>) {
        let mut recording = self.lock();
        recording.total += chunk.len() as u64;
        let room = KEPT_LIMIT_BYTES.saturating_sub(recording.kept.len());
        recording
            .kept
            .extend_from_slice(&chunk[..chunk.len().min(room)]);
        // Under the lock, so a new link gets every block once and in order.
        if let Some(feed) = &recording.feed {
            let _ = feed.send(chunk);
        }
    }

    /// The user stopped: the open link's audio ends too.
    fn end(&self) {
        let mut recording = self.lock();
        recording.ended = true;
        recording.feed = None;
    }

    /// The audio for a new link: everything recorded so far, then the microphone as it comes.
    fn new_link(&self) -> UnboundedReceiver<Vec<u8>> {
        let (feed, audio) = unbounded_channel();
        let mut recording = self.lock();
        // In half-second pieces, so no single message is too big for the server.
        for piece in recording.kept.chunks(BYTES_PER_SECOND as usize / 2) {
            let _ = feed.send(piece.to_vec());
        }
        recording.feed = (!recording.ended).then_some(feed);
        audio
    }

    fn bytes(&self) -> u64 {
        self.lock().total
    }

    fn ended(&self) -> bool {
        self.lock().ended
    }

    fn take_recording(&self) -> Vec<u8> {
        std::mem::take(&mut self.lock().kept)
    }
}

/// Runs one dictation to its end.
///
/// - `next_link`: the engine of the next link, with what a live link needs (a fresh
///   token), or why there is none. Asked again before every new link.
/// - `offline`: runs the dictation on this machine, from the audio it is given, to its end.
/// - `audio`: the microphone (PCM s16le 16 kHz mono); closing the channel means the user
///   stopped.
/// - `whole_audio`: turns the whole recording into text, when the live link could not.
pub async fn run_dictation<P, PF, O, OF, W, WF>(
    mut next_link: P,
    mut offline: O,
    mut audio: UnboundedReceiver<Vec<u8>>,
    whole_audio: W,
    reconnect_delay: Duration,
    mut on_event: impl FnMut(DictationEvent),
) -> DictationOutcome
where
    P: FnMut() -> PF,
    PF: Future<Output = Result<NextLink, (Failure, String)>>,
    O: FnMut(UnboundedReceiver<Vec<u8>>) -> OF,
    OF: Future<Output = SessionOutcome>,
    W: FnOnce(Vec<u8>) -> WF,
    WF: Future<Output = Result<String, ApiError>>,
{
    let recorder = Recorder::default();
    let mut recording = tokio::spawn({
        let recorder = recorder.clone();
        async move {
            while let Some(chunk) = audio.recv().await {
                recorder.push(chunk);
            }
            recorder.end();
        }
    });
    let mut outcome = DictationOutcome::default();
    // The words of the last link that recognised any.
    let mut seen = String::new();

    let fall_back = loop {
        outcome.failure = None;
        outcome.engine = Engine::Online;
        let link: LinkOutcome = match next_link().await {
            Err((failure, detail)) => SessionOutcome::not_started(failure, detail).into(),
            Ok(NextLink::Online(params)) => {
                run_link(params, recorder.new_link(), |event| {
                    on_event(DictationEvent::Link(event))
                })
                .await
            }
            Ok(NextLink::Offline) => {
                outcome.engine = Engine::Offline;
                offline(recorder.new_link()).await.into()
            }
        };
        let session = link.session;
        let heard = !session.text.is_empty();
        // This machine heard the whole recording again: its answer replaces what a broken
        // live link heard, even when it is empty. Only a model that failed keeps those words.
        let replaces =
            outcome.engine == Engine::Offline && !matches!(session.end, SessionEnd::Failed(_));
        if heard || replaces {
            seen = session.text;
        }
        outcome.billing = session.billing.or(outcome.billing);
        outcome.opened |= session.opened;
        if outcome.engine == Engine::Online {
            outcome.online_opened |= session.opened;
        }
        outcome.end = session.end.name();
        outcome.detail = session.detail;
        let spoke = recorder.bytes() >= MIN_SPEECH_BYTES;
        if outcome.engine == Engine::Offline {
            // What this machine heard is the result: nothing is tried again, and the
            // recording is never sent to the service.
            if let SessionEnd::Failed(failure) = session.end {
                outcome.failure = Some(failure);
            }
            break false;
        }

        match session.end {
            SessionEnd::Finished => {
                outcome.task_uid = link.task_uid;
                break false;
            }
            // Nothing more will come: with no words at all, the recording is sent whole.
            SessionEnd::Closed => break !heard && spoke,
            // The server never said it had all the audio, so the text may stop mid-sentence.
            SessionEnd::FinishTimeout => break spoke,
            SessionEnd::Failed(failure) => {
                outcome.failure = Some(failure);
                if !may_retry(failure) {
                    break false;
                }
                // After the user stopped there is nothing to keep a link for.
                if recorder.ended()
                    || outcome.reconnects >= MAX_RECONNECTS
                    || recorder.bytes() > REPLAY_LIMIT_BYTES
                {
                    break true;
                }
                outcome.reconnects += 1;
                on_event(DictationEvent::Reconnecting(outcome.reconnects));
                tokio::time::sleep(reconnect_delay).await;
            }
        }
    };

    if fall_back {
        if !recorder.ended() {
            on_event(DictationEvent::RecordingWithoutLink);
        }
        // Until the user stops.
        let _ = (&mut recording).await;
        let pcm = recorder.take_recording();
        if pcm.len() as u64 >= MIN_SPEECH_BYTES {
            on_event(DictationEvent::SendingWholeAudio);
            match whole_audio(pcm).await {
                Ok(text) => {
                    if !text.trim().is_empty() {
                        seen = text;
                    }
                    outcome.whole_audio = WholeAudio::Succeeded;
                    outcome.failure = None;
                    outcome.detail = None;
                }
                Err(error) => {
                    outcome.whole_audio = WholeAudio::Failed;
                    outcome.failure = Some(error.failure);
                    outcome.failure_why = error.message_fa;
                    outcome.detail = Some(error.detail);
                }
            }
        }
    }
    recording.abort();
    outcome.audio_bytes = recorder.bytes();
    outcome.text = clean_transcript(&seen);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(text: &str, failure: Option<Failure>, whole_audio: WholeAudio) -> DictationOutcome {
        DictationOutcome {
            text: text.into(),
            failure,
            whole_audio,
            ..DictationOutcome::default()
        }
    }

    #[test]
    fn the_notice_of_an_outcome() {
        use WholeAudio::*;
        // The text says it all.
        assert_eq!(outcome("متن", None, NotUsed).notice(), None);
        assert_eq!(outcome("متن", None, Succeeded).notice(), None);
        assert_eq!(
            outcome("", None, NotUsed).notice().as_deref(),
            Some("صدایی شنیده نشد")
        );
        // A failure with no words is named.
        assert_eq!(
            outcome("", Some(Failure::NoCredit), NotUsed)
                .notice()
                .as_deref(),
            Some("دیکته انجام نشد. اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید.")
        );
        // With words: only when the user has to do something.
        assert_eq!(
            outcome("متن", Some(Failure::Unknown), NotUsed).notice(),
            None
        );
        assert_eq!(
            outcome("متن", Some(Failure::SignedOut), NotUsed)
                .notice()
                .as_deref(),
            Some("از حساب میرزا بیرون آمده‌اید؛ دوباره وارد شوید.")
        );
        assert_eq!(
            outcome("متن", Some(Failure::SessionOver), NotUsed)
                .notice()
                .as_deref(),
            Some("این دیکته روی سرور بسته شد؛ دوباره میان‌بر را بزنید و ادامه دهید.")
        );
        // The one-file send failed.
        assert_eq!(
            outcome("متن", Some(Failure::Slow), Failed)
                .notice()
                .as_deref(),
            Some("ارتباط کند بود؛ شاید آخر متن جا افتاده باشد.")
        );
        assert_eq!(
            outcome("", Some(Failure::NoInternet), Failed)
                .notice()
                .as_deref(),
            Some("ارسال صدا نشد. اینترنت وصل نیست؛ وقتی وصل شد دوباره امتحان کنید.")
        );
        let mut late = outcome("", Some(Failure::Slow), Failed);
        late.failure_why = Some("رونویسی طول کشید؛ دوباره امتحان کنید.".into());
        assert_eq!(
            late.notice().as_deref(),
            Some("ارسال صدا نشد. رونویسی طول کشید؛ دوباره امتحان کنید.")
        );
    }

    #[test]
    fn only_a_whole_text_is_tidied_up() {
        assert!(outcome("متن", None, WholeAudio::Succeeded).may_clean_up());
        assert!(!outcome("", None, WholeAudio::NotUsed).may_clean_up());
        assert!(!outcome("متن", Some(Failure::SessionOver), WholeAudio::NotUsed).may_clean_up());
        assert!(!outcome("متن", Some(Failure::Slow), WholeAudio::Failed).may_clean_up());
    }

    #[test]
    fn only_a_broken_connection_is_tried_again() {
        for failure in [
            Failure::Cut,
            Failure::NoInternet,
            Failure::Slow,
            Failure::ServerDown,
        ] {
            assert!(may_retry(failure), "{failure:?}");
        }
        for failure in [
            Failure::SignedOut,
            Failure::NoCredit,
            Failure::SubscriptionExhausted,
            Failure::SessionOver,
            Failure::NotAllowed,
            Failure::TooMany,
            Failure::Unknown,
        ] {
            assert!(!may_retry(failure), "{failure:?}");
        }
    }

    #[test]
    fn the_kept_recording_stops_at_ten_minutes_and_a_new_link_gets_it_in_pieces() {
        let recorder = Recorder::default();
        recorder.push(vec![1; 40_000]);
        let mut link = recorder.new_link();
        let mut pieces = Vec::new();
        while let Ok(piece) = link.try_recv() {
            pieces.push(piece.len());
        }
        assert_eq!(pieces, [16_000, 16_000, 8_000]);
        // What the microphone gives next goes to the open link as it is.
        recorder.push(vec![2; 320]);
        assert_eq!(link.try_recv().map(|piece| piece.len()), Ok(320));

        recorder.push(vec![3; KEPT_LIMIT_BYTES]);
        assert_eq!(recorder.bytes(), 40_320 + KEPT_LIMIT_BYTES as u64);
        recorder.end();
        assert!(recorder.ended());
        assert_eq!(recorder.take_recording().len(), KEPT_LIMIT_BYTES);
    }
}

//! One dictation on this machine, with no network. To the rest of the app it is the same
//! as the online session: audio in, the text so far while the user speaks, and a
//! [`SessionOutcome`] at the end.
//!
//! Two kinds, as on the Android keyboard:
//! - [`run_live_session`] for a streaming model: each piece of audio is decoded once, as
//!   it arrives; at each pause the phrase becomes settled text and a fresh stream starts
//!   (`LiveOfflineSession.kt`).
//! - [`run_phrase_session`] for a model that decodes whole phrases: the audio is cut at
//!   pauses, each phrase is decoded once, and the phrase being spoken is decoded about
//!   once a second as a preview (`OfflineSession.kt`).
//!
//! Both run on one thread, in order, and block it while the model works: call them on a
//! blocking thread. Audio that arrives meanwhile waits in the channel and is not lost.

use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedReceiver;

use super::cutter::{CutterConfig, SegmentCutter};
use super::itn;
use crate::errors::Failure;
use crate::protocol::ServerMessage;
use crate::session::{SessionEnd, SessionEvent, SessionOutcome, FRAME_BYTES};
use crate::transcript::TranscriptAccumulator;

/// The open phrase is decoded for a preview once it is this long,
const PREVIEW_MIN_MS: usize = 800;
/// at most this often,
const PREVIEW_EVERY: Duration = Duration::from_millis(1000);
/// and only when it has grown this much since the last preview.
const PREVIEW_MIN_GROWTH_MS: usize = 400;
/// A streaming phrase is closed at a pause; only a very long run of speech without one
/// is closed, at a minute, since closing mid-speech can split a word.
const LIVE_MAX_PHRASE_MS: usize = 60_000;

/// A loaded model that turns one phrase of 16 kHz samples into text.
pub trait PhraseModel {
    fn decode(&self, samples: &[f32]) -> Result<String, String>;
}

/// A loaded model that decodes while the user speaks.
pub trait LiveModel {
    /// A new stream. Dropping it frees it.
    fn open_live(&self) -> Result<Box<dyn LiveStream + '_>, String>;
}

pub trait LiveStream {
    /// Feeds 16 kHz samples and decodes what they complete.
    fn accept(&mut self, samples: &[f32]) -> Result<(), String>;
    /// The text so far.
    fn text(&mut self) -> Result<String, String>;
    /// Decodes the rest (the model needs some silence to finish its last words) and
    /// returns the whole text. The stream is not used after this.
    fn finish(&mut self) -> Result<String, String>;
}

/// Where the audio comes from: blocks of PCM s16le, 16 kHz, mono.
pub trait AudioSource {
    /// The next block; `None` when the user stopped. May block.
    fn next_block(&mut self) -> Option<Vec<u8>>;
    /// True when more audio is already waiting: the model is behind the speaker.
    fn waiting(&self) -> bool;
}

/// The microphone channel. `next_block` blocks its thread: not for an async task.
impl AudioSource for UnboundedReceiver<Vec<u8>> {
    fn next_block(&mut self) -> Option<Vec<u8>> {
        self.blocking_recv()
    }

    fn waiting(&self) -> bool {
        !self.is_empty()
    }
}

pub fn pcm_to_f32(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|s| f32::from(*s) / 32768.0).collect()
}

fn bytes_to_f32(pcm: &[u8]) -> Vec<f32> {
    pcm.chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect()
}

/// What both kinds of session keep: the text, and how much audio came.
struct Progress<F> {
    transcript: TranscriptAccumulator,
    on_event: F,
    audio_bytes: u64,
}

impl<F: FnMut(SessionEvent)> Progress<F> {
    fn new(on_event: F) -> Self {
        Self {
            transcript: TranscriptAccumulator::new(),
            on_event,
            audio_bytes: 0,
        }
    }

    /// A finished phrase becomes settled text; an empty one only clears the preview.
    fn settle(&mut self, text: &str) {
        let message = if text.is_empty() {
            ServerMessage::Partial(String::new())
        } else {
            ServerMessage::Final(format!("{text} "))
        };
        self.show(&message);
    }

    fn preview(&mut self, text: String) {
        self.show(&ServerMessage::Partial(text));
    }

    fn show(&mut self, message: &ServerMessage) {
        self.transcript.apply(message);
        (self.on_event)(SessionEvent::Live(self.transcript.live_text()));
    }

    /// The outcome: what was recognised is kept even when the model failed midway.
    fn outcome(self, opened: bool, error: Option<String>) -> SessionOutcome {
        SessionOutcome {
            text: self.transcript.live_text().trim().to_string(),
            end: match error {
                Some(_) => SessionEnd::Failed(Failure::OfflineEngine),
                None => SessionEnd::Finished,
            },
            audio_bytes: self.audio_bytes,
            opened,
            billing: None,
            detail: error,
        }
    }
}

/// Runs one dictation with a model that decodes whole phrases. `now` is the clock that
/// spaces the previews.
pub fn run_phrase_session(
    model: &dyn PhraseModel,
    mut audio: impl AudioSource,
    now: impl Fn() -> Instant,
    on_event: impl FnMut(SessionEvent),
) -> SessionOutcome {
    let mut progress = Progress::new(on_event);
    (progress.on_event)(SessionEvent::Opened);
    let mut cutter = SegmentCutter::default();
    let mut last_preview: Option<Instant> = None;
    let mut last_preview_ms = 0usize;

    let decode_phrase = |progress: &mut Progress<_>, phrase: &[i16]| {
        let text = model.decode(&pcm_to_f32(phrase))?;
        progress.settle(&itn::convert(text.trim()));
        Ok::<(), String>(())
    };

    while let Some(block) = audio.next_block() {
        progress.audio_bytes += block.len() as u64;
        let finished = cutter.feed(&block);
        for phrase in &finished {
            if let Err(error) = decode_phrase(&mut progress, phrase) {
                return progress.outcome(true, Some(error));
            }
        }
        let open_ms = cutter.current_ms();
        if !finished.is_empty() || open_ms == 0 {
            last_preview_ms = 0;
            continue;
        }
        // A preview decodes the open phrase again from its start, so it is skipped while
        // the model is behind the speaker: the phrase's own decode must not wait for it.
        let due = open_ms >= PREVIEW_MIN_MS
            && open_ms.saturating_sub(last_preview_ms) >= PREVIEW_MIN_GROWTH_MS
            && last_preview.is_none_or(|at| now().duration_since(at) >= PREVIEW_EVERY);
        if due && !audio.waiting() {
            last_preview = Some(now());
            last_preview_ms = open_ms;
            // A failed preview is invisible; the decode of the phrase reports real problems.
            if let Ok(text) = model.decode(&pcm_to_f32(cutter.current())) {
                let text = itn::convert(text.trim());
                if !text.is_empty() {
                    progress.preview(text);
                }
            }
        }
    }
    // The user stopped mid-sentence: the open phrase is the last one.
    if let Some(phrase) = cutter.flush() {
        if let Err(error) = decode_phrase(&mut progress, &phrase) {
            return progress.outcome(true, Some(error));
        }
    }
    progress.outcome(true, None)
}

/// Runs one dictation with a streaming model.
pub fn run_live_session(
    model: &dyn LiveModel,
    mut audio: impl AudioSource,
    on_event: impl FnMut(SessionEvent),
) -> SessionOutcome {
    let mut progress = Progress::new(on_event);
    let mut live = match model.open_live() {
        Ok(stream) => stream,
        Err(error) => return progress.outcome(false, Some(error)),
    };
    (progress.on_event)(SessionEvent::Opened);
    // The cutter only tells where the pauses are; the audio itself goes to the model as it comes.
    let mut cutter = SegmentCutter::new(CutterConfig {
        max_segment_ms: LIVE_MAX_PHRASE_MS,
        ..CutterConfig::default()
    });
    let mut pending: Vec<u8> = Vec::with_capacity(FRAME_BYTES * 2);
    let mut shown = String::new();

    let result: Result<(), String> = (|| {
        loop {
            let ended = match audio.next_block() {
                Some(block) => {
                    progress.audio_bytes += block.len() as u64;
                    pending.extend_from_slice(&block);
                    // In steps of 100 ms, as the model was measured.
                    if pending.len() < FRAME_BYTES {
                        continue;
                    }
                    false
                }
                None => true,
            };
            // Whole samples only; half a sample waits for its other byte.
            let whole = pending.len() - pending.len() % 2;
            let step: Vec<u8> = pending.drain(..whole).collect();
            if !step.is_empty() {
                let pause = !cutter.feed(&step).is_empty();
                live.accept(&bytes_to_f32(&step))?;
                if pause {
                    // The phrase so far becomes settled text and a fresh stream starts,
                    // so a long dictation never holds one ever-growing stream.
                    let text = itn::convert(live.finish()?.trim());
                    shown.clear();
                    progress.settle(&text);
                    live = model.open_live()?;
                } else {
                    let text = itn::convert(live.text()?.trim());
                    if text != shown {
                        shown.clone_from(&text);
                        progress.preview(text);
                    }
                }
            }
            if ended {
                let text = itn::convert(live.finish()?.trim());
                progress.settle(&text);
                return Ok(());
            }
        }
    })();
    drop(live);
    progress.outcome(true, result.err())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;
    use crate::offline::cutter::test_audio::{silence, tone};

    /// Audio that is all there at once, handed out in blocks; never "behind".
    struct Blocks(VecDeque<Vec<u8>>);

    impl Blocks {
        fn of(audio: &[Vec<u8>], block: usize) -> Self {
            Self(audio.concat().chunks(block).map(<[u8]>::to_vec).collect())
        }
    }

    impl AudioSource for Blocks {
        fn next_block(&mut self) -> Option<Vec<u8>> {
            self.0.pop_front()
        }
        fn waiting(&self) -> bool {
            false
        }
    }

    /// A clock that moves on by the audio handed out: one block is `block_ms` long.
    fn audio_clock(block_ms: u64) -> (impl Fn() -> Instant, Rc<Cell<u64>>) {
        let start = Instant::now();
        let blocks = Rc::new(Cell::new(0u64));
        let seen = blocks.clone();
        (
            move || start + Duration::from_millis(seen.get() * block_ms),
            blocks,
        )
    }

    struct FakePhrase<T: Fn(usize) -> Result<String, String>> {
        text: T,
        decodes: Cell<usize>,
    }

    impl<T: Fn(usize) -> Result<String, String>> PhraseModel for FakePhrase<T> {
        fn decode(&self, samples: &[f32]) -> Result<String, String> {
            self.decodes.set(self.decodes.get() + 1);
            (self.text)(samples.len())
        }
    }

    fn phrase_model(
        text: impl Fn(usize) -> Result<String, String>,
    ) -> FakePhrase<impl Fn(usize) -> Result<String, String>> {
        FakePhrase {
            text,
            decodes: Cell::new(0),
        }
    }

    fn run_phrase(
        model: &dyn PhraseModel,
        audio: &[Vec<u8>],
    ) -> (SessionOutcome, Vec<SessionEvent>) {
        let mut events = Vec::new();
        let outcome = run_phrase_session(model, Blocks::of(audio, 3200), Instant::now, |e| {
            events.push(e)
        });
        (outcome, events)
    }

    // The cases of the Android keyboard's OfflineSessionTest.
    #[test]
    fn opens_types_each_phrase_then_finishes() {
        let model = phrase_model(|_| Ok("سلام".into()));
        let (outcome, events) = run_phrase(&model, &[tone(800), silence(900)]);
        assert_eq!(events[0], SessionEvent::Opened);
        assert_eq!(events.last(), Some(&SessionEvent::Live("سلام ".into())));
        assert_eq!(outcome.text, "سلام");
        assert_eq!(outcome.end, SessionEnd::Finished);
        assert!(outcome.opened);
        assert_eq!(outcome.audio_bytes, 1700 * 32);
        assert_eq!(outcome.billing, None);
    }

    #[test]
    fn two_phrases_are_joined_with_a_space() {
        let model = phrase_model(|_| Ok(" سلام ".into()));
        let audio = [tone(800), silence(900), tone(800), silence(900)];
        let (outcome, events) = run_phrase(&model, &audio);
        assert_eq!(outcome.text, "سلام سلام");
        assert_eq!(events.last(), Some(&SessionEvent::Live("سلام سلام ".into())));
    }

    #[test]
    fn numbers_in_the_output_become_digits() {
        let model = phrase_model(|_| Ok("صد و بیست".into()));
        let (outcome, _) = run_phrase(&model, &[tone(800), silence(900)]);
        assert_eq!(outcome.text, "۱۲۰");
    }

    #[test]
    fn the_last_phrase_is_decoded_when_the_user_stops_mid_sentence() {
        let model = phrase_model(|_| Ok("آخر".into()));
        // Under 800 ms: too short for a preview, so the one decode is the phrase's own.
        let (outcome, _) = run_phrase(&model, &[tone(600)]);
        assert_eq!(outcome.text, "آخر");
        assert_eq!(model.decodes.get(), 1);
    }

    #[test]
    fn a_model_failure_ends_the_dictation_and_keeps_what_was_recognised() {
        let calls = Cell::new(0);
        let model = phrase_model(|_| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                Ok("اول".into())
            } else {
                Err("model failed".into())
            }
        });
        let audio = [tone(600), silence(900), tone(600), silence(900)];
        let (outcome, _) = run_phrase(&model, &audio);
        assert_eq!(outcome.text, "اول");
        assert_eq!(outcome.end, SessionEnd::Failed(Failure::OfflineEngine));
        assert_eq!(outcome.detail.as_deref(), Some("model failed"));
    }

    #[test]
    fn silence_gives_no_text_and_no_decode() {
        let model = phrase_model(|_| Ok("نباید".into()));
        let (outcome, events) = run_phrase(&model, &[silence(3000)]);
        assert_eq!(outcome.text, "");
        assert_eq!(outcome.end, SessionEnd::Finished);
        assert_eq!(model.decodes.get(), 0);
        assert_eq!(events, [SessionEvent::Opened]);
    }

    #[test]
    fn a_phrase_the_model_hears_nothing_in_clears_the_preview() {
        let model = phrase_model(|samples| {
            // The preview hears something; the phrase's own decode hears nothing.
            Ok(if samples < 16 * 2400 {
                "پیش".to_string()
            } else {
                String::new()
            })
        });
        let mut events = Vec::new();
        let (clock, blocks) = audio_clock(100);
        let mut source = Blocks::of(&[tone(2500), silence(900)], 3200);
        let outcome = run_phrase_session(&model, Ticking(&mut source, blocks), clock, |e| {
            events.push(e)
        });
        assert!(events.contains(&SessionEvent::Live("پیش".into())));
        assert_eq!(events.last(), Some(&SessionEvent::Live(String::new())));
        assert_eq!(outcome.text, "");
    }

    /// Counts the blocks handed out, for [`audio_clock`].
    struct Ticking<'a>(&'a mut Blocks, Rc<Cell<u64>>);

    impl AudioSource for Ticking<'_> {
        fn next_block(&mut self) -> Option<Vec<u8>> {
            self.1.set(self.1.get() + 1);
            self.0.next_block()
        }
        fn waiting(&self) -> bool {
            false
        }
    }

    #[test]
    fn the_open_phrase_is_previewed_about_once_a_second() {
        let model = phrase_model(|samples| Ok(format!("{}", samples / 16)));
        let mut events = Vec::new();
        let (clock, blocks) = audio_clock(100);
        let mut source = Blocks::of(&[tone(3000), silence(900)], 3200);
        let outcome = run_phrase_session(&model, Ticking(&mut source, blocks), clock, |e| {
            events.push(e)
        });
        let previews: Vec<&SessionEvent> = events[1..events.len() - 1].iter().collect();
        // At 0.8 s (long enough), then every second: 1.8 s and 2.8 s. The pause ends the
        // phrase at 3.7 s, before the next one would be due.
        assert_eq!(
            previews,
            [
                &SessionEvent::Live("800".into()),
                &SessionEvent::Live("1800".into()),
                &SessionEvent::Live("2800".into()),
            ]
        );
        // The phrase itself: the speech and 200 ms of the pause.
        assert_eq!(outcome.text, "3200");
        assert_eq!(model.decodes.get(), 4);
    }

    #[test]
    fn no_preview_while_the_model_is_behind_the_speaker() {
        struct Behind(Blocks);
        impl AudioSource for Behind {
            fn next_block(&mut self) -> Option<Vec<u8>> {
                self.0.next_block()
            }
            fn waiting(&self) -> bool {
                true
            }
        }
        let model = phrase_model(|_| Ok("متن".into()));
        let source = Behind(Blocks::of(&[tone(3000), silence(900)], 3200));
        let outcome = run_phrase_session(&model, source, Instant::now, |_| {});
        assert_eq!(outcome.text, "متن");
        assert_eq!(model.decodes.get(), 1);
    }

    #[test]
    fn the_microphone_channel_is_an_audio_source() {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        for block in [tone(800), silence(900)].concat().chunks(320) {
            sender.send(block.to_vec()).unwrap();
        }
        drop(sender);
        let model = phrase_model(|_| Ok("سلام".into()));
        let outcome = run_phrase_session(&model, receiver, Instant::now, |_| {});
        assert_eq!(outcome.text, "سلام");
    }

    /// A model that "hears" one word per 100 ms of loud audio.
    #[derive(Default)]
    struct FakeLive {
        opened: Cell<usize>,
        closed: Rc<Cell<usize>>,
        finished: Rc<Cell<usize>>,
        fail_on_accept: Cell<bool>,
        fail_on_open: Cell<bool>,
        /// Sizes of the pieces of audio the streams got.
        steps: Rc<RefCell<Vec<usize>>>,
    }

    struct FakeStream<'a> {
        model: &'a FakeLive,
        words: Vec<String>,
    }

    impl LiveModel for FakeLive {
        fn open_live(&self) -> Result<Box<dyn LiveStream + '_>, String> {
            if self.fail_on_open.get() {
                return Err("no model".into());
            }
            self.opened.set(self.opened.get() + 1);
            Ok(Box::new(FakeStream {
                model: self,
                words: Vec::new(),
            }))
        }
    }

    impl LiveStream for FakeStream<'_> {
        fn accept(&mut self, samples: &[f32]) -> Result<(), String> {
            if self.model.fail_on_accept.get() {
                return Err("model failed".into());
            }
            self.model.steps.borrow_mut().push(samples.len());
            if samples.iter().any(|s| s.abs() > 0.1) {
                self.words.push(format!("w{}", self.words.len() + 1));
            }
            Ok(())
        }
        fn text(&mut self) -> Result<String, String> {
            Ok(self.words.join(" "))
        }
        fn finish(&mut self) -> Result<String, String> {
            self.model.finished.set(self.model.finished.get() + 1);
            self.text()
        }
    }

    impl Drop for FakeStream<'_> {
        fn drop(&mut self) {
            self.model.closed.set(self.model.closed.get() + 1);
        }
    }

    fn run_live(
        model: &FakeLive,
        audio: &[Vec<u8>],
        block: usize,
    ) -> (SessionOutcome, Vec<SessionEvent>) {
        let mut events = Vec::new();
        let outcome = run_live_session(model, Blocks::of(audio, block), |e| events.push(e));
        (outcome, events)
    }

    fn live(texts: &[&str]) -> Vec<SessionEvent> {
        texts
            .iter()
            .map(|t| SessionEvent::Live((*t).into()))
            .collect()
    }

    // The cases of the Android keyboard's LiveOfflineSessionTest.
    #[test]
    fn text_shows_while_speaking_before_any_pause() {
        let model = FakeLive::default();
        let (outcome, events) = run_live(&model, &[tone(300)], 3200);
        assert_eq!(events[0], SessionEvent::Opened);
        assert_eq!(events[1..4], live(&["w1", "w1 w2", "w1 w2 w3"]));
        // Stopping settles the last words.
        assert_eq!(events[4..], live(&["w1 w2 w3 "]));
        assert_eq!(outcome.text, "w1 w2 w3");
        assert_eq!(outcome.end, SessionEnd::Finished);
    }

    #[test]
    fn a_pause_settles_the_phrase_and_starts_a_fresh_stream() {
        let model = FakeLive::default();
        let (outcome, events) = run_live(&model, &[tone(300), silence(1000), tone(200)], 3200);
        assert!(events.contains(&SessionEvent::Live("w1 w2 w3 ".into())));
        // The second phrase counts from one again: it is a new stream.
        assert!(events.contains(&SessionEvent::Live("w1 w2 w3 w1 w2".into())));
        assert_eq!(outcome.text, "w1 w2 w3 w1 w2");
        assert_eq!(model.opened.get(), 2);
        assert_eq!(model.finished.get(), 2);
        assert_eq!(model.closed.get(), 2);
    }

    #[test]
    fn stopping_decodes_the_last_words_and_closes_the_stream() {
        let model = FakeLive::default();
        let (outcome, events) = run_live(&model, &[tone(200)], 3200);
        assert_eq!(events.last(), Some(&SessionEvent::Live("w1 w2 ".into())));
        assert_eq!(outcome.text, "w1 w2");
        assert_eq!(
            (model.opened.get(), model.finished.get(), model.closed.get()),
            (1, 1, 1)
        );
    }

    #[test]
    fn a_model_failure_during_dictation_is_reported_not_swallowed() {
        let model = FakeLive::default();
        model.fail_on_accept.set(true);
        let (outcome, events) = run_live(&model, &[tone(100)], 3200);
        assert_eq!(outcome.end, SessionEnd::Failed(Failure::OfflineEngine));
        assert_eq!(outcome.detail.as_deref(), Some("model failed"));
        assert!(outcome.opened);
        assert_eq!(events, [SessionEvent::Opened]);
        assert_eq!(model.closed.get(), 1);
    }

    #[test]
    fn a_model_that_cannot_open_reports_failure_instead_of_opening() {
        let model = FakeLive::default();
        model.fail_on_open.set(true);
        let (outcome, events) = run_live(&model, &[tone(300)], 3200);
        assert_eq!(outcome.end, SessionEnd::Failed(Failure::OfflineEngine));
        assert!(!outcome.opened);
        assert!(events.is_empty());
    }

    #[test]
    fn small_microphone_blocks_reach_the_model_in_steps_of_100_ms() {
        let model = FakeLive::default();
        // 10 ms blocks, and a length that leaves a rest: 250 ms.
        let (outcome, _) = run_live(&model, &[tone(250)], 320);
        assert_eq!(*model.steps.borrow(), [1600, 1600, 800]);
        assert_eq!(outcome.text, "w1 w2 w3");
        assert_eq!(outcome.audio_bytes, 250 * 32);
    }

    #[test]
    fn a_block_that_cuts_a_sample_in_half_loses_nothing() {
        let model = FakeLive::default();
        let (outcome, _) = run_live(&model, &[tone(300)], 3201);
        assert_eq!(model.steps.borrow().iter().sum::<usize>(), 300 * 16);
        assert_eq!(outcome.audio_bytes, 300 * 32);
    }

    #[test]
    fn numbers_become_digits_in_live_text_too() {
        struct Numbers;
        struct NumberStream(usize);
        impl LiveModel for Numbers {
            fn open_live(&self) -> Result<Box<dyn LiveStream + '_>, String> {
                Ok(Box::new(NumberStream(0)))
            }
        }
        impl LiveStream for NumberStream {
            fn accept(&mut self, _: &[f32]) -> Result<(), String> {
                self.0 += 1;
                Ok(())
            }
            fn text(&mut self) -> Result<String, String> {
                Ok(["صد", "صد و", "صد و بیست"][self.0.min(3) - 1].to_string())
            }
            fn finish(&mut self) -> Result<String, String> {
                Ok(" صد و بیست و سه ".to_string())
            }
        }
        let mut events = Vec::new();
        let outcome =
            run_live_session(&Numbers, Blocks::of(&[tone(300)], 3200), |e| events.push(e));
        assert_eq!(events[1..], live(&["۱۰۰", "۱۰۰ و", "۱۲۰", "۱۲۳ "]));
        assert_eq!(outcome.text, "۱۲۳");
    }
}

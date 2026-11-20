//! A whole online dictation against a local live-socket server whose links break as the
//! test says, and a local HTTP server for the one-file send: the reconnects with the
//! recording sent again, the fallback to one file, and the refusals that are never retried.
//! And the dictations that run on this machine, from the start or from a broken link on:
//! nothing of them goes to either server.

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use mirza_desktop_core::api::{Api, ApiError, BatchTiming};
use mirza_desktop_core::dictation::{
    run_dictation, DictationEvent, DictationOutcome, NextLink, WholeAudio, MAX_RECONNECTS,
    REPLAY_LIMIT_BYTES,
};
use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::log::EventLog;
use mirza_desktop_core::offline::choice::Engine;
use mirza_desktop_core::offline::session::{run_phrase_session, AudioSource, PhraseModel};
use mirza_desktop_core::recent;
use mirza_desktop_core::session::{LinkEvent, SessionEvent, SessionParams};
use serde_json::{json, Value};
use support::{reply, Asked, FakeServer, Reply};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_async, WebSocketStream};

/// How one live link behaves.
#[derive(Clone, Copy)]
enum Link {
    /// Shows the first words while audio comes in; after "end" the whole text and `finished`.
    Transcribes,
    /// Takes some audio, shows these words (when any), then drops the connection.
    Drops(Option<&'static str>),
    /// Takes this many bytes of audio, then drops the connection.
    DropsAfter(usize),
    /// Takes the audio and "end", then drops the connection without a word.
    DropsAfterEnd,
    /// Shows a word, takes "end", and never says `finished`.
    NeverFinishes,
    /// Closes with this code as soon as the config came.
    Closes(u16),
    /// Shows a word, then sends an error with this `error_code`.
    Refuses(&'static str),
}

/// What one link saw from the app.
#[derive(Default, Debug, Clone)]
struct SeenLink {
    config: Option<Value>,
    audio: Vec<u8>,
    got_end: bool,
}

type Socket = WebSocketStream<TcpStream>;

async fn send_json(socket: &mut Socket, value: Value) {
    let _ = socket.send(Message::text(value.to_string())).await;
}

/// Reads until "end" (true) or the app is gone (false). `on_audio` is sent at the first audio.
async fn read_until_end(
    socket: &mut Socket,
    seen: &Mutex<Vec<SeenLink>>,
    index: usize,
    mut on_audio: Option<Value>,
    stop_at_audio: bool,
) -> bool {
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                let mut seen = seen.lock().unwrap();
                if seen[index].config.is_none() {
                    seen[index].config = Some(value);
                } else if value == json!({"type": "end"}) {
                    seen[index].got_end = true;
                    return true;
                }
            }
            Message::Binary(bytes) => {
                seen.lock().unwrap()[index].audio.extend_from_slice(&bytes);
                if let Some(words) = on_audio.take() {
                    send_json(socket, words).await;
                }
                if stop_at_audio {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

async fn serve(stream: TcpStream, link: Link, seen: Arc<Mutex<Vec<SeenLink>>>, index: usize) {
    let Ok(mut socket) = accept_async(stream).await else {
        return;
    };
    let words = |text: &str| Some(json!({"type": "final", "text": text, "tokens": []}));
    match link {
        Link::Transcribes => {
            let first = json!({"type": "partial", "text": "فردا ساع", "tokens": []});
            if read_until_end(&mut socket, &seen, index, Some(first), false).await {
                send_json(
                    &mut socket,
                    json!({"type": "session", "billing": "subscription", "seconds_left": 3540}),
                )
                .await;
                send_json(
                    &mut socket,
                    json!({"type": "final", "text": "فردا ساعت ده جلسه داریم. <end>"}),
                )
                .await;
                send_json(
                    &mut socket,
                    json!({"type": "finished", "task_uid": "0193-abc"}),
                )
                .await;
                let _ = socket.close(None).await;
            }
        }
        Link::Drops(text) => {
            read_until_end(&mut socket, &seen, index, text.and_then(words), true).await;
            // Dropping the socket cuts the connection with no close frame.
        }
        Link::DropsAfter(bytes) => {
            while seen.lock().unwrap()[index].audio.len() < bytes {
                if read_until_end(&mut socket, &seen, index, None, true).await {
                    break;
                }
            }
        }
        Link::DropsAfterEnd => {
            read_until_end(&mut socket, &seen, index, None, false).await;
        }
        Link::NeverFinishes => {
            if read_until_end(&mut socket, &seen, index, words("نیمهٔ "), false).await {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        Link::Closes(code) => {
            read_until_end(&mut socket, &seen, index, None, true).await;
            let frame = CloseFrame {
                code: CloseCode::from(code),
                reason: "".into(),
            };
            let _ = socket.close(Some(frame)).await;
        }
        Link::Refuses(error_code) => {
            read_until_end(&mut socket, &seen, index, words("متن تا اینجا "), true).await;
            send_json(
                &mut socket,
                json!({"type": "error", "error_code": error_code, "detail": "refused", "task_uid": "0193-abc"}),
            )
            .await;
            let _ = socket.close(None).await;
        }
    }
}

/// When the user stops.
enum Stop {
    /// Shortly after the first audio was given.
    Soon,
    /// Once these events have been seen; then `more` blocks are spoken and the user stops.
    When(fn(&[DictationEvent]) -> bool),
    /// Never: the dictation has to end by itself.
    Never,
}

struct Scene {
    links: Vec<Link>,
    /// The answers of the HTTP server (the one-file send).
    http: Box<dyn Fn(&Asked) -> Reply + Send + Sync>,
    /// Microphone blocks of 10 ms given before the socket is open.
    blocks: usize,
    /// Blocks spoken after the `Stop::When` events were seen.
    more: usize,
    stop: Stop,
    signed_in: bool,
    /// The engine choice is "offline" from this link on (the first link is 0).
    offline_from: usize,
    /// What the speech model on this machine makes of a phrase.
    model: Result<&'static str, &'static str>,
}

struct Run {
    outcome: DictationOutcome,
    events: Vec<DictationEvent>,
    links: Vec<SeenLink>,
    asked: Vec<Asked>,
    /// Everything the microphone gave.
    spoken: Vec<u8>,
    /// The audio the speech model on this machine was given.
    heard_here: Vec<u8>,
}

/// A speech model on this machine that makes the same of every phrase.
struct OnePhrase(Result<&'static str, &'static str>);

impl PhraseModel for OnePhrase {
    fn decode(&self, _samples: &[f32]) -> Result<String, String> {
        self.0.map(str::to_string).map_err(str::to_string)
    }
}

/// The audio of an offline session, kept as it is handed out.
struct Listening {
    audio: mpsc::UnboundedReceiver<Vec<u8>>,
    heard: Arc<Mutex<Vec<u8>>>,
}

impl AudioSource for Listening {
    fn next_block(&mut self) -> Option<Vec<u8>> {
        let block = self.audio.next_block()?;
        self.heard.lock().unwrap().extend_from_slice(&block);
        Some(block)
    }
    fn waiting(&self) -> bool {
        self.audio.waiting()
    }
}

fn block(n: usize) -> Vec<u8> {
    vec![(n % 251) as u8; 320]
}

/// The HTTP answers of a one-file send that works: the upload, the task, one "not yet"
/// and then the text.
fn file_becomes_text(text: &'static str) -> Box<dyn Fn(&Asked) -> Reply + Send + Sync> {
    let polls = AtomicUsize::new(0);
    Box::new(
        move |asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => reply(
                200,
                r#"{"url":"https://media.example/f/dictation one.wav","uid":"m-1"}"#,
            ),
            ("POST", "/api/ai/v1/transcribes") => {
                reply(200, r#"{"uid":"t-1","task_status":"init"}"#)
            }
            ("GET", "/api/ai/v1/transcribes/t-1") => {
                if polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    reply(
                        200,
                        r#"{"uid":"t-1","task_status":"processing","result":null}"#,
                    )
                } else {
                    reply(
                        200,
                        &json!({"uid": "t-1", "task_status": "completed", "result": text})
                            .to_string(),
                    )
                }
            }
            _ => reply(404, "{}"),
        },
    )
}

fn no_http() -> Box<dyn Fn(&Asked) -> Reply + Send + Sync> {
    Box::new(|_| reply(500, "{}"))
}

const FAST: BatchTiming = BatchTiming {
    poll_every: Duration::from_millis(20),
    longest_wait: Duration::from_secs(5),
};

async fn dictate(scene: Scene) -> Run {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server_seen = seen.clone();
    let links = scene.links;
    tokio::spawn(async move {
        let mut index = 0;
        while let Ok((stream, _)) = listener.accept().await {
            server_seen.lock().unwrap().push(SeenLink::default());
            // A link the test did not expect is dropped at once and fails the count.
            if let Some(link) = links.get(index) {
                tokio::spawn(serve(stream, *link, server_seen.clone(), index));
            }
            index += 1;
        }
    });
    let http = Arc::new(FakeServer::start(scene.http).await);

    let mut params =
        SessionParams::dictation(&format!("http://{address}/api/ai/v1"), "tok-1", "session-1");
    params.finish_grace = Duration::from_millis(300);
    let signed_in = scene.signed_in;
    let offline_from = scene.offline_from;
    let mut asked_for_links = 0;
    let next_link = move || {
        let params = params.clone();
        let offline = asked_for_links >= offline_from;
        asked_for_links += 1;
        async move {
            if offline {
                Ok(NextLink::Offline)
            } else if signed_in {
                Ok(NextLink::Online(params))
            } else {
                Err((Failure::SignedOut, "no token".to_string()))
            }
        }
    };
    let heard_here = Arc::new(Mutex::new(Vec::new()));
    // The real offline session, on a blocking thread as in the app, with a model that
    // needs no files.
    let offline = {
        let heard = heard_here.clone();
        let model = scene.model;
        move |audio| {
            let audio = Listening {
                audio,
                heard: heard.clone(),
            };
            async move {
                tokio::task::spawn_blocking(move || {
                    run_phrase_session(&OnePhrase(model), audio, Instant::now, |_| {})
                })
                .await
                .unwrap()
            }
        }
    };
    let whole_audio = {
        let http = http.clone();
        move |pcm: Vec<u8>| async move {
            let base = http.api_base();
            let api = Api {
                http: &http.http,
                api_base: &base,
                token: "tok-1",
            };
            api.transcribe_whole_audio(&pcm, "session-1", FAST).await
        }
    };

    let (audio, audio_rx) = mpsc::unbounded_channel();
    let mut spoken = Vec::new();
    for n in 0..scene.blocks {
        spoken.extend_from_slice(&block(n));
        audio.send(block(n)).unwrap();
    }
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let dictation = tokio::spawn(run_dictation(
        next_link,
        offline,
        audio_rx,
        whole_audio,
        Duration::from_millis(10),
        move |event| {
            let _ = event_tx.send(event);
        },
    ));

    let mut events = Vec::new();
    let mut dictation = dictation;
    match scene.stop {
        Stop::Never => {
            let outcome = tokio::time::timeout(Duration::from_secs(20), &mut dictation)
                .await
                .expect("the dictation never ended by itself")
                .unwrap();
            while let Ok(event) = event_rx.try_recv() {
                events.push(event);
            }
            let links = seen.lock().unwrap().clone();
            return Run {
                outcome,
                events,
                links,
                asked: http.asked(),
                spoken,
                heard_here: heard_here.lock().unwrap().clone(),
            };
        }
        Stop::Soon => tokio::time::sleep(Duration::from_millis(150)).await,
        Stop::When(seen_enough) => {
            while !seen_enough(&events) {
                let event = tokio::time::timeout(Duration::from_secs(10), event_rx.recv())
                    .await
                    .expect("the awaited events never came")
                    .expect("the dictation ended before the awaited events");
                events.push(event);
            }
            for n in scene.blocks..scene.blocks + scene.more {
                spoken.extend_from_slice(&block(n));
                audio.send(block(n)).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    drop(audio);
    let outcome = tokio::time::timeout(Duration::from_secs(20), dictation)
        .await
        .expect("the dictation never ended")
        .unwrap();
    while let Ok(event) = event_rx.try_recv() {
        events.push(event);
    }
    let links = seen.lock().unwrap().clone();
    let heard_here = heard_here.lock().unwrap().clone();
    Run {
        outcome,
        events,
        links,
        asked: http.asked(),
        spoken,
        heard_here,
    }
}

fn opened(events: &[DictationEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                DictationEvent::Link(LinkEvent::Session(SessionEvent::Opened))
            )
        })
        .count()
}

fn scene(links: Vec<Link>) -> Scene {
    Scene {
        links,
        http: no_http(),
        blocks: 60,
        more: 0,
        stop: Stop::Soon,
        signed_in: true,
        offline_from: usize::MAX,
        model: Ok(""),
    }
}

/// A dictation whose engine choice is "offline" from its start.
fn offline_scene(model: Result<&'static str, &'static str>) -> Scene {
    Scene {
        offline_from: 0,
        model,
        // Both servers would answer: a request to either is seen, not hidden by a failure.
        http: file_becomes_text("متن سرور"),
        ..scene(vec![Link::Transcribes])
    }
}

#[tokio::test]
async fn a_healthy_link_needs_no_recovery() {
    let run = dictate(scene(vec![Link::Transcribes])).await;

    // The recogniser's mark is not part of the text.
    assert_eq!(run.outcome.text, "فردا ساعت ده جلسه داریم.");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.reconnects, 0);
    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert_eq!(run.outcome.task_uid.as_deref(), Some("0193-abc"));
    assert_eq!(run.outcome.billing, Some("subscription"));
    assert_eq!(run.outcome.audio_bytes, 60 * 320);
    assert_eq!(run.outcome.end, "finished");
    assert!(run.outcome.opened);
    assert_eq!(run.outcome.notice(), None);
    assert!(run.outcome.may_clean_up());
    assert_eq!(run.links.len(), 1);
    assert_eq!(run.links[0].audio, run.spoken);
    assert!(run.asked.is_empty());
}

#[tokio::test]
async fn a_link_that_drops_once_is_replaced_and_gets_the_whole_recording_again() {
    let run = dictate(Scene {
        more: 20,
        stop: Stop::When(|events| opened(events) == 2),
        ..scene(vec![Link::Drops(Some("فردا ")), Link::Transcribes])
    })
    .await;

    assert_eq!(run.outcome.text, "فردا ساعت ده جلسه داریم.");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.reconnects, 1);
    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert!(run.events.contains(&DictationEvent::Reconnecting(1)));
    assert_eq!(run.links.len(), 2);
    // The new link gets everything from the first word on, also what was said after the break.
    assert_eq!(run.links[1].audio.len(), 80 * 320);
    assert_eq!(run.links[1].audio, run.spoken);
    assert!(run.links[1].got_end);
    // The same attempt on both links, so the server charges the dictation once.
    for link in &run.links {
        assert_eq!(link.config.as_ref().unwrap()["attempt_id"], "session-1");
    }
    assert!(run.asked.is_empty());
}

#[tokio::test]
async fn after_four_broken_links_the_recording_is_sent_as_one_file() {
    let run = dictate(Scene {
        http: file_becomes_text("فردا ساعت ده جلسه داریم. end."),
        more: 20,
        stop: Stop::When(|events| events.contains(&DictationEvent::RecordingWithoutLink)),
        ..scene(vec![Link::Drops(Some("فردا ")); 4])
    })
    .await;

    assert_eq!(run.outcome.text, "فردا ساعت ده جلسه داریم.");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.reconnects, MAX_RECONNECTS);
    assert_eq!(run.outcome.whole_audio, WholeAudio::Succeeded);
    // No live transcription stands behind this text.
    assert_eq!(run.outcome.task_uid, None);
    assert_eq!(run.outcome.notice(), None);
    assert!(run.outcome.may_clean_up());
    assert_eq!(run.links.len(), 4);
    let order: Vec<&DictationEvent> = run
        .events
        .iter()
        .filter(|event| !matches!(event, DictationEvent::Link(_)))
        .collect();
    assert_eq!(
        order,
        [
            &DictationEvent::Reconnecting(1),
            &DictationEvent::Reconnecting(2),
            &DictationEvent::Reconnecting(3),
            &DictationEvent::RecordingWithoutLink,
            &DictationEvent::SendingWholeAudio,
        ]
    );

    // The upload: one multipart file, a WAV of everything that was said.
    let paths: Vec<(&str, &str)> = run
        .asked
        .iter()
        .map(|asked| (asked.method.as_str(), asked.path.as_str()))
        .collect();
    assert_eq!(
        paths,
        [
            ("POST", "/api/media/v1/f/upload"),
            ("POST", "/api/ai/v1/transcribes"),
            ("GET", "/api/ai/v1/transcribes/t-1"),
            ("GET", "/api/ai/v1/transcribes/t-1"),
        ]
    );
    for asked in &run.asked {
        assert_eq!(asked.header("authorization"), "Bearer tok-1");
    }
    let upload = &run.asked[0];
    assert_eq!(
        upload.header("content-type"),
        "multipart/form-data; boundary=mirza-session-1"
    );
    let head = "--mirza-session-1\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n";
    let tail = "\r\n--mirza-session-1--\r\n";
    assert!(upload.body.starts_with(head.as_bytes()));
    assert!(upload.body.ends_with(tail.as_bytes()));
    let wav = &upload.body[head.len()..upload.body.len() - tail.len()];
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[44..], &run.spoken[..]);
    assert_eq!(run.spoken.len(), 80 * 320);

    // The task: the file's address without a space, the length, and the same attempt.
    assert_eq!(
        run.asked[1].json(),
        json!({
            "file_url": "https://media.example/f/dictation%20one.wav",
            "audio_duration_seconds": 0.8,
            "meta_data": {
                "source": "desktop",
                "app_version": env!("CARGO_PKG_VERSION"),
                "attempt_id": "session-1",
            },
        })
    );
}

#[tokio::test]
async fn a_recording_too_long_to_send_again_goes_straight_to_the_file() {
    let blocks = REPLAY_LIMIT_BYTES as usize / 320 + 10;
    let run = dictate(Scene {
        http: file_becomes_text("متن بلند"),
        blocks,
        stop: Stop::When(|events| events.contains(&DictationEvent::RecordingWithoutLink)),
        ..scene(vec![Link::DropsAfter(REPLAY_LIMIT_BYTES as usize + 320)])
    })
    .await;

    assert_eq!(run.outcome.text, "متن بلند");
    assert_eq!(run.outcome.reconnects, 0);
    assert_eq!(run.outcome.whole_audio, WholeAudio::Succeeded);
    assert_eq!(run.links.len(), 1);
    // The whole recording is in the file, however long.
    let wav = run.asked[0].body.len() - 44;
    assert!(wav > blocks * 320 && wav < blocks * 320 + 400, "{wav}");
}

#[tokio::test]
async fn a_link_lost_after_the_user_stopped_goes_straight_to_the_file() {
    let run = dictate(Scene {
        http: file_becomes_text("متن از فایل"),
        ..scene(vec![Link::DropsAfterEnd])
    })
    .await;

    assert_eq!(run.outcome.text, "متن از فایل");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.reconnects, 0);
    assert_eq!(run.outcome.whole_audio, WholeAudio::Succeeded);
    assert_eq!(run.links.len(), 1);
    assert!(run.links[0].got_end);
    // The user had already stopped: no "still recording" is said.
    assert!(!run.events.contains(&DictationEvent::RecordingWithoutLink));
    assert!(run.events.contains(&DictationEvent::SendingWholeAudio));
}

#[tokio::test]
async fn without_finished_the_recording_is_sent_whole() {
    let run = dictate(Scene {
        http: file_becomes_text("نیمهٔ اول و نیمهٔ دوم"),
        ..scene(vec![Link::NeverFinishes])
    })
    .await;

    // The text of the live link may stop mid-sentence; the file's text is whole.
    assert_eq!(run.outcome.text, "نیمهٔ اول و نیمهٔ دوم");
    assert_eq!(run.outcome.end, "finish_timeout");
    assert_eq!(run.outcome.whole_audio, WholeAudio::Succeeded);
    assert_eq!(run.links.len(), 1);
}

#[tokio::test]
async fn too_little_audio_is_never_sent_as_a_file() {
    // A quarter of a second: no words in it.
    let run = dictate(Scene {
        blocks: 25,
        ..scene(vec![Link::DropsAfterEnd])
    })
    .await;

    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert_eq!(run.outcome.failure, Some(Failure::Cut));
    assert!(run.asked.is_empty());
}

#[tokio::test]
async fn a_one_file_send_that_fails_keeps_the_words_already_heard() {
    let run = dictate(Scene {
        stop: Stop::When(|events| events.contains(&DictationEvent::RecordingWithoutLink)),
        ..scene(vec![Link::Drops(Some("فردا ساعت ")); 4])
    })
    .await;

    assert_eq!(run.outcome.text, "فردا ساعت");
    assert_eq!(run.outcome.whole_audio, WholeAudio::Failed);
    assert_eq!(run.outcome.failure, Some(Failure::ServerDown));
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("ارتباط کند بود؛ شاید آخر متن جا افتاده باشد.")
    );
    // Not whole: it goes in as it is.
    assert!(!run.outcome.may_clean_up());
    assert_eq!(run.asked.len(), 1);
}

#[tokio::test]
async fn a_one_file_send_that_fails_with_no_words_says_so() {
    let run = dictate(Scene {
        http: Box::new(|_| reply(402, r#"{"detail":"Insufficient funds"}"#)),
        ..scene(vec![Link::DropsAfterEnd])
    })
    .await;

    assert_eq!(run.outcome.text, "");
    assert_eq!(run.outcome.whole_audio, WholeAudio::Failed);
    assert_eq!(run.outcome.failure, Some(Failure::NoCredit));
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("ارسال صدا نشد. اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید.")
    );
}

#[tokio::test]
async fn a_refusal_is_never_tried_again() {
    let refusals = [
        (Link::Closes(4401), Failure::SignedOut, ""),
        (Link::Closes(4402), Failure::NoCredit, ""),
        (Link::Closes(4403), Failure::NotAllowed, ""),
        (
            Link::Refuses("session_over"),
            Failure::SessionOver,
            "متن تا اینجا",
        ),
        (
            Link::Refuses("subscription_exhausted"),
            Failure::SubscriptionExhausted,
            "متن تا اینجا",
        ),
        (
            Link::Refuses("insufficient_quota"),
            Failure::NoCredit,
            "متن تا اینجا",
        ),
    ];
    for (link, failure, text) in refusals {
        // The user never stops: the dictation ends by itself.
        let run = dictate(Scene {
            stop: Stop::Never,
            ..scene(vec![link, Link::Transcribes])
        })
        .await;
        assert_eq!(run.outcome.failure, Some(failure));
        assert_eq!(run.outcome.text, text, "{failure:?}");
        assert_eq!(run.outcome.reconnects, 0, "{failure:?}");
        assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed, "{failure:?}");
        assert_eq!(run.links.len(), 1, "{failure:?}");
        assert!(run.asked.is_empty(), "{failure:?}");
        assert!(!run.outcome.may_clean_up());
    }
}

#[tokio::test]
async fn a_dictation_the_server_closed_keeps_its_words_and_says_to_start_again() {
    let run = dictate(Scene {
        stop: Stop::Never,
        ..scene(vec![Link::Refuses("session_over")])
    })
    .await;

    assert_eq!(run.outcome.text, "متن تا اینجا");
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("این دیکته روی سرور بسته شد؛ دوباره میان‌بر را بزنید و ادامه دهید.")
    );
}

#[tokio::test]
async fn without_a_sign_in_nothing_is_tried() {
    let run = dictate(Scene {
        signed_in: false,
        stop: Stop::Never,
        ..scene(vec![Link::Transcribes])
    })
    .await;

    assert_eq!(run.outcome.failure, Some(Failure::SignedOut));
    assert!(!run.outcome.opened);
    assert!(run.links.is_empty());
    assert!(run.asked.is_empty());
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("دیکته انجام نشد. از حساب میرزا بیرون آمده‌اید؛ دوباره وارد شوید.")
    );
}

#[tokio::test]
async fn the_log_of_a_recovered_dictation_never_holds_the_text() {
    let run = dictate(Scene {
        http: file_becomes_text("فردا ساعت ده جلسه داریم."),
        stop: Stop::When(|events| events.contains(&DictationEvent::RecordingWithoutLink)),
        ..scene(vec![Link::Drops(Some("فردا ")); 4])
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let log = EventLog::open(dir.path());
    log.info(
        "dictation_end",
        Some("session-1"),
        &run.outcome.log_fields(),
    );

    let raw = std::fs::read_to_string(log.path().unwrap()).unwrap();
    for word in ["فردا", "جلسه", "tok-1", "media.example"] {
        assert!(!raw.contains(word), "the log holds {word:?}: {raw}");
    }
    let event: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
    assert_eq!(event["session_id"], "session-1");
    assert_eq!(event["reconnects"], 3);
    assert_eq!(event["whole_audio"], "succeeded");
    assert_eq!(event["audio_ms"], 600);
    assert_eq!(event["text_chars"], 24);
    assert_eq!(event["end"], "failed");
    assert!(event.get("failure").is_none());
}

// Where offline and online meet.

#[tokio::test]
async fn a_dictation_on_this_machine_asks_the_service_for_nothing() {
    let run = dictate(offline_scene(Ok("سلام دنیا"))).await;

    assert_eq!(run.outcome.engine, Engine::Offline);
    assert_eq!(run.outcome.text, "سلام دنیا");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.end, "finished");
    assert_eq!(run.outcome.notice(), None);
    assert_eq!(run.heard_here, run.spoken);
    // No live link, no one-file send; and the text is whole, but it is not tidied up
    // and the subscription is not read again: both are requests to the service.
    assert!(run.links.is_empty());
    assert!(run.asked.is_empty());
    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert_eq!(run.outcome.task_uid, None);
    assert_eq!(run.outcome.billing, None);
    assert!(!run.outcome.may_clean_up());
    assert!(!run.outcome.used_service());
    assert!(!run
        .events
        .iter()
        .any(|event| matches!(event, DictationEvent::Link(LinkEvent::Paid(_)))));
}

#[tokio::test]
async fn an_online_dictation_is_tidied_up_and_counts_against_the_subscription() {
    let run = dictate(scene(vec![Link::Transcribes])).await;

    assert_eq!(run.outcome.engine, Engine::Online);
    assert!(run.outcome.may_clean_up());
    assert!(run.outcome.used_service());
    assert!(run.heard_here.is_empty());
    assert!(run
        .events
        .iter()
        .any(|event| matches!(event, DictationEvent::Link(LinkEvent::Paid(_)))));
}

#[tokio::test]
async fn what_was_said_offline_is_kept_among_the_recent_writings() {
    let dir = tempfile::tempdir().unwrap();
    let online = dictate(scene(vec![Link::Transcribes])).await;
    recent::add(dir.path(), &online.outcome.text).unwrap();
    let offline = dictate(offline_scene(Ok("سلام دنیا"))).await;
    recent::add(dir.path(), &offline.outcome.text).unwrap();

    // Newest first; only the texts, nothing about where they were made.
    assert_eq!(
        recent::load(dir.path()),
        ["سلام دنیا", "فردا ساعت ده جلسه داریم."]
    );
}

#[tokio::test]
async fn a_model_that_fails_is_not_tried_again_and_nothing_is_sent() {
    let run = dictate(offline_scene(Err("the model broke"))).await;

    assert_eq!(run.outcome.engine, Engine::Offline);
    assert_eq!(run.outcome.failure, Some(Failure::OfflineEngine));
    assert_eq!(run.outcome.text, "");
    assert_eq!(run.outcome.reconnects, 0);
    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert!(run.links.is_empty());
    assert!(run.asked.is_empty());
    assert!(!run.outcome.may_clean_up());
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("دیکته انجام نشد. دیکتهٔ آفلاین روی این دستگاه کار نکرد؛ دوباره امتحان کنید، یا در تنظیمات «آنلاین» را انتخاب کنید.")
    );
}

#[tokio::test]
async fn a_link_that_breaks_when_the_network_is_gone_goes_on_on_this_machine() {
    // Android: `DictationEngines.open` picks the engine again for every new link.
    let run = dictate(Scene {
        offline_from: 1,
        model: Ok("سلام دنیا"),
        http: file_becomes_text("متن سرور"),
        more: 30,
        stop: Stop::When(|events| events.contains(&DictationEvent::Reconnecting(1))),
        ..scene(vec![Link::Drops(Some("فردا ")), Link::Transcribes])
    })
    .await;

    assert_eq!(run.outcome.engine, Engine::Offline);
    assert_eq!(run.outcome.text, "سلام دنیا");
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.reconnects, 1);
    // The model heard the recording from its start, with what was said after the break.
    assert_eq!(run.spoken.len(), 90 * 320);
    assert_eq!(run.heard_here, run.spoken);
    // One live link, the broken one; after it the service is asked for nothing.
    assert_eq!(run.links.len(), 1);
    assert!(run.asked.is_empty());
    assert_eq!(run.outcome.whole_audio, WholeAudio::NotUsed);
    assert!(!run.outcome.may_clean_up());
    // The broken live link was open, so the subscription may have been used: read it again.
    assert!(run.outcome.used_service());
}

#[tokio::test]
async fn a_model_that_fails_after_a_broken_link_keeps_the_words_and_says_so() {
    let run = dictate(Scene {
        offline_from: 1,
        model: Err("the model broke"),
        more: 30,
        stop: Stop::When(|events| events.contains(&DictationEvent::Reconnecting(1))),
        ..scene(vec![Link::Drops(Some("فردا ")), Link::Transcribes])
    })
    .await;

    assert_eq!(run.outcome.failure, Some(Failure::OfflineEngine));
    // The words the live link heard are inserted, and the user is told the text stopped.
    assert_eq!(run.outcome.text, "فردا");
    assert_eq!(
        run.outcome.notice().as_deref(),
        Some("دیکتهٔ آفلاین روی این دستگاه کار نکرد؛ دوباره امتحان کنید، یا در تنظیمات «آنلاین» را انتخاب کنید.")
    );
    assert!(run.asked.is_empty());
}

#[tokio::test]
async fn an_empty_result_here_does_not_bring_back_the_broken_links_words() {
    let run = dictate(Scene {
        offline_from: 1,
        model: Ok(""),
        more: 30,
        stop: Stop::When(|events| events.contains(&DictationEvent::Reconnecting(1))),
        ..scene(vec![Link::Drops(Some("فردا ")), Link::Transcribes])
    })
    .await;

    // This machine heard the whole recording and found no words: nothing half is inserted.
    assert_eq!(run.outcome.failure, None);
    assert_eq!(run.outcome.text, "");
}

#[tokio::test]
async fn the_end_of_a_dictation_is_logged_with_its_engine() {
    let run = dictate(offline_scene(Ok("سلام دنیا"))).await;
    let dir = tempfile::tempdir().unwrap();
    let log = EventLog::open(dir.path());
    log.info(
        "dictation_end",
        Some("session-1"),
        &run.outcome.log_fields(),
    );

    let raw = std::fs::read_to_string(log.path().unwrap()).unwrap();
    assert!(!raw.contains("سلام"), "the log holds the text: {raw}");
    let event: Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
    assert_eq!(event["engine"], "offline");
    assert_eq!(event["end"], "finished");
    assert_eq!(event["text_chars"], 9);
}

// The one-file send by itself.

async fn whole_audio(
    answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static,
    timing: BatchTiming,
) -> (Result<String, ApiError>, Vec<Asked>) {
    let server = FakeServer::start(answer).await;
    let base = server.api_base();
    let api = Api {
        http: &server.http,
        api_base: &base,
        token: "tok-1",
    };
    let result = api
        .transcribe_whole_audio(&[0u8; 32_000], "session-1", timing)
        .await;
    (result, server.asked())
}

#[tokio::test]
async fn an_upload_answer_with_only_an_id_gives_the_files_address() {
    let (result, asked) = whole_audio(
        |asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => reply(200, r#"{"uid":"m-7","url":""}"#),
            ("POST", _) => reply(200, r#"{"uid":"t-1"}"#),
            _ => reply(200, r#"{"task_status":"Done","result":"متن"}"#),
        },
        FAST,
    )
    .await;

    assert_eq!(result.as_deref(), Ok("متن"));
    let file_url = asked[1].json()["file_url"].as_str().unwrap().to_string();
    assert!(file_url.starts_with("http://127.0.0.1:"), "{file_url}");
    assert!(file_url.ends_with("/api/media/v1/f/m-7"), "{file_url}");
    assert_eq!(asked[1].json()["audio_duration_seconds"], 1.0);
}

#[tokio::test]
async fn an_upload_or_a_task_that_is_refused_ends_the_send() {
    let (result, asked) = whole_audio(|_| reply(413, r#"{"detail":"too large"}"#), FAST).await;
    assert_eq!(result.unwrap_err().failure, Failure::Unknown);
    assert_eq!(asked.len(), 1);

    let (result, _) = whole_audio(|_| reply(200, r#"{"name":"x"}"#), FAST).await;
    let error = result.unwrap_err();
    assert_eq!(error.failure, Failure::ServerDown);
    assert_eq!(error.detail, "upload: answer without an address");

    let (result, asked) = whole_audio(
        |asked| match asked.path.as_str() {
            "/api/media/v1/f/upload" => reply(200, r#"{"url":"https://media.example/a.wav"}"#),
            _ => reply(402, r#"{"detail":"Insufficient funds"}"#),
        },
        FAST,
    )
    .await;
    assert_eq!(result.unwrap_err().failure, Failure::NoCredit);
    assert_eq!(asked.len(), 2);
}

#[tokio::test]
async fn a_failed_task_is_an_error_with_the_servers_persian_sentence() {
    let task = |status: &'static str, detail: &'static str| {
        move |asked: &Asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => {
                reply(200, r#"{"url":"https://media.example/a.wav"}"#)
            }
            ("POST", _) => reply(200, r#"{"uid":"t-1"}"#),
            _ => reply(
                200,
                &json!({"task_status": status, "failure_detail": detail}).to_string(),
            ),
        }
    };
    let (result, _) = whole_audio(task("error", "فایل صدا خوانده نشد."), FAST).await;
    let error = result.unwrap_err();
    assert_eq!(error.failure, Failure::Unknown);
    assert_eq!(error.why(), "فایل صدا خوانده نشد.");

    // English from a library is not shown: the app's own sentence is.
    let (result, _) = whole_audio(task("failed", "ffmpeg exited with 1"), FAST).await;
    assert_eq!(
        result.unwrap_err().why(),
        "کار انجام نشد؛ دوباره امتحان کنید."
    );
}

#[tokio::test]
async fn a_task_that_is_not_done_in_time_is_given_up() {
    let started = std::time::Instant::now();
    let (result, asked) = whole_audio(
        |asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => {
                reply(200, r#"{"url":"https://media.example/a.wav"}"#)
            }
            ("POST", _) => reply(200, r#"{"uid":"t-1"}"#),
            _ => reply(200, r#"{"task_status":"processing"}"#),
        },
        BatchTiming {
            poll_every: Duration::from_millis(20),
            longest_wait: Duration::from_millis(200),
        },
    )
    .await;

    let error = result.unwrap_err();
    assert_eq!(error.failure, Failure::Slow);
    assert_eq!(error.why(), "رونویسی طول کشید؛ دوباره امتحان کنید.");
    assert!(started.elapsed() < Duration::from_secs(3));
    // The upload, the task, and at least one look at it before giving up.
    assert!(asked.len() >= 3, "{}", asked.len());
}

#[tokio::test]
async fn a_status_request_without_an_answer_is_asked_again_and_a_refusal_is_not() {
    let polls = AtomicUsize::new(0);
    let (result, asked) = whole_audio(
        move |asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => {
                reply(200, r#"{"url":"https://media.example/a.wav"}"#)
            }
            ("POST", _) => reply(200, r#"{"uid":"t-1"}"#),
            _ => match polls.fetch_add(1, Ordering::SeqCst) {
                0 => Reply {
                    hang_up: true,
                    ..reply(200, "")
                },
                _ => reply(200, r#"{"task_status":"completed","result":"متن"}"#),
            },
        },
        FAST,
    )
    .await;
    assert_eq!(result.as_deref(), Ok("متن"));
    assert_eq!(asked.len(), 4);

    let (result, asked) = whole_audio(
        |asked| match (asked.method.as_str(), asked.path.as_str()) {
            ("POST", "/api/media/v1/f/upload") => {
                reply(200, r#"{"url":"https://media.example/a.wav"}"#)
            }
            ("POST", _) => reply(200, r#"{"uid":"t-1"}"#),
            _ => reply(401, r#"{"detail":"Not authenticated"}"#),
        },
        FAST,
    )
    .await;
    assert_eq!(result.unwrap_err().failure, Failure::SignedOut);
    assert_eq!(asked.len(), 3);
}

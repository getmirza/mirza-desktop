//! A dictation from end to end against a local server that speaks the protocol of
//! ai-toolkit's `realtime.py`: the handshake, the config, the audio, "end", and the
//! server's answers and refusals.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mirza_desktop_core::errors::Failure;
use mirza_desktop_core::log::EventLog;
use mirza_desktop_core::session::{
    run_link, run_session, LinkEvent, PaidFrom, SessionEnd, SessionEvent, SessionOutcome,
    SessionParams,
};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_hdr_async, WebSocketStream};

type ServerSocket = WebSocketStream<TcpStream>;

/// What the server saw from the client.
#[derive(Default, Debug)]
struct Seen {
    authorization: Option<String>,
    path: Option<String>,
    config: Option<Value>,
    audio: Vec<u8>,
    frames: Vec<usize>,
    got_end: bool,
}

/// How the server behaves after the handshake.
#[derive(Clone, Copy)]
enum Script {
    /// Transcribes: a partial and a final while audio comes in, the last words and `finished` after "end".
    Transcribe,
    /// Refuses at connect: the user has no coins.
    NoCredit,
    /// Sends some text, then says the subscription ran out.
    SubscriptionExhausted,
    /// Sends some text, then drops the connection without a close.
    DropMidway,
    /// Takes "end" but never says `finished`.
    NeverFinishes,
    /// Takes "end", sends the last words, then closes normally without `finished`.
    ClosesAfterEnd,
    /// Accepts, then closes with the unauthorized code.
    CloseUnauthorized,
    /// Refuses the handshake with this status.
    RefuseHandshake(u16),
}

async fn send_json(socket: &mut ServerSocket, value: Value) {
    socket.send(Message::text(value.to_string())).await.unwrap();
}

async fn close_with(socket: &mut ServerSocket, code: u16) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: "".into(),
    };
    let _ = socket.close(Some(frame)).await;
}

/// Reads the config and then audio until "end" (true) or the client is gone (false).
async fn read_until_end(
    socket: &mut ServerSocket,
    seen: &Arc<Mutex<Seen>>,
    on_audio: Option<Value>,
) -> bool {
    let mut on_audio = on_audio;
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                let mut seen = seen.lock().unwrap();
                if seen.config.is_none() {
                    seen.config = Some(value);
                } else if value == json!({"type": "end"}) {
                    seen.got_end = true;
                    return true;
                }
            }
            Message::Binary(bytes) => {
                {
                    let mut seen = seen.lock().unwrap();
                    seen.frames.push(bytes.len());
                    seen.audio.extend_from_slice(&bytes);
                }
                if let Some(reply) = on_audio.take() {
                    send_json(socket, reply).await;
                }
            }
            _ => {}
        }
    }
    false
}

async fn serve(stream: TcpStream, script: Script, seen: Arc<Mutex<Seen>>) {
    let seen_in_handshake = seen.clone();
    // The callback's error type is tungstenite's own.
    #[allow(clippy::result_large_err)]
    let handshake = accept_hdr_async(stream, move |request: &Request, response: Response| {
        let mut seen = seen_in_handshake.lock().unwrap();
        seen.path = Some(request.uri().path().to_string());
        seen.authorization = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        if let Script::RefuseHandshake(status) = script {
            let mut refusal = ErrorResponse::new(None);
            *refusal.status_mut() = StatusCode::from_u16(status).unwrap();
            return Err(refusal);
        }
        Ok(response)
    })
    .await;
    let Ok(mut socket) = handshake else { return };

    match script {
        Script::Transcribe => {
            // The message shapes of realtime.py, with the tokens the client ignores.
            let partial = json!({"type": "partial", "text": "فردا ساع", "tokens": [{"text": "فردا ساع", "is_final": false}]});
            if !read_until_end(&mut socket, &seen, Some(partial)).await {
                return;
            }
            send_json(
                &mut socket,
                json!({"type": "session", "billing": "subscription", "seconds_left": 3540}),
            )
            .await;
            send_json(&mut socket, json!({"type": "final", "text": " فردا ساعت ده ", "tokens": [{"text": " فردا ساعت ده ", "is_final": true}]})).await;
            send_json(
                &mut socket,
                json!({"type": "partial", "text": "با تیم", "tokens": []}),
            )
            .await;
            send_json(
                &mut socket,
                json!({"type": "final", "text": "با تیم جلسه داریم.", "tokens": []}),
            )
            .await;
            send_json(&mut socket, json!({"type": "finished", "final_audio_proc_ms": 1000, "total_audio_proc_ms": 1000, "task_uid": "0193-abc"})).await;
            close_with(&mut socket, 1000).await;
        }
        Script::NoCredit => {
            send_json(&mut socket, json!({"type": "error", "error_code": "insufficient_quota", "detail": "Insufficient funds"})).await;
            close_with(&mut socket, 4402).await;
        }
        Script::SubscriptionExhausted => {
            let text = json!({"type": "final", "text": "متن تا اینجا ", "tokens": []});
            // Wait for some audio, answer with text, then refuse.
            while let Some(Ok(message)) = socket.next().await {
                if message.is_binary() {
                    send_json(&mut socket, text.clone()).await;
                    send_json(&mut socket, json!({"type": "error", "error_code": "subscription_exhausted", "retryable": false, "detail": "The subscription has no seconds left and there are no coins.", "task_uid": "0193-abc"})).await;
                    close_with(&mut socket, 4402).await;
                    break;
                }
            }
        }
        Script::DropMidway => {
            while let Some(Ok(message)) = socket.next().await {
                if message.is_binary() {
                    send_json(
                        &mut socket,
                        json!({"type": "final", "text": "نیمهٔ اول ", "tokens": []}),
                    )
                    .await;
                    break;
                }
            }
            // Dropping the socket cuts the TCP connection with no close frame.
            drop(socket);
        }
        Script::NeverFinishes => {
            let partial = json!({"type": "final", "text": "متن ", "tokens": []});
            if read_until_end(&mut socket, &seen, Some(partial)).await {
                send_json(
                    &mut socket,
                    json!({"type": "partial", "text": "ناتمام", "tokens": []}),
                )
                .await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        Script::ClosesAfterEnd => {
            if read_until_end(&mut socket, &seen, None).await {
                send_json(
                    &mut socket,
                    json!({"type": "final", "text": "آخرین کلمات", "tokens": []}),
                )
                .await;
                close_with(&mut socket, 1000).await;
            }
        }
        Script::CloseUnauthorized => close_with(&mut socket, 4401).await,
        Script::RefuseHandshake(_) => {}
    }
}

struct Dictation {
    outcome: SessionOutcome,
    seen: Arc<Mutex<Seen>>,
    events: Vec<SessionEvent>,
}

/// Starts the server, runs one dictation of `audio_blocks` microphone blocks, and stops.
async fn dictate(script: Script, audio_blocks: Vec<Vec<u8>>, stop: bool) -> Dictation {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let server_seen = seen.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        serve(stream, script, server_seen).await;
    });

    let mut params =
        SessionParams::dictation(&format!("http://{address}/api/ai/v1"), "tok-1", "session-1");
    params.finish_grace = Duration::from_millis(300);
    let (audio, audio_rx) = mpsc::unbounded_channel();
    // The microphone starts before the socket is open: these blocks wait in the channel.
    for block in audio_blocks {
        audio.send(block).unwrap();
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let session = tokio::spawn(run_session(params, audio_rx, move |event| {
        sink.lock().unwrap().push(event)
    }));
    if stop {
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(audio);
        let outcome = tokio::time::timeout(Duration::from_secs(10), session)
            .await
            .unwrap()
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
        let events = events.lock().unwrap().clone();
        return Dictation {
            outcome,
            seen,
            events,
        };
    }
    // The user never stops: the session must end by itself.
    let outcome = tokio::time::timeout(Duration::from_secs(10), session)
        .await
        .unwrap()
        .unwrap();
    drop(audio);
    let events = events.lock().unwrap().clone();
    Dictation {
        outcome,
        seen,
        events,
    }
}

/// Microphone blocks of 10 ms (320 bytes), `count` of them, with a recognisable pattern.
fn mic_blocks(count: usize) -> Vec<Vec<u8>> {
    (0..count).map(|i| vec![(i % 251) as u8; 320]).collect()
}

#[tokio::test]
async fn a_dictation_sends_config_audio_and_end_and_returns_the_text() {
    let blocks = mic_blocks(25);
    let all_audio: Vec<u8> = blocks.concat();
    let run = dictate(Script::Transcribe, blocks, true).await;

    assert_eq!(run.outcome.end, SessionEnd::Finished);
    assert_eq!(run.outcome.text, "فردا ساعت ده با تیم جلسه داریم.");
    assert_eq!(run.outcome.audio_bytes, 8000);
    assert_eq!(run.outcome.billing, Some("subscription"));
    assert!(run.outcome.opened);

    let seen = run.seen.lock().unwrap();
    assert_eq!(
        seen.path.as_deref(),
        Some("/api/ai/v1/transcribes/realtime")
    );
    assert_eq!(seen.authorization.as_deref(), Some("Bearer tok-1"));
    assert_eq!(
        seen.config,
        Some(json!({
            "audio_format": "pcm_s16le",
            "sample_rate": 16000,
            "num_channels": 1,
            "language_hints": ["fa", "en"],
            "enable_endpoint_detection": true,
            "attempt_id": "session-1",
            "purpose": "dictation",
        }))
    );
    // Every byte arrives, in order, in blocks of at least 100 ms except the last.
    assert_eq!(seen.audio, all_audio);
    assert!(
        seen.frames[..seen.frames.len() - 1]
            .iter()
            .all(|size| *size >= 3200),
        "{:?}",
        seen.frames
    );
    assert!(seen.got_end);

    assert_eq!(run.events.first(), Some(&SessionEvent::Opened));
    assert!(run.events.contains(&SessionEvent::Live("فردا ساع".into())));
    assert_eq!(
        run.events.last(),
        Some(&SessionEvent::Live(
            " فردا ساعت ده با تیم جلسه داریم.".into()
        ))
    );
}

#[tokio::test]
async fn a_link_also_reports_how_it_is_paid_and_the_servers_task() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        serve(stream, Script::Transcribe, seen).await;
    });
    let mut params =
        SessionParams::dictation(&format!("http://{address}/api/ai/v1"), "tok-1", "session-1");
    params.finish_grace = Duration::from_millis(300);
    let (audio, audio_rx) = mpsc::unbounded_channel();
    for block in mic_blocks(25) {
        audio.send(block).unwrap();
    }
    drop(audio);
    let mut events = Vec::new();

    let link = run_link(params, audio_rx, |event| events.push(event)).await;

    assert_eq!(link.session.end, SessionEnd::Finished);
    assert_eq!(link.session.text, "فردا ساعت ده با تیم جلسه داریم.");
    assert_eq!(link.task_uid.as_deref(), Some("0193-abc"));
    assert_eq!(
        events.first(),
        Some(&LinkEvent::Session(SessionEvent::Opened))
    );
    let paid: Vec<&LinkEvent> = events
        .iter()
        .filter(|event| matches!(event, LinkEvent::Paid(_)))
        .collect();
    assert_eq!(
        paid,
        [&LinkEvent::Paid(PaidFrom {
            billing: "subscription".into(),
            seconds_left: Some(3540),
            reason: None,
        })]
    );
}

#[tokio::test]
async fn no_coins_is_refused_at_connect() {
    let run = dictate(Script::NoCredit, mic_blocks(25), false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::NoCredit));
    assert_eq!(run.outcome.text, "");
    assert_eq!(
        Failure::NoCredit.dictation_message(),
        "دیکته انجام نشد. اعتبارتان تمام شده است؛ از حساب میرزا اعتبار بخرید."
    );
}

#[tokio::test]
async fn an_exhausted_subscription_keeps_the_text_so_far() {
    let run = dictate(Script::SubscriptionExhausted, mic_blocks(25), false).await;
    assert_eq!(
        run.outcome.end,
        SessionEnd::Failed(Failure::SubscriptionExhausted)
    );
    assert_eq!(run.outcome.text, "متن تا اینجا");
}

#[tokio::test]
async fn a_connection_cut_midway_keeps_the_text_so_far() {
    let run = dictate(Script::DropMidway, mic_blocks(25), false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::Cut));
    assert_eq!(run.outcome.text, "نیمهٔ اول");
}

#[tokio::test]
async fn a_server_that_never_finishes_is_not_waited_for_forever() {
    let started = std::time::Instant::now();
    let run = dictate(Script::NeverFinishes, mic_blocks(25), true).await;
    assert_eq!(run.outcome.end, SessionEnd::FinishTimeout);
    // The settled words and the tail the user saw.
    assert_eq!(run.outcome.text, "متن ناتمام");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_normal_close_after_end_uses_the_text_that_came() {
    let run = dictate(Script::ClosesAfterEnd, mic_blocks(25), true).await;
    assert_eq!(run.outcome.end, SessionEnd::Closed);
    assert_eq!(run.outcome.text, "آخرین کلمات");
}

#[tokio::test]
async fn the_unauthorized_close_code_means_signed_out() {
    let run = dictate(Script::CloseUnauthorized, mic_blocks(5), false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::SignedOut));
}

#[tokio::test]
async fn a_refused_handshake_maps_by_status() {
    let run = dictate(Script::RefuseHandshake(401), vec![], false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::SignedOut));
    assert!(!run.outcome.opened);
    assert!(run.events.is_empty());

    let run = dictate(Script::RefuseHandshake(403), vec![], false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::NotAllowed));

    let run = dictate(Script::RefuseHandshake(503), vec![], false).await;
    assert_eq!(run.outcome.end, SessionEnd::Failed(Failure::ServerDown));
}

#[tokio::test]
async fn nothing_listening_is_no_internet() {
    // Bind and drop to get a port nobody listens on.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let params =
        SessionParams::dictation(&format!("http://{address}/api/ai/v1"), "tok-1", "session-1");
    let (_audio, audio_rx) = mpsc::unbounded_channel();
    let outcome = run_session(params, audio_rx, |_| {}).await;
    assert_eq!(outcome.end, SessionEnd::Failed(Failure::NoInternet));
    assert!(!outcome.opened);
}

#[tokio::test]
async fn the_log_of_a_dictation_never_holds_the_text() {
    let run = dictate(Script::Transcribe, mic_blocks(25), true).await;
    let dir = tempfile::tempdir().unwrap();
    let log = EventLog::open(dir.path());
    log.info(
        "dictation_end",
        Some("session-1"),
        &run.outcome.log_fields(),
    );
    let failed = dictate(Script::SubscriptionExhausted, mic_blocks(25), false).await;
    log.error(
        "dictation_end",
        Some("session-2"),
        &failed.outcome.log_fields(),
    );

    let raw = std::fs::read_to_string(log.path().unwrap()).unwrap();
    for word in ["فردا", "جلسه", "متن", "tok-1"] {
        assert!(!raw.contains(word), "the log holds {word:?}: {raw}");
    }
    let events: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[0]["session_id"], "session-1");
    assert_eq!(events[0]["end"], "finished");
    assert_eq!(events[0]["audio_ms"], 250);
    assert_eq!(events[0]["text_chars"], 31);
    assert_eq!(events[0]["billing"], "subscription");
    assert_eq!(events[1]["failure"], "subscription_exhausted");
    assert_eq!(events[1]["text_chars"], 12);
}

/// Real TLS, real server, no account: production refuses a token that is not one.
/// Run by hand: `cargo test -p mirza-desktop-core --test session -- --ignored`.
#[tokio::test]
#[ignore = "talks to the production server"]
async fn live_production_refuses_a_bad_token() {
    let params = SessionParams::dictation(
        mirza_desktop_core::config::API_BASE,
        "not-a-token",
        "live-check",
    );
    let (_audio, audio_rx) = mpsc::unbounded_channel();
    let outcome = run_session(params, audio_rx, |_| {}).await;
    println!(
        "live outcome: {:?} detail: {:?}",
        outcome.end, outcome.detail
    );
    assert!(
        matches!(
            outcome.end,
            SessionEnd::Failed(Failure::SignedOut | Failure::NotAllowed)
        ),
        "{outcome:?}"
    );
}

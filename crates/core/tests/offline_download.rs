//! Model downloads against a local HTTP server: pieces, a link that breaks, a stop and
//! a later continue, a damaged file, a missing file, and a whole model. The cases of
//! the Android keyboard's `ModelDownloadTest`, and a few more.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mirza_desktop_core::offline::catalog::{ModelFile, ModelSpec, Runtime};
use mirza_desktop_core::offline::download::{
    part_path, sha256_file, unchecked_path, Cancel, DownloadError, Downloader, RETRIES,
};
use mirza_desktop_core::offline::store::ModelStore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const GOOD: &[u8] = b"the right model";
const BAD: &[u8] = b"a damaged model";

fn big() -> Vec<u8> {
    (0..10_000u32).map(|i| (i % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    fs::write(&path, bytes).unwrap();
    sha256_file(&path).unwrap()
}

/// A server that honours Range, like getmirza.ir, and can misbehave on request.
#[derive(Default)]
struct Server {
    requests: AtomicUsize,
    /// Ranges asked of `/ranged`, as (from, to).
    ranges: Mutex<Vec<(usize, usize)>>,
    /// Break the link after this many bytes of the next `/ranged` reply (once).
    drop_after: Mutex<Option<usize>>,
    /// Answer 503 to this many requests first.
    busy: Mutex<usize>,
}

async fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn serve(server: Arc<Server>, mut stream: TcpStream) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await.unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let range = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("range: bytes=")
                .map(str::to_string)
        })
        .and_then(|range| {
            let (from, to) = range.trim().split_once('-')?;
            Some((from.parse::<usize>().ok()?, to.parse::<usize>().ok()))
        });
    server.requests.fetch_add(1, Ordering::SeqCst);
    let busy = {
        let mut left = server.busy.lock().unwrap();
        let busy = *left > 0;
        *left = left.saturating_sub(1);
        busy
    };
    if busy {
        return reply(&mut stream, "503 Service Unavailable", "", b"").await;
    }
    let ranged = |body: Vec<u8>| {
        let (from, to) = range.unwrap_or((0, None));
        let to = to.unwrap_or(usize::MAX).min(body.len().saturating_sub(1));
        (from, to, body)
    };
    match path.as_str() {
        "/good" => reply(&mut stream, "200 OK", "", GOOD).await,
        "/bad" => reply(&mut stream, "200 OK", "", BAD).await,
        // Ignores Range, as a plain file server may.
        "/whole" => reply(&mut stream, "200 OK", "", &big()).await,
        "/always-drops" => {
            let head = "HTTP/1.1 206 Partial Content\r\nContent-Length: 3000\r\nContent-Range: bytes 0-2999/10000\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
        "/ranged" | "/model/host/tokens.txt" | "/model/host/model.onnx" => {
            let body = match path.as_str() {
                "/model/host/tokens.txt" => GOOD.to_vec(),
                _ => big(),
            };
            let (from, to, body) = ranged(body);
            if from >= body.len() {
                return reply(&mut stream, "416 Range Not Satisfiable", "", b"").await;
            }
            server.ranges.lock().unwrap().push((from, to));
            let slice = &body[from..=to];
            let headers = format!("Content-Range: bytes {from}-{to}/{}\r\n", body.len());
            let cut = server
                .drop_after
                .lock()
                .unwrap()
                .take_if(|cut| slice.len() > *cut);
            match cut {
                Some(cut) => {
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&slice[..cut]).await;
                    let _ = stream.shutdown().await;
                }
                None => reply(&mut stream, "206 Partial Content", &headers, slice).await,
            }
        }
        _ => reply(&mut stream, "404 Not Found", "", b"").await,
    }
}

async fn start() -> (Arc<Server>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = Arc::new(Server::default());
    let shared = server.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(shared.clone(), stream));
        }
    });
    (server, base)
}

/// A downloader with small pieces that records its retry waits instead of waiting.
fn downloader(piece_bytes: u64) -> (Downloader, Arc<Mutex<Vec<Duration>>>) {
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = waits.clone();
    let mut downloader = Downloader::new().unwrap();
    downloader.piece_bytes = piece_bytes;
    downloader.pause = Box::new(move |wait| {
        recorded.lock().unwrap().push(wait);
        Box::pin(async {})
    });
    (downloader, waits)
}

fn leftovers(dest: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_good_file_is_accepted_and_nothing_else_is_left() {
    let (_, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let (downloader, waits) = downloader(3_000);
    let mut progress = Vec::new();
    downloader
        .download_verified(
            &format!("{base}/good"),
            &dest,
            &sha(GOOD),
            &Cancel::new(),
            &mut |p| progress.push(p),
        )
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), GOOD);
    assert_eq!(leftovers(&dest), ["model.onnx"]);
    assert!(waits.lock().unwrap().is_empty());
    assert!(!progress.is_empty());
}

#[tokio::test]
async fn a_damaged_file_never_appears_under_the_real_name() {
    let (_, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let (downloader, _) = downloader(3_000);
    let result = downloader
        .download_verified(
            &format!("{base}/bad"),
            &dest,
            &sha(GOOD),
            &Cancel::new(),
            &mut |_| {},
        )
        .await;
    assert_eq!(result, Err(DownloadError::Damaged));
    assert!(leftovers(&dest).is_empty(), "{:?}", leftovers(&dest));
}

#[tokio::test]
async fn a_damaged_download_never_replaces_a_good_file_already_there() {
    let (_, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    fs::write(&dest, GOOD).unwrap();
    let (downloader, _) = downloader(3_000);
    let result = downloader
        .download_verified(
            &format!("{base}/bad"),
            &dest,
            &sha(GOOD),
            &Cancel::new(),
            &mut |_| {},
        )
        .await;
    assert_eq!(result, Err(DownloadError::Damaged));
    assert_eq!(fs::read(&dest).unwrap(), GOOD);
}

#[tokio::test]
async fn a_missing_file_says_so_at_once_without_retries() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let (downloader, waits) = downloader(3_000);
    let result = downloader
        .download_verified(
            &format!("{base}/missing"),
            &dest,
            &sha(GOOD),
            &Cancel::new(),
            &mut |_| {},
        )
        .await;
    assert_eq!(result, Err(DownloadError::Refused(404)));
    assert!(result
        .unwrap_err()
        .message_fa()
        .contains("روی سرور میرزا نیست"));
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
    assert!(waits.lock().unwrap().is_empty());
    assert!(!dest.exists());
}

#[tokio::test]
async fn the_file_comes_in_pieces_and_a_broken_piece_continues_where_it_stopped() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    *server.drop_after.lock().unwrap() = Some(1_500);
    let (downloader, waits) = downloader(3_000);
    let mut progress: Vec<f32> = Vec::new();
    downloader
        .download_verified(
            &format!("{base}/ranged"),
            &dest,
            &sha(&big()),
            &Cancel::new(),
            &mut |p| progress.extend(p),
        )
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
    // 0-2999 broke at 1500; then 1500-4499, 4500-7499, 7500-9999: the broken piece is
    // not asked for from 0 again.
    assert_eq!(
        *server.ranges.lock().unwrap(),
        [(0, 2_999), (1_500, 4_499), (4_500, 7_499), (7_500, 9_999)]
    );
    assert_eq!(*waits.lock().unwrap(), [Duration::from_secs(1)]);
    assert_eq!(leftovers(&dest), ["model.onnx"]);
    // The bar never goes back and ends full.
    assert!(progress.windows(2).all(|w| w[0] <= w[1]), "{progress:?}");
    assert_eq!(progress.last(), Some(&1.0));
}

#[tokio::test]
async fn a_stopped_download_keeps_its_pieces_and_the_next_try_asks_only_for_the_rest() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let url = format!("{base}/ranged");
    let (downloader, _) = downloader(3_000);
    let cancel = Cancel::new();
    let stop = cancel.clone();
    let mut seen = 0;
    let result = downloader
        .download_verified(&url, &dest, &sha(&big()), &cancel, &mut |p| {
            // Stop once the second piece has started.
            seen += 1;
            if p.is_some_and(|p| p > 0.3) {
                stop.cancel();
            }
        })
        .await;
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert!(seen > 0);
    let kept = fs::metadata(part_path(&unchecked_path(&dest)))
        .unwrap()
        .len();
    assert!((3_000..10_000).contains(&kept), "kept {kept}");
    assert!(!dest.exists());

    server.ranges.lock().unwrap().clear();
    downloader
        .download_verified(&url, &dest, &sha(&big()), &Cancel::new(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
    let ranges = server.ranges.lock().unwrap().clone();
    assert_eq!(ranges[0].0, kept as usize, "{ranges:?}");
    assert!(ranges.len() <= 3, "{ranges:?}");
}

#[tokio::test]
async fn a_link_that_keeps_breaking_gives_up_after_the_retries() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let (downloader, waits) = downloader(3_000);
    let result = downloader
        .download(
            &format!("{base}/always-drops"),
            &dest,
            &Cancel::new(),
            &mut |_| {},
        )
        .await;
    assert!(
        matches!(
            result,
            Err(DownloadError::Network { .. } | DownloadError::Incomplete)
        ),
        "{result:?}"
    );
    assert!(!dest.exists());
    let seconds: Vec<u64> = waits
        .lock()
        .unwrap()
        .iter()
        .map(Duration::as_secs)
        .collect();
    assert_eq!(seconds, [1, 2, 4, 8, 16]);
    assert_eq!(server.requests.load(Ordering::SeqCst) as u32, RETRIES + 1);
}

#[tokio::test]
async fn a_busy_server_is_asked_again() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    *server.busy.lock().unwrap() = 2;
    let (downloader, waits) = downloader(20_000);
    downloader
        .download_verified(
            &format!("{base}/ranged"),
            &dest,
            &sha(&big()),
            &Cancel::new(),
            &mut |_| {},
        )
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
    assert_eq!(waits.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_server_that_ignores_range_gives_the_whole_file_from_the_start() {
    let (_, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    // An old part of something else must not end up in front of the file.
    fs::write(part_path(&unchecked_path(&dest)), b"old junk").unwrap();
    let (downloader, _) = downloader(3_000);
    downloader
        .download_verified(
            &format!("{base}/whole"),
            &dest,
            &sha(&big()),
            &Cancel::new(),
            &mut |_| {},
        )
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
}

#[tokio::test]
async fn a_part_that_is_already_whole_is_checked_and_a_wrong_one_is_thrown_away() {
    let (server, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let url = format!("{base}/ranged");
    let part = part_path(&unchecked_path(&dest));
    let (downloader, _) = downloader(3_000);

    // The app closed after the last piece, before the rename.
    fs::write(&part, big()).unwrap();
    downloader
        .download_verified(&url, &dest, &sha(&big()), &Cancel::new(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
    assert!(server.ranges.lock().unwrap().is_empty());

    // A part with the right size and the wrong content: refused and removed, so the
    // next try starts clean.
    fs::remove_file(&dest).unwrap();
    fs::write(&part, vec![7u8; 10_000]).unwrap();
    let result = downloader
        .download_verified(&url, &dest, &sha(&big()), &Cancel::new(), &mut |_| {})
        .await;
    assert_eq!(result, Err(DownloadError::Damaged));
    assert!(leftovers(&dest).is_empty());
    downloader
        .download_verified(&url, &dest, &sha(&big()), &Cancel::new(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), big());
}

#[tokio::test]
async fn a_stop_during_the_wait_before_a_retry_ends_the_download_at_once() {
    let (_, base) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    // The real wait (1 s, then more): the stop must not wait for it.
    let mut downloader = Downloader::new().unwrap();
    downloader.pause = Box::new(|_| Box::pin(tokio::time::sleep(Duration::from_secs(60))));
    let cancel = Cancel::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        stop.cancel();
    });
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        downloader.download(&format!("{base}/always-drops"), &dest, &cancel, &mut |_| {}),
    )
    .await
    .expect("the stop was not seen");
    assert_eq!(result, Err(DownloadError::Cancelled));
}

#[tokio::test]
async fn no_server_at_all_is_a_network_failure_with_a_persian_sentence() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.onnx");
    let (downloader, waits) = downloader(3_000);
    // A port nothing listens on.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/ranged", listener.local_addr().unwrap());
    drop(listener);
    let result = downloader
        .download(&url, &dest, &Cancel::new(), &mut |_| {})
        .await;
    let error = result.unwrap_err();
    assert!(matches!(error, DownloadError::Network { .. }), "{error:?}");
    assert!(error.message_fa().starts_with("دانلود نشد. "));
    assert_eq!(waits.lock().unwrap().len(), RETRIES as usize);
    // The log detail never carries the address.
    assert!(!error.detail().contains("127.0.0.1"), "{}", error.detail());
}

/// A model of two small files served under `/model/host/`.
fn test_model() -> &'static ModelSpec {
    let files: &'static [ModelFile] = Box::leak(Box::new([
        ModelFile {
            name: "tokens.txt",
            bytes: GOOD.len() as u64,
            sha256: Box::leak(sha(GOOD).into_boxed_str()),
        },
        ModelFile {
            name: "model.onnx",
            bytes: 10_000,
            sha256: Box::leak(sha(&big()).into_boxed_str()),
        },
    ]));
    Box::leak(Box::new(ModelSpec {
        id: "test",
        language: "fa",
        runtime: Runtime::NemoCtc,
        label_fa: "سبک",
        note_fa: "",
        dir: "test-model",
        host_dir: "host",
        files,
        peak_ram_mb: 1,
        license: "test",
    }))
}

#[tokio::test]
async fn a_whole_model_downloads_resumes_after_a_stop_and_is_not_fetched_twice() {
    let (server, base) = start().await;
    let root = tempfile::tempdir().unwrap();
    let store = ModelStore::new(root.path());
    let model = test_model();
    let (mut downloader, _) = downloader(3_000);
    downloader.models_base_url = format!("{base}/model");

    // Stopped midway through the big file.
    let cancel = Cancel::new();
    let stop = cancel.clone();
    let result = store
        .download(&downloader, model, &cancel, &mut |fraction| {
            if fraction > 0.5 {
                stop.cancel();
            }
        })
        .await;
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert!(!store.is_ready(model));
    let kept = store.bytes_on_disk(model);
    assert!(
        kept > GOOD.len() as u64 && kept < model.download_bytes(),
        "kept {kept}"
    );

    // The next try takes only what is missing, and the bar goes up to full.
    server.requests.store(0, Ordering::SeqCst);
    let mut progress = Vec::new();
    store
        .download(&downloader, model, &Cancel::new(), &mut |fraction| {
            progress.push(fraction)
        })
        .await
        .unwrap();
    assert!(store.is_ready(model));
    assert_eq!(
        fs::read(store.dir(model).join("model.onnx")).unwrap(),
        big()
    );
    assert_eq!(fs::read(store.dir(model).join("tokens.txt")).unwrap(), GOOD);
    assert!(progress.windows(2).all(|w| w[0] <= w[1]), "{progress:?}");
    // After the file that is already here, the bar starts at what was kept, not at zero.
    assert!(
        progress[1] >= kept as f32 / model.download_bytes() as f32 - 0.01,
        "{progress:?}"
    );
    assert_eq!(progress.last(), Some(&1.0));
    // The tokens file was already right: only pieces of the big file were asked for.
    assert!(server.requests.load(Ordering::SeqCst) <= 3);
    assert_eq!(store.bytes_on_disk(model), model.download_bytes());

    assert_eq!(store.verify(model), Ok(()));

    // Everything is here and right: nothing is asked of the server.
    server.requests.store(0, Ordering::SeqCst);
    store
        .download(&downloader, model, &Cancel::new(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(server.requests.load(Ordering::SeqCst), 0);

    // A file damaged on disk later (same size, other content) is fetched again.
    fs::write(store.dir(model).join("tokens.txt"), BAD).unwrap();
    assert_eq!(store.verify(model), Err("tokens.txt"));
    store
        .download(&downloader, model, &Cancel::new(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(fs::read(store.dir(model).join("tokens.txt")).unwrap(), GOOD);
}
